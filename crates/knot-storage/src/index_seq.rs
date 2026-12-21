//! The guard of a page's derived indexes (`doc_links`, `doc_tasks`): the
//! `doc_index_seqs` row that records the seq of the newest refresh that wrote
//! them. Every index write claims it first, so a refresh that finishes after
//! a newer one writes nothing, and two overlapping writes of one page run one
//! after the other (migration `20261221120000_doc_index_seqs`).

use uuid::Uuid;

use crate::updates_store::DOC_KEY_SHARE_SQL;

/// The `doc_updates.seq` a refresh rendered, which guards its index writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndexSeq(i64);

impl IndexSeq {
    /// For the first index write of a page that was just created (template, workspace import): 0.
    pub const NEW_PAGE: IndexSeq = IndexSeq(0);

    /// The guard seq of a refresh that rendered the page at `update_seq`.
    pub const fn from_update_seq(update_seq: i64) -> Self {
        IndexSeq(update_seq)
    }

    /// The seq, as stored in `doc_index_seqs.indexed_at_seq`.
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// What an index write did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexWrite {
    /// The rows were replaced and the guard now holds this seq.
    Written,
    /// A refresh of a later seq already wrote the page's indexes; nothing was written.
    Skipped,
    /// The page no longer exists; nothing was written.
    PageGone,
}

/// Moves the page's guard to `seq` unless it already holds a later one.
/// `<=`, as in `put_rendered`, so a re-render at the same seq still rewrites
/// the indexes. The upsert locks the guard row until the transaction ends,
/// so a second writer waits here and then compares against the committed
/// value.
const GUARD_UPSERT_SQL: &str = "INSERT INTO doc_index_seqs AS s (doc_id, indexed_at_seq) \
     VALUES ($1, $2) \
     ON CONFLICT (doc_id) DO UPDATE SET indexed_at_seq = EXCLUDED.indexed_at_seq \
     WHERE s.indexed_at_seq <= EXCLUDED.indexed_at_seq";

/// The first two statements of every index write, in `conn`'s transaction:
/// `DOC_KEY_SHARE_SQL` (`updates_store.rs`), then the guard upsert.
/// `Written` means the caller now holds the guard row and must write its rows.
/// `Skipped` and `PageGone` mean it must write nothing.
///
/// The page row comes first, as in every flush (`append_in_tx`), so a purge
/// of the page, which locks the page row before the cascade reaches the
/// guard row, waits for the write instead of deadlocking with it.
pub(crate) async fn claim_index_write(
    conn: &mut sqlx::PgConnection,
    doc_id: Uuid,
    seq: IndexSeq,
) -> Result<IndexWrite, sqlx::Error> {
    let page: Option<i32> = sqlx::query_scalar(DOC_KEY_SHARE_SQL)
        .bind(doc_id)
        .fetch_optional(&mut *conn)
        .await?;
    if page.is_none() {
        return Ok(IndexWrite::PageGone);
    }
    let claimed = sqlx::query(GUARD_UPSERT_SQL)
        .bind(doc_id)
        .bind(seq.get())
        .execute(&mut *conn)
        .await?;
    if claimed.rows_affected() == 0 {
        return Ok(IndexWrite::Skipped);
    }
    Ok(IndexWrite::Written)
}
