//! knot server binary.
//!
//! Plan 2 wires layered config + observability + Postgres pool.
//! Plan 3 adds a clap subcommand router: `Serve` (default) and `Admin`.

#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::process;

use knot_server::admin;

use clap::{Parser, Subcommand};
use knot_config::Config;

#[derive(Parser)]
#[command(name = "knot-server", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the HTTP/WS server (default).
    Serve,
    /// Administrative commands.
    Admin(admin::AdminArgs),
    /// Run pending Postgres migrations and exit.
    Migrate,
    /// Export every page offline to DOCX and ODT and report failures and
    /// fallbacks. Does not migrate; meant for a staging copy.
    ExportCheck,
    /// Report how fast the page-history log grows. Read-only; does not migrate.
    HistoryStats {
        /// Window for the rows-per-page-per-day figures.
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(i32).range(1..))]
        days: i32,
    },
}

#[tokio::main]
async fn main() {
    // Load .env from the current directory (and walk up). Silently OK if absent.
    // Existing process env always wins, so prod (k8s envFrom) is unaffected.
    let _ = dotenvy::dotenv();

    let cli = Cli::parse();
    let cfg = match Config::load(std::env::var("KNOT_CONFIG").ok()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config: {e}");
            process::exit(2);
        }
    };

    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Serve => run_server(cfg).await,
        Cmd::Admin(a) => match admin::run(cfg, a).await {
            Ok(()) => {}
            Err(e) => {
                eprintln!("admin: {e}");
                process::exit(1);
            }
        },
        Cmd::ExportCheck => {
            if let Err(e) = knot_server::export_check::run(cfg).await {
                eprintln!("export-check: {e}");
                process::exit(1);
            }
        }
        Cmd::HistoryStats { days } => {
            if let Err(e) = knot_server::history_stats::run(cfg, days).await {
                eprintln!("history-stats: {e:#}");
                process::exit(1);
            }
        }
        Cmd::Migrate => {
            if cfg.database_url.is_empty() {
                eprintln!("migrate: KNOT_DATABASE_URL must be set");
                process::exit(2);
            }
            match knot_storage::connect(&cfg.database_url, 1).await {
                Ok(_) => {
                    eprintln!("migrate: ok");
                }
                Err(e) => {
                    eprintln!("migrate: {e}");
                    process::exit(1);
                }
            }
        }
    }
}

async fn run_server(cfg: Config) {
    let cfg = std::sync::Arc::new(cfg);
    // 2. Init observability (logging + optional OTLP; metrics).
    let otlp_provider = if cfg.tracing_enabled && !cfg.otlp_endpoint.is_empty() {
        match knot_obs::tracing::init_with_otlp(
            &cfg.log_level,
            &cfg.log_format,
            &cfg.otlp_endpoint,
            "knot-server",
        ) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("tracing init: {e}");
                process::exit(2);
            }
        }
    } else {
        if let Err(e) = knot_obs::logging::init(&cfg.log_level, &cfg.log_format) {
            eprintln!("logging init: {e}");
            process::exit(2);
        }
        None
    };
    if let Err(e) = knot_obs::metrics::init(&cfg.metrics_addr) {
        tracing::warn!(error=?e, "metrics init failed; continuing without /metrics");
    }

    // 3a. OIDC discovery if enabled.
    let oidc = if cfg.oidc_enabled {
        match knot_auth::oidc::OidcClient::discover(
            &cfg.oidc_issuer,
            &cfg.oidc_client_id,
            &cfg.oidc_client_secret,
            &cfg.oidc_redirect_url,
            cfg.oidc_extra_audiences_list(),
        )
        .await
        {
            Ok(c) => {
                tracing::info!(issuer=%cfg.oidc_issuer, "OIDC client ready");
                Some(std::sync::Arc::new(c))
            }
            Err(e) => {
                tracing::error!(error=?e, "OIDC discovery failed");
                process::exit(2);
            }
        }
    } else {
        None
    };

    // 3. Connect to Postgres if configured.
    let pool = if !cfg.database_url.is_empty() {
        match knot_storage::connect(&cfg.database_url, cfg.db_max_connections).await {
            Ok(p) => Some(p),
            Err(e) => {
                tracing::error!(error=?e, "database connect failed");
                process::exit(3);
            }
        }
    } else {
        tracing::warn!("KNOT_DATABASE_URL not set; running in-memory only");
        None
    };

    // The process's one shutdown token: drives the collab sockets and the
    // graceful shutdown (assigned to AppState below). The change event hook
    // has its own, stopped after the drain (step 6).
    let shutdown = tokio_util::sync::CancellationToken::new();

    // 3b. CRDT bus + Rooms registry (only when a real pool exists).
    let (bus, rooms_v2, reindex_rx, history_updates, change_events) =
        if let Some(pool) = pool.clone() {
            match knot_crdt::PgBus::connect(&cfg.database_url).await {
                Ok(b) => {
                    let bus: std::sync::Arc<dyn knot_crdt::Bus> = std::sync::Arc::new(b);
                    let updates: std::sync::Arc<dyn knot_storage::UpdatesStore> =
                        std::sync::Arc::new(knot_storage::PgUpdatesStore::new(pool.clone()));
                    // The history builder reads the same log (spawned below,
                    // once the shutdown token exists).
                    let history_updates = updates.clone();
                    let snapshots: std::sync::Arc<dyn knot_storage::SnapshotStore> =
                        std::sync::Arc::new(knot_storage::PgSnapshotStore::new(pool.clone()));
                    let policy = knot_crdt::SnapshotPolicy {
                        every_n: cfg.snapshot_every_n,
                        idle: std::time::Duration::from_secs(cfg.snapshot_idle_sec as u64),
                    };
                    // Channel feeding the reindex worker. Bounded so a
                    // pathological burst can't pile up unbounded; if it
                    // fills, the room actor's try_send drops the
                    // notification (next applied update will refire).
                    let (dirty_tx, dirty_rx) = tokio::sync::mpsc::channel::<uuid::Uuid>(4096);
                    // Spawned before `Rooms` so the rooms get the content sender.
                    let change_events =
                        knot_server::change_events::Hook::from_config(&cfg).map(|hook| {
                            tracing::info!("change event hook enabled");
                            hook.spawn(std::sync::Arc::new(knot_storage::PgDocStore::new(
                                pool.clone(),
                            )))
                        });
                    let mut rooms = knot_crdt::Rooms::new(
                        std::sync::Arc::new(knot_crdt::YrsEngine),
                        bus.clone(),
                        updates,
                        snapshots.clone(),
                        policy,
                        std::time::Duration::from_secs(cfg.room_idle_evict_sec as u64),
                    )
                    .with_dirty_tx(dirty_tx);
                    if let Some((events, _)) = &change_events {
                        rooms = rooms.with_local_change_tx(events.content_sender());
                    }
                    let rooms = std::sync::Arc::new(rooms);
                    knot_crdt::spawn_gc(pool.clone(), snapshots, knot_history::BUILDER_VERSION);
                    (
                        Some(bus),
                        Some(rooms),
                        Some(dirty_rx),
                        Some(history_updates),
                        change_events,
                    )
                }
                Err(e) => {
                    tracing::error!(error=?e, "PgBus connect failed");
                    process::exit(2);
                }
            }
        } else {
            #[allow(clippy::type_complexity)]
            let none: (
                Option<std::sync::Arc<dyn knot_crdt::Bus>>,
                Option<std::sync::Arc<knot_crdt::Rooms>>,
                Option<tokio::sync::mpsc::Receiver<uuid::Uuid>>,
                Option<std::sync::Arc<dyn knot_storage::UpdatesStore>>,
                Option<(
                    knot_server::change_events::ChangeEvents,
                    knot_server::change_events::HookTasks,
                )>,
            ) = (None, None, None, None, None);
            none
        };
    let (change_events, change_event_hook) = change_events.unzip();

    // 3c. BoardRooms registry — wired to the same Bus as the document Rooms
    //     so board edits converge across pods via Postgres LISTEN/NOTIFY.
    let board_rooms = if let (Some(pool), Some(b)) = (pool.clone(), bus.clone()) {
        let store: std::sync::Arc<dyn knot_storage::BoardStore> =
            std::sync::Arc::new(knot_storage::PgBoardStore::new(pool.clone()));
        Some(std::sync::Arc::new(knot_crdt::BoardRooms::new(
            std::sync::Arc::new(knot_crdt::YrsEngine),
            store,
            b,
        )))
    } else {
        None
    };

    // 4. Build router.
    let state = match pool {
        Some(p) => {
            let views_pool = p.clone();
            let mut s = knot_server::AppState::with_pool(p);
            // The process's one set of history permits (at least one compute
            // permit, also with `history_workers` 0), shared by the builder
            // below and the version views.
            s.history_permits = knot_history::history_permits(cfg.history_workers as usize);
            s.history_views = Some(std::sync::Arc::new(knot_history::Views::new(
                views_pool,
                s.history_permits.clone(),
                knot_history::ViewLimits::from_config(&cfg),
            )));
            s.session_key = cfg.session_key.clone().into_bytes();
            s.base_url = cfg.base_url.clone();
            s.cookie_secure = cfg.cookie_secure;
            s.oidc_enabled = cfg.oidc_enabled;
            s.oidc = oidc;
            s.config = cfg.clone();
            s.bus = bus;
            s.rooms_v2 = rooms_v2;
            s.board_rooms = board_rooms;
            s.change_events = change_events;
            s.shutdown = shutdown.clone();

            // Optional S3 blob backend (default: Postgres bytea, already wired
            // by AppState::with_pool).
            if cfg.blob_backend == "s3" {
                if cfg.s3_bucket.is_empty() {
                    eprintln!("KNOT_S3_BUCKET is required when KNOT_BLOB_BACKEND=s3");
                    process::exit(2);
                }
                match knot_storage::S3Store::from_env(
                    cfg.s3_bucket.clone(),
                    cfg.s3_region.clone(),
                    cfg.s3_endpoint.clone(),
                    cfg.s3_prefix.clone(),
                ) {
                    Ok(store) => {
                        tracing::info!(
                            bucket = %cfg.s3_bucket,
                            endpoint = %cfg.s3_endpoint,
                            "blob backend: s3"
                        );
                        s.blob_store = Some(std::sync::Arc::new(store));
                    }
                    Err(e) => {
                        eprintln!("S3 backend: {e}");
                        process::exit(2);
                    }
                }
            } else {
                tracing::info!("blob backend: postgres");
            }

            s
        }
        None => {
            let mut s = knot_server::AppState::in_memory();
            s.config = cfg.clone();
            s.shutdown = shutdown.clone();
            s
        }
    };
    if let Some(rx) = reindex_rx {
        knot_server::reindex::spawn_with_sweep(state.clone(), rx);
        tracing::info!("reindex worker spawned");
    }
    // The page history builder, after `state`: it stops with the shutdown
    // token that lives in AppState. `history_workers == 0` turns off the
    // builder and the table-size sampler on this replica.
    let mut history_builder = None;
    if let (Some(pool), Some(history_updates)) = (state.pool.clone(), history_updates) {
        if cfg.history_workers == 0 {
            tracing::warn!("history builder disabled");
        } else {
            knot_history::spawn_size_sampler(pool.clone());
            let handle = std::sync::Arc::new(knot_history::Builder::new(
                pool,
                history_updates,
                knot_history::BuildLimits::from_config(&cfg),
                state.history_permits.clone(),
            ))
            .spawn(state.shutdown.clone());
            history_builder = Some(handle);
            tracing::info!("history builder spawned");
        }
    }
    if state.pool.is_some() {
        knot_server::archive::spawn_purge_job(state.clone());
        tracing::info!(
            retention_days = cfg.archive_retention_days,
            "archive purge job spawned"
        );
    }
    if let (Some(pool), Some(acl), Some(docs)) =
        (state.pool.clone(), state.acl.clone(), state.docs.clone())
    {
        let socket_hooks = knot_server::revoke_doc_sockets(&state);
        let _handle = knot_docs::spawn_listener(pool, acl, docs, socket_hooks);
        tracing::info!("acl listener spawned");
    }
    if let (Some(pool), Some(rooms)) = (state.pool.clone(), state.rooms_v2.clone()) {
        let _handle = knot_server::comments_listener::spawn(pool, rooms);
        tracing::info!("comments listener spawned");
    }
    if let Some(pool) = state.pool.clone() {
        let _handle = knot_server::notifications_sweep::spawn(pool);
        tracing::info!("notification sweep spawned");
    }
    if state.rooms_v2.is_some() {
        let _handle = knot_server::suggestions_sweep::spawn(state.clone());
        tracing::info!("suggestion sweep spawned");
    }

    // Token shared with every collab socket; cancelled on SIGTERM so they
    // send a clean 1001 Close and drain instead of being severed mid-rollout.
    // Kept for the page-writer drain once HTTP has drained.
    let rooms = state.rooms_v2.clone();
    let app = knot_server::router_with_state(state);

    // 5. Bind + serve.
    let listener = match tokio::net::TcpListener::bind(normalize_addr(&cfg.addr)).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(error=?e, addr=%cfg.addr, "bind failed");
            process::exit(4);
        }
    };
    tracing::info!(addr=%listener.local_addr().unwrap(), "listening");
    let serve_result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(shutdown))
    .await;
    if let Err(e) = serve_result {
        tracing::error!(error=?e, "serve failed");
        process::exit(5);
    }

    // After the HTTP drain, so no request still awaits a room: end every
    // room and give each page writer up to SHUTDOWN_DRAIN to write the
    // edits it holds (during a database outage it may still be retrying).
    if let Some(rooms) = rooms {
        let pending = rooms.drain_all(knot_crdt::SHUTDOWN_DRAIN).await;
        tracing::info!(pending, "page writers drained");
    }
    // Last, so changes persisted during the drain are reported: the hook
    // flushes its open window and says goodbye.
    if let Some(hook) = change_event_hook {
        hook.shutdown(knot_server::change_events::SHUTDOWN_GRACE)
            .await;
    }
    // The builder released its leases when the token was cancelled; wait
    // briefly so that statement is not cut off by the exit.
    if let Some(handle) = history_builder {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
    }

    // Normal (drained) exit: flush traces.
    tracing::info!("server stopped; flushing telemetry");
    if let Some(p) = otlp_provider {
        knot_obs::tracing::shutdown(p);
    }
}

/// Resolves when a shutdown signal (SIGTERM in k8s, Ctrl-C locally) arrives.
/// Cancels the collab token first so in-flight WebSocket sessions close
/// cleanly, then returns to let axum stop accepting and drain HTTP.
async fn shutdown_signal(shutdown: tokio_util::sync::CancellationToken) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received; draining collab sockets");
    shutdown.cancel();
}

fn normalize_addr(addr: &str) -> String {
    if let Some(port) = addr.strip_prefix(':')
        && port.parse::<u16>().is_ok()
    {
        return format!("0.0.0.0:{port}");
    }
    addr.to_string()
}
