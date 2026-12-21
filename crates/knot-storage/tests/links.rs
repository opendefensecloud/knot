//! Integration tests for `PgLinkStore`. Uses `knot_test_support::fresh_db`
//! against the dev compose Postgres — never spawns a new container.

use knot_storage::{
    DocStore, LinkStore, PgDocStore, PgLinkStore, PgUserStore, PgWorkspaceStore, UserStore,
    WorkspaceRole, WorkspaceStore, sort_key_between,
};
use sqlx::PgPool;
use uuid::Uuid;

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
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_sets_and_replaces_the_set() {
    let mut fx = Fixture::new().await;
    let (a, b, c) = (fx.page("A").await, fx.page("B").await, fx.page("C").await);
    fx.store
        .replace_for_doc(fx.workspace_id, a, &[b, c])
        .await
        .unwrap();
    let mut both = fx.links().await;
    both.sort();
    let mut expected = vec![(a, b), (a, c)];
    expected.sort();
    assert_eq!(both, expected);

    fx.store
        .replace_for_doc(fx.workspace_id, a, &[c])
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
        .replace_for_doc(fx.workspace_id, a, &[a, Uuid::new_v4(), foreign.id, b, b])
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
        .replace_for_doc(fx.workspace_id, a, &[b, c, d])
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
            .replace_for_doc(fx.workspace_id, source, &[a])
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
        .replace_for_doc(fx.workspace_id, a, &[b])
        .await
        .unwrap();
    fx.store
        .replace_for_doc(fx.workspace_id, b, &[c])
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
        fx.store.replace_for_doc(fx.workspace_id, a, &targets),
        fx.store.replace_for_doc(fx.workspace_id, a, &targets),
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(fx.links().await, vec![(a, b)]);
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
