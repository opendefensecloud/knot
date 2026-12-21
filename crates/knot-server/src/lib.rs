//! knot server library — exports `router()` for tests + state for main.

use std::sync::Arc;

use axum::{
    Router,
    extract::{Path, State, WebSocketUpgrade},
    response::IntoResponse,
    routing::get,
};
use knot_auth::{Hasher, Throttle};
use knot_config::Config;
use knot_docs::AclCache;
use knot_storage::{
    BlobMeta, BlobStore, CommentStore, DocStore, GrantStore, MarkdownCacheStore, NotificationStore,
    PgBytesStore, PgCommentStore, PgDocStore, PgGrantStore, PgMarkdownCache, PgNotificationStore,
    PgSearchStore, PgSessionStore, PgShareTokenStore, PgSuggestionStore, PgUserStore,
    PgWorkspaceStore, Pool, SearchStore, SessionStore, ShareTokenStore, SuggestionStore, UserStore,
    WorkspaceStore,
};
use uuid::Uuid;

use crate::rate_limit::CollabKind;

/// Max inbound collab/board WS message. CRDT updates and board ops are far
/// smaller; this bounds memory amplification from a malicious frame.
const MAX_WS_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

pub mod admin;
pub mod archive;
pub mod auth;
pub mod board_room_shim;
pub mod bots;
pub mod change_events;
pub mod client_ip;
pub mod comments_listener;
pub mod duplicate;
pub mod export;
pub mod export_check;
pub(crate) mod history_restore;
pub mod history_stats;
pub mod http_error;
pub mod metrics;
pub mod move_to_subpage;
pub mod notifications_sweep;
pub mod protocol;
pub mod quota;
pub mod rate_limit;
pub mod reindex;
pub mod release_notes;
pub mod restricted;
pub mod room;
pub mod routes;
pub mod security_headers;
pub mod static_files;
pub(crate) mod suggestion_notifications;
pub mod suggestions_sweep;
mod ws_writer;
#[doc(hidden)]
pub use ws_writer::handshake_frames_queued;

use auth::SessionDeps;

#[derive(Clone)]
pub struct AppState {
    pub pool: Option<Pool>,
    pub users: Option<Arc<dyn UserStore>>,
    pub workspaces: Option<Arc<dyn WorkspaceStore>>,
    pub sessions: Option<Arc<dyn SessionStore>>,
    /// Scoped bearer credentials; `None` keeps the server cookie-only.
    pub api_keys: Option<Arc<dyn knot_storage::ApiKeyStore>>,
    pub docs: Option<Arc<dyn DocStore>>,
    pub grants: Option<Arc<dyn GrantStore>>,
    pub acl: Option<Arc<AclCache>>,
    pub markdown_cache: Option<Arc<dyn MarkdownCacheStore>>,
    pub search: Option<Arc<dyn SearchStore>>,
    pub shares: Option<Arc<dyn ShareTokenStore>>,
    pub short_links: Option<Arc<dyn knot_storage::ShortLinkStore>>,
    pub comments: Option<Arc<dyn CommentStore>>,
    /// Change suggestions and their reply threads.
    pub suggestions: Option<Arc<dyn SuggestionStore>>,
    pub blob_store: Option<Arc<dyn BlobStore>>,
    pub blob_meta: Option<Arc<BlobMeta>>,
    pub snapshots: Option<Arc<dyn knot_storage::SnapshotStore>>,
    pub rooms_v2: Option<Arc<knot_crdt::Rooms>>,
    pub bus: Option<Arc<dyn knot_crdt::Bus>>,
    pub boards: Option<Arc<dyn knot_storage::BoardStore>>,
    pub board_rooms: Option<Arc<knot_crdt::BoardRooms>>,
    pub tasks: Option<Arc<dyn knot_storage::TaskStore>>,
    /// Links between pages, for the page graph.
    pub links: Option<Arc<dyn knot_storage::LinkStore>>,
    pub notifications: Option<Arc<dyn NotificationStore>>,
    /// The pages each user starred.
    pub favorites: Option<Arc<dyn knot_storage::FavoriteStore>>,
    pub contributors: Option<Arc<dyn knot_storage::ContributorStore>>,
    /// The change event hook; `None` when `KNOT_CHANGE_EVENT_HOOK_URL` is unset.
    pub change_events: Option<change_events::ChangeEvents>,
    pub hasher: Arc<Hasher>,
    pub throttle: Arc<Throttle>,
    pub session_key: Vec<u8>,
    pub base_url: String,
    pub cookie_secure: bool,
    pub oidc_enabled: bool,
    pub oidc: Option<Arc<knot_auth::oidc::OidcClient>>,
    pub config: Arc<Config>,
    /// The release this binary reports to what's-new: `KNOT_BUILD_VERSION`
    /// ("dev" unless built with `KNOT_VERSION`). A field so tests can pose
    /// as a release build.
    pub build_version: &'static str,
    /// Cancelled on SIGTERM/SIGINT so in-flight collab sockets send a clean
    /// 1001 Close and the process can drain within the grace period instead
    /// of being SIGKILLed mid-rollout.
    pub shutdown: tokio_util::sync::CancellationToken,
    /// Page exports (DOCX/ODT) running at once in this process.
    pub export_permits: Arc<tokio::sync::Semaphore>,
    /// How long an export waits for a permit before it is refused as busy.
    pub export_busy_wait: std::time::Duration,
    /// Duplicates running at once in this process, each until the refresh
    /// of its copy ends.
    pub duplicate_permits: Arc<tokio::sync::Semaphore>,
    /// How long a duplicate waits for a permit before it is refused as busy.
    pub duplicate_busy_wait: std::time::Duration,
    /// Markdown refreshes that HTTP handlers run detached at once in this
    /// process (`routes::api::markdown::refresh_markdown_and_index_detached`).
    /// A request takes its permit before the refresh is spawned.
    pub detached_refresh_permits: Arc<tokio::sync::Semaphore>,
    /// How long a detached refresh may run before it is given up; the sweep
    /// re-does what it left undone.
    pub detached_refresh_timeout: std::time::Duration,
    /// The process's one set of page-history replay permits, shared by the
    /// history builder and [`AppState::history_views`]. `main` sizes it
    /// from `history_workers`; the constructors give one compute permit.
    pub history_permits: knot_history::HistoryPermits,
    /// Renders past versions of a page (`GET
    /// /api/docs/{id}/history/entries/{eid}/view`); `None` without a pool,
    /// where the view answers 500 `internal`.
    pub history_views: Option<Arc<knot_history::Views>>,
    /// The HTTP and collab rate limits. Built from `config` in
    /// [`router_with_state`]; the constructors leave them off.
    pub rate_limits: Arc<rate_limit::RateLimits>,
    /// The proxies whose `X-Forwarded-For` is believed. Built from `config`
    /// in [`router_with_state`].
    pub trusted_proxies: Arc<client_ip::TrustedProxies>,
    /// Which quota refusals get an audit row: one per user, quota and scope
    /// per `quota::AUDIT_WINDOW`.
    pub quota_audit: Arc<quota::QuotaAuditThrottle>,
}

/// The config the `AppState` constructors start with: the defaults with rate
/// limits off, so tests run unlimited unless they set a config. `main`
/// replaces it with the operator's.
fn constructor_config() -> Arc<Config> {
    Arc::new(Config {
        rate_limit_enabled: false,
        ..Default::default()
    })
}

impl AppState {
    /// Report a page change to the change event hook (no-op when off).
    pub fn emit_change(&self, workspace_id: Uuid, doc_id: Uuid, kind: change_events::ChangeKind) {
        if let Some(events) = &self.change_events {
            events.emit(workspace_id, doc_id, kind);
        }
    }

    /// [`Self::emit_change`] for each page of a bulk operation.
    pub fn emit_changes(
        &self,
        workspace_id: Uuid,
        doc_ids: &[Uuid],
        kind: change_events::ChangeKind,
    ) {
        if let Some(events) = &self.change_events {
            events.emit_many(workspace_id, doc_ids, kind);
        }
    }

    pub fn in_memory() -> Self {
        Self {
            pool: None,
            users: None,
            workspaces: None,
            sessions: None,
            api_keys: None,
            docs: None,
            grants: None,
            acl: None,
            markdown_cache: None,
            search: None,
            shares: None,
            short_links: None,
            comments: None,
            suggestions: None,
            blob_store: None,
            blob_meta: None,
            snapshots: None,
            rooms_v2: None,
            bus: None,
            boards: None,
            board_rooms: None,
            tasks: None,
            links: None,
            notifications: None,
            favorites: None,
            contributors: None,
            change_events: None,
            hasher: Arc::new(Hasher::new()),
            throttle: Arc::new(Throttle::new()),
            session_key: Vec::new(),
            base_url: "http://localhost:3000".into(),
            cookie_secure: true,
            oidc_enabled: false,
            oidc: None,
            config: constructor_config(),
            build_version: env!("KNOT_BUILD_VERSION"),
            shutdown: tokio_util::sync::CancellationToken::new(),
            export_permits: Arc::new(tokio::sync::Semaphore::new(export::MAX_CONCURRENT_EXPORTS)),
            export_busy_wait: export::BUSY_WAIT,
            duplicate_permits: Arc::new(tokio::sync::Semaphore::new(
                duplicate::MAX_CONCURRENT_DUPLICATES,
            )),
            duplicate_busy_wait: duplicate::BUSY_WAIT,
            detached_refresh_permits: Arc::new(tokio::sync::Semaphore::new(
                routes::api::markdown::MAX_DETACHED_REFRESHES,
            )),
            detached_refresh_timeout: routes::api::markdown::DETACHED_REFRESH_TIMEOUT,
            history_permits: knot_history::history_permits(1),
            history_views: None,
            rate_limits: Arc::new(rate_limit::RateLimits::disabled()),
            trusted_proxies: Arc::new(client_ip::TrustedProxies::default()),
            quota_audit: Arc::new(quota::QuotaAuditThrottle::new()),
        }
    }

    /// Constructor used by `main` + integration tests when a real Postgres
    /// pool is available. Wires every storage trait to the corresponding
    /// `Pg*` impl so callers don't have to assemble them by hand. Caller is
    /// still responsible for setting `session_key`, `base_url`, and
    /// `oidc_enabled` from configuration.
    pub fn with_pool(pool: Pool) -> Self {
        let users: Arc<dyn UserStore> = Arc::new(PgUserStore::new(pool.clone()));
        let workspaces: Arc<dyn WorkspaceStore> = Arc::new(PgWorkspaceStore::new(pool.clone()));
        let sessions: Arc<dyn SessionStore> = Arc::new(PgSessionStore::new(pool.clone()));
        let api_keys: Arc<dyn knot_storage::ApiKeyStore> =
            Arc::new(knot_storage::PgApiKeyStore::new(pool.clone()));
        let docs: Arc<dyn DocStore> = Arc::new(PgDocStore::new(pool.clone()));
        let grants: Arc<dyn GrantStore> = Arc::new(PgGrantStore::new(pool.clone()));
        let acl = Arc::new(AclCache::new(
            workspaces.clone(),
            grants.clone(),
            docs.clone(),
        ));
        let markdown_cache: Arc<dyn MarkdownCacheStore> =
            Arc::new(PgMarkdownCache::new(pool.clone()));
        let search: Arc<dyn SearchStore> = Arc::new(PgSearchStore::new(pool.clone()));
        let shares: Arc<dyn ShareTokenStore> = Arc::new(PgShareTokenStore::new(pool.clone()));
        let short_links: Arc<dyn knot_storage::ShortLinkStore> =
            Arc::new(knot_storage::PgShortLinkStore::new(pool.clone()));
        let comments: Arc<dyn CommentStore> = Arc::new(PgCommentStore::new(pool.clone()));
        let suggestions: Arc<dyn SuggestionStore> = Arc::new(PgSuggestionStore::new(pool.clone()));
        let blob_store: Arc<dyn BlobStore> = Arc::new(PgBytesStore::new(pool.clone()));
        let blob_meta = Arc::new(BlobMeta::new(pool.clone()));
        let snapshots: Arc<dyn knot_storage::SnapshotStore> =
            Arc::new(knot_storage::PgSnapshotStore::new(pool.clone()));
        let boards: Arc<dyn knot_storage::BoardStore> =
            Arc::new(knot_storage::PgBoardStore::new(pool.clone()));
        let tasks: Arc<dyn knot_storage::TaskStore> =
            Arc::new(knot_storage::PgTaskStore::new(pool.clone()));
        let links: Arc<dyn knot_storage::LinkStore> =
            Arc::new(knot_storage::PgLinkStore::new(pool.clone()));
        let notifications: Arc<dyn NotificationStore> =
            Arc::new(PgNotificationStore::new(pool.clone()));
        let favorites: Arc<dyn knot_storage::FavoriteStore> =
            Arc::new(knot_storage::PgFavoriteStore::new(pool.clone()));
        let contributors: Arc<dyn knot_storage::ContributorStore> =
            Arc::new(knot_storage::PgContributorStore::new(pool.clone()));
        let history_permits = knot_history::history_permits(1);
        let history_views = Arc::new(knot_history::Views::new(
            pool.clone(),
            history_permits.clone(),
            knot_history::ViewLimits::default(),
        ));
        Self {
            pool: Some(pool),
            users: Some(users),
            workspaces: Some(workspaces),
            sessions: Some(sessions),
            api_keys: Some(api_keys),
            docs: Some(docs),
            grants: Some(grants),
            acl: Some(acl),
            markdown_cache: Some(markdown_cache),
            search: Some(search),
            shares: Some(shares),
            short_links: Some(short_links),
            comments: Some(comments),
            suggestions: Some(suggestions),
            blob_store: Some(blob_store),
            blob_meta: Some(blob_meta),
            snapshots: Some(snapshots),
            rooms_v2: None,
            bus: None,
            boards: Some(boards),
            board_rooms: None,
            tasks: Some(tasks),
            links: Some(links),
            notifications: Some(notifications),
            favorites: Some(favorites),
            contributors: Some(contributors),
            change_events: None,
            hasher: Arc::new(Hasher::new()),
            throttle: Arc::new(Throttle::new()),
            session_key: Vec::new(),
            base_url: "http://localhost:3000".into(),
            cookie_secure: true,
            oidc_enabled: false,
            oidc: None,
            config: constructor_config(),
            build_version: env!("KNOT_BUILD_VERSION"),
            shutdown: tokio_util::sync::CancellationToken::new(),
            export_permits: Arc::new(tokio::sync::Semaphore::new(export::MAX_CONCURRENT_EXPORTS)),
            export_busy_wait: export::BUSY_WAIT,
            duplicate_permits: Arc::new(tokio::sync::Semaphore::new(
                duplicate::MAX_CONCURRENT_DUPLICATES,
            )),
            duplicate_busy_wait: duplicate::BUSY_WAIT,
            detached_refresh_permits: Arc::new(tokio::sync::Semaphore::new(
                routes::api::markdown::MAX_DETACHED_REFRESHES,
            )),
            detached_refresh_timeout: routes::api::markdown::DETACHED_REFRESH_TIMEOUT,
            history_permits,
            history_views: Some(history_views),
            rate_limits: Arc::new(rate_limit::RateLimits::disabled()),
            trusted_proxies: Arc::new(client_ip::TrustedProxies::default()),
            quota_audit: Arc::new(quota::QuotaAuditThrottle::new()),
        }
    }

    pub fn session_deps(&self) -> Option<SessionDeps> {
        Some(SessionDeps {
            sessions: self.sessions.clone()?,
            workspaces: self.workspaces.clone()?,
            api_keys: self.api_keys.clone(),
            session_key: self.session_key.clone(),
        })
    }
}

/// In-memory router (used by tests + the spike main without DB).
pub fn router() -> Router {
    router_with_state(AppState::in_memory())
}

pub fn router_with_state(mut state: AppState) -> Router {
    // Before any clone of `state`: every layer and handler sees these.
    state.rate_limits = Arc::new(rate_limit::RateLimits::from_config(&state.config));
    state.trusted_proxies = Arc::new(client_ip::TrustedProxies::from_config(&state.config));

    let web_dist = std::env::var("KNOT_WEB_DIST").unwrap_or_else(|_| "/web/dist".into());

    // WS routes: NO timeout / body-limit (long-lived, streamed).
    let collab = Router::new()
        .route("/collab/doc/{doc_id}", get(collab_upgrade))
        .route("/collab/board/{board_id}", get(collab_board_upgrade));

    // The per-client-IP buckets of the anonymous routes (`/auth/*`, `/p/*`);
    // the `/api` buckets are layered in `routes::api::router`.
    let anonymous_rate_limit =
        axum::middleware::from_fn_with_state(state.clone(), rate_limit::http::anonymous_mw);

    // Everything else: request timeout + body-size limit.
    let api_and_pages = Router::new()
        .merge(routes::health::router())
        .merge(routes::auth::router().layer(anonymous_rate_limit.clone()))
        .merge(routes::public::router().layer(anonymous_rate_limit))
        .merge(routes::api::router(state.clone()))
        .merge(static_files::router(&web_dist))
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            std::time::Duration::from_secs(30),
        ));

    let mut r = collab.merge(api_and_pages);

    if let Some(deps) = state.session_deps() {
        r = r.layer(axum::middleware::from_fn_with_state(
            deps,
            auth::session_loader_mw,
        ));
    }

    r.layer(axum::middleware::from_fn_with_state(
        state.cookie_secure,
        crate::security_headers::set_security_headers,
    ))
    .layer(tower_http::trace::TraceLayer::new_for_http())
    .layer(axum::middleware::from_fn(crate::metrics::record))
    .with_state(state)
}

/// The ACL listener's hooks (`knot_docs::spawn_listener`).
///
/// `on_invalidate`: the access to `doc_id` changed, so close every socket
/// open on it, the page's own (`Rooms::revoke_all_for_doc`) and its boards'
/// (`BoardRooms::revoke_for_doc`), with 4403. Each client re-checks its
/// access before it reconnects. The listener calls it for the doc and each
/// descendant, so a restrict reaches the whole subtree.
///
/// `on_invalidate_all`: access may have changed anywhere, unheard (the
/// listener lost its connection, or could not walk a subtree) or for one
/// member in every doc (a role change, a removal). End every doc and board
/// room here (`Rooms::restart_all`, `BoardRooms::restart_all`): each socket
/// closes with 1012, and its client reconnects through the upgrade's access
/// check, which only refuses those who lost their access.
pub fn revoke_doc_sockets(state: &AppState) -> knot_docs::InvalidationHooks {
    let rooms = state.rooms_v2.clone();
    let board_rooms = state.board_rooms.clone();
    let on_invalidate = {
        let rooms = rooms.clone();
        let board_rooms = board_rooms.clone();
        Arc::new(move |doc_id| {
            if let Some(rooms) = rooms.clone() {
                tokio::spawn(async move {
                    rooms.revoke_all_for_doc(doc_id).await;
                });
            }
            if let Some(board_rooms) = board_rooms.clone() {
                tokio::spawn(async move {
                    board_rooms.revoke_for_doc(doc_id).await;
                });
            }
        })
    };
    let on_invalidate_all = Arc::new(move || {
        if let Some(rooms) = rooms.clone() {
            tokio::spawn(async move {
                rooms.restart_all().await;
            });
        }
        if let Some(board_rooms) = board_rooms.clone() {
            tokio::spawn(async move {
                board_rooms.restart_all().await;
            });
        }
    });
    knot_docs::InvalidationHooks {
        on_invalidate,
        on_invalidate_all,
    }
}

/// Whether a collab connection may write (`Ok(true)`), may only read
/// (`Ok(false)`), or is refused. Viewers read; editors and owners write,
/// except on archived docs, which open read-only for them and not at all
/// for viewers.
pub fn collab_write_access(
    access: Option<knot_docs::DocAccess>,
) -> Result<bool, axum::http::StatusCode> {
    match access {
        Some(access) if access.can_read() => Ok(access.can_write()),
        _ => Err(axum::http::StatusCode::FORBIDDEN),
    }
}

/// The collab limits' admission of an upgrade by `ctx`'s user to `target_id`
/// (spec "Collab WebSocket"): the open-socket cap per user, then the upgrade
/// bucket per user and target. A refusal is a 429 `rate.limited` with
/// `Retry-After`, which the browser sees as a failed upgrade (close 1006)
/// and both providers back off from; no new close code.
#[allow(
    clippy::result_large_err,
    reason = "the Err is the ready axum Response, returned unboxed like the async handlers do"
)]
fn admit_collab_socket(
    state: &AppState,
    ctx: &crate::auth::AuthContext,
    kind: CollabKind,
    target_id: Uuid,
) -> Result<rate_limit::collab::SocketGuard, axum::response::Response> {
    state
        .rate_limits
        .collab
        .open_socket(ctx.user_id, kind, target_id, tokio::time::Instant::now())
        .map_err(|wait| crate::http_error::rate_limited(rate_limit::retry_after_secs(wait)))
}

#[tracing::instrument(skip_all, name = "collab.upgrade", fields(doc_id = %doc_id))]
async fn collab_upgrade(
    Path(doc_id): Path<Uuid>,
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
    req: axum::extract::Request,
) -> axum::response::Response {
    let Some(ctx) = req.extensions().get::<crate::auth::AuthContext>().cloned() else {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            "auth.session_required",
        )
            .into_response();
    };
    // Before the access check, so a refused upgrade costs no ACL lookup.
    let socket_guard = match admit_collab_socket(&state, &ctx, CollabKind::Doc, doc_id) {
        Ok(socket_guard) => socket_guard,
        Err(refusal) => return refusal,
    };
    let acl = match state.acl.as_ref() {
        Some(a) => a.clone(),
        None => {
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal").into_response();
        }
    };
    let rooms = match state.rooms_v2.as_ref() {
        Some(r) => r.clone(),
        None => {
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal").into_response();
        }
    };
    // Before the access check: a revoke after this read and before the
    // join, which could miss the connection, changes it (`room::serve`).
    let acl_epoch_at_check = rooms.acl_epoch(doc_id);
    let can_write = match acl
        .access(ctx.workspace_id, doc_id, ctx.user_id, ctx.root_doc_id)
        .await
    {
        Ok(access) => match collab_write_access(access) {
            Ok(can_write) => can_write,
            Err(status) => return (status, "acl.no_grant").into_response(),
        },
        Err(_) => {
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal").into_response();
        }
    };
    let shutdown = state.shutdown.clone();
    let rate_limits = state.rate_limits.clone();
    let ws = ws
        .max_message_size(MAX_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_WS_MESSAGE_BYTES);
    ws.on_upgrade(move |socket| async move {
        // Holds the socket's place under the per-user cap for the session.
        let _socket_guard = socket_guard;
        crate::room::serve(
            rooms,
            doc_id,
            ctx.user_id,
            socket,
            can_write,
            acl_epoch_at_check,
            shutdown,
            rate_limits,
        )
        .await;
    })
    .into_response()
}

#[tracing::instrument(skip_all, name = "collab.board.upgrade", fields(board_id = %board_id))]
async fn collab_board_upgrade(
    Path(board_id): Path<Uuid>,
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
    req: axum::extract::Request,
) -> axum::response::Response {
    let Some(ctx) = req.extensions().get::<crate::auth::AuthContext>().cloned() else {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            "auth.session_required",
        )
            .into_response();
    };
    // Before the board lookup and the access check, as in `collab_upgrade`.
    let socket_guard = match admit_collab_socket(&state, &ctx, CollabKind::Board, board_id) {
        Ok(socket_guard) => socket_guard,
        Err(refusal) => return refusal,
    };
    let Some(boards) = state.boards.as_ref().cloned() else {
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal").into_response();
    };
    let Some(acl) = state.acl.as_ref().cloned() else {
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal").into_response();
    };
    let Some(board_rooms) = state.board_rooms.as_ref().cloned() else {
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal").into_response();
    };
    // Resolve the parent doc and gate on its ACL (editor+ for v1).
    let board = match boards.get(board_id).await {
        Ok(b) => b,
        Err(_) => return (axum::http::StatusCode::NOT_FOUND, "board.not_found").into_response(),
    };
    // Before the access check, as in `collab_upgrade`.
    let acl_epoch_at_check = board_rooms.acl_epoch(board.doc_id);
    // The board socket only exists for editing, so it needs write access:
    // refused for viewers and for every board of an archived doc (whose
    // read-only preview shows boards through their cached SVG).
    match acl
        .access(ctx.workspace_id, board.doc_id, ctx.user_id, ctx.root_doc_id)
        .await
    {
        Ok(Some(access)) if access.can_write() => {}
        Ok(Some(access)) if access.archived && access.can_read() => {
            return (axum::http::StatusCode::CONFLICT, "doc.archived").into_response();
        }
        Ok(_) => return (axum::http::StatusCode::FORBIDDEN, "acl.no_grant").into_response(),
        Err(_) => {
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal").into_response();
        }
    }
    let doc_id = board.doc_id;
    let shutdown = state.shutdown.clone();
    let rate_limits = state.rate_limits.clone();
    let ws = ws
        .max_message_size(MAX_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_WS_MESSAGE_BYTES);
    ws.on_upgrade(move |socket| async move {
        let _socket_guard = socket_guard;
        crate::board_room_shim::serve(
            board_rooms,
            board_id,
            doc_id,
            ctx.user_id,
            acl_epoch_at_check,
            socket,
            shutdown,
            rate_limits,
        )
        .await;
    })
    .into_response()
}

#[cfg(test)]
mod collab_access_tests {
    use super::collab_write_access;
    use axum::http::StatusCode;
    use knot_docs::DocAccess;
    use knot_storage::WorkspaceRole::{Editor, Owner, Viewer};

    #[test]
    fn live_doc_writable_for_editors_read_only_for_viewers() {
        let live = |role| {
            Some(DocAccess {
                role,
                archived: false,
                restriction_root: None,
            })
        };
        assert_eq!(collab_write_access(live(Owner)), Ok(true));
        assert_eq!(collab_write_access(live(Editor)), Ok(true));
        assert_eq!(collab_write_access(live(Viewer)), Ok(false));
    }

    #[test]
    fn archived_doc_read_only_for_editors_refused_for_viewers() {
        let archived = |role| {
            Some(DocAccess {
                role,
                archived: true,
                restriction_root: None,
            })
        };
        assert_eq!(collab_write_access(archived(Owner)), Ok(false));
        assert_eq!(collab_write_access(archived(Editor)), Ok(false));
        assert_eq!(
            collab_write_access(archived(Viewer)),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(collab_write_access(None), Err(StatusCode::FORBIDDEN));
    }
}
