//! The guard of a page's derived indexes (`doc_links`, `doc_tasks`): the
//! `doc_index_seqs` row that records, for each index, the seq of the newest
//! refresh that wrote it. Every index write claims its own column first, so
//! a refresh that finishes after a newer one writes nothing, and two
//! overlapping writes of one page, of either index, run one after the other
//! (migration `20261221120000_doc_index_seqs`).

use uuid::Uuid;

use crate::updates_store::DOC_KEY_SHARE_SQL;

/// The `doc_updates.seq` a refresh rendered, which guards its index writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndexSeq(i64);

impl IndexSeq {
    /// The seq of a page with no stored update yet: 0. A copied page's task
    /// write (template, workspace import) claims it when the page has none.
    pub const NEW_PAGE: IndexSeq = IndexSeq(0);

    /// The guard seq of a refresh that rendered the page at `update_seq`.
    pub const fn from_update_seq(update_seq: i64) -> Self {
        IndexSeq(update_seq)
    }

    /// The seq, as stored in `doc_index_seqs` (`links_seq`, `tasks_seq`).
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// One of a page's derived indexes, each guarded by its own column of the
/// page's `doc_index_seqs` row, so that a refresh whose link write landed and
/// whose task write never ran leaves the tasks behind its render, where the
/// refresh sweep finds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IndexKind {
    /// `doc_links`, guarded by `links_seq`.
    Links,
    /// `doc_tasks`, guarded by `tasks_seq`.
    Tasks,
}

impl IndexKind {
    /// The `doc_index_seqs` column that guards this index.
    pub const fn column(self) -> &'static str {
        match self {
            IndexKind::Links => "links_seq",
            IndexKind::Tasks => "tasks_seq",
        }
    }

    /// The guard upsert of this index's column ([`LINKS_GUARD_UPSERT_SQL`],
    /// [`TASKS_GUARD_UPSERT_SQL`]).
    const fn guard_upsert_sql(self) -> &'static str {
        match self {
            IndexKind::Links => LINKS_GUARD_UPSERT_SQL,
            IndexKind::Tasks => TASKS_GUARD_UPSERT_SQL,
        }
    }
}

/// What an index write did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexWrite {
    /// The rows were replaced and the index's guard column now holds this seq.
    Written,
    /// A refresh of a later seq already wrote this index of the page; nothing was written.
    Skipped,
    /// The page no longer exists; nothing was written.
    PageGone,
}

/// Moves the page's `links_seq` to `$2` unless it already holds a later seq.
/// `<=`, as in `put_rendered`, so a re-render at the same seq still rewrites
/// the links; a NULL column (never written) counts as older than any seq.
/// The upsert locks the guard row until the transaction ends, whichever
/// column it moves, so a second index writer of the page waits here and then
/// compares against the committed value.
const LINKS_GUARD_UPSERT_SQL: &str = "INSERT INTO doc_index_seqs AS s (doc_id, links_seq) \
     VALUES ($1, $2) \
     ON CONFLICT (doc_id) DO UPDATE SET links_seq = EXCLUDED.links_seq \
     WHERE coalesce(s.links_seq, -1) <= EXCLUDED.links_seq";

/// [`LINKS_GUARD_UPSERT_SQL`] for `tasks_seq`.
const TASKS_GUARD_UPSERT_SQL: &str = "INSERT INTO doc_index_seqs AS s (doc_id, tasks_seq) \
     VALUES ($1, $2) \
     ON CONFLICT (doc_id) DO UPDATE SET tasks_seq = EXCLUDED.tasks_seq \
     WHERE coalesce(s.tasks_seq, -1) <= EXCLUDED.tasks_seq";

/// The first two statements of every write of the `index` of a page, in
/// `conn`'s transaction: `DOC_KEY_SHARE_SQL` (`updates_store.rs`), then the
/// upsert of that index's guard column, which moves only that column.
/// `Written` means the caller now holds the guard row and must write its rows.
/// `Skipped` and `PageGone` mean it must write nothing.
///
/// The page row comes first, as in every flush (`append_in_tx`), so a purge
/// of the page, which locks the page row before the cascade reaches the
/// guard row, waits for the write instead of deadlocking with it.
pub(crate) async fn claim_index_write(
    conn: &mut sqlx::PgConnection,
    doc_id: Uuid,
    index: IndexKind,
    seq: IndexSeq,
) -> Result<IndexWrite, sqlx::Error> {
    let page: Option<i32> = sqlx::query_scalar(DOC_KEY_SHARE_SQL)
        .bind(doc_id)
        .fetch_optional(&mut *conn)
        .await?;
    if page.is_none() {
        return Ok(IndexWrite::PageGone);
    }
    let claimed = sqlx::query(index.guard_upsert_sql())
        .bind(doc_id)
        .bind(seq.get())
        .execute(&mut *conn)
        .await?;
    if claimed.rows_affected() == 0 {
        return Ok(IndexWrite::Skipped);
    }
    Ok(IndexWrite::Written)
}
