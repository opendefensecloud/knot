//! Leftover `t_*` test databases must not pile up on the dev Postgres.
//!
//! With 12k leftovers the autovacuum launcher kept the idle container at
//! ~45 % CPU, so creating a test database also sweeps out the ones a
//! previous run left behind: anything older than an hour goes, anything
//! younger may belong to a run still in progress and stays, and so does
//! anything not named the way the helper names its databases.

use std::time::{SystemTime, UNIX_EPOCH};

use knot_test_support::{admin_url, fresh_db_url};
use sqlx::{AssertSqlSafe, Executor, PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

async fn admin() -> PgPool {
    let url = admin_url();
    let base = &url[..url.rfind('/').expect("db name in admin url")];
    PgPoolOptions::new()
        .max_connections(1)
        .connect(&format!("{base}/postgres"))
        .await
        .expect("admin connect (is `make compose.up` running?)")
}

async fn create(pool: &PgPool, name: &str) {
    pool.execute(AssertSqlSafe(format!(r#"CREATE DATABASE "{name}""#)))
        .await
        .expect("create database");
}

async fn exists(pool: &PgPool, name: &str) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("query pg_database")
}

#[tokio::test]
async fn creating_a_test_db_drops_leftovers_older_than_an_hour_and_keeps_recent_ones() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_secs();
    let stale = format!("t_{}_{}", now - 2 * 3600, Uuid::new_v4().simple());
    let recent = format!("t_{}_{}", now - 60, Uuid::new_v4().simple());
    // Name scheme before the timestamp was added: no way to tell its age,
    // and every one of them predates this change.
    let legacy = format!("t_{}", Uuid::new_v4().simple());
    // Old, but not a name the helper makes: not ours to drop.
    let foreign = format!("t_{}_keep", now - 2 * 3600);

    let pool = admin().await;
    for name in [&stale, &recent, &legacy, &foreign] {
        create(&pool, name).await;
    }

    let _ = fresh_db_url().await;

    assert!(
        !exists(&pool, &stale).await,
        "stale {stale} should be dropped"
    );
    assert!(
        !exists(&pool, &legacy).await,
        "legacy {legacy} should be dropped"
    );
    assert!(exists(&pool, &recent).await, "recent {recent} must stay");
    assert!(exists(&pool, &foreign).await, "foreign {foreign} must stay");

    for name in [&recent, &foreign] {
        pool.execute(AssertSqlSafe(format!(r#"DROP DATABASE "{name}""#)))
            .await
            .expect("drop leftover");
    }
}
