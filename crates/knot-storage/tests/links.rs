//! Integration tests for `PgLinkStore`. Uses `knot_test_support::fresh_db`
//! against the dev compose Postgres — never spawns a new container.

use std::time::Duration;

use knot_storage::{
    DocStore, IndexKind, IndexSeq, IndexWrite, LinkStore, PgDocStore, PgLinkStore, PgUserStore,
    PgWorkspaceStore, UserStore, WorkspaceRole, WorkspaceStore, sort_key_between,
};
use knot_test_support::locks::wait_for_lock_waits;
use sqlx::PgPool;
use uuid::Uuid;

/// The guard seq of a write, from the `doc_updates.seq` its refresh rendered.
fn seq(update_seq: i64) -> IndexSeq {
    IndexSeq::from_update_seq(update_seq)
}

struct Fixture {
    pool: PgPool,
    store: PgLinkStore,
    docs: PgDocStore,
    workspace_id: Uuid,
    user_id: Uuid,
    /// The last sort key handed out, so each sibling gets a distinct one.
    last_sort_key: Option<String>,
}

impl Fixture {
    async fn new() -> Self {
        let pool = knot_test_support::fresh_db().await.pool;
        let workspaces = PgWorkspaceStore::new(pool.clone());
        let workspace = workspaces.create("default", "W").await.unwrap();
        let user = PgUserStore::new(pool.clone())
            .create_local("a@x.test", "A", "$h$")
            .await
            .unwrap();
        workspaces
            .add_member(workspace.id, user.id, WorkspaceRole::Owner)
            .await
            .unwrap();
        Self {
            store: PgLinkStore::new(pool.clone()),
            docs: PgDocStore::new(pool.clone()),
            pool,
            workspace_id: workspace.id,
            user_id: user.id,
            last_sort_key: None,
        }
    }

    async fn page(&mut self, title: &str) -> Uuid {
        let sort_key = sort_key_between(self.last_sort_key.as_deref(), None);
        let doc = self
            .docs
            .create(self.workspace_id, None, title, &sort_key, self.user_id)
            .await
            .unwrap();
        self.last_sort_key = Some(sort_key);
        doc.id
    }

    async fn links(&self) -> Vec<(Uuid, Uuid)> {
        self.store
            .list_for_workspace(self.workspace_id, &[])
            .await
            .unwrap()
    }

    /// The seq `doc`'s guard row holds for `index`, if the row exists and
    /// that index was written under the guard.
    async fn index_seq(&self, doc: Uuid, index: IndexKind) -> Option<i64> {
        sqlx::query_scalar::<_, Option<i64>>(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM doc_index_seqs WHERE doc_id = $1",
            index.column()
        )))
        .bind(doc)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
        .flatten()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_sets_and_replaces_the_set() {
    let mut fx = Fixture::new().await;
    let (a, b, c) = (fx.page("A").await, fx.page("B").await, fx.page("C").await);
    fx.store
        .replace_for_doc(fx.workspace_id, a, &[b, c], seq(0))
        .await
        .unwrap();
    let mut both = fx.links().await;
    both.sort();
    let mut expected = vec![(a, b), (a, c)];
    expected.sort();
    assert_eq!(both, expected);

    fx.store
        .replace_for_doc(fx.workspace_id, a, &[c], seq(0))
        .await
        .unwrap();
    assert_eq!(fx.links().await, vec![(a, c)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_drops_self_unknown_and_other_workspace_targets() {
    let mut fx = Fixture::new().await;
    let (a, b) = (fx.page("A").await, fx.page("B").await);
    let other_workspace = PgWorkspaceStore::new(fx.pool.clone())
        .create("other", "Other")
        .await
        .unwrap();
    let foreign = fx
        .docs
        .create(
            other_workspace.id,
            None,
            "D",
            &sort_key_between(None, None),
            fx.user_id,
        )
        .await
        .unwrap();
    fx.store
        .replace_for_doc(
            fx.workspace_id,
            a,
            &[a, Uuid::new_v4(), foreign.id, b, b],
            seq(0),
        )
        .await
        .unwrap();
    assert_eq!(fx.links().await, vec![(a, b)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn list_skips_archived_templates_and_hidden() {
    let mut fx = Fixture::new().await;
    let (a, b, c, d) = (
        fx.page("A").await,
        fx.page("B").await,
        fx.page("C").await,
        fx.page("D").await,
    );
    fx.store
        .replace_for_doc(fx.workspace_id, a, &[b, c, d], seq(0))
        .await
        .unwrap();
    fx.docs
        .archive(fx.workspace_id, b, fx.user_id)
        .await
        .unwrap();
    fx.docs
        .set_template(fx.workspace_id, c, fx.user_id, true)
        .await
        .unwrap();
    let listed = fx
        .store
        .list_for_workspace(fx.workspace_id, &[d])
        .await
        .unwrap();
    assert!(listed.is_empty(), "got {listed:?}");

    fx.docs
        .restore(fx.workspace_id, b, fx.user_id)
        .await
        .unwrap();
    let listed = fx
        .store
        .list_for_workspace(fx.workspace_id, &[d])
        .await
        .unwrap();
    assert_eq!(listed, vec![(a, b)]);
}

/// The same filters at the source end: an archived page (B→A) and a
/// template (T→A) linking a live page are left out, and so is a hidden
/// source (H→A).
#[tokio::test(flavor = "multi_thread")]
async fn list_skips_archived_templates_and_hidden_sources() {
    let mut fx = Fixture::new().await;
    let (a, b, t, h) = (
        fx.page("A").await,
        fx.page("B").await,
        fx.page("T").await,
        fx.page("H").await,
    );
    for source in [b, t, h] {
        fx.store
            .replace_for_doc(fx.workspace_id, source, &[a], seq(0))
            .await
            .unwrap();
    }
    fx.docs
        .archive(fx.workspace_id, b, fx.user_id)
        .await
        .unwrap();
    fx.docs
        .set_template(fx.workspace_id, t, fx.user_id, true)
        .await
        .unwrap();
    let listed = fx
        .store
        .list_for_workspace(fx.workspace_id, &[h])
        .await
        .unwrap();
    assert!(listed.is_empty(), "got {listed:?}");

    fx.docs
        .restore(fx.workspace_id, b, fx.user_id)
        .await
        .unwrap();
    let listed = fx
        .store
        .list_for_workspace(fx.workspace_id, &[h])
        .await
        .unwrap();
    assert_eq!(listed, vec![(b, a)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn purge_cascades_both_ends() {
    let mut fx = Fixture::new().await;
    let (a, b, c) = (fx.page("A").await, fx.page("B").await, fx.page("C").await);
    fx.store
        .replace_for_doc(fx.workspace_id, a, &[b], seq(0))
        .await
        .unwrap();
    fx.store
        .replace_for_doc(fx.workspace_id, b, &[c], seq(0))
        .await
        .unwrap();
    fx.docs
        .archive(fx.workspace_id, b, fx.user_id)
        .await
        .unwrap();
    fx.docs.begin_purge(fx.workspace_id, b).await.unwrap();
    fx.docs.purge(fx.workspace_id, b, None).await.unwrap();
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM doc_links WHERE source_doc_id = $1 OR target_doc_id = $1",
    )
    .bind(b)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_replace_does_not_conflict() {
    let mut fx = Fixture::new().await;
    let (a, b) = (fx.page("A").await, fx.page("B").await);
    let targets = [b];
    let (first, second) = tokio::join!(
        fx.store
            .replace_for_doc(fx.workspace_id, a, &targets, seq(0)),
        fx.store
            .replace_for_doc(fx.workspace_id, a, &targets, seq(0)),
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(fx.links().await, vec![(a, b)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_link_write_after_a_newer_one_is_skipped() {
    let mut fx = Fixture::new().await;
    let (a, b, c) = (fx.page("A").await, fx.page("B").await, fx.page("C").await);
    let newer = fx
        .store
        .replace_for_doc(fx.workspace_id, a, &[b], seq(6))
        .await
        .unwrap();
    assert_eq!(newer, IndexWrite::Written);
    let older = fx
        .store
        .replace_for_doc(fx.workspace_id, a, &[c], seq(5))
        .await
        .unwrap();
    assert_eq!(older, IndexWrite::Skipped);
    assert_eq!(fx.links().await, vec![(a, b)]);
    assert_eq!(fx.index_seq(a, IndexKind::Links).await, Some(6));
}

/// A re-render at the same seq (a renderer upgrade) rewrites the links.
#[tokio::test(flavor = "multi_thread")]
async fn an_equal_seq_link_write_applies() {
    let mut fx = Fixture::new().await;
    let (a, b, c) = (fx.page("A").await, fx.page("B").await, fx.page("C").await);
    let first = fx
        .store
        .replace_for_doc(fx.workspace_id, a, &[b], seq(6))
        .await
        .unwrap();
    assert_eq!(first, IndexWrite::Written);
    let again = fx
        .store
        .replace_for_doc(fx.workspace_id, a, &[c], seq(6))
        .await
        .unwrap();
    assert_eq!(again, IndexWrite::Written);
    assert_eq!(fx.links().await, vec![(a, c)]);
}

/// Two writes of A that overlap run one after the other on A's guard row,
/// so the table holds exactly the newer set, never the union of both.
#[tokio::test(flavor = "multi_thread")]
async fn overlapping_link_writes_leave_exactly_the_newer_set() {
    let mut fx = Fixture::new().await;
    let (a, b, c) = (fx.page("A").await, fx.page("B").await, fx.page("C").await);
    fx.store
        .replace_for_doc(fx.workspace_id, a, &[], seq(1))
        .await
        .unwrap();

    let mut holder = fx.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM doc_index_seqs WHERE doc_id = $1 FOR UPDATE")
        .bind(a)
        .execute(&mut *holder)
        .await
        .unwrap();

    let newer_store = PgLinkStore::new(fx.pool.clone());
    let workspace_id = fx.workspace_id;
    let newer = tokio::spawn(async move {
        newer_store
            .replace_for_doc(workspace_id, a, &[c], seq(6))
            .await
    });
    wait_for_lock_waits(&fx.pool, 1).await;
    let older_store = PgLinkStore::new(fx.pool.clone());
    let older = tokio::spawn(async move {
        older_store
            .replace_for_doc(workspace_id, a, &[b], seq(5))
            .await
    });
    wait_for_lock_waits(&fx.pool, 2).await;
    holder.rollback().await.unwrap();

    let newer = tokio::time::timeout(Duration::from_secs(10), newer)
        .await
        .expect("the newer write hung")
        .unwrap()
        .unwrap();
    let older = tokio::time::timeout(Duration::from_secs(10), older)
        .await
        .expect("the older write hung")
        .unwrap()
        .unwrap();
    assert_eq!(newer, IndexWrite::Written);
    // Which waiter gets the row first is up to Postgres: the older write is
    // skipped when it comes second, and overwritten when it comes first.
    assert!(
        matches!(older, IndexWrite::Written | IndexWrite::Skipped),
        "got {older:?}"
    );
    assert_eq!(fx.links().await, vec![(a, c)]);
    assert_eq!(fx.index_seq(a, IndexKind::Links).await, Some(6));
}

/// An index write takes A's page row before its guard row, as a purge
/// takes the page row first too. So a purge of A that starts while the
/// write waits on the guard row waits for the write, instead of the two
/// deadlocking (40P01).
#[tokio::test(flavor = "multi_thread")]
async fn a_purge_waits_for_an_index_write_instead_of_deadlocking() {
    let mut fx = Fixture::new().await;
    let (a, b) = (fx.page("A").await, fx.page("B").await);
    fx.store
        .replace_for_doc(fx.workspace_id, a, &[b], seq(1))
        .await
        .unwrap();

    let mut holder = fx.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM doc_index_seqs WHERE doc_id = $1 FOR UPDATE")
        .bind(a)
        .execute(&mut *holder)
        .await
        .unwrap();

    let writer_store = PgLinkStore::new(fx.pool.clone());
    let workspace_id = fx.workspace_id;
    let write = tokio::spawn(async move {
        writer_store
            .replace_for_doc(workspace_id, a, &[b], seq(2))
            .await
    });
    // The write now holds A's page row and waits on the guard row.
    wait_for_lock_waits(&fx.pool, 1).await;
    // A raw delete, not `purge`: its `retry_on_deadlock` would hide a 40P01.
    let purge_pool = fx.pool.clone();
    let purge = tokio::spawn(async move {
        sqlx::query("DELETE FROM documents WHERE id = $1")
            .bind(a)
            .execute(&purge_pool)
            .await
    });
    wait_for_lock_waits(&fx.pool, 2).await;
    holder.rollback().await.unwrap();

    let written = tokio::time::timeout(Duration::from_secs(10), write)
        .await
        .expect("the index write hung")
        .unwrap()
        .expect("the index write failed");
    tokio::time::timeout(Duration::from_secs(10), purge)
        .await
        .expect("the purge hung")
        .unwrap()
        .expect("the purge failed");
    assert_eq!(written, IndexWrite::Written);
    let links_left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM doc_links WHERE source_doc_id = $1")
            .bind(a)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!(links_left, 0);
    assert_eq!(fx.index_seq(a, IndexKind::Links).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_write_for_a_deleted_page_reports_it_gone() {
    let mut fx = Fixture::new().await;
    let (a, b) = (fx.page("A").await, fx.page("B").await);
    sqlx::query("DELETE FROM documents WHERE id = $1")
        .bind(a)
        .execute(&fx.pool)
        .await
        .unwrap();
    let outcome = fx
        .store
        .replace_for_doc(fx.workspace_id, a, &[b], seq(1))
        .await
        .unwrap();
    assert_eq!(outcome, IndexWrite::PageGone);
    let links_left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM doc_links WHERE source_doc_id = $1")
            .bind(a)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!(links_left, 0);
    assert_eq!(fx.index_seq(a, IndexKind::Links).await, None);
}

/// `replace_for_doc` runs inside the reindex worker, which can be dropped
/// mid-flight; a raw `pool.begin()` can then strand an open transaction on
/// a pooled connection (see `knot_storage::begin`). Pin the safe helper.
#[test]
fn links_store_begins_through_the_helper() {
    let src = include_str!("../src/links.rs");
    assert!(
        !src.contains(".begin()"),
        "links.rs must use crate::begin, not pool.begin()"
    );
    assert!(src.contains("crate::begin(&self.pool)"));
}
