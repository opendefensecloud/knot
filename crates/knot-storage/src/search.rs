//! Postgres-backed full-text search across docs in a workspace.
//!
//! Indexes:
//! - `documents.title_tsv` (STORED GENERATED, english)
//! - `doc_markdown_cache.body_tsv` (STORED GENERATED, english)
//!
//! Body search is eventually consistent — the cache lags live editor
//! state until the next snapshot. v0.1 accepts this lag.
//!
//! Query model: prefix matching via `to_tsquery` with `:*` suffix on each
//! word. The user's raw input goes through `to_prefix_tsquery` which quotes
//! each word, also looks for it without its punctuation, drops words with
//! under 2 letters or digits, and ANDs the rest. No usable word → empty
//! result list (no DB hit).

use async_trait::async_trait;
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum SearchStoreError {
    #[error("sqlx: {0}")]
    Sqlx(#[from] sqlx::Error),
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SearchHit {
    pub doc_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub title: String,
    pub snippet: String,
    pub rank: f32,
}

#[async_trait]
pub trait SearchStore: Send + Sync {
    /// Up to `limit` live docs matching `q`, best first. Docs in `hidden`
    /// (those the caller can't read) are left out before the limit is
    /// applied, so they can't crowd readable matches out of the page.
    async fn search(
        &self,
        workspace_id: Uuid,
        q: &str,
        limit: i64,
        hidden: &[Uuid],
    ) -> Result<Vec<SearchHit>, SearchStoreError>;
}

/// How many parts of words (runs of letters and digits) a query may have.
/// The cost of matching and highlighting grows with the parts times their
/// matches in a page, and a single word can hold any number of them.
const MAX_PARTS: usize = 8;

/// The same bound on what Postgres made of the query, in `numnode`s (words
/// and operators): [`MAX_PARTS`] parts give at most 31. It only takes effect
/// when Postgres splits a word where Rust sees one part, as it may for rare
/// characters, depending on the database's locale.
const MAX_QUERY_NODES: i32 = 40;

/// Build a `to_tsquery`-safe expression that ANDs the query's words, each as
/// a prefix (`:*`). Returns `None` when it has no usable words. What follows
/// the first [`MAX_PARTS`] parts is ignored.
pub(crate) fn to_prefix_tsquery(raw: &str) -> Option<String> {
    let words: Vec<String> = first_parts(raw)
        .split_whitespace()
        .filter_map(word_tsquery)
        .collect();
    (!words.is_empty()).then(|| words.join(" & "))
}

/// One word of a query: as it is written, or with its punctuation left out,
/// so "front-end" finds "front-end" and "frontend". `None` when it has under
/// two letters or digits.
///
/// The written form is quoted, so Postgres splits it as it did the indexed
/// text: "kube-proxy", "v1.31" and "Schlüssel" match themselves. Quoting also
/// makes every operator character plain text; only `'` and `\` need escaping.
fn word_tsquery(word: &str) -> Option<String> {
    let closed_up: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
    if closed_up.chars().count() < 2 {
        return None;
    }
    // Inside a text, Postgres indexes "~/.kube" and "./bin" from the slash on.
    // It refuses NUL.
    let written = word
        .trim_start_matches(['~', '.'])
        .replace(char::is_control, "");
    if written == closed_up {
        return Some(format!("'{closed_up}':*"));
    }
    let written = written.replace('\\', r"\\").replace('\'', "''");
    Some(format!("('{written}':* | '{closed_up}':*)"))
}

/// `raw` up to the end of its [`MAX_PARTS`]th part.
fn first_parts(raw: &str) -> &str {
    let mut parts = 0;
    let mut in_part = false;
    for (at, c) in raw.char_indices() {
        if c.is_alphanumeric() && !in_part {
            if parts == MAX_PARTS {
                return &raw[..at];
            }
            parts += 1;
        }
        in_part = c.is_alphanumeric();
    }
    raw
}

pub struct PgSearchStore {
    pool: PgPool,
}

impl PgSearchStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl SearchStore for PgSearchStore {
    async fn search(
        &self,
        workspace_id: Uuid,
        q: &str,
        limit: i64,
        hidden: &[Uuid],
    ) -> Result<Vec<SearchHit>, SearchStoreError> {
        let Some(ts) = to_prefix_tsquery(q) else {
            return Ok(vec![]);
        };
        let rows: Vec<(Uuid, Option<Uuid>, String, Option<String>, f32)> = sqlx::query_as(
            r#"
            SELECT d.id,
                   d.parent_id,
                   d.title,
                   CASE
                     WHEN c.body_tsv @@ to_tsquery('english', $2) THEN
                       ts_headline('english', c.markdown_text,
                                   to_tsquery('english', $2),
                                   'MaxFragments=2,MinWords=5,MaxWords=15,StartSel=<b>,StopSel=</b>')
                     ELSE NULL
                   END AS snippet,
                   GREATEST(
                     COALESCE(ts_rank_cd(d.title_tsv, to_tsquery('english', $2)), 0.0) * 2.0,
                     COALESCE(ts_rank_cd(c.body_tsv,  to_tsquery('english', $2)), 0.0)
                   )::real AS rank
              FROM documents d
              LEFT JOIN doc_markdown_cache c ON c.doc_id = d.id
             WHERE d.workspace_id = $1
               AND d.archived_at IS NULL
               AND NOT (d.id = ANY($4))
               AND numnode(to_tsquery('english', $2)) <= $5
               AND (
                     d.title_tsv @@ to_tsquery('english', $2)
                  OR c.body_tsv  @@ to_tsquery('english', $2)
                   )
             ORDER BY rank DESC
             LIMIT $3
            "#,
        )
        .bind(workspace_id)
        .bind(&ts)
        .bind(limit)
        .bind(hidden)
        .bind(MAX_QUERY_NODES)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|(doc_id, parent_id, title, snippet, rank)| SearchHit {
                doc_id,
                parent_id,
                title,
                snippet: snippet.unwrap_or_default(),
                rank,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::to_prefix_tsquery;

    #[test]
    fn words_are_quoted_and_also_searched_without_punctuation() {
        assert_eq!(
            to_prefix_tsquery("foo & bär-x"),
            Some("'foo':* & ('bär-x':* | 'bärx':*)".into())
        );
        assert_eq!(
            to_prefix_tsquery(r"it's a\\b"),
            Some(r"('it''s':* | 'its':*) & ('a\\\\b':* | 'ab':*)".into())
        );
        assert_eq!(to_prefix_tsquery("a\0b"), Some("'ab':*".into()));
        assert_eq!(
            to_prefix_tsquery("~/.kube"),
            Some("('/.kube':* | 'kube':*)".into())
        );
    }

    #[test]
    fn drops_words_with_under_two_letters_or_digits() {
        assert_eq!(to_prefix_tsquery("a b cd C++"), Some("'cd':*".into()));
    }

    #[test]
    fn empty_when_no_usable_tokens() {
        assert_eq!(to_prefix_tsquery(""), None);
        assert_eq!(to_prefix_tsquery("!@#$%"), None);
        assert_eq!(to_prefix_tsquery("a b c"), None);
    }

    #[test]
    fn caps_the_parts_however_they_are_joined() {
        let words = |separator: &str, n: usize| {
            let parts: Vec<_> = (0..n).map(|i| format!("word{i}")).collect();
            parts.join(separator)
        };
        let spaced = to_prefix_tsquery(&words(" ", 20)).unwrap();
        assert_eq!(spaced.matches(":*").count(), 8);
        let joined = to_prefix_tsquery(&words(",", 1000)).unwrap();
        assert_eq!(
            joined,
            format!("('{},':* | '{}':*)", words(",", 8), words("", 8))
        );
    }
}
