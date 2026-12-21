//! GET  /api/docs/{id}/markdown    → text/markdown export
//! POST /api/docs/{id}/markdown    → cold-import markdown as a y-update
//!
//! The room actor is the exclusive owner of the live `DocHandle`, so we only
//! ask it for an encoded state snapshot (`Event::ExportState`) and perform
//! the (potentially expensive) markdown serialization here in the handler
//! against a transient doc. This keeps the actor responsive for editor
//! traffic and avoids polluting the `Engine` trait with a markdown concern.
//!
//! For import we parse the markdown to a y-update in the handler (pure
//! transform) and hand the bytes to the room, which applies + persists +
//! fans out to local connections.
//!
//! Import takes `?mode=append` (the default) or `?mode=replace`. Append adds
//! the content behind the page's last block
//! (`knot_markdown::from_markdown::parse_after`) and sends that through
//! `Event::ApplyUpdate`, so edits made meanwhile are kept. Replace goes
//! through `Event::ReplaceWithMarkdown`, which clears the fragment and applies
//! in a single transaction. The default stays `append` so existing callers are
//! unaffected; the doc page's import control asks for `replace`.

use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use knot_crdt::{Engine, YrsEngine};
use knot_storage::{IndexSeq, IndexWrite};
use tracing::Instrument;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{AuthContext, EffectiveDocRole};
use crate::http_error::json_err;

/// Detached refreshes ([`refresh_markdown_and_index_detached`]) one server
/// process runs at once. `TimeoutLayer` doesn't bound them, so this does:
/// under load, a request that finds every permit taken refreshes in its own
/// future instead of piling up another refresh that outlives it.
pub const MAX_DETACHED_REFRESHES: usize = 8;
/// How long a detached refresh may run before it is given up. A refresh
/// that waits on a room that stopped answering, or on a pool that hands out
/// no connection, would otherwise hold its permit forever.
pub const DETACHED_REFRESH_TIMEOUT: Duration = Duration::from_secs(120);

/// Errors `refresh_markdown_and_index` can return. Distinguishing the
/// kinds lets callers decide whether to surface them: the export
/// endpoint maps every variant to 500, while the patch endpoint logs
/// and ignores because the index refresh is bookkeeping rather than the
/// critical path.
#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    #[error("room actor unreachable for {0}")]
    RoomUnreachable(Uuid),
    #[error("room actor returned an error: {0}")]
    Actor(String),
    #[error("yrs apply: {0}")]
    Apply(String),
    #[error("markdown serialise: {0}")]
    Serialise(String),
    #[error("reading stored state: {0}")]
    Storage(String),
    /// The detached refresh did not finish: it ran past
    /// [`DETACHED_REFRESH_TIMEOUT`], or the runtime cancelled it (shutdown).
    #[error("refresh task cancelled for {0}")]
    Cancelled(Uuid),
}

/// Why [`current_snapshot`] could not copy a page's state, and why
/// [`live_snapshot`] could not once it had the room.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SnapshotError {
    #[error("room actor unreachable for {0}")]
    RoomUnreachable(Uuid),
    #[error("room actor: {0}")]
    Actor(knot_crdt::EngineError),
    #[error(transparent)]
    Apply(knot_crdt::EngineError),
    #[error("reading stored state: {0}")]
    Storage(String),
}

/// Why [`live_snapshot`] could not copy a page's state: it opens the room
/// first.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LiveSnapshotError {
    #[error("server state missing rooms registry")]
    NoRooms,
    #[error("room acquire failed for {doc_id}: {source}")]
    Acquire {
        doc_id: Uuid,
        source: knot_crdt::AcquireError,
    },
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
}

/// Keeps `RefreshError`'s variants and messages as they were before the
/// snapshot step was shared (Debug-formatted engine errors).
impl From<SnapshotError> for RefreshError {
    fn from(e: SnapshotError) -> Self {
        match e {
            SnapshotError::RoomUnreachable(doc_id) => Self::RoomUnreachable(doc_id),
            SnapshotError::Actor(e) => Self::Actor(format!("{e:?}")),
            SnapshotError::Apply(e) => Self::Apply(format!("{e:?}")),
            SnapshotError::Storage(e) => Self::Storage(e),
        }
    }
}

/// Copy the page's live state into a transient doc, with the room's seq at
/// the time of the copy. The room actor only encodes its state
/// (`Event::ExportState`), so it keeps serving editors while the caller
/// reads the copy. Used by the DOCX/ODT export, which opens the room.
pub(crate) async fn live_snapshot(
    state: &AppState,
    doc_id: Uuid,
) -> Result<(knot_crdt::DocHandle, i64), LiveSnapshotError> {
    let rooms = state.rooms_v2.clone().ok_or(LiveSnapshotError::NoRooms)?;
    let room = rooms
        .acquire(doc_id)
        .await
        .map_err(|source| LiveSnapshotError::Acquire { doc_id, source })?;
    Ok(room_snapshot(&room, doc_id).await?)
}

/// The page's current state in a transient doc, with its seq, without
/// booting a room: rooms are never evicted when idle, so a reader that
/// booted them would keep every page it read in memory (P18).
///
/// - If a room is running here, its state, as [`live_snapshot`] copies it.
/// - Otherwise the stored state, loaded the way a room loads it (latest
///   snapshot, then the updates after it), with the latest seq applied.
///
/// Used by the markdown refresh, and so by its background sweep.
pub(crate) async fn current_snapshot(
    state: &AppState,
    doc_id: Uuid,
) -> Result<(knot_crdt::DocHandle, i64), SnapshotError> {
    if let Some(room) = state.rooms_v2.as_ref().and_then(|r| r.get_active(doc_id)) {
        return room_snapshot(&room, doc_id).await;
    }
    let pool = state
        .pool
        .as_ref()
        .ok_or_else(|| SnapshotError::Storage("database pool not configured".into()))?;
    stored_snapshot(pool, doc_id).await
}

/// The page's stored state, loaded the way a room loads it (latest
/// snapshot, then the log rows after it: [`knot_crdt::boot`], read-only, so
/// it never writes), with the latest seq applied. Read errors fail the
/// snapshot instead of leaving content out, and so does a row that fails to
/// apply, so a refresh never caches a page with part of it missing. Also the
/// offline export check's load (`export_check::hydrate`).
pub(crate) async fn stored_snapshot(
    pool: &knot_storage::Pool,
    doc_id: Uuid,
) -> Result<(knot_crdt::DocHandle, i64), SnapshotError> {
    let booted = knot_crdt::boot(
        &YrsEngine,
        &knot_storage::PgUpdatesStore::new(pool.clone()),
        &knot_storage::PgSnapshotStore::new(pool.clone()),
        doc_id,
        knot_crdt::BootMode::ReadOnly,
    )
    .await
    .map_err(|e| match e {
        knot_crdt::BootError::Store(e) => SnapshotError::Storage(e),
        knot_crdt::BootError::Apply(e) => SnapshotError::Apply(e),
    })?;
    Ok((booted.doc, booted.last_seq))
}

/// Copy a running room's state into a transient doc, with its seq.
async fn room_snapshot(
    room: &knot_crdt::RoomHandle,
    doc_id: Uuid,
) -> Result<(knot_crdt::DocHandle, i64), SnapshotError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if room
        .tx
        .send(knot_crdt::Event::ExportState(tx))
        .await
        .is_err()
    {
        return Err(SnapshotError::RoomUnreachable(doc_id));
    }
    let (state_bytes, seq) = match rx.await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(SnapshotError::Actor(e)),
        Err(_) => return Err(SnapshotError::RoomUnreachable(doc_id)),
    };
    let engine = YrsEngine;
    let transient = engine.new_doc();
    engine
        .apply_update(&transient, &state_bytes)
        .map_err(SnapshotError::Apply)?;
    Ok((transient, seq))
}

/// Re-render markdown from the doc's current state ([`current_snapshot`]),
/// write to the cache, and re-run the task indexer. Used after any mutation
/// that should be reflected on `/tasks` (markdown export, full-doc import
/// via ApplyUpdate/ReplaceWithMarkdown, individual task patch).
///
/// Best-effort: cache-put + indexer failures are logged but never
/// propagated. The Result reports only the steps before the cache write
/// (state export + markdown serialise), because failures there mean
/// callers got no usable text to return. A failed task write marks the
/// cache row stale, so the refresh sweep tries the page again.
///
/// `actor_id` is whoever's edit triggered this refresh, forwarded to the
/// task indexer so a fresh `task_assigned` notification can name an actor
/// and self-assignment can be suppressed. Pass `None` when the caller has
/// no edit to attribute (e.g. a plain export) or genuinely doesn't know.
///
/// An HTTP handler calls [`refresh_markdown_and_index_detached`] instead:
/// a future dropped with its request (client gone, `TimeoutLayer`) would
/// stop this one between its cache write and its index writes.
pub async fn refresh_markdown_and_index(
    state: &AppState,
    doc_id: Uuid,
    actor_id: Option<Uuid>,
) -> Result<String, RefreshError> {
    refresh_markdown_inner(
        state,
        doc_id,
        TaskIndex::Write(knot_storage::TaskWrite::Edit(actor_id)),
    )
    .await
}

/// [`refresh_markdown_and_index`] in a task of its own, awaited: dropping the
/// caller (client gone, `TimeoutLayer`) no longer cuts the refresh off between
/// its cache write and its index writes. A panic in it resumes in the caller.
///
/// At most [`MAX_DETACHED_REFRESHES`] run at once
/// (`AppState::detached_refresh_permits`). The permit is taken in the
/// caller's future without waiting, and the task holds it until it ends; it
/// gives up with [`RefreshError::Cancelled`] after
/// `AppState::detached_refresh_timeout`. A caller that finds every permit
/// taken, say by reads of a page whose room stopped answering, runs the
/// refresh in its own future instead, as before refreshes were detached:
/// it doesn't queue behind the stuck ones, the request's own timeout bounds
/// it, and nothing outlives the request. Either way, the reindex sweep
/// re-does the index writes a refresh that was cut off left undone.
pub async fn refresh_markdown_and_index_detached(
    state: &AppState,
    doc_id: Uuid,
    actor_id: Option<Uuid>,
) -> Result<String, RefreshError> {
    let permit = match state.detached_refresh_permits.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(tokio::sync::TryAcquireError::NoPermits) => {
            tracing::debug!(
                %doc_id,
                "every detached refresh permit is taken; refreshing in the request"
            );
            return refresh_markdown_and_index(state, doc_id, actor_id).await;
        }
        // The semaphore is never closed; a closed one would refuse every refresh.
        Err(tokio::sync::TryAcquireError::Closed) => return Err(RefreshError::Cancelled(doc_id)),
    };
    let detached_state = state.clone();
    let timeout = state.detached_refresh_timeout;
    let refresh = tokio::spawn(
        async move {
            let refreshed = tokio::time::timeout(
                timeout,
                refresh_markdown_and_index(&detached_state, doc_id, actor_id),
            )
            .await;
            drop(permit);
            refreshed.unwrap_or_else(|_| {
                tracing::warn!(
                    %doc_id,
                    ?timeout,
                    "detached markdown refresh timed out; the reindex sweep re-does it"
                );
                Err(RefreshError::Cancelled(doc_id))
            })
        }
        .in_current_span(),
    );
    match refresh.await {
        Ok(refreshed) => refreshed,
        Err(join_error) if join_error.is_panic() => {
            std::panic::resume_unwind(join_error.into_panic())
        }
        Err(_) => Err(RefreshError::Cancelled(doc_id)),
    }
}

/// Export the doc to markdown WITHOUT re-running the task indexer.
/// Used by the from-template flow so cloning a template doesn't
/// trigger a write to the template's own task rows.
///
/// The cache row it writes is marked stale: the template's task rows may
/// be an older renderer's, and only a refresh that writes them may mark the
/// page current. The sweep then refreshes the template in full.
pub async fn export_markdown_only(state: &AppState, doc_id: Uuid) -> Result<String, RefreshError> {
    refresh_markdown_inner(state, doc_id, TaskIndex::Skip).await
}

/// [`refresh_markdown_and_index`] for a page nobody edited: the refresh
/// sweep's. It writes only the task rows whose values change, so a healthy
/// page's tasks keep their `updated_at` and `/tasks` doesn't reshuffle.
pub(crate) async fn refresh_markdown_quietly(
    state: &AppState,
    doc_id: Uuid,
) -> Result<String, RefreshError> {
    refresh_markdown_inner(state, doc_id, TaskIndex::Quiet).await
}

/// What a refresh does with the page's task rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskIndex {
    /// Leaves them as they are, and so marks the cache row stale.
    Skip,
    /// Rewrites them all (`upsert_for_doc`), as after an edit or for a copy.
    Write(knot_storage::TaskWrite),
    /// Writes only the rows whose values change (`sync_for_doc_quiet`).
    Quiet,
}

/// [`refresh_markdown_and_index`] for a page whose state the caller already
/// holds, `page` at `seq`: a copy Duplicate just stored. Its tasks are a
/// copy's, so nobody is notified about them.
pub(crate) async fn refresh_markdown_from(
    state: &AppState,
    doc_id: Uuid,
    page: &knot_crdt::DocHandle,
    seq: i64,
) -> Result<String, RefreshError> {
    let copy = TaskIndex::Write(knot_storage::TaskWrite::Copy);
    render_and_index(state, doc_id, page, seq, copy).await
}

/// Writes the task rows of a copied page, `page`, before its content goes
/// to the room (from-template, workspace import), so they arrive assigned
/// without notifying anyone: the reindex that follows the room's update
/// finds them already recorded. Best effort; failures are logged.
///
/// The write claims the page's latest stored seq ([`copied_tasks_seq`]), not
/// 0. The page was just created, but it can already have been refreshed at a
/// later seq while it was empty: a teammate who opens it makes the editor
/// store a first paragraph, and the worker refreshes it. At that seq the copy
/// still lands; at 0 it would be skipped, and the refresh after the content
/// arrives would then notify every assignee of a copied task.
///
/// Two cases are left (see the outcome doc's Deferred list):
/// - A refresh of the empty page at the *same* seq that commits after the
///   copy still deletes the copied rows (`<=`): a sweep pass that boots the
///   empty page at 0 while an import copies into it, or a refresh at the
///   editor's seq that has rendered but not yet written. The content's own
///   refresh then notifies the assignees. Only a copy taken after the room
///   applied the content, at its seq, would close this.
/// - A refresh that commits between this read and the room's apply, at a
///   seq above it (the editor's first update landing in those
///   milliseconds), skips the copy the same way.
///
/// The page is not always new: a workspace-import manifest that lists one
/// doc id twice copies into a page the first entry already filled. The
/// second copy claims the first content's seq and lands, except in the
/// same-seq case above (the worker's refresh of the first content
/// committing after it).
pub async fn index_copied_tasks(state: &AppState, doc_id: Uuid, page: &knot_crdt::DocHandle) {
    if let (Some(tasks), Some(docs)) = (state.tasks.as_deref(), state.docs.as_deref()) {
        let copy = TaskIndex::Write(knot_storage::TaskWrite::Copy);
        let seq = copied_tasks_seq(state, doc_id).await;
        index_tasks(tasks, docs, doc_id, page, copy, seq).await;
    }
}

/// The seq a copied page's task write claims: the page's latest stored
/// `doc_updates.seq`, which no refresh of the page so far can be ahead of,
/// or [`IndexSeq::NEW_PAGE`] (0) for a page with no update yet. When the
/// seq can't be read, 0: the copy then lands unless a refresh already wrote.
async fn copied_tasks_seq(state: &AppState, doc_id: Uuid) -> IndexSeq {
    use knot_storage::UpdatesStore as _;
    let Some(pool) = state.pool.as_ref() else {
        return IndexSeq::NEW_PAGE;
    };
    match knot_storage::PgUpdatesStore::new(pool.clone())
        .max_seq(doc_id)
        .await
    {
        Ok(latest_seq) => IndexSeq::from_update_seq(latest_seq),
        Err(e) => {
            tracing::warn!(error=?e, %doc_id, "copied tasks: reading the page's seq failed");
            IndexSeq::NEW_PAGE
        }
    }
}

async fn refresh_markdown_inner(
    state: &AppState,
    doc_id: Uuid,
    task_index: TaskIndex,
) -> Result<String, RefreshError> {
    let (transient, seq) = current_snapshot(state, doc_id).await?;
    render_and_index(state, doc_id, &transient, seq, task_index).await
}

/// The refresh after the snapshot: render `transient`, the page's state at
/// `seq`, cache it, and write its task rows as `task_index` says.
async fn render_and_index(
    state: &AppState,
    doc_id: Uuid,
    transient: &knot_crdt::DocHandle,
    seq: i64,
    task_index: TaskIndex,
) -> Result<String, RefreshError> {
    let text = match knot_markdown::serialise_reporting(&YrsEngine, transient) {
        Ok((md, report)) => {
            record_export_report(doc_id, &report);
            md
        }
        Err(e) => return Err(RefreshError::Serialise(format!("{e:?}"))),
    };
    // Only a refresh that writes the task rows marks the page current; one
    // that leaves them (from-template) marks it stale, as the rows may be
    // an older renderer's.
    let version = if task_index == TaskIndex::Skip {
        knot_storage::STALE_RENDERER_VERSION
    } else {
        knot_markdown::RENDERER_VERSION
    };
    // A render of an older seq than the cached one writes nothing, and its
    // tasks would be older too, so the reindex is skipped. When the write
    // fails, whether it is older is unknown: reindex, as before the guard.
    let newest = match state.markdown_cache.clone() {
        Some(cache) => cache
            .put_rendered(doc_id, seq, &text, version)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error=?e, "md cache put failed");
                true
            }),
        None => true,
    };
    if !newest || task_index == TaskIndex::Skip {
        return Ok(text);
    }
    let index_seq = IndexSeq::from_update_seq(seq);
    let links_ok = index_links(state, doc_id, &text, index_seq).await;
    let tasks_ok = match (state.tasks.as_deref(), state.docs.as_deref()) {
        (Some(tasks), Some(docs)) => {
            index_tasks(tasks, docs, doc_id, transient, task_index, index_seq).await
        }
        _ => true,
    };
    // When the task rows or the links weren't written, the row says the
    // current renderer wrote the page while they are older: mark it stale
    // again, so the sweep tries the page again.
    if !(tasks_ok && links_ok)
        && let Some(cache) = state.markdown_cache.as_ref()
        && let Err(e) = cache.mark_stale(doc_id).await
    {
        tracing::warn!(error=?e, %doc_id, "md cache mark stale failed");
    }
    Ok(text)
}

/// Write the page's outgoing page links, read from its Markdown `markdown`
/// (its `knot://doc` links, page addresses and short links, see
/// `page_link_targets`), its render at `seq`. Returns false only when a
/// lookup (the page's, or its short links') or the write failed (logged):
/// a write skipped because a later refresh had already written the links,
/// or because the page is gone, is true, and so is having no link store.
async fn index_links(state: &AppState, doc_id: Uuid, markdown: &str, seq: IndexSeq) -> bool {
    let (Some(links), Some(docs)) = (state.links.as_deref(), state.docs.as_deref()) else {
        return true;
    };
    let workspace_id = match docs.get(doc_id).await {
        Ok(Some(doc)) => doc.workspace_id,
        Ok(None) => {
            tracing::debug!(%doc_id, "link reindex skipped: the page is gone");
            return true;
        }
        Err(e) => {
            tracing::warn!(error=?e, %doc_id, "link reindex: doc lookup failed");
            return false;
        }
    };
    let targets = match page_link_targets(state, markdown).await {
        Ok(targets) => targets,
        Err(e) => {
            tracing::warn!(error=?e, %doc_id, "link reindex: short link lookup failed");
            return false;
        }
    };
    match links
        .replace_for_doc(workspace_id, doc_id, &targets, seq)
        .await
    {
        Ok(outcome) => {
            record_index_write(doc_id, "links", seq, outcome);
            true
        }
        Err(e) => {
            tracing::warn!(error=?e, %doc_id, "link reindex failed");
            false
        }
    }
}

/// The pages `markdown` links to: its `knot://doc` links, then `/doc/<uuid>`
/// addresses (any host or none), then the pages of this instance's short
/// links (`<base_url origin>/<code>`), looked up in one query. Deduped,
/// first appearance first. Err when the lookup fails.
///
/// Pages of other workspaces or instances are left in: the link write keeps
/// only live pages of the source's workspace.
async fn page_link_targets(
    state: &AppState,
    markdown: &str,
) -> Result<Vec<Uuid>, knot_storage::ShortLinkStoreError> {
    let mut targets = knot_markdown::links::doc_link_targets(markdown);
    let instance_links =
        knot_markdown::links::instance_page_link_targets(markdown, &state.base_url);
    targets.extend(instance_links.page_ids);
    let short_codes: Vec<String> = instance_links
        .short_codes
        .into_iter()
        .filter(|candidate| knot_storage::is_short_code(candidate))
        .collect();
    if let Some(short_links) = state.short_links.as_deref()
        && !short_codes.is_empty()
    {
        // `resolve_many` returns its rows in no particular order: put them
        // back in the order the codes appear.
        let page_by_code: HashMap<String, Uuid> = short_links
            .resolve_many(&short_codes)
            .await?
            .into_iter()
            .map(|short_link| (short_link.code, short_link.doc_id))
            .collect();
        targets.extend(
            short_codes
                .iter()
                .filter_map(|code| page_by_code.get(code).copied()),
        );
    }
    let mut seen = HashSet::new();
    targets.retain(|target| seen.insert(*target));
    Ok(targets)
}

/// Counts and logs an index write (`index`: `"links"` or `"tasks"`) that a
/// refresh of a later seq had got ahead of, so a guard that skipped writes
/// all the time would show. A page gone mid-refresh is only logged; a write
/// that went through is the normal case.
fn record_index_write(doc_id: Uuid, index: &'static str, seq: IndexSeq, outcome: IndexWrite) {
    match outcome {
        IndexWrite::Written => {}
        IndexWrite::Skipped => {
            metrics::counter!("knot_index_writes_skipped_total", "index" => index).increment(1);
            tracing::debug!(
                %doc_id,
                index,
                seq = seq.get(),
                "index write skipped: a later refresh already wrote it"
            );
        }
        IndexWrite::PageGone => {
            tracing::debug!(%doc_id, index, "index write skipped: the page is gone");
        }
    }
}

/// Write the page's task rows, read from `page`, its state at `seq`, as
/// `task_index` says. Returns false when the write failed (logged) or
/// `task_index` is `Skip`: a write skipped because a later refresh had
/// already written the tasks, or because the page is gone, is true.
async fn index_tasks(
    tasks: &dyn knot_storage::TaskStore,
    docs: &dyn knot_storage::DocStore,
    doc_id: Uuid,
    page: &knot_crdt::DocHandle,
    task_index: TaskIndex,
    seq: IndexSeq,
) -> bool {
    // From the page itself, so that listing index k is the item the
    // `/tasks` toggle with index k flips (spec A11, A12).
    let extracted = knot_markdown::tasks::extract_tasks_from_doc(page);
    let inputs: Vec<knot_storage::DocTaskInput> = extracted
        .into_iter()
        .map(|t| knot_storage::DocTaskInput {
            item_index: t.item_index,
            text: t.text,
            assignee_user_id: t.assignee_user_id,
            checked: t.checked,
            due_at: t.due_at,
        })
        .collect();
    let workspace_id = match docs.get(doc_id).await {
        Ok(Some(doc)) => doc.workspace_id,
        Ok(None) => {
            tracing::debug!(%doc_id, "task reindex skipped: the page is gone");
            return true;
        }
        Err(e) => {
            tracing::warn!(error=?e, %doc_id, "task reindex: doc lookup failed");
            return false;
        }
    };
    let written = match task_index {
        TaskIndex::Quiet => {
            tasks
                .sync_for_doc_quiet(workspace_id, doc_id, &inputs, seq)
                .await
        }
        TaskIndex::Write(write) => {
            tasks
                .upsert_for_doc(workspace_id, doc_id, &inputs, write, seq)
                .await
        }
        TaskIndex::Skip => return false,
    };
    match written {
        Ok(outcome) => {
            record_index_write(doc_id, "tasks", seq, outcome);
            true
        }
        Err(e) => {
            tracing::warn!(error=?e, %doc_id, "task reindex failed");
            false
        }
    }
}

/// Warns about and counts what a page's export wrote as text where the page
/// has something else (`serialise_reporting`): the nodes the schema doesn't
/// name ([`record_unknown_nodes`]), and the containers nested past the
/// writer's depth limit, each with a warning and a counter of its own.
fn record_export_report(doc_id: Uuid, report: &knot_markdown::to_markdown::Report) {
    record_unknown_nodes(doc_id, &report.unknown);
    if report.depth_limited > 0 {
        metrics::counter!("knot_markdown_depth_limited_total")
            .increment(report.depth_limited as u64);
        tracing::warn!(
            %doc_id,
            count = report.depth_limited,
            limit = knot_markdown::to_markdown::MAX_DEPTH,
            "markdown export wrote containers nested past the depth limit as text"
        );
    }
}

/// Warns about and counts the nodes a page's export wrote as their text
/// because the schema doesn't name them (`unknown`, their tags, from
/// `serialise_with_report`). The tags are page content, so they go to the
/// log, not into metric labels.
fn record_unknown_nodes(doc_id: Uuid, unknown: &[String]) {
    if unknown.is_empty() {
        return;
    }
    metrics::counter!("knot_markdown_unknown_nodes_total").increment(unknown.len() as u64);
    let mut tags = unknown.to_vec();
    tags.sort();
    tags.dedup();
    tracing::warn!(
        %doc_id,
        count = unknown.len(),
        ?tags,
        "markdown export wrote unknown nodes as text"
    );
}

pub(super) async fn export_inline(
    State(state): State<AppState>,
    Path(doc_id): Path<Uuid>,
    req: Request,
) -> Response {
    if req.extensions().get::<AuthContext>().is_none() {
        return json_err(StatusCode::UNAUTHORIZED, "auth.session_required", "");
    }
    if req.extensions().get::<EffectiveDocRole>().is_none() {
        return json_err(StatusCode::FORBIDDEN, "acl.no_grant", "");
    }
    // A plain export doesn't edit the doc, so there's no actor to
    // attribute a `task_assigned` notification to.
    let text = match refresh_markdown_and_index_detached(&state, doc_id, None).await {
        Ok(t) => t,
        Err(e) => {
            tracing::error!(error=?e, %doc_id, "md export refresh");
            return internal();
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .body(Body::from(text))
        .unwrap()
}

/// Query for [`import_inline`].
///
/// Deliberately typed as `Option<String>` rather than a serde enum: an enum
/// would make an unknown value fail deserialization, and axum would answer
/// with its own plain-text 400 instead of our JSON error envelope.
#[derive(serde::Deserialize)]
pub(super) struct ImportQuery {
    #[serde(default)]
    mode: Option<String>,
}

pub(super) async fn import_inline(
    State(state): State<AppState>,
    Path(doc_id): Path<Uuid>,
    Query(q): Query<ImportQuery>,
    req: Request,
) -> Response {
    let Some(ctx) = req.extensions().get::<AuthContext>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "auth.session_required", "");
    };
    let Some(role) = req.extensions().get::<EffectiveDocRole>().copied() else {
        return json_err(StatusCode::FORBIDDEN, "acl.no_grant", "");
    };
    if role.0 == knot_storage::WorkspaceRole::Viewer {
        return json_err(StatusCode::FORBIDDEN, "acl.editor_required", "");
    }
    // `append` is the default because it is what shipped, and API clients
    // rely on it. Only the doc page's import control asks for `replace`.
    let replace = match q.mode.as_deref() {
        None | Some("append") => false,
        Some("replace") => true,
        Some(_) => return json_err(StatusCode::BAD_REQUEST, "markdown.bad_mode", ""),
    };
    let Some(rooms) = state.rooms_v2.clone() else {
        return internal();
    };

    let body = match axum::body::to_bytes(req.into_body(), 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "bad_request", ""),
    };
    let text = match std::str::from_utf8(&body) {
        Ok(s) => s.to_string(),
        Err(_) => return json_err(StatusCode::UNPROCESSABLE_ENTITY, "markdown.not_utf8", ""),
    };

    let room = match rooms.acquire(doc_id).await {
        Ok(h) => h,
        Err(e) => {
            tracing::error!(error=?e, %doc_id, "room acquire failed");
            return internal();
        }
    };

    // Parse markdown to a y-update via knot_markdown: the whole new content
    // for a replace, and for an append the blocks to add behind the page's
    // last one, which takes a copy of the page to anchor them in.
    let parsed = if replace {
        knot_markdown::from_markdown::parse(&text).map(|(_doc, bytes)| bytes)
    } else {
        match room_snapshot(&room, doc_id).await {
            Ok((page, _seq)) => knot_markdown::from_markdown::parse_after(&page, &text),
            Err(e) => {
                tracing::error!(error=?e, %doc_id, "md import snapshot");
                return internal();
            }
        }
    };
    let update_bytes = match parsed {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::warn!(error=?e, "md import parse");
            return json_err(StatusCode::UNPROCESSABLE_ENTITY, "markdown.parse", "");
        }
    };
    // The two events reply over differently-typed channels (`EngineError`
    // vs `String`), so they cannot share one oneshot — normalise to
    // `Result<i64, String>` here.
    let applied: Result<i64, String> = if replace {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if room
            .tx
            .send(knot_crdt::Event::ReplaceWithMarkdown {
                update_bytes,
                by_user: Some(ctx.user_id),
                source: knot_storage::UpdateSource::Import,
                // Both modes are `import` rows; the mode tells page history
                // "replaced the content" from "imported content".
                meta: Some(serde_json::json!({"mode": "replace"})),
                reply: tx,
            })
            .await
            .is_err()
        {
            return internal();
        }
        match rx.await {
            Ok(r) => r,
            Err(_) => return internal(),
        }
    } else {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if room
            .tx
            .send(knot_crdt::Event::ApplyUpdate {
                update_bytes,
                by_user: Some(ctx.user_id),
                source: knot_storage::UpdateSource::Import,
                meta: Some(serde_json::json!({"mode": "append"})),
                reply: tx,
            })
            .await
            .is_err()
        {
            return internal();
        }
        match rx.await {
            Ok(Ok(seq)) => Ok(seq),
            Ok(Err(e)) => Err(format!("{e:?}")),
            Err(_) => return internal(),
        }
    };

    match applied {
        Ok(_seq) => {
            let _ = refresh_markdown_and_index_detached(&state, doc_id, Some(ctx.user_id)).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => {
            tracing::warn!(error = %e, %doc_id, replace, "md import apply");
            json_err(StatusCode::UNPROCESSABLE_ENTITY, "markdown.apply", "")
        }
    }
}

fn internal() -> Response {
    json_err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A counter's running total.
    #[derive(Default)]
    struct Total(AtomicU64);

    impl metrics::CounterFn for Total {
        fn increment(&self, value: u64) {
            self.0.fetch_add(value, Ordering::Relaxed);
        }
        fn absolute(&self, value: u64) {
            self.0.store(value, Ordering::Relaxed);
        }
    }

    /// Remembers the name and the labels of every counter registered with
    /// it, and adds up what they count.
    #[derive(Default)]
    struct Counters {
        names: Mutex<Vec<String>>,
        labels: Mutex<Vec<Vec<(String, String)>>>,
        total: Arc<Total>,
    }

    impl metrics::Recorder for Counters {
        fn describe_counter(
            &self,
            _: metrics::KeyName,
            _: Option<metrics::Unit>,
            _: metrics::SharedString,
        ) {
        }
        fn describe_gauge(
            &self,
            _: metrics::KeyName,
            _: Option<metrics::Unit>,
            _: metrics::SharedString,
        ) {
        }
        fn describe_histogram(
            &self,
            _: metrics::KeyName,
            _: Option<metrics::Unit>,
            _: metrics::SharedString,
        ) {
        }
        fn register_counter(
            &self,
            key: &metrics::Key,
            _: &metrics::Metadata<'_>,
        ) -> metrics::Counter {
            self.names.lock().unwrap().push(key.name().to_owned());
            self.labels.lock().unwrap().push(
                key.labels()
                    .map(|label| (label.key().to_owned(), label.value().to_owned()))
                    .collect(),
            );
            metrics::Counter::from_arc(self.total.clone())
        }
        fn register_gauge(&self, _: &metrics::Key, _: &metrics::Metadata<'_>) -> metrics::Gauge {
            metrics::Gauge::noop()
        }
        fn register_histogram(
            &self,
            _: &metrics::Key,
            _: &metrics::Metadata<'_>,
        ) -> metrics::Histogram {
            metrics::Histogram::noop()
        }
    }

    #[test]
    fn unknown_nodes_are_counted() {
        let counters = Counters::default();
        metrics::with_local_recorder(&counters, || {
            record_unknown_nodes(Uuid::nil(), &[]);
            record_unknown_nodes(Uuid::nil(), &["callout".to_owned(), "mention".to_owned()]);
        });
        assert_eq!(
            *counters.names.lock().unwrap(),
            ["knot_markdown_unknown_nodes_total"]
        );
        assert_eq!(counters.total.0.load(Ordering::Relaxed), 2);
    }

    /// Only a write that a later refresh got ahead of counts, labelled with
    /// its index: a written one is the normal case, and a page purged
    /// mid-refresh is no guard skip.
    #[test]
    fn a_skipped_index_write_is_counted_and_nothing_else_is() {
        let counters = Counters::default();
        let index_seq = IndexSeq::from_update_seq(5);
        metrics::with_local_recorder(&counters, || {
            for index in ["links", "tasks"] {
                record_index_write(Uuid::nil(), index, index_seq, IndexWrite::Written);
                record_index_write(Uuid::nil(), index, index_seq, IndexWrite::PageGone);
                record_index_write(Uuid::nil(), index, index_seq, IndexWrite::Skipped);
            }
        });
        assert_eq!(
            *counters.names.lock().unwrap(),
            [
                "knot_index_writes_skipped_total",
                "knot_index_writes_skipped_total"
            ]
        );
        let index_label = |index: &str| vec![("index".to_owned(), index.to_owned())];
        assert_eq!(
            *counters.labels.lock().unwrap(),
            [index_label("links"), index_label("tasks")]
        );
        assert_eq!(counters.total.0.load(Ordering::Relaxed), 2);
    }

    /// A page nested past the writer's depth limit counts under a counter
    /// of its own, not as unknown nodes (F1 review).
    #[test]
    fn a_deep_page_counts_its_depth_limit_apart_from_unknown_nodes() {
        use yrs::{Transact, XmlElementPrelim, XmlFragment, XmlTextPrelim};

        let doc = YrsEngine.new_doc();
        {
            let ydoc = doc.inner();
            let frag = ydoc.get_or_insert_xml_fragment("default");
            let mut txn = ydoc.transact_mut();
            let mut quote = frag.push_back(&mut txn, XmlElementPrelim::empty("blockquote"));
            for _ in 0..knot_markdown::to_markdown::MAX_DEPTH {
                quote = quote.push_back(&mut txn, XmlElementPrelim::empty("blockquote"));
            }
            let p = quote.push_back(&mut txn, XmlElementPrelim::empty("paragraph"));
            p.push_back(&mut txn, XmlTextPrelim::new("deep"));
        }
        let (_, report) = knot_markdown::serialise_reporting(&YrsEngine, &doc).unwrap();
        let counters = Counters::default();
        metrics::with_local_recorder(&counters, || record_export_report(Uuid::nil(), &report));
        assert_eq!(
            *counters.names.lock().unwrap(),
            ["knot_markdown_depth_limited_total"]
        );
        assert_eq!(counters.total.0.load(Ordering::Relaxed), 1);
    }
}
