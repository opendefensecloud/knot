//! Coalesces changes per `(doc_id, kind)` over a leading-edge window: the
//! window opens at the first pending change and closes `window` later. Each
//! (doc, kind) is sent once, in the order of its last change.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use knot_storage::DocStore;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Batch, ChangeKind, Lifecycle, WireMessage};

/// The changes of the open window, one per (doc, kind), in the order of
/// each one's last change: a kind that repeats moves to the end, so a page's
/// last event tells its final state (archived, restored, archived again
/// ends on `archived`).
pub(super) struct Pending {
    opened_at: Option<Instant>,
    /// Numbers the changes of the window, in arrival order.
    next_seq: u64,
    /// Per (doc, kind): the seq of its last change and its workspace.
    entries: HashMap<(Uuid, ChangeKind), (u64, Option<Uuid>)>,
}

impl Pending {
    pub(super) fn new() -> Self {
        Self {
            opened_at: None,
            next_seq: 0,
            entries: HashMap::new(),
        }
    }

    pub(super) fn push(
        &mut self,
        doc_id: Uuid,
        kind: ChangeKind,
        workspace_id: Option<Uuid>,
        now: Instant,
    ) {
        self.opened_at.get_or_insert(now);
        let seq = self.next_seq;
        self.next_seq += 1;
        let entry = self
            .entries
            .entry((doc_id, kind))
            .or_insert((seq, workspace_id));
        entry.0 = seq;
        if entry.1.is_none() {
            entry.1 = workspace_id;
        }
    }

    pub(super) fn deadline(&self, window: Duration) -> Option<Instant> {
        self.opened_at.map(|t| t + window)
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn take(&mut self) -> Vec<(Uuid, ChangeKind, Option<Uuid>)> {
        self.opened_at = None;
        self.next_seq = 0;
        let mut changes: Vec<_> = std::mem::take(&mut self.entries).into_iter().collect();
        changes.sort_unstable_by_key(|(_, (seq, _))| *seq);
        changes
            .into_iter()
            .map(|((doc_id, kind), (_, workspace_id))| (doc_id, kind, workspace_id))
            .collect()
    }
}

fn dropped(reason: &'static str, count: usize) {
    if count > 0 {
        metrics::counter!("knot_change_event_hook_events_dropped_total", "reason" => reason)
            .increment(count as u64);
    }
}

/// Close the window: resolve workspaces of content changes (a page gone
/// by now, e.g. purged, is skipped) and hand the batch to the connection,
/// tagged with the connection generation checked here: should that
/// connection end while this awaits, its successor drops the batch.
async fn flush(
    batch: Vec<(Uuid, ChangeKind, Option<Uuid>)>,
    out: &mpsc::Sender<Batch>,
    connected: &AtomicU64,
    docs: &dyn DocStore,
) {
    let epoch = connected.load(Ordering::Acquire);
    if epoch == 0 {
        dropped("disconnected", batch.len());
        return;
    }
    let at = chrono::Utc::now();
    let mut messages = Vec::with_capacity(batch.len());
    for (doc_id, kind, workspace_id) in batch {
        let workspace_id = match workspace_id {
            Some(ws) => ws,
            None => match docs.get(doc_id).await {
                Ok(Some(doc)) => doc.workspace_id,
                Ok(None) => {
                    tracing::debug!(%doc_id, "change event hook: page gone before flush; skipping");
                    continue;
                }
                Err(e) => {
                    tracing::warn!(error = ?e, %doc_id, "change event hook: workspace lookup failed");
                    dropped("lookup_failed", 1);
                    continue;
                }
            },
        };
        messages.push(WireMessage::PageChanged {
            doc_id,
            workspace_id,
            kind,
            at,
        });
    }
    if messages.is_empty() {
        return;
    }
    let message_count = messages.len();
    match out.try_send(Batch { epoch, messages }) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(_)) => dropped("queue_full", message_count),
        Err(mpsc::error::TrySendError::Closed(_)) => dropped("disconnected", message_count),
    }
}

pub(super) async fn run(
    mut lifecycle_rx: mpsc::Receiver<Lifecycle>,
    mut content_rx: mpsc::Receiver<Uuid>,
    out: mpsc::Sender<Batch>,
    connected: Arc<AtomicU64>,
    docs: Arc<dyn DocStore>,
    window: Duration,
    shutdown: CancellationToken,
) {
    let mut pending = Pending::new();
    loop {
        let deadline = pending.deadline(window);
        tokio::select! {
            _ = shutdown.cancelled() => {
                // The last window: report what it holds. Dropping `out` on
                // return then tells the connection nothing more comes.
                flush(pending.take(), &out, &connected, docs.as_ref()).await;
                return;
            }
            Some(lifecycle_change) = lifecycle_rx.recv() => {
                pending.push(
                    lifecycle_change.doc_id,
                    lifecycle_change.kind,
                    Some(lifecycle_change.workspace_id),
                    Instant::now(),
                );
            }
            Some(doc_id) = content_rx.recv() => {
                pending.push(doc_id, ChangeKind::Content, None, Instant::now());
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                flush(pending.take(), &out, &connected, docs.as_ref()).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::Instant;
    use uuid::Uuid;

    use crate::change_events::ChangeKind;

    /// The batch carries the connection generation `flush` checked, and
    /// nothing is handed over while disconnected (generation 0).
    #[tokio::test]
    async fn flush_tags_the_batch_with_the_connection_epoch() {
        // Never queried: every change below knows its workspace.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused@127.0.0.1:1/unused")
            .unwrap();
        let docs = knot_storage::PgDocStore::new(pool);
        let (tx, mut rx) = mpsc::channel(4);
        let connected = AtomicU64::new(7);
        let (doc, ws) = (Uuid::new_v4(), Uuid::new_v4());

        flush(
            vec![(doc, ChangeKind::Created, Some(ws))],
            &tx,
            &connected,
            &docs,
        )
        .await;
        let batch = rx.try_recv().expect("a batch");
        assert_eq!(batch.epoch, 7);
        assert_eq!(batch.messages.len(), 1);

        connected.store(0, Ordering::Release);
        flush(
            vec![(doc, ChangeKind::Created, Some(ws))],
            &tx,
            &connected,
            &docs,
        )
        .await;
        assert!(rx.try_recv().is_err(), "nothing sent while disconnected");
    }

    /// A failed workspace lookup is told apart from a failed send: a
    /// database outage must not point operators at the receiver.
    #[tokio::test(flavor = "current_thread")]
    async fn a_failed_workspace_lookup_is_counted_as_such() {
        // Nothing listens there: every lookup fails.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(200))
            .connect_lazy("postgres://unused@127.0.0.1:1/unused")
            .unwrap();
        let docs = knot_storage::PgDocStore::new(pool);
        let (tx, _rx) = mpsc::channel(4);
        let connected = AtomicU64::new(1);
        let counters = crate::change_events::tests::Counters::default();
        let _guard = metrics::set_default_local_recorder(&counters);
        flush(
            vec![(Uuid::new_v4(), ChangeKind::Content, None)],
            &tx,
            &connected,
            &docs,
        )
        .await;
        assert_eq!(
            *counters.0.lock().unwrap(),
            ["knot_change_event_hook_events_dropped_total{reason=lookup_failed}"]
        );
    }

    #[test]
    fn dedupes_per_doc_and_kind_in_order_of_the_last_change() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let now = Instant::now();
        let mut p = Pending::new();
        p.push(a, ChangeKind::Content, None, now);
        p.push(b, ChangeKind::Created, Some(Uuid::nil()), now);
        p.push(a, ChangeKind::Content, None, now);
        p.push(a, ChangeKind::Renamed, Some(Uuid::nil()), now);
        let kinds: Vec<_> = p.take().into_iter().map(|(d, k, _)| (d, k)).collect();
        assert_eq!(
            kinds,
            vec![
                (b, ChangeKind::Created),
                (a, ChangeKind::Content),
                (a, ChangeKind::Renamed)
            ]
        );
        assert!(p.is_empty());
    }

    /// The last event of a page tells its final state: archived, restored
    /// and archived again in one window ends on `archived`.
    #[test]
    fn a_repeated_kind_moves_to_the_end() {
        let (doc, ws) = (Uuid::new_v4(), Uuid::new_v4());
        let now = Instant::now();
        let mut p = Pending::new();
        p.push(doc, ChangeKind::Archived, Some(ws), now);
        p.push(doc, ChangeKind::Restored, Some(ws), now);
        p.push(doc, ChangeKind::Archived, Some(ws), now);
        let kinds: Vec<_> = p.take().into_iter().map(|(_, k, _)| k).collect();
        assert_eq!(kinds, vec![ChangeKind::Restored, ChangeKind::Archived]);
    }

    #[test]
    fn window_opens_at_first_change() {
        let t0 = Instant::now();
        let w = Duration::from_millis(100);
        let mut p = Pending::new();
        assert_eq!(p.deadline(w), None);
        p.push(Uuid::new_v4(), ChangeKind::Content, None, t0);
        p.push(
            Uuid::new_v4(),
            ChangeKind::Content,
            None,
            t0 + Duration::from_millis(80),
        );
        assert_eq!(p.deadline(w), Some(t0 + w));
        p.take();
        assert_eq!(p.deadline(w), None, "take closes the window");
    }

    #[test]
    fn a_known_workspace_wins_over_none() {
        let a = Uuid::new_v4();
        let ws = Uuid::new_v4();
        let mut p = Pending::new();
        p.push(a, ChangeKind::Content, None, Instant::now());
        p.push(a, ChangeKind::Content, Some(ws), Instant::now());
        assert_eq!(p.take(), vec![(a, ChangeKind::Content, Some(ws))]);
    }
}
