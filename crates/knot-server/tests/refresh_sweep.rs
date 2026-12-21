//! Integration: after an upgrade, the reindex worker's sweep re-renders every
//! cached Markdown row an older renderer wrote, and every live page that has
//! no row, and reindexes their tasks (P17). It never boots a room (P18), it
//! leaves alone what is already current (fresh cache rows, and task rows
//! whose values don't change), and only one replica sweeps at a time.
//!
//! A refresh that doesn't write a page's task rows leaves the page stale, so
//! the sweep refreshes it in full later.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{DateTime, Utc};
use knot_auth::Hasher;
use knot_crdt::{Rooms, SnapshotPolicy, YrsEngine};
use knot_markdown::RENDERER_VERSION;
use knot_server::routes::api::markdown::{
    MAX_DETACHED_REFRESHES, RefreshError, export_markdown_only, index_copied_tasks,
    refresh_markdown_and_index, refresh_markdown_and_index_detached,
};
use knot_server::{AppState, router_with_state};
use knot_storage::{
    AssignedTask, DocTask, DocTaskInput, IndexKind, IndexSeq, IndexWrite, LinkStore,
    LinkStoreError, MarkdownCacheEntry, MarkdownCacheError, MarkdownCacheStore, PgLinkStore,
    PgMarkdownCache, PgShortLinkStore, PgSnapshotStore, PgTaskStore, PgUpdatesStore, ShortLink,
    ShortLinkStore, ShortLinkStoreError, SnapshotStore, TaskStore, TaskStoreError, TaskWrite,
    UpdateSource, UpdatesStore, WorkspaceRole,
};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::{Notify, Semaphore, mpsc};
use tower::ServiceExt;
use uuid::Uuid;

/// How long a test waits for the sweep. Its first pass starts at once and
/// takes ten pages per two-second tick.
const DEADLINE: Duration = Duration::from_secs(15);

/// A timestamp no write of this test produces, to tell untouched rows apart.
const LONG_AGO: &str = "2001-01-01T00:00:00Z";

/// A page whose nested checklist the legacy writer flattened.
const NESTED_CHECKLIST: &str = "- [ ] a\n  - [x] b\n    - [ ] c\n";

/// The version a stale row carries.
const STALE: i32 = knot_storage::STALE_RENDERER_VERSION;

/// The guard seq of a task write that no refresh of its page precedes.
const SEQ_ZERO: IndexSeq = IndexSeq::from_update_seq(0);

/// The harness user's login, for the tests that go through the router.
const EMAIL: &str = "alice@example.com";
const PASSWORD: &str = "hunter22hunter22";

/// A logged-in session: its cookie header and CSRF token.
struct Session {
    cookie: String,
    csrf: String,
}

/// The server state and rooms of `tasks_live_reindex.rs`, with pages that are
/// only in storage: no room has loaded them.
struct Harness {
    db: knot_test_support::TestDb,
    state: AppState,
    rooms: Arc<Rooms>,
    /// What the rooms tell the reindex worker after an edit.
    dirty_tx: mpsc::Sender<Uuid>,
    dirty_rx: Option<mpsc::Receiver<Uuid>>,
    ws: Uuid,
    user: Uuid,
}

impl Harness {
    async fn new() -> Self {
        let db = knot_test_support::fresh_db().await;
        let pool = db.pool.clone();
        let mut state = AppState::with_pool(pool.clone());
        state.hasher = Arc::new(Hasher::fast_for_tests());
        state.session_key = b"test-key-32-bytes-aaaaaaaaaaaaaa".to_vec();
        let password_hash = state.hasher.hash(PASSWORD).unwrap();
        let ws = state
            .workspaces
            .as_ref()
            .unwrap()
            .create("default", "WS")
            .await
            .unwrap();
        let user = state
            .users
            .as_ref()
            .unwrap()
            .create_local(EMAIL, "Alice", &password_hash)
            .await
            .unwrap();
        state
            .workspaces
            .as_ref()
            .unwrap()
            .add_member(ws.id, user.id, WorkspaceRole::Owner)
            .await
            .unwrap();

        let bus: Arc<dyn knot_crdt::Bus> =
            Arc::new(knot_crdt::PgBus::connect(&db.url).await.unwrap());
        let updates: Arc<dyn UpdatesStore> = Arc::new(PgUpdatesStore::new(pool.clone()));
        let snaps: Arc<dyn SnapshotStore> = Arc::new(PgSnapshotStore::new(pool.clone()));
        let policy = SnapshotPolicy {
            every_n: 1000,
            idle: Duration::from_secs(3600),
        };
        let (dirty_tx, dirty_rx) = mpsc::channel::<Uuid>(64);
        let rooms = Arc::new(
            Rooms::new(
                Arc::new(YrsEngine),
                bus.clone(),
                updates,
                snaps,
                policy,
                Duration::from_secs(3600),
            )
            .with_dirty_tx(dirty_tx.clone()),
        );
        state.bus = Some(bus);
        state.rooms_v2 = Some(rooms.clone());
        Harness {
            db,
            state,
            rooms,
            dirty_tx,
            dirty_rx: Some(dirty_rx),
            ws: ws.id,
            user: user.id,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    /// A top-level page, keyed `sort_key`, whose stored content is `md`.
    async fn page(&self, sort_key: &str, md: &str) -> Uuid {
        let doc = self.empty_page(sort_key).await;
        self.fill(doc, md).await;
        doc
    }

    /// Stores `md` as the content of an empty page.
    async fn fill(&self, doc: Uuid, md: &str) {
        let (_, update) = knot_markdown::from_markdown::parse(md).unwrap();
        self.store_update(doc, update).await;
    }

    async fn empty_page(&self, sort_key: &str) -> Uuid {
        self.state
            .docs
            .as_ref()
            .unwrap()
            .create(self.ws, None, "P", sort_key, self.user)
            .await
            .unwrap()
            .id
    }

    async fn store_update(&self, doc: Uuid, update: Vec<u8>) -> i64 {
        PgUpdatesStore::new(self.pool().clone())
            .insert_batch(doc, &[(Some(self.user), update)])
            .await
            .unwrap()[0]
    }

    /// The page's content, read the way a room loads it.
    async fn content(&self, doc: Uuid) -> knot_crdt::DocHandle {
        knot_server::export_check::hydrate(self.pool(), doc)
            .await
            .unwrap()
    }

    async fn latest_seq(&self, doc: Uuid) -> i64 {
        PgUpdatesStore::new(self.pool().clone())
            .max_seq(doc)
            .await
            .unwrap()
    }

    /// A cache row as an earlier release wrote it, rendered at the page's
    /// latest seq, last written `LONG_AGO`.
    async fn seed_cache(&self, doc: Uuid, version: i32, md: &str) {
        self.seed_cache_at(doc, self.latest_seq(doc).await, version, md)
            .await;
    }

    /// [`Self::seed_cache`], rendered at `seq`.
    async fn seed_cache_at(&self, doc: Uuid, seq: i64, version: i32, md: &str) {
        sqlx::query(
            "INSERT INTO doc_markdown_cache
                 (doc_id, rendered_at_seq, markdown_text, renderer_version, updated_at)
             VALUES ($1, $2, $3, $4, $5::timestamptz)",
        )
        .bind(doc)
        .bind(seq)
        .bind(md)
        .bind(version)
        .bind(LONG_AGO)
        .execute(self.pool())
        .await
        .unwrap();
    }

    /// A guard row at `seq` for both indexes, as a refresh that indexed
    /// `doc`'s links and tasks at `seq` leaves.
    async fn seed_index_seq(&self, doc: Uuid, seq: i64) {
        sqlx::query(
            "INSERT INTO doc_index_seqs (doc_id, links_seq, tasks_seq) VALUES ($1, $2, $2)
             ON CONFLICT (doc_id) DO UPDATE
                 SET links_seq = EXCLUDED.links_seq, tasks_seq = EXCLUDED.tasks_seq",
        )
        .bind(doc)
        .bind(seq)
        .execute(self.pool())
        .await
        .unwrap();
    }

    /// The seq `doc`'s guard row holds for `index`, if the row exists and
    /// that index was written under the guard.
    async fn index_seq(&self, doc: Uuid, index: IndexKind) -> Option<i64> {
        sqlx::query_scalar::<_, Option<i64>>(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM doc_index_seqs WHERE doc_id = $1",
            index.column()
        )))
        .bind(doc)
        .fetch_optional(self.pool())
        .await
        .unwrap()
        .flatten()
    }

    /// Waits until both of `doc`'s guard columns hold `seq`: its links and
    /// its tasks are written. They are written after the cache row, each in
    /// a transaction of its own, so a current cache row or the links alone
    /// don't mean the tasks are written yet.
    async fn wait_until_indexed(&self, doc: Uuid, seq: i64) {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            let links_seq = self.index_seq(doc, IndexKind::Links).await;
            let tasks_seq = self.index_seq(doc, IndexKind::Tasks).await;
            if links_seq == Some(seq) && tasks_seq == Some(seq) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{doc} is not indexed at {seq}: links at {links_seq:?}, tasks at {tasks_seq:?}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The live pages the sweep's next pass would refresh.
    async fn stale_ids(&self) -> Vec<Uuid> {
        self.state
            .markdown_cache
            .as_ref()
            .unwrap()
            .stale_ids(RENDERER_VERSION, None, 10)
            .await
            .unwrap()
    }

    /// The page's task rows as the edit path writes them, last written
    /// `LONG_AGO`. At `SEQ_ZERO`: callers seed before any refresh of `doc`.
    async fn seed_tasks(&self, doc: Uuid, tasks: &[(i32, &str, bool)]) {
        let inputs: Vec<DocTaskInput> = tasks
            .iter()
            .map(|(item_index, text, checked)| DocTaskInput {
                item_index: *item_index,
                text: (*text).to_owned(),
                checked: *checked,
                ..DocTaskInput::default()
            })
            .collect();
        PgTaskStore::new(self.pool().clone())
            .upsert_for_doc(self.ws, doc, &inputs, TaskWrite::Edit(None), SEQ_ZERO)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE doc_tasks SET updated_at = $2::timestamptz, created_at = $2::timestamptz
             WHERE doc_id = $1",
        )
        .bind(doc)
        .bind(LONG_AGO)
        .execute(self.pool())
        .await
        .unwrap();
    }

    /// The cache row and task rows an earlier release wrote for `doc`, a
    /// page holding [`NESTED_CHECKLIST`]: its legacy render as a stale row,
    /// and the task rows read from that render. Returns those task rows,
    /// after checking that both differ from what the current renderer
    /// writes.
    async fn seed_legacy_checklist(&self, doc: Uuid) -> Vec<(i32, String, bool)> {
        let content = self.content(doc).await;
        let legacy_md =
            knot_markdown::legacy::to_markdown::serialise(&YrsEngine, &content).unwrap();
        let healed_md = knot_markdown::serialise(&YrsEngine, &content).unwrap();
        assert_eq!(healed_md, NESTED_CHECKLIST);
        assert_ne!(legacy_md, healed_md, "the legacy render is not broken");
        let legacy_tasks: Vec<(i32, String, bool)> =
            knot_markdown::legacy::tasks::extract_tasks(&legacy_md)
                .into_iter()
                .map(|t| (t.item_index, t.text, t.checked))
                .collect();
        assert_ne!(
            legacy_tasks,
            owned(HEALED_CHECKLIST),
            "the legacy task rows are right"
        );
        self.seed_cache(doc, STALE, &legacy_md).await;
        let seeded: Vec<(i32, &str, bool)> = legacy_tasks
            .iter()
            .map(|(i, text, checked)| (*i, text.as_str(), *checked))
            .collect();
        self.seed_tasks(doc, &seeded).await;
        legacy_tasks
    }

    /// Replaces the task store with one whose writes can be made to fail.
    /// Call before [`Self::start_sweep`], which copies the state.
    fn flaky_tasks(&mut self) -> Arc<FlakyTasks> {
        let tasks = Arc::new(FlakyTasks {
            inner: PgTaskStore::new(self.pool().clone()),
            fail: FailNext::default(),
        });
        self.state.tasks = Some(tasks.clone());
        tasks
    }

    /// Replaces the link store with one whose writes can be made to fail.
    /// Call before [`Self::start_sweep`], which copies the state.
    fn flaky_links(&mut self) -> Arc<FlakyLinks> {
        let links = Arc::new(FlakyLinks {
            inner: PgLinkStore::new(self.pool().clone()),
            fail: FailNext::default(),
        });
        self.state.links = Some(links.clone());
        links
    }

    /// Replaces the short-link store with one whose lookups of many codes
    /// can be made to fail. Call before [`Self::start_sweep`], which copies
    /// the state.
    fn flaky_short_links(&mut self) -> Arc<FlakyShortLinks> {
        let short_links = Arc::new(FlakyShortLinks {
            inner: PgShortLinkStore::new(self.pool().clone()),
            fail: FailNext::default(),
        });
        self.state.short_links = Some(short_links.clone());
        short_links
    }

    /// Replaces the link store with one that holds the next link write
    /// until it is opened. Call before copying the state.
    fn gated_links(&mut self) -> Arc<GatedLinks> {
        let links = Arc::new(GatedLinks {
            inner: PgLinkStore::new(self.pool().clone()),
            armed: AtomicBool::new(true),
            entered: Notify::new(),
            open: Semaphore::new(0),
        });
        self.state.links = Some(links.clone());
        links
    }

    /// Replaces `doc`'s content with `md` through its room, as a Markdown
    /// import does, and returns the seq of that edit.
    async fn replace_content(&self, doc: Uuid, md: &str) -> i64 {
        let room = self.rooms.acquire(doc).await.unwrap();
        let (_, update_bytes) = knot_markdown::from_markdown::parse(md).unwrap();
        let (reply, replied) = tokio::sync::oneshot::channel();
        room.tx
            .send(knot_crdt::Event::ReplaceWithMarkdown {
                update_bytes,
                by_user: Some(self.user),
                source: UpdateSource::Import,
                meta: None,
                reply,
            })
            .await
            .expect("the room stopped");
        replied
            .await
            .expect("the room dropped the reply")
            .expect("the room could not replace the content")
    }

    /// The workspace's links, from the real link store.
    async fn links(&self) -> Vec<(Uuid, Uuid)> {
        PgLinkStore::new(self.pool().clone())
            .list_for_workspace(self.ws, &[])
            .await
            .unwrap()
    }

    /// Waits until the workspace's links are `expected`.
    async fn wait_until_links(&self, expected: &[(Uuid, Uuid)]) {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            let links = self.links().await;
            if links == expected {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the links are {links:?}, not {expected:?}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The router on the harness's state, with the harness user logged in.
    /// Call after replacing a store: the router copies the state.
    async fn app(&self) -> (axum::Router, Session) {
        let app = router_with_state(self.state.clone());
        let login = Request::builder()
            .method("POST")
            .uri("/auth/login")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"email": EMAIL, "password": PASSWORD}).to_string(),
            ))
            .unwrap();
        let response = app.clone().oneshot(login).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT, "login");
        let cookies: Vec<String> = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
            .collect();
        let sid = cookies.iter().find(|c| c.starts_with("sid=")).unwrap();
        let csrf = cookies.iter().find(|c| c.starts_with("csrf=")).unwrap();
        let session = Session {
            cookie: format!("{sid}; {csrf}"),
            csrf: csrf.trim_start_matches("csrf=").to_string(),
        };
        (app, session)
    }

    /// Replaces the markdown cache with one whose write of `doc`'s render
    /// panics. Call before [`Self::start_sweep`], which copies the state.
    fn panicky_cache(&mut self, doc: Uuid) -> Arc<PanickyCache> {
        let cache = Arc::new(PanickyCache {
            inner: PgMarkdownCache::new(self.pool().clone()),
            panics_on: doc,
            panicked: AtomicUsize::new(0),
        });
        self.state.markdown_cache = Some(cache.clone());
        cache
    }

    /// A cache that deletes `doc` right after writing its render, and counts
    /// the pages it marks stale.
    fn purging_cache(&mut self, doc: Uuid) -> Arc<PurgingCache> {
        self.install_purging_cache(Some(doc))
    }

    /// The real cache, except that it counts the pages it marks stale.
    fn stale_counting_cache(&mut self) -> Arc<PurgingCache> {
        self.install_purging_cache(None)
    }

    fn install_purging_cache(&mut self, purges: Option<Uuid>) -> Arc<PurgingCache> {
        let cache = Arc::new(PurgingCache {
            inner: PgMarkdownCache::new(self.pool().clone()),
            pool: self.pool().clone(),
            purges,
            marked_stale: AtomicUsize::new(0),
        });
        self.state.markdown_cache = Some(cache.clone());
        cache
    }

    /// A link store that deletes `doc` right before its first link write
    /// reaches Postgres, as a purge that lands mid-refresh would.
    fn purging_links(&mut self, doc: Uuid) -> Arc<PurgingLinks> {
        let links = Arc::new(PurgingLinks {
            inner: PgLinkStore::new(self.pool().clone()),
            pool: self.pool().clone(),
            purges: doc,
            gone: AtomicUsize::new(0),
        });
        self.state.links = Some(links.clone());
        links
    }

    /// A second member of the workspace, an editor; returns their id.
    async fn member(&self, email: &str) -> Uuid {
        let member = self
            .state
            .users
            .as_ref()
            .unwrap()
            .create_local(email, "Bob", "$h$")
            .await
            .unwrap();
        self.state
            .workspaces
            .as_ref()
            .unwrap()
            .add_member(self.ws, member.id, WorkspaceRole::Editor)
            .await
            .unwrap();
        member.id
    }

    /// How many `task_assigned` notifications `user` has.
    async fn assignments_notified(&self, user: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM notifications WHERE user_id = $1 AND kind = 'task_assigned'",
        )
        .bind(user)
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    /// Whether `doc`'s row is still in `documents`.
    async fn page_exists(&self, doc: Uuid) -> bool {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
            .bind(doc)
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    fn start_sweep(&mut self) {
        let rx = self.dirty_rx.take().expect("sweep already started");
        knot_server::reindex::spawn_with_sweep(self.state.clone(), rx);
    }

    /// The reindex worker without the sweep: it refreshes edited pages only.
    fn start_worker(&mut self) {
        let rx = self.dirty_rx.take().expect("worker already started");
        knot_server::reindex::spawn(self.state.clone(), rx);
    }

    /// An unfinished render of `doc` by the sweep, as an earlier process
    /// left it: `attempts` renders by renderer `version` that never
    /// returned, because they panicked or the process died during them.
    async fn seed_attempts(&self, doc: Uuid, version: i32, attempts: i32) {
        sqlx::query(
            "INSERT INTO doc_markdown_sweep_attempts (doc_id, renderer_version, attempts)
             VALUES ($1, $2, $3)",
        )
        .bind(doc)
        .bind(version)
        .bind(attempts)
        .execute(self.pool())
        .await
        .unwrap();
    }

    /// The sweep's unfinished renders of `doc`: renderer version and count.
    async fn attempts(&self, doc: Uuid) -> Option<(i32, i32)> {
        sqlx::query_as(
            "SELECT renderer_version, attempts FROM doc_markdown_sweep_attempts
             WHERE doc_id = $1",
        )
        .bind(doc)
        .fetch_optional(self.pool())
        .await
        .unwrap()
    }

    /// Waits until the sweep's unfinished renders of `doc` are `expected`.
    async fn wait_until_attempts(&self, doc: Uuid, expected: Option<(i32, i32)>) {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            let got = self.attempts(doc).await;
            if got == expected {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the sweep's attempts at {doc} are {got:?}, not {expected:?}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The page's cache row: renderer version, Markdown and last write.
    async fn cache_row(&self, doc: Uuid) -> Option<(i32, String, DateTime<Utc>)> {
        sqlx::query_as(
            "SELECT renderer_version, markdown_text, updated_at
             FROM doc_markdown_cache WHERE doc_id = $1",
        )
        .bind(doc)
        .fetch_optional(self.pool())
        .await
        .unwrap()
    }

    /// The page's task rows, as `(item_index, text, checked)`.
    async fn tasks(&self, doc: Uuid) -> Vec<(i32, String, bool)> {
        tuples(&self.task_rows(doc).await)
    }

    async fn task_rows(&self, doc: Uuid) -> Vec<DocTask> {
        PgTaskStore::new(self.pool().clone())
            .list_for_doc(doc)
            .await
            .unwrap()
    }

    /// Waits until the page's task rows are `expected`.
    async fn wait_until_tasks(&self, doc: Uuid, expected: &[(i32, &str, bool)]) {
        let expected = owned(expected);
        self.wait_until_task_rows(doc, |rows| tuples(rows) == expected)
            .await;
    }

    /// Waits until the page's task rows are `done`, and returns them. A
    /// refresh writes them after the cache row, in a transaction of their
    /// own, so a current cache row doesn't mean they are written yet.
    async fn wait_until_task_rows(
        &self,
        doc: Uuid,
        done: impl Fn(&[DocTask]) -> bool,
    ) -> Vec<DocTask> {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            let rows = self.task_rows(doc).await;
            if done(&rows) {
                return rows;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the task rows of {doc} did not change as expected in time: {:?}",
                tuples(&rows)
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until every page in `docs` has a current cache row.
    async fn wait_until_rendered(&self, docs: &[Uuid]) {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            let mut done = true;
            for doc in docs {
                done &= matches!(
                    self.cache_row(*doc).await,
                    Some((version, _, _)) if version == RENDERER_VERSION
                );
            }
            if done {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the sweep did not re-render {docs:?} in time"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until `failed()` is 1 and `doc`'s cache row is at `STALE`, as
    /// after a refresh that wrote the render and then failed an index step.
    /// Panics after `DEADLINE` with the cache row and `failed()`.
    async fn wait_until_marked_stale(&self, doc: Uuid, failed: impl Fn() -> usize) {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        while !(failed() == 1
            && matches!(self.cache_row(doc).await, Some((version, _, _)) if version == STALE))
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the page is not stale again: {:?}, {} failed calls",
                self.cache_row(doc).await,
                failed()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// A fake store's switch for failing its next calls, as when the database
/// drops out. Shared by `FlakyTasks`, `FlakyLinks` and `FlakyShortLinks`.
#[derive(Default)]
struct FailNext {
    to_fail: AtomicUsize,
    failed: AtomicUsize,
}

impl FailNext {
    /// Fail the next `n` calls.
    fn fail_next(&self, n: usize) {
        self.to_fail.store(n, Ordering::SeqCst);
    }

    /// The calls that failed so far.
    fn failed(&self) -> usize {
        self.failed.load(Ordering::SeqCst)
    }

    /// Whether this call fails: true while failures are left, counting it.
    fn take(&self) -> bool {
        let fails = self
            .to_fail
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        if fails {
            self.failed.fetch_add(1, Ordering::SeqCst);
        }
        fails
    }
}

/// The task store, except that its next writes fail when told to, as when
/// the database drops out between a page's cache write and its task write.
struct FlakyTasks {
    inner: PgTaskStore,
    fail: FailNext,
}

impl FlakyTasks {
    fn write(&self) -> Result<(), TaskStoreError> {
        if self.fail.take() {
            return Err(TaskStoreError::Sqlx(sqlx::Error::PoolTimedOut));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl TaskStore for FlakyTasks {
    async fn upsert_for_doc(
        &self,
        workspace_id: Uuid,
        doc_id: Uuid,
        items: &[DocTaskInput],
        write: TaskWrite,
        seq: IndexSeq,
    ) -> Result<IndexWrite, TaskStoreError> {
        self.write()?;
        self.inner
            .upsert_for_doc(workspace_id, doc_id, items, write, seq)
            .await
    }

    async fn sync_for_doc_quiet(
        &self,
        workspace_id: Uuid,
        doc_id: Uuid,
        items: &[DocTaskInput],
        seq: IndexSeq,
    ) -> Result<IndexWrite, TaskStoreError> {
        self.write()?;
        self.inner
            .sync_for_doc_quiet(workspace_id, doc_id, items, seq)
            .await
    }

    async fn list_for_assignee(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
        include_completed: bool,
        hidden: &[Uuid],
    ) -> Result<Vec<AssignedTask>, TaskStoreError> {
        self.inner
            .list_for_assignee(workspace_id, user_id, include_completed, hidden)
            .await
    }

    async fn list_for_doc(&self, doc_id: Uuid) -> Result<Vec<DocTask>, TaskStoreError> {
        self.inner.list_for_doc(doc_id).await
    }
}

/// The link store, except that its next writes fail when told to.
struct FlakyLinks {
    inner: PgLinkStore,
    fail: FailNext,
}

#[async_trait::async_trait]
impl LinkStore for FlakyLinks {
    async fn replace_for_doc(
        &self,
        workspace_id: Uuid,
        source_doc_id: Uuid,
        targets: &[Uuid],
        seq: IndexSeq,
    ) -> Result<IndexWrite, LinkStoreError> {
        if self.fail.take() {
            return Err(LinkStoreError::Sqlx(sqlx::Error::PoolTimedOut));
        }
        self.inner
            .replace_for_doc(workspace_id, source_doc_id, targets, seq)
            .await
    }

    async fn list_for_workspace(
        &self,
        workspace_id: Uuid,
        hidden: &[Uuid],
    ) -> Result<Vec<(Uuid, Uuid)>, LinkStoreError> {
        self.inner.list_for_workspace(workspace_id, hidden).await
    }
}

/// The short-link store, except that its next `resolve_many` calls fail
/// when told to, as when the database drops out during a link reindex.
struct FlakyShortLinks {
    inner: PgShortLinkStore,
    fail: FailNext,
}

#[async_trait::async_trait]
impl ShortLinkStore for FlakyShortLinks {
    async fn get_or_create(
        &self,
        doc_id: Uuid,
        created_by: Uuid,
    ) -> Result<ShortLink, ShortLinkStoreError> {
        self.inner.get_or_create(doc_id, created_by).await
    }

    async fn find_for_doc(&self, doc_id: Uuid) -> Result<Option<ShortLink>, ShortLinkStoreError> {
        self.inner.find_for_doc(doc_id).await
    }

    async fn resolve(&self, code: &str) -> Result<Option<ShortLink>, ShortLinkStoreError> {
        self.inner.resolve(code).await
    }

    async fn resolve_many(&self, codes: &[String]) -> Result<Vec<ShortLink>, ShortLinkStoreError> {
        if self.fail.take() {
            return Err(ShortLinkStoreError::Sqlx(sqlx::Error::PoolTimedOut));
        }
        self.inner.resolve_many(codes).await
    }
}

/// The link store, except that it holds its first write until opened, and
/// lets every later write through at once: one refresh stops between its
/// cache write and its link write while others pass it.
struct GatedLinks {
    inner: PgLinkStore,
    armed: AtomicBool,
    entered: Notify,
    open: Semaphore,
}

impl GatedLinks {
    /// Waits until the first write is held.
    async fn entered(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.entered.notified())
            .await
            .expect("a link write reached the gate");
    }

    /// Lets the held write through.
    fn open(&self) {
        self.open.add_permits(1);
    }
}

#[async_trait::async_trait]
impl LinkStore for GatedLinks {
    async fn replace_for_doc(
        &self,
        workspace_id: Uuid,
        source_doc_id: Uuid,
        targets: &[Uuid],
        seq: IndexSeq,
    ) -> Result<IndexWrite, LinkStoreError> {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            // Given back at once: the semaphore is only the gate.
            drop(self.open.acquire().await);
        }
        self.inner
            .replace_for_doc(workspace_id, source_doc_id, targets, seq)
            .await
    }

    async fn list_for_workspace(
        &self,
        workspace_id: Uuid,
        hidden: &[Uuid],
    ) -> Result<Vec<(Uuid, Uuid)>, LinkStoreError> {
        self.inner.list_for_workspace(workspace_id, hidden).await
    }
}

/// The link store, except that it deletes one page right before writing its
/// links, and counts the writes that found their page gone.
struct PurgingLinks {
    inner: PgLinkStore,
    pool: PgPool,
    purges: Uuid,
    gone: AtomicUsize,
}

impl PurgingLinks {
    /// How many writes reported their page gone so far.
    fn gone(&self) -> usize {
        self.gone.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl LinkStore for PurgingLinks {
    async fn replace_for_doc(
        &self,
        workspace_id: Uuid,
        source_doc_id: Uuid,
        targets: &[Uuid],
        seq: IndexSeq,
    ) -> Result<IndexWrite, LinkStoreError> {
        if source_doc_id == self.purges {
            sqlx::query("DELETE FROM documents WHERE id = $1")
                .bind(source_doc_id)
                .execute(&self.pool)
                .await
                .unwrap();
        }
        let written = self
            .inner
            .replace_for_doc(workspace_id, source_doc_id, targets, seq)
            .await;
        if matches!(written, Ok(IndexWrite::PageGone)) {
            self.gone.fetch_add(1, Ordering::SeqCst);
        }
        written
    }

    async fn list_for_workspace(
        &self,
        workspace_id: Uuid,
        hidden: &[Uuid],
    ) -> Result<Vec<(Uuid, Uuid)>, LinkStoreError> {
        self.inner.list_for_workspace(workspace_id, hidden).await
    }
}

/// The markdown cache, except that writing one page's render panics, as a bug
/// in a writer would.
struct PanickyCache {
    inner: PgMarkdownCache,
    panics_on: Uuid,
    panicked: AtomicUsize,
}

impl PanickyCache {
    /// How many writes panicked so far.
    fn panicked(&self) -> usize {
        self.panicked.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl MarkdownCacheStore for PanickyCache {
    async fn get_if_fresh(
        &self,
        doc_id: Uuid,
        current_seq: i64,
    ) -> Result<Option<MarkdownCacheEntry>, MarkdownCacheError> {
        self.inner.get_if_fresh(doc_id, current_seq).await
    }

    async fn get(&self, doc_id: Uuid) -> Result<Option<MarkdownCacheEntry>, MarkdownCacheError> {
        self.inner.get(doc_id).await
    }

    async fn put(
        &self,
        doc_id: Uuid,
        rendered_at_seq: i64,
        markdown: &str,
    ) -> Result<(), MarkdownCacheError> {
        self.inner.put(doc_id, rendered_at_seq, markdown).await
    }

    async fn put_rendered(
        &self,
        doc_id: Uuid,
        rendered_at_seq: i64,
        markdown: &str,
        renderer_version: i32,
    ) -> Result<bool, MarkdownCacheError> {
        if doc_id == self.panics_on {
            self.panicked.fetch_add(1, Ordering::SeqCst);
            panic!("a render of {doc_id} panicked");
        }
        self.inner
            .put_rendered(doc_id, rendered_at_seq, markdown, renderer_version)
            .await
    }

    async fn stale_ids(
        &self,
        current: i32,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<Uuid>, MarkdownCacheError> {
        self.inner.stale_ids(current, after, limit).await
    }

    async fn mark_stale(&self, doc_id: Uuid) -> Result<(), MarkdownCacheError> {
        self.inner.mark_stale(doc_id).await
    }

    async fn invalidate(&self, doc_id: Uuid) -> Result<(), MarkdownCacheError> {
        self.inner.invalidate(doc_id).await
    }

    async fn start_sweep_attempt(
        &self,
        doc_id: Uuid,
        renderer_version: i32,
        max_attempts: i32,
    ) -> Result<bool, MarkdownCacheError> {
        self.inner
            .start_sweep_attempt(doc_id, renderer_version, max_attempts)
            .await
    }

    async fn finish_sweep_attempt(&self, doc_id: Uuid) -> Result<(), MarkdownCacheError> {
        self.inner.finish_sweep_attempt(doc_id).await
    }
}

/// The markdown cache, except that the page `purges`, if any, is deleted
/// right after its render is written, as a purge that lands mid-refresh
/// would, and that it counts the pages it marks stale.
struct PurgingCache {
    inner: PgMarkdownCache,
    pool: PgPool,
    /// The page whose render write deletes it, if any.
    purges: Option<Uuid>,
    marked_stale: AtomicUsize,
}

impl PurgingCache {
    /// How many times a page was marked stale so far.
    fn marked_stale(&self) -> usize {
        self.marked_stale.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl MarkdownCacheStore for PurgingCache {
    async fn get_if_fresh(
        &self,
        doc_id: Uuid,
        current_seq: i64,
    ) -> Result<Option<MarkdownCacheEntry>, MarkdownCacheError> {
        self.inner.get_if_fresh(doc_id, current_seq).await
    }

    async fn get(&self, doc_id: Uuid) -> Result<Option<MarkdownCacheEntry>, MarkdownCacheError> {
        self.inner.get(doc_id).await
    }

    async fn put(
        &self,
        doc_id: Uuid,
        rendered_at_seq: i64,
        markdown: &str,
    ) -> Result<(), MarkdownCacheError> {
        self.inner.put(doc_id, rendered_at_seq, markdown).await
    }

    async fn put_rendered(
        &self,
        doc_id: Uuid,
        rendered_at_seq: i64,
        markdown: &str,
        renderer_version: i32,
    ) -> Result<bool, MarkdownCacheError> {
        let newest = self
            .inner
            .put_rendered(doc_id, rendered_at_seq, markdown, renderer_version)
            .await?;
        if Some(doc_id) == self.purges {
            sqlx::query("DELETE FROM documents WHERE id = $1")
                .bind(doc_id)
                .execute(&self.pool)
                .await
                .unwrap();
        }
        Ok(newest)
    }

    async fn stale_ids(
        &self,
        current: i32,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<Uuid>, MarkdownCacheError> {
        self.inner.stale_ids(current, after, limit).await
    }

    async fn mark_stale(&self, doc_id: Uuid) -> Result<(), MarkdownCacheError> {
        self.marked_stale.fetch_add(1, Ordering::SeqCst);
        self.inner.mark_stale(doc_id).await
    }

    async fn invalidate(&self, doc_id: Uuid) -> Result<(), MarkdownCacheError> {
        self.inner.invalidate(doc_id).await
    }

    async fn start_sweep_attempt(
        &self,
        doc_id: Uuid,
        renderer_version: i32,
        max_attempts: i32,
    ) -> Result<bool, MarkdownCacheError> {
        self.inner
            .start_sweep_attempt(doc_id, renderer_version, max_attempts)
            .await
    }

    async fn finish_sweep_attempt(&self, doc_id: Uuid) -> Result<(), MarkdownCacheError> {
        self.inner.finish_sweep_attempt(doc_id).await
    }
}

fn long_ago() -> DateTime<Utc> {
    LONG_AGO.parse().unwrap()
}

fn owned(tasks: &[(i32, &str, bool)]) -> Vec<(i32, String, bool)> {
    tasks
        .iter()
        .map(|(i, text, checked)| (*i, (*text).to_owned(), *checked))
        .collect()
}

/// Task rows as `(item_index, text, checked)`.
fn tuples(rows: &[DocTask]) -> Vec<(i32, String, bool)> {
    rows.iter()
        .map(|t| (t.item_index, t.text.clone(), t.checked))
        .collect()
}

/// The task rows of [`NESTED_CHECKLIST`].
const HEALED_CHECKLIST: &[(i32, &str, bool)] = &[(0, "a", false), (1, "b", true), (2, "c", false)];

#[tokio::test(flavor = "multi_thread")]
async fn sweep_rerenders_stale_rows_and_reindexes_tasks() {
    let mut h = Harness::new().await;

    // What an earlier release cached and indexed for a nested checklist.
    let broken = h.page("a", NESTED_CHECKLIST).await;
    h.seed_legacy_checklist(broken).await;

    // A stale page a room has loaded is refreshed too, and its room stays.
    let open = h.page("b", "- [ ] open\n").await;
    h.seed_cache(open, STALE, "stale\n").await;
    h.rooms.acquire(open).await.unwrap();

    // A row the current renderer wrote.
    let fresh = h.page("c", "fresh\n").await;
    h.seed_cache(fresh, RENDERER_VERSION, "fresh\n").await;
    let fresh_seq = h.latest_seq(fresh).await;
    h.seed_index_seq(fresh, fresh_seq).await;

    h.start_sweep();
    h.wait_until_rendered(&[broken, open]).await;

    let (_, md, _) = h.cache_row(broken).await.unwrap();
    assert_eq!(md, NESTED_CHECKLIST);
    h.wait_until_tasks(broken, HEALED_CHECKLIST).await;
    let (_, md, _) = h.cache_row(open).await.unwrap();
    assert_eq!(md, "- [ ] open\n");
    h.wait_until_tasks(open, &[(0, "open", false)]).await;
    assert_eq!(
        h.cache_row(fresh).await,
        Some((RENDERER_VERSION, "fresh\n".to_owned(), long_ago()))
    );

    // The sweep loaded no page into a room; the one already open stays so.
    assert!(h.rooms.get_active(broken).is_none());
    assert!(h.rooms.get_active(fresh).is_none());
    assert!(h.rooms.get_active(open).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_skips_past_a_failing_doc() {
    let mut h = Harness::new().await;
    // More pages that fail than one tick takes, all ahead of the good ones
    // in the sweep's order.
    let mut pages = Vec::new();
    for i in 0..12 {
        pages.push(h.empty_page(&format!("k{i:02}")).await);
    }
    pages.sort();
    let (failing, good) = pages.split_at(10);
    for doc in failing {
        // Bytes no update decodes from, so loading the page fails.
        h.store_update(*doc, vec![0xff; 4]).await;
    }
    let (_, update) = knot_markdown::from_markdown::parse("- [ ] ok\n").unwrap();
    for doc in good {
        h.store_update(*doc, update.clone()).await;
    }

    h.start_sweep();
    h.wait_until_rendered(good).await;

    for doc in good {
        assert_eq!(h.cache_row(*doc).await.unwrap().1, "- [ ] ok\n");
        h.wait_until_tasks(*doc, &[(0, "ok", false)]).await;
    }
    for doc in failing {
        assert!(h.cache_row(*doc).await.is_none());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_renders_a_page_without_cache_row() {
    let mut h = Harness::new().await;
    let doc = h.page("a", "# Plan\n\n- [x] done\n").await;

    h.start_sweep();
    h.wait_until_rendered(&[doc]).await;

    assert_eq!(h.cache_row(doc).await.unwrap().1, "# Plan\n\n- [x] done\n");
    h.wait_until_tasks(doc, &[(0, "done", true)]).await;
    assert!(h.rooms.get_active(doc).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_keeps_healthy_task_timestamps() {
    let mut h = Harness::new().await;
    // The healthy page, and after it in the sweep's order, so in the same
    // tick, a page whose task rows the sweep writes: once they are there,
    // the sweep is done with the healthy page.
    let mut pages = [h.empty_page("a").await, h.empty_page("b").await];
    pages.sort();
    let [doc, marker] = pages;
    let md = "- [ ] one\n- [x] two\n";
    h.fill(doc, md).await;
    h.fill(marker, "- [ ] marker\n").await;
    h.seed_cache(doc, STALE, md).await;
    let tasks = [(0, "one", false), (1, "two", true)];
    h.seed_tasks(doc, &tasks).await;
    let before = h.task_rows(doc).await;

    h.start_sweep();
    h.wait_until_rendered(&[doc, marker]).await;
    h.wait_until_tasks(marker, &[(0, "marker", false)]).await;

    let after = h.task_rows(doc).await;
    assert_eq!(h.tasks(doc).await, owned(&tasks));
    let stamps = |rows: &[DocTask]| -> Vec<_> {
        rows.iter()
            .map(|t| (t.created_at, t.updated_at, t.completed_at))
            .collect()
    };
    assert_eq!(stamps(&after), stamps(&before));
    assert!(after.iter().all(|t| t.updated_at == long_ago()));
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_rewrites_only_the_task_rows_that_change() {
    let mut h = Harness::new().await;
    let md = "- [ ] one\n- [x] two\n- [ ] three\n";
    let doc = h.page("a", md).await;
    h.seed_cache(doc, STALE, md).await;
    // Row 0 is right, row 1 has an older render's text, row 2 is missing and
    // row 5 is left over.
    h.seed_tasks(
        doc,
        &[(0, "one", false), (1, "old two", true), (5, "gone", false)],
    )
    .await;
    let before = h.task_rows(doc).await;

    h.start_sweep();
    h.wait_until_rendered(&[doc]).await;

    // One transaction writes the changes, so once they show, all of them do.
    h.wait_until_tasks(
        doc,
        &[(0, "one", false), (1, "two", true), (2, "three", false)],
    )
    .await;
    let after = h.task_rows(doc).await;
    let row = |rows: &[DocTask], i: i32| rows.iter().find(|t| t.item_index == i).unwrap().clone();
    let stamps = |t: DocTask| (t.created_at, t.updated_at, t.completed_at);
    // The row that stays the same is left as it was.
    assert_eq!(stamps(row(&after, 0)), stamps(row(&before, 0)));
    // The row that changes is updated now, and keeps when it was made and
    // ticked.
    let (was, is) = (row(&before, 1), row(&after, 1));
    assert!(is.updated_at > long_ago());
    assert_eq!(
        (is.created_at, is.completed_at),
        (was.created_at, was.completed_at)
    );
    // The missing row is written now.
    assert!(row(&after, 2).created_at > long_ago());
}

#[tokio::test(flavor = "multi_thread")]
async fn page_both_stale_and_edited_takes_the_edit_path() {
    let mut h = Harness::new().await;
    let md = "- [ ] one\n";
    let mut pages = Vec::new();
    for i in 0..11 {
        pages.push(h.page(&format!("k{i:02}"), md).await);
    }
    pages.sort();
    // The first tick takes the ten lowest; the next one takes `edited`.
    let (first, rest) = pages.split_at(10);
    let edited = rest[0];
    h.seed_cache(edited, STALE, md).await;
    h.seed_tasks(edited, &[(0, "one", false)]).await;

    h.start_sweep();
    h.wait_until_rendered(first).await;
    // An edit marks the page dirty before the tick that sweeps it.
    h.dirty_tx.send(edited).await.unwrap();
    h.wait_until_rendered(&[edited]).await;

    // The edit's reindex rewrites the row, which the sweep's would leave as
    // it was.
    let rows = h
        .wait_until_task_rows(edited, |rows| {
            !rows.is_empty() && rows.iter().all(|t| t.updated_at > long_ago())
        })
        .await;
    assert_eq!(tuples(&rows), owned(&[(0, "one", false)]));
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_older_than_the_cached_render_leaves_the_tasks() {
    let h = Harness::new().await;
    let doc = h.page("a", "- [ ] one\n").await;
    // A render of a later state than the one this refresh reads, written
    // by another replica, say.
    let later = h.latest_seq(doc).await + 5;
    h.seed_cache_at(doc, later, RENDERER_VERSION, "- [x] one\n")
        .await;
    h.seed_tasks(doc, &[(0, "one", true)]).await;

    let md = refresh_markdown_and_index(&h.state, doc, None)
        .await
        .unwrap();

    assert_eq!(md, "- [ ] one\n");
    assert_eq!(
        h.cache_row(doc).await,
        Some((RENDERER_VERSION, "- [x] one\n".to_owned(), long_ago()))
    );
    assert_eq!(h.tasks(doc).await, owned(&[(0, "one", true)]));
    let rows = h.task_rows(doc).await;
    assert!(rows.iter().all(|t| t.updated_at == long_ago()), "{rows:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_heals_a_template_read_before_its_turn() {
    let mut h = Harness::new().await;
    let template = h.page("a", NESTED_CHECKLIST).await;
    h.state
        .docs
        .as_ref()
        .unwrap()
        .set_template(h.ws, template, h.user, true)
        .await
        .unwrap();
    let legacy_tasks = h.seed_legacy_checklist(template).await;

    // Making a page from the template reads it without touching its task
    // rows, so the template stays stale.
    let md = export_markdown_only(&h.state, template).await.unwrap();
    assert_eq!(md, NESTED_CHECKLIST);
    assert_eq!(h.tasks(template).await, legacy_tasks);
    let (version, cached, _) = h.cache_row(template).await.unwrap();
    assert_eq!((version, cached.as_str()), (STALE, NESTED_CHECKLIST));

    h.start_sweep();
    h.wait_until_rendered(&[template]).await;

    h.wait_until_tasks(template, HEALED_CHECKLIST).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_leaves_a_page_stale_when_its_task_write_fails() {
    let mut h = Harness::new().await;
    let tasks = h.flaky_tasks();
    tasks.fail.fail_next(1);
    let doc = h.page("a", "- [ ] one\n").await;

    h.start_sweep();
    // The refresh writes the render, then fails to write the task rows.
    h.wait_until_marked_stale(doc, || tasks.fail.failed()).await;

    // The render stays, and the next pass's query finds the page again.
    assert_eq!(h.cache_row(doc).await.unwrap().1, "- [ ] one\n");
    assert!(h.tasks(doc).await.is_empty());
    let stale = h.stale_ids().await;
    assert_eq!(stale, [doc]);
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_retries_a_page_whose_edit_reindex_failed() {
    let mut h = Harness::new().await;
    let tasks = h.flaky_tasks();
    let doc = h.page("a", "- [ ] one\n").await;

    // An edit's refresh writes the render, then fails to write the tasks.
    tasks.fail.fail_next(1);
    let md = refresh_markdown_and_index(&h.state, doc, None)
        .await
        .unwrap();
    assert_eq!(md, "- [ ] one\n");
    assert_eq!(tasks.fail.failed(), 1);
    assert!(h.tasks(doc).await.is_empty());
    assert_eq!(h.cache_row(doc).await.unwrap().0, STALE);

    h.start_sweep();
    h.wait_until_rendered(&[doc]).await;

    h.wait_until_tasks(doc, &[(0, "one", false)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_waits_while_another_replica_sweeps() {
    let mut h = Harness::new().await;
    let doc = h.page("a", "- [ ] one\n").await;
    h.seed_cache(doc, STALE, "- [ ] one\n").await;
    let mut other = h.pool().acquire().await.unwrap().detach();
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(knot_server::reindex::SWEEP_LOCK_KEY)
        .execute(&mut other)
        .await
        .unwrap();

    h.start_sweep();
    // Two ticks.
    tokio::time::sleep(Duration::from_millis(4500)).await;

    assert_eq!(h.cache_row(doc).await.unwrap().0, STALE);
    assert!(h.tasks(doc).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_ends_its_pass_when_its_lock_connection_drops() {
    let mut h = Harness::new().await;
    // Three ticks' worth of pages.
    let mut pages = Vec::new();
    for i in 0..30 {
        pages.push(h.empty_page(&format!("k{i:02}")).await);
    }
    pages.sort();

    h.start_sweep();
    h.wait_until_rendered(&pages[..10]).await;
    // The database ends the session that holds the lock, as a restart or a
    // failover does.
    let ended: Vec<bool> = sqlx::query_scalar(
        "SELECT pg_terminate_backend(l.pid)
         FROM pg_locks l
         JOIN pg_database db ON db.oid = l.database
         WHERE db.datname = current_database()
           AND l.locktype = 'advisory'
           AND l.objsubid = 1
           AND (l.classid::bigint << 32 | l.objid::bigint) = $1",
    )
    .bind(knot_server::reindex::SWEEP_LOCK_KEY)
    .fetch_all(h.pool())
    .await
    .unwrap();
    assert_eq!(ended, [true]);

    // Three ticks on, the pass has stopped short of the last pages: it
    // ended once its lock was gone.
    tokio::time::sleep(Duration::from_millis(6500)).await;
    for doc in &pages[20..] {
        assert!(h.cache_row(*doc).await.is_none(), "{doc} was refreshed");
    }
}

/// A page nested far deeper than the editor makes one (an import of `>`
/// repeated 100,000 times) is rendered degraded, and the sweep goes on to the
/// next page. A writer that recursed once per quote overflowed the worker's
/// stack, which aborts the process, and the sweep met the page again on every
/// boot (final review md-1).
#[tokio::test(flavor = "multi_thread")]
async fn sweep_renders_a_deeply_nested_page_degraded_and_moves_on() {
    let mut h = Harness::new().await;
    let mut pages = [h.empty_page("a").await, h.empty_page("b").await];
    pages.sort();
    let [deep, after] = pages;
    h.fill(deep, &format!("{} x\n", ">".repeat(100_000))).await;
    h.fill(after, "- [ ] after\n").await;

    h.start_sweep();
    h.wait_until_rendered(&[deep, after]).await;

    let degraded = format!("{}x\n", "> ".repeat(knot_markdown::to_markdown::MAX_DEPTH));
    assert_eq!(h.cache_row(deep).await.unwrap().1, degraded);
    assert_eq!(h.cache_row(after).await.unwrap().1, "- [ ] after\n");
    h.wait_until_tasks(after, &[(0, "after", false)]).await;
}

/// A page whose render killed the process (a stack overflow aborts it) is
/// skipped after a restart, so that it can't kill every replica in turn, on
/// every boot. The sweep records an attempt before it renders a page, and
/// clears it when the render returns; it skips a page the current renderer
/// started twice without finishing. A page started once (a deploy may have
/// stopped the process) is tried again, and so is one only an older renderer
/// never finished.
#[tokio::test(flavor = "multi_thread")]
async fn sweep_skips_a_page_whose_render_never_finished_twice() {
    let mut h = Harness::new().await;
    let mut pages = Vec::new();
    for i in 0..4 {
        pages.push(h.page(&format!("k{i}"), "- [ ] one\n").await);
    }
    // In the sweep's order, so that its turn at the page it skips comes
    // before the renders the test waits for.
    pages.sort();
    let (killer, once, older, fresh) = (pages[0], pages[1], pages[2], pages[3]);
    h.seed_attempts(killer, RENDERER_VERSION, 2).await;
    h.seed_attempts(once, RENDERER_VERSION, 1).await;
    h.seed_attempts(older, STALE, 2).await;

    h.start_sweep();
    h.wait_until_rendered(&[once, older, fresh]).await;
    for doc in [once, older, fresh] {
        h.wait_until_attempts(doc, None).await;
        h.wait_until_tasks(doc, &[(0, "one", false)]).await;
    }

    assert!(h.cache_row(killer).await.is_none());
    assert!(h.tasks(killer).await.is_empty());
    assert_eq!(h.attempts(killer).await, Some((RENDERER_VERSION, 2)));
}

/// A page the sweep gave up on (two of its renders were cut short, by
/// deploys say) is swept again once a render of it finishes, an edit's too,
/// and it goes stale again (F1 review).
#[tokio::test(flavor = "multi_thread")]
async fn sweep_takes_a_page_again_once_a_render_of_it_finishes() {
    let mut h = Harness::new().await;
    let doc = h.page("a", "- [ ] one\n").await;
    h.seed_attempts(doc, RENDERER_VERSION, 2).await;

    refresh_markdown_and_index(&h.state, doc, None)
        .await
        .unwrap();
    assert_eq!(h.attempts(doc).await, None, "the edit's render finished");

    // Stale again, as after a failed task write or an old pod's render.
    h.state
        .markdown_cache
        .as_ref()
        .unwrap()
        .mark_stale(doc)
        .await
        .unwrap();
    h.start_sweep();
    h.wait_until_rendered(&[doc]).await;
    h.wait_until_attempts(doc, None).await;
}

/// A render that panics ends neither the worker nor the sweep's pass: the
/// sweep renders the pages after it. The page stays stale, and its attempt
/// stays recorded, so the sweep tries it once more on its next pass and
/// then skips it.
#[tokio::test(flavor = "multi_thread")]
async fn sweep_moves_on_past_a_render_that_panics() {
    let mut h = Harness::new().await;
    let mut pages = [h.empty_page("a").await, h.empty_page("b").await];
    pages.sort();
    let [panics, after] = pages;
    h.fill(panics, "- [ ] boom\n").await;
    h.fill(after, "- [ ] after\n").await;
    let cache = h.panicky_cache(panics);

    h.start_sweep();
    h.wait_until_rendered(&[after]).await;
    h.wait_until_tasks(after, &[(0, "after", false)]).await;

    assert_eq!(cache.panicked(), 1);
    assert!(h.cache_row(panics).await.is_none());
    h.wait_until_attempts(panics, Some((RENDERER_VERSION, 1)))
        .await;
}

/// An edit whose refresh panics doesn't stop the reindex worker: it goes on
/// refreshing the pages edited after it.
#[tokio::test(flavor = "multi_thread")]
async fn worker_goes_on_after_a_refresh_panics() {
    let mut h = Harness::new().await;
    let panics = h.page("a", "- [ ] boom\n").await;
    let edited = h.page("b", "- [ ] edited\n").await;
    let cache = h.panicky_cache(panics);

    h.start_worker();
    h.dirty_tx.send(panics).await.unwrap();
    let deadline = tokio::time::Instant::now() + DEADLINE;
    while cache.panicked() == 0 {
        assert!(tokio::time::Instant::now() < deadline, "no refresh ran");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    h.dirty_tx
        .send(edited)
        .await
        .expect("the reindex worker stopped");
    h.wait_until_rendered(&[edited]).await;
    h.wait_until_tasks(edited, &[(0, "edited", false)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_fills_links_for_pages_rendered_by_an_older_version() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let source = h.page("b", &format!("[t](knot://doc/{target})\n")).await;

    h.start_sweep();
    // The links are written after the cache row, in a transaction of their
    // own: a current cache row doesn't mean they are there yet.
    h.wait_until_indexed(source, h.latest_seq(source).await)
        .await;

    assert_eq!(h.links().await, [(source, target)]);
}

/// A page refreshed by 0.14.0, or whose refresh died after its cache write,
/// has a current render and no guard row. The sweep indexes it once and then
/// leaves it alone.
#[tokio::test(flavor = "multi_thread")]
async fn sweep_reindexes_a_page_whose_indexes_are_behind_its_cache() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    h.seed_index_seq(target, 0).await;
    h.seed_cache(target, RENDERER_VERSION, "").await;
    let markdown = format!("[t](knot://doc/{target})\n");
    let source = h.page("b", &markdown).await;
    h.seed_cache(source, RENDERER_VERSION, &markdown).await;

    h.start_sweep();
    h.wait_until_indexed(source, h.latest_seq(source).await)
        .await;

    assert_eq!(h.links().await, [(source, target)]);
    let stale = h.stale_ids().await;
    assert!(stale.is_empty(), "still swept on every pass: {stale:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_leaves_a_page_stale_when_its_link_write_fails() {
    let mut h = Harness::new().await;
    let links = h.flaky_links();
    links.fail.fail_next(1);
    let target = h.empty_page("a").await;
    // The target is current, so the sweep leaves it alone and the failing
    // write is the source's.
    h.seed_cache(target, RENDERER_VERSION, "").await;
    let target_seq = h.latest_seq(target).await;
    h.seed_index_seq(target, target_seq).await;
    let source = h.page("b", &format!("[t](knot://doc/{target})\n")).await;

    h.start_sweep();
    // The refresh writes the render, then fails to write the links.
    h.wait_until_marked_stale(source, || links.fail.failed())
        .await;
    assert!(h.links().await.is_empty());

    // The next pass's query finds the page again, and a refresh that
    // succeeds writes the links and marks it current.
    let stale = h.stale_ids().await;
    assert_eq!(stale, [source]);
    refresh_markdown_and_index(&h.state, source, None)
        .await
        .unwrap();
    assert_eq!(h.cache_row(source).await.unwrap().0, RENDERER_VERSION);
    assert_eq!(h.links().await, [(source, target)]);
}

/// A page indexed by renderer version 3 has its `knot://doc` links only. Its
/// version alone makes it stale, and the sweep's refresh adds the links its
/// page addresses and short links make.
#[tokio::test(flavor = "multi_thread")]
async fn sweep_adds_address_links_to_pages_indexed_by_the_previous_version() {
    let mut h = Harness::new().await;
    let address_target = h.empty_page("a").await;
    let short_link_target = h.empty_page("b").await;
    let code = PgShortLinkStore::new(h.pool().clone())
        .get_or_create(short_link_target, h.user)
        .await
        .unwrap()
        .code;
    let markdown = format!(
        "[https://old.example/doc/{address_target}](https://old.example/doc/{address_target})\n\n\
         [http://localhost:3000/{code}](http://localhost:3000/{code})\n"
    );
    let source_page = h.page("c", &markdown).await;
    h.seed_cache(source_page, RENDERER_VERSION - 1, &markdown)
        .await;
    h.seed_index_seq(source_page, h.latest_seq(source_page).await)
        .await;

    h.start_sweep();
    // Not `wait_until_indexed`: the seeded guard row already holds the
    // latest seq.
    let mut expected_links = vec![
        (source_page, address_target),
        (source_page, short_link_target),
    ];
    expected_links.sort();
    h.wait_until_links(&expected_links).await;

    assert_eq!(h.cache_row(source_page).await.unwrap().0, RENDERER_VERSION);
    let stale = h.stale_ids().await;
    assert!(
        !stale.contains(&source_page),
        "still swept on every pass: {stale:?}"
    );
}

/// A short-link lookup that fails during a refresh must not leave the page
/// current with its short links missing: nothing is written and the page is
/// stale again, so the sweep retries it. The page also holds a `knot://doc`
/// link and an address link, which need no lookup, and an earlier refresh
/// indexed its short link: a partial write would replace that edge with the
/// other two.
#[tokio::test(flavor = "multi_thread")]
async fn sweep_leaves_a_page_stale_when_its_short_link_lookup_fails() {
    let mut h = Harness::new().await;
    let short_links = h.flaky_short_links();
    short_links.fail.fail_next(1);
    let doc_link_target = h.empty_page("a").await;
    let address_target = h.empty_page("b").await;
    let short_link_target = h.empty_page("c").await;
    // The targets are current, so the sweep leaves them alone and the
    // failing lookup is the source's.
    for target in [doc_link_target, address_target, short_link_target] {
        h.seed_cache(target, RENDERER_VERSION, "").await;
        let target_seq = h.latest_seq(target).await;
        h.seed_index_seq(target, target_seq).await;
    }
    let code = PgShortLinkStore::new(h.pool().clone())
        .get_or_create(short_link_target, h.user)
        .await
        .unwrap()
        .code;
    let source_page = h.empty_page("d").await;
    let earlier_seq = h.latest_seq(source_page).await;
    let earlier_write = PgLinkStore::new(h.pool().clone())
        .replace_for_doc(
            h.ws,
            source_page,
            &[short_link_target],
            IndexSeq::from_update_seq(earlier_seq),
        )
        .await
        .unwrap();
    assert_eq!(earlier_write, IndexWrite::Written);
    h.fill(
        source_page,
        &format!(
            "[d](knot://doc/{doc_link_target})\n\n\
             [a](http://localhost:3000/doc/{address_target})\n\n\
             [s](http://localhost:3000/{code})\n"
        ),
    )
    .await;

    h.start_sweep();
    // The refresh writes the render, then fails to look up the short link.
    h.wait_until_marked_stale(source_page, || short_links.fail.failed())
        .await;
    assert_eq!(
        h.links().await,
        [(source_page, short_link_target)],
        "the failed refresh wrote some of the page's links"
    );
    assert_eq!(
        h.index_seq(source_page, IndexKind::Links).await,
        Some(earlier_seq),
        "the failed refresh claimed the link index"
    );

    // The next pass's query finds the page again, and a refresh that
    // succeeds writes the links and marks it current.
    let stale = h.stale_ids().await;
    assert_eq!(stale, [source_page]);
    refresh_markdown_and_index(&h.state, source_page, None)
        .await
        .unwrap();
    assert_eq!(h.cache_row(source_page).await.unwrap().0, RENDERER_VERSION);
    let mut expected_links = vec![
        (source_page, doc_link_target),
        (source_page, address_target),
        (source_page, short_link_target),
    ];
    expected_links.sort();
    assert_eq!(h.links().await, expected_links);
}

/// A page deleted after its render was written and before its indexes are
/// is gone, not a failed write: the refresh finds no page to index (the doc
/// lookup comes back empty) and marks nothing stale. Its links and tasks
/// would be gone either way (`ON DELETE CASCADE`), so the test checks that
/// the page really went, and that nothing called it a failure.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_deleted_mid_refresh_is_not_marked_stale() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let doc = h
        .page("b", &format!("- [ ] one\n\n[t](knot://doc/{target})\n"))
        .await;
    let cache = h.purging_cache(doc);

    let text = refresh_markdown_and_index(&h.state, doc, None)
        .await
        .unwrap();

    assert!(
        text.contains("one"),
        "the refresh rendered the page: {text:?}"
    );
    assert!(
        !h.page_exists(doc).await,
        "the cache did not purge the page"
    );
    assert_eq!(cache.marked_stale(), 0);
}

/// A page purged while its refresh writes its links: the link store finds the
/// page row gone (`IndexWrite::PageGone`), which is not a failed write, so the
/// refresh marks nothing stale.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_purged_during_its_link_write_is_not_marked_stale() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let doc = h
        .page("b", &format!("- [ ] one\n\n[t](knot://doc/{target})\n"))
        .await;
    let cache = h.stale_counting_cache();
    let links = h.purging_links(doc);

    refresh_markdown_and_index(&h.state, doc, None)
        .await
        .unwrap();

    assert_eq!(links.gone(), 1, "the link write did not find the page gone");
    assert!(!h.page_exists(doc).await);
    assert_eq!(cache.marked_stale(), 0);
}

/// A refresh cut off after its link write and before its task write (a
/// shutdown cancels the refreshes in flight) leaves the page's tasks behind
/// its render: the sweep picks the page until a refresh writes them.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_killed_between_its_link_and_task_writes_leaves_the_page_stale() {
    let h = Harness::new().await;
    let markdown = "no tasks any more\n";
    let doc = h.page("a", markdown).await;
    // A task an earlier refresh indexed, which the page no longer has.
    h.seed_tasks(doc, &[(0, "removed", false)]).await;
    // The killed refresh wrote the render at the page's seq, then its links.
    h.seed_cache(doc, RENDERER_VERSION, markdown).await;
    let rendered_seq = h.latest_seq(doc).await;
    let links_written = PgLinkStore::new(h.pool().clone())
        .replace_for_doc(h.ws, doc, &[], IndexSeq::from_update_seq(rendered_seq))
        .await
        .unwrap();
    assert_eq!(links_written, IndexWrite::Written);
    assert_eq!(h.index_seq(doc, IndexKind::Tasks).await, Some(0));

    assert_eq!(h.stale_ids().await, [doc]);

    refresh_markdown_and_index(&h.state, doc, None)
        .await
        .unwrap();
    assert!(h.tasks(doc).await.is_empty());
    assert_eq!(h.index_seq(doc, IndexKind::Links).await, Some(rendered_seq));
    assert_eq!(h.index_seq(doc, IndexKind::Tasks).await, Some(rendered_seq));
    let stale = h.stale_ids().await;
    assert!(stale.is_empty(), "still swept on every pass: {stale:?}");
}

/// A page created by a workspace import or from a template, which a teammate
/// opened while it was still empty: the editor's first update and its refresh
/// wrote the page's (empty) task index at a seq above 0. The copied tasks
/// still land, so the refresh after the copied content arrives finds them
/// recorded and notifies nobody about them.
#[tokio::test(flavor = "multi_thread")]
async fn copied_tasks_land_after_the_empty_page_was_refreshed() {
    let h = Harness::new().await;
    let bob = h.member("bob@example.com").await;
    let doc = h.empty_page("a").await;
    h.fill(doc, "\n").await;
    refresh_markdown_and_index(&h.state, doc, None)
        .await
        .unwrap();
    let empty_page_seq = h.latest_seq(doc).await;
    assert!(empty_page_seq > 0);
    assert_eq!(
        h.index_seq(doc, IndexKind::Tasks).await,
        Some(empty_page_seq)
    );

    let copied = format!("- [ ] [Bob](knot://user/{bob}) ship it\n");
    let (page, _) = knot_markdown::from_markdown::parse(&copied).unwrap();
    index_copied_tasks(&h.state, doc, &page).await;
    let copied_rows = h.task_rows(doc).await;
    assert_eq!(tuples(&copied_rows), owned(&[(0, "ship it", false)]));
    assert_eq!(copied_rows[0].assignee_user_id, Some(bob));

    h.replace_content(doc, &copied).await;
    refresh_markdown_and_index(&h.state, doc, Some(h.user))
        .await
        .unwrap();
    assert_eq!(
        tuples(&h.task_rows(doc).await),
        owned(&[(0, "ship it", false)])
    );
    assert_eq!(h.assignments_notified(bob).await, 0);
}

/// Two refreshes of one page that finish in the wrong order: the older one,
/// held between its cache write and its link write, writes its links last.
/// The newer refresh's links stay, and the page isn't marked stale.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_refresh_finishing_last_leaves_the_newer_links() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let source = h.page("b", &format!("[t](knot://doc/{target})\n")).await;
    let gate = h.gated_links();

    let older_state = h.state.clone();
    let older_refresh =
        tokio::spawn(async move { refresh_markdown_and_index(&older_state, source, None).await });
    gate.entered().await;

    let newer_seq = h.replace_content(source, "plain\n").await;
    refresh_markdown_and_index(&h.state, source, None)
        .await
        .unwrap();
    assert_eq!(h.links().await, []);

    gate.open();
    let older_text = older_refresh.await.unwrap().unwrap();
    assert!(
        older_text.contains(&format!("knot://doc/{target}")),
        "the older refresh rendered the link: {older_text:?}"
    );

    assert_eq!(h.links().await, []);
    let (version, markdown, _) = h.cache_row(source).await.unwrap();
    assert_eq!((version, markdown.as_str()), (RENDERER_VERSION, "plain\n"));
    assert_eq!(h.index_seq(source, IndexKind::Links).await, Some(newer_seq));
    assert_eq!(h.index_seq(source, IndexKind::Tasks).await, Some(newer_seq));
}

/// A request that is dropped (its client went away, or `TimeoutLayer` gave
/// up) between the refresh's cache write and its link write no longer cuts
/// the refresh off: it runs in a task of its own and writes the links.
#[tokio::test(flavor = "multi_thread")]
async fn a_detached_refresh_finishes_after_its_caller_is_dropped() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let source = h.page("b", &format!("[t](knot://doc/{target})\n")).await;
    let gate = h.gated_links();

    let request_state = h.state.clone();
    let request = tokio::spawn(async move {
        refresh_markdown_and_index_detached(&request_state, source, None).await
    });
    gate.entered().await;
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());

    gate.open();
    h.wait_until_links(&[(source, target)]).await;

    // The tasks are written after the links: the whole refresh finished.
    let latest_seq = h.latest_seq(source).await;
    h.wait_until_indexed(source, latest_seq).await;
    assert_eq!(h.cache_row(source).await.unwrap().0, RENDERER_VERSION);
}

/// A panic in the detached refresh reaches its caller as a panic, as it did
/// before the refresh had a task of its own: never an `Ok` or an error.
#[tokio::test(flavor = "multi_thread")]
async fn a_panic_in_a_detached_refresh_reaches_its_caller() {
    let mut h = Harness::new().await;
    let doc = h.page("a", "- [ ] boom\n").await;
    let cache = h.panicky_cache(doc);

    let state = h.state.clone();
    let caller =
        tokio::spawn(async move { refresh_markdown_and_index_detached(&state, doc, None).await });

    let join_error = caller.await.expect_err("the refresh panicked");
    assert!(join_error.is_panic(), "not a panic: {join_error}");
    assert_eq!(cache.panicked(), 1);
}

/// With every one of the `MAX_DETACHED_REFRESHES` permits taken (say by
/// reads of a page whose room stopped answering), a refresh of another page
/// doesn't queue behind them: it runs in its caller's future, as HTTP
/// refreshes did before they were detached, bounded by the request's own
/// timeout.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_finding_every_permit_taken_runs_in_its_callers_future() {
    let mut h = Harness::new().await;
    let doc = h.page("a", "- [ ] not queued\n").await;
    h.state.detached_refresh_permits = Arc::new(Semaphore::new(0));

    let refreshed = tokio::time::timeout(
        DEADLINE,
        refresh_markdown_and_index_detached(&h.state, doc, None),
    )
    .await
    .expect("the refresh queued for a permit");

    assert!(refreshed.unwrap().contains("not queued"));
    let latest_seq = h.latest_seq(doc).await;
    assert_eq!(h.index_seq(doc, IndexKind::Links).await, Some(latest_seq));
    assert_eq!(h.index_seq(doc, IndexKind::Tasks).await, Some(latest_seq));
    assert_eq!(h.tasks(doc).await, owned(&[(0, "not queued", false)]));
    assert_eq!(h.state.detached_refresh_permits.available_permits(), 0);
}

/// A refresh that found no permit runs in its caller's future, so a caller
/// dropped mid-refresh takes it along: no work outlives the request. The
/// render it wrote is current and its links are not, so the sweep picks the
/// page up.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_without_a_permit_ends_with_its_caller() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let source = h.page("b", &format!("[t](knot://doc/{target})\n")).await;
    let gate = h.gated_links();
    h.state.detached_refresh_permits = Arc::new(Semaphore::new(0));

    let request_state = h.state.clone();
    let request = tokio::spawn(async move {
        refresh_markdown_and_index_detached(&request_state, source, None).await
    });
    gate.entered().await;
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());

    gate.open();
    // Long enough for a refresh that went on without its caller to write.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(h.links().await, []);
    assert_eq!(h.index_seq(source, IndexKind::Links).await, None);
    assert_eq!(h.cache_row(source).await.unwrap().0, RENDERER_VERSION);
    assert!(h.stale_ids().await.contains(&source));
}

/// A detached refresh that outlives its timeout (a room that stops
/// answering, a pool that hands out no connection) is given up as
/// `Cancelled` and gives its permit back. The page it cut off between its
/// cache write and its link write is left for the sweep.
#[tokio::test(flavor = "multi_thread")]
async fn a_detached_refresh_past_its_timeout_is_cancelled() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let source = h.page("b", &format!("[t](knot://doc/{target})\n")).await;
    let _never_opened = h.gated_links();
    h.state.detached_refresh_timeout = Duration::from_millis(300);

    let refreshed = tokio::time::timeout(
        DEADLINE,
        refresh_markdown_and_index_detached(&h.state, source, None),
    )
    .await
    .expect("the timeout ended the held refresh");
    assert!(
        matches!(refreshed, Err(RefreshError::Cancelled(doc)) if doc == source),
        "{refreshed:?}"
    );

    assert_eq!(
        h.state.detached_refresh_permits.available_permits(),
        MAX_DETACHED_REFRESHES
    );
    assert_eq!(h.links().await, []);
    assert_eq!(h.cache_row(source).await.unwrap().0, RENDERER_VERSION);
    // Its render is current, its links are not: the sweep picks it up.
    assert!(h.stale_ids().await.contains(&source));
}

/// `GET /api/docs/{id}/markdown` (MCP `read_page`) dropped mid-refresh,
/// between the cache write and the link write: the links still land.
#[tokio::test(flavor = "multi_thread")]
async fn a_markdown_export_dropped_mid_refresh_still_writes_the_links() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let source = h.page("b", &format!("[t](knot://doc/{target})\n")).await;
    let gate = h.gated_links();
    let (app, session) = h.app().await;

    let export = request(
        &session,
        "GET",
        &format!("/api/docs/{source}/markdown"),
        "",
        "",
    );
    let in_flight = tokio::spawn(app.oneshot(export));
    gate.entered().await;
    in_flight.abort();
    assert!(in_flight.await.unwrap_err().is_cancelled());

    gate.open();
    h.wait_until_links(&[(source, target)]).await;
}

/// `POST /api/docs/{id}/markdown` dropped mid-refresh: the links of the
/// imported content still land.
#[tokio::test(flavor = "multi_thread")]
async fn a_markdown_import_dropped_mid_refresh_still_writes_the_links() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let source = h.empty_page("b").await;
    let gate = h.gated_links();
    let (app, session) = h.app().await;

    let import = request(
        &session,
        "POST",
        &format!("/api/docs/{source}/markdown?mode=replace"),
        "text/markdown",
        format!("[t](knot://doc/{target})\n"),
    );
    let in_flight = tokio::spawn(app.oneshot(import));
    gate.entered().await;
    in_flight.abort();
    assert!(in_flight.await.unwrap_err().is_cancelled());

    gate.open();
    h.wait_until_links(&[(source, target)]).await;
}

/// `POST /api/workspace/import` dropped mid-refresh of an imported page: the
/// links of that page still land.
#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_import_dropped_mid_refresh_still_writes_the_links() {
    let mut h = Harness::new().await;
    let target = h.empty_page("a").await;
    let gate = h.gated_links();
    let (app, session) = h.app().await;

    let exported_id = Uuid::new_v4();
    let manifest = json!({
        "knot_export_version": "2",
        "docs": [{
            "id": exported_id.to_string(),
            "parent_id": null,
            "title": "Imported",
            "sort_key": "m",
            "path": "docs/Imported.md",
        }],
        "attachments": [],
        "boards": [],
    });
    let body = format!("[t](knot://doc/{target})\n");
    let archive = zip_of(&manifest, &[("docs/Imported.md", body.as_bytes())]);
    let import = request(
        &session,
        "POST",
        "/api/workspace/import",
        "application/zip",
        archive,
    );
    let in_flight = tokio::spawn(app.oneshot(import));
    gate.entered().await;
    in_flight.abort();
    assert!(in_flight.await.unwrap_err().is_cancelled());

    let imported: Uuid = sqlx::query_scalar(
        "SELECT id FROM documents WHERE workspace_id = $1 AND title = 'Imported'",
    )
    .bind(h.ws)
    .fetch_one(h.pool())
    .await
    .unwrap();
    gate.open();
    h.wait_until_links(&[(imported, target)]).await;
}

/// A request as `session`, with its CSRF token.
fn request(
    session: &Session,
    method: &str,
    uri: &str,
    content_type: &str,
    body: impl Into<Body>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", &session.cookie)
        .header("x-csrf-token", &session.csrf);
    if !content_type.is_empty() {
        builder = builder.header("content-type", content_type);
    }
    builder.body(body.into()).unwrap()
}

/// A zip of `manifest` as `index.json` plus `entries` (as in
/// `workspace_import_integration.rs`).
fn zip_of(manifest: &serde_json::Value, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("index.json", options).unwrap();
    zip.write_all(manifest.to_string().as_bytes()).unwrap();
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
