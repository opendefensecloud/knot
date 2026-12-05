//! Test database helper — reuses the dev-compose Postgres at
//! `localhost:5432`. Each call to [`fresh_db`] creates a unique database
//! (`CREATE DATABASE`) and returns a connected, migrated pool. No
//! containers are spawned; running `make compose.up` before `cargo test`
//! is a prerequisite.
//!
//! Why this approach: an earlier iteration spawned a testcontainers
//! Postgres per call (then per binary via `OnceCell`). `OnceCell` only
//! dedupes within a single process — `cargo test` launches one process
//! per test binary, so the workspace's ~10 test binaries produced ~10
//! containers per run. With no cleanup, the host accumulated thousands.
//! Sharing the long-lived dev-compose container reduces this to zero
//! test-owned containers.
//!
//! **Cleanup**: databases are NOT dropped when `TestDb` goes out of
//! scope (Drop with async work is awkward, and most tests consume `.pool`
//! directly which would conflict). Instead every database name carries its
//! creation time (`t_<unix secs>_<uuid>`), and [`fresh_db_url`] first drops
//! the `t_*` databases older than [`STALE_AFTER`] — leftovers of earlier or
//! killed runs — and the ones named before the timestamp (`t_<uuid>`).
//! Younger ones may belong to a run still in progress and stay.
//! Leftovers are not free: the autovacuum launcher visits every database in
//! turn, and with ~12k of them it kept the idle dev Postgres at ~45 % CPU.
//! `make db.cleanup` still drops all of them at once by hand.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::{AssertSqlSafe, Executor, PgConnection, PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

pub mod crafted;
pub mod locks;
pub mod migrate;
pub mod old_sql;

/// Connection string for the dev-compose Postgres. Override with the
/// `KNOT_TEST_DATABASE_URL` env var if you run Postgres on a different
/// port or host.
pub fn admin_url() -> String {
    std::env::var("KNOT_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://knot:knot@127.0.0.1:5432/knot".to_string())
}

/// A freshly-created, migrated database on the shared dev Postgres.
pub struct TestDb {
    /// Connection URL for the unique per-call database.
    /// Use this when something needs to open its own connection
    /// (e.g. `PgBus::connect(&db.url)` for LISTEN/NOTIFY).
    pub url: String,
    /// Pool already connected to `url` with all workspace migrations
    /// applied.
    pub pool: PgPool,
}

/// Returns the admin URL (same host/port/user as `admin_url`, but with
/// the database name forced to `postgres`).
fn parse_admin_db_url(url: &str) -> String {
    match url.rfind('/') {
        Some(i) => format!("{}/postgres", &url[..i]),
        None => url.to_string(),
    }
}

/// Test databases older than this are leftovers and get dropped by the
/// next [`fresh_db_url`]. Long enough that no test run still uses them.
pub const STALE_AFTER: Duration = Duration::from_secs(3600);

/// Create a fresh empty database on the dev Postgres and return its
/// connection URL. No migrations are applied. Drops stale `t_*` databases
/// first (see the module docs).
pub async fn fresh_db_url() -> String {
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&parse_admin_db_url(&admin_url()))
        .await
        .expect("admin connect (is `make compose.up` running?)");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_secs();
    {
        let mut conn = admin.acquire().await.expect("admin acquire");
        drop_stale_dbs(&mut conn, now).await;
    }
    let name = format!("t_{now}_{}", Uuid::new_v4().simple());
    admin
        .execute(AssertSqlSafe(format!(r#"CREATE DATABASE "{name}""#)))
        .await
        .expect("create database");
    drop(admin);
    // Replace the database name in the admin URL with the new one.
    let base = admin_url();
    match base.rfind('/') {
        Some(i) => format!("{}/{name}", &base[..i]),
        None => format!("{base}/{name}"),
    }
}

/// Key for the session advisory lock that lets one sweeper run at a time.
const SWEEP_LOCK: i64 = 0x6b6e_6f74_7377_6570; // "knotswep"

/// Drop `t_<secs>_<uuid>` databases created before `now - STALE_AFTER`,
/// and every `t_<uuid>` one (the name scheme before the timestamp).
///
/// Sweepers take turns under an advisory lock, so parallel tests do not
/// all walk the same backlog; whoever comes next finds it gone. No
/// `FORCE`: a database someone is still connected to (an old-scheme
/// branch tested alongside) fails to drop and only warns. Best effort
/// throughout, a failed sweep never fails a test.
async fn drop_stale_dbs(conn: &mut PgConnection, now: u64) {
    if let Err(e) = sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(SWEEP_LOCK)
        .execute(&mut *conn)
        .await
    {
        eprintln!("knot-test-support: taking the sweep lock failed: {e}");
        return;
    }
    let cutoff = now.saturating_sub(STALE_AFTER.as_secs()) as i64;
    let stale: Result<Vec<String>, _> = sqlx::query_scalar(
        // CASE, not OR: SQL does not promise to short-circuit, and the
        // cast must only see names that matched the timestamp pattern.
        r"SELECT datname FROM pg_database
          WHERE CASE
            WHEN datname ~ '^t_[0-9]{1,18}_[0-9a-f]{32}$'
              THEN split_part(datname, '_', 2)::bigint < $1
            ELSE datname ~ '^t_[0-9a-f]{32}$'
          END",
    )
    .bind(cutoff)
    .fetch_all(&mut *conn)
    .await;
    match stale {
        Ok(names) => {
            for name in names {
                let sql = format!(r#"DROP DATABASE IF EXISTS "{name}""#);
                if let Err(e) = conn.execute(AssertSqlSafe(sql)).await {
                    eprintln!("knot-test-support: dropping stale test database {name} failed: {e}");
                }
            }
        }
        Err(e) => eprintln!("knot-test-support: listing stale test databases failed: {e}"),
    }
    if let Err(e) = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(SWEEP_LOCK)
        .execute(&mut *conn)
        .await
    {
        eprintln!("knot-test-support: releasing the sweep lock failed: {e}");
    }
}

/// Create a fresh database on the dev Postgres, run all workspace
/// migrations against it, and return both the URL and a connected pool.
pub async fn fresh_db() -> TestDb {
    let url = fresh_db_url().await;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .expect("pool connect");
    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("migrate");
    TestDb { url, pool }
}
