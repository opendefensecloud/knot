//! Page-link index for the page graph. Links are derived from each page's
//! Markdown: every time the reindex worker refreshes a page it calls
//! `replace_for_doc` with the pages the text links to and the seq it
//! rendered. The `links_seq` column of the page's guard row (`index_seq`)
//! makes a refresh that finishes after a newer one write nothing.

use async_trait::async_trait;
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use crate::index_seq::{IndexKind, IndexSeq, IndexWrite, claim_index_write};

#[derive(Debug, Error)]
pub enum LinkStoreError {
    #[error("sqlx: {0}")]
    Sqlx(#[from] sqlx::Error),
}

#[async_trait]
pub trait LinkStore: Send + Sync + 'static {
    /// Replace the page's outgoing links with those of its render at `seq`.
    /// Keeps only targets that are pages of `workspace_id` other than the
    /// source; duplicates collapse.
    ///
    /// Locks the source page's row (FOR KEY SHARE) first, then its guard row
    /// in `doc_index_seqs`, in one transaction with the write, and moves
    /// only the row's `links_seq`:
    /// - `Written`: the links were replaced and `links_seq` now holds `seq`.
    /// - `Skipped`: a refresh of a later seq already wrote the page's
    ///   links, so nothing was written. Not an error.
    /// - `PageGone`: the source page no longer exists; nothing was written.
    ///
    /// A write at the seq `links_seq` already holds is written again.
    async fn replace_for_doc(
        &self,
        workspace_id: Uuid,
        source_doc_id: Uuid,
        targets: &[Uuid],
        seq: IndexSeq,
    ) -> Result<IndexWrite, LinkStoreError>;

    /// Every (source, target) pair whose two pages are alive, not templates
    /// and not in `hidden`.
    async fn list_for_workspace(
        &self,
        workspace_id: Uuid,
        hidden: &[Uuid],
    ) -> Result<Vec<(Uuid, Uuid)>, LinkStoreError>;
}

pub struct PgLinkStore {
    pool: PgPool,
}

impl PgLinkStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl LinkStore for PgLinkStore {
    async fn replace_for_doc(
        &self,
        workspace_id: Uuid,
        source_doc_id: Uuid,
        targets: &[Uuid],
        seq: IndexSeq,
    ) -> Result<IndexWrite, LinkStoreError> {
        let mut tx = crate::begin(&self.pool).await?;
        let claimed = claim_index_write(&mut tx, source_doc_id, IndexKind::Links, seq).await?;
        if claimed != IndexWrite::Written {
            // Nothing written: dropping `tx` rolls it back.
            return Ok(claimed);
        }
        sqlx::query("DELETE FROM doc_links WHERE source_doc_id = $1")
            .bind(source_doc_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO doc_links (workspace_id, source_doc_id, target_doc_id) \
             SELECT $1, $2, d.id FROM documents d \
             WHERE d.id = ANY($3) AND d.workspace_id = $1 AND d.id <> $2 \
             ON CONFLICT DO NOTHING",
        )
        .bind(workspace_id)
        .bind(source_doc_id)
        .bind(targets)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(IndexWrite::Written)
    }

    async fn list_for_workspace(
        &self,
        workspace_id: Uuid,
        hidden: &[Uuid],
    ) -> Result<Vec<(Uuid, Uuid)>, LinkStoreError> {
        let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT l.source_doc_id, l.target_doc_id \
             FROM doc_links l \
             JOIN documents s ON s.id = l.source_doc_id \
             JOIN documents t ON t.id = l.target_doc_id \
             WHERE l.workspace_id = $1 \
               AND s.archived_at IS NULL AND NOT s.is_template \
               AND t.archived_at IS NULL AND NOT t.is_template \
               AND NOT (l.source_doc_id = ANY($2)) \
               AND NOT (l.target_doc_id = ANY($2)) \
             ORDER BY l.source_doc_id, l.target_doc_id",
        )
        .bind(workspace_id)
        .bind(hidden)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}
