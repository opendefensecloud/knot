use std::collections::HashSet;
use std::sync::Arc;

use knot_storage::{
    DocStore, PgDocStore, PgShortLinkStore, PgUserStore, PgWorkspaceStore, ShortLinkStore,
    UserStore, WorkspaceRole, WorkspaceStore, sort_key_between,
};
use uuid::Uuid;

struct Fixture {
    links: PgShortLinkStore,
    docs: PgDocStore,
    pool: sqlx::PgPool,
    ws: Uuid,
    user: Uuid,
    doc: Uuid,
}

async fn setup() -> Fixture {
    let pool = knot_test_support::fresh_db().await.pool;
    let ws = PgWorkspaceStore::new(pool.clone())
        .create("default", "W")
        .await
        .unwrap();
    let u = PgUserStore::new(pool.clone())
        .create_local("a@x.test", "A", "$h$")
        .await
        .unwrap();
    PgWorkspaceStore::new(pool.clone())
        .add_member(ws.id, u.id, WorkspaceRole::Owner)
        .await
        .unwrap();
    let docs = PgDocStore::new(pool.clone());
    let doc = docs
        .create(ws.id, None, "Doc", &sort_key_between(None, None), u.id)
        .await
        .unwrap();
    Fixture {
        links: PgShortLinkStore::new(pool.clone()),
        docs,
        pool,
        ws: ws.id,
        user: u.id,
        doc: doc.id,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn get_or_create_is_idempotent() {
    let f = setup().await;
    let a = f.links.get_or_create(f.doc, f.user).await.unwrap();
    let b = f.links.get_or_create(f.doc, f.user).await.unwrap();
    assert_eq!(a.code, b.code);
    assert_eq!(a.doc_id, f.doc);
    assert_eq!(
        f.links.find_for_doc(f.doc).await.unwrap().unwrap().code,
        a.code
    );
    assert_eq!(
        f.links.resolve(&a.code).await.unwrap().unwrap().doc_id,
        f.doc
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_get_or_create_returns_one_code() {
    let f = setup().await;
    let links = Arc::new(PgShortLinkStore::new(f.pool.clone()));
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let links = links.clone();
            let (doc, user) = (f.doc, f.user);
            tokio::spawn(async move { links.get_or_create(doc, user).await.unwrap().code })
        })
        .collect();
    let mut codes = HashSet::new();
    for t in tasks {
        codes.insert(t.await.unwrap());
    }
    assert_eq!(codes.len(), 1, "{codes:?}");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_short_links WHERE doc_id = $1")
        .bind(f.doc)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn code_survives_rename_and_move() {
    let f = setup().await;
    let code = f.links.get_or_create(f.doc, f.user).await.unwrap().code;
    f.docs
        .rename(f.ws, f.doc, f.user, "Renamed", None)
        .await
        .unwrap();
    let parent = f
        .docs
        .create(f.ws, None, "Parent", "z", f.user)
        .await
        .unwrap();
    f.docs
        .move_to(
            f.ws,
            f.doc,
            f.user,
            Some(parent.id),
            &sort_key_between(None, None),
        )
        .await
        .unwrap();
    assert_eq!(f.links.resolve(&code).await.unwrap().unwrap().doc_id, f.doc);
}

#[tokio::test(flavor = "multi_thread")]
async fn purge_removes_code() {
    let f = setup().await;
    let code = f.links.get_or_create(f.doc, f.user).await.unwrap().code;
    f.docs.archive(f.ws, f.doc, f.user).await.unwrap();
    f.docs.purge(f.ws, f.doc, Some(f.user)).await.unwrap();
    assert!(f.links.resolve(&code).await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_code_resolves_none() {
    let f = setup().await;
    assert!(f.links.resolve("Zz9Zz9Z").await.unwrap().is_none());
    assert!(f.links.find_for_doc(f.doc).await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn resolve_many_returns_the_known_codes() {
    let f = setup().await;
    let second_doc = f
        .docs
        .create(f.ws, None, "Second", "z", f.user)
        .await
        .unwrap()
        .id;
    let first_code = f.links.get_or_create(f.doc, f.user).await.unwrap().code;
    let second_code = f
        .links
        .get_or_create(second_doc, f.user)
        .await
        .unwrap()
        .code;

    let mut found = f
        .links
        .resolve_many(&[
            first_code.clone(),
            "zzzzzz2".to_string(),
            second_code.clone(),
            first_code.clone(),
        ])
        .await
        .unwrap();
    found.sort_by(|a, b| a.code.cmp(&b.code));

    let mut expected = vec![(first_code, f.doc), (second_code, second_doc)];
    expected.sort();
    let actual: Vec<(String, Uuid)> = found.into_iter().map(|l| (l.code, l.doc_id)).collect();
    assert_eq!(actual, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn resolve_many_matches_codes_exactly() {
    let f = setup().await;
    sqlx::query(
        "INSERT INTO doc_short_links (code, doc_id, created_by) VALUES ('aB3cdE2', $1, $2)",
    )
    .bind(f.doc)
    .bind(f.user)
    .execute(&f.pool)
    .await
    .unwrap();

    let flipped = f
        .links
        .resolve_many(&["AB3CDE2".to_string(), "ab3cde2".to_string()])
        .await
        .unwrap();
    assert!(flipped.is_empty(), "{flipped:?}");

    let exact = f
        .links
        .resolve_many(&["aB3cdE2".to_string()])
        .await
        .unwrap();
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].doc_id, f.doc);
}

/// No codes means no query: the answer comes back even with the pool
/// closed. A refresh of a page without short links never touches the
/// database for them.
#[tokio::test(flavor = "multi_thread")]
async fn resolve_many_of_nothing_is_empty() {
    let f = setup().await;
    f.pool.close().await;
    assert!(
        f.links
            .resolve_many(&["aB3cdE2".to_string()])
            .await
            .is_err(),
        "the closed pool still answered a query"
    );
    assert!(f.links.resolve_many(&[]).await.unwrap().is_empty());
}
