//! `GET /api/graph`: the links between pages the caller can read. Links are
//! seeded the way they arise, by importing Markdown into a page. HTTP-level,
//! against a fresh database per test.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use knot_auth::{Hasher, Throttle};
use knot_crdt::{Rooms, SnapshotPolicy, YrsEngine};
use knot_server::{AppState, router_with_state};
use knot_storage::{PgSnapshotStore, PgUpdatesStore, SnapshotStore, UpdatesStore, WorkspaceRole};
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "hunter22hunter22";

/// A logged-in user: cookie header and CSRF token.
#[derive(Clone)]
struct Session {
    cookie: String,
    csrf: String,
}

struct World {
    app: axum::Router,
    owner: Session,
}

async fn world() -> World {
    let db = knot_test_support::fresh_db().await;
    let mut state = AppState::with_pool(db.pool.clone());
    state.hasher = Arc::new(Hasher::fast_for_tests());
    state.throttle = Arc::new(Throttle::new());
    state.session_key = b"test-key-32-bytes-aaaaaaaaaaaaaa".to_vec();
    let workspace = state
        .workspaces
        .as_ref()
        .unwrap()
        .create("default", "W")
        .await
        .unwrap();
    let hash = state.hasher.hash(PASSWORD).unwrap();
    let owner = state
        .users
        .as_ref()
        .unwrap()
        .create_local("alice@graph.test", "Alice", &hash)
        .await
        .unwrap();
    state
        .workspaces
        .as_ref()
        .unwrap()
        .add_member(workspace.id, owner.id, WorkspaceRole::Owner)
        .await
        .unwrap();
    wire_rooms(&mut state, &db.url).await;
    let app = router_with_state(state);
    let owner = login(&app, "alice@graph.test").await;
    World { app, owner }
}

/// A real Rooms registry, so `POST /api/docs/{id}/markdown` can acquire a room.
async fn wire_rooms(state: &mut AppState, db_url: &str) {
    let pool = state.pool.as_ref().unwrap().clone();
    let bus = Arc::new(knot_crdt::PgBus::connect(db_url).await.unwrap());
    let updates: Arc<dyn UpdatesStore> = Arc::new(PgUpdatesStore::new(pool.clone()));
    let snaps: Arc<dyn SnapshotStore> = Arc::new(PgSnapshotStore::new(pool));
    let policy = SnapshotPolicy {
        every_n: 1000,
        idle: Duration::from_secs(3600),
    };
    let rooms = Arc::new(Rooms::new(
        Arc::new(YrsEngine),
        bus.clone(),
        updates,
        snaps,
        policy,
        Duration::from_secs(3600),
    ));
    state.bus = Some(bus);
    state.rooms_v2 = Some(rooms);
}

async fn login(app: &axum::Router, email: &str) -> Session {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"email": email, "password": PASSWORD}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT, "login {email}");
    let cookies: Vec<String> = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
        .collect();
    let sid = cookies.iter().find(|c| c.starts_with("sid=")).unwrap();
    let csrf = cookies.iter().find(|c| c.starts_with("csrf=")).unwrap();
    Session {
        cookie: format!("{sid}; {csrf}"),
        csrf: csrf.trim_start_matches("csrf=").to_string(),
    }
}

async fn finish(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

impl World {
    async fn member(&self, email: &str, name: &str, role: &str) -> Session {
        let (status, _) = self
            .send(
                &self.owner,
                "POST",
                "/api/workspace/members",
                Some(json!({"email": email, "role": role, "password": PASSWORD, "display_name": name})),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "invite {email}");
        login(&self.app, email).await
    }

    async fn send(
        &self,
        who: &Session,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("cookie", &who.cookie)
                    .header("x-csrf-token", &who.csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
                    .unwrap(),
            )
            .await
            .unwrap();
        finish(response).await
    }

    async fn bearer(&self, key: &str, uri: &str) -> (StatusCode, Value) {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("authorization", format!("Bearer {key}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        finish(response).await
    }

    async fn create_doc(&self, who: &Session, title: &str, parent: Option<&str>) -> String {
        let (status, body) = self
            .send(
                who,
                "POST",
                "/api/docs",
                Some(json!({"title": title, "parent_id": parent})),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "create {title}: {body}");
        body["id"].as_str().unwrap().to_string()
    }

    /// Replace `doc`'s content with `markdown`, which refreshes its links.
    async fn write_markdown(&self, who: &Session, doc: &str, markdown: String) {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/docs/{doc}/markdown?mode=replace"))
                    .header("cookie", &who.cookie)
                    .header("x-csrf-token", &who.csrf)
                    .header("content-type", "text/markdown")
                    .body(Body::from(markdown))
                    .unwrap(),
            )
            .await
            .unwrap();
        let (status, body) = finish(response).await;
        assert!(status.is_success(), "import into {doc}: {status} {body}");
    }

    /// `source` links to every page in `targets`.
    async fn link(&self, who: &Session, source: &str, targets: &[&str]) {
        let markdown = targets
            .iter()
            .map(|target| format!("[page](knot://doc/{target})"))
            .collect::<Vec<_>>()
            .join("\n\n");
        self.write_markdown(who, source, markdown).await;
    }

    async fn restrict(&self, who: &Session, doc: &str) {
        let (status, body) = self
            .send(
                who,
                "PUT",
                &format!("/api/docs/{doc}/restricted"),
                Some(json!({"restricted": true})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "restrict {doc}: {body}");
    }

    /// `doc`'s short link, created on first use: its full URL.
    async fn short_link(&self, who: &Session, doc: &str) -> String {
        let (status, body) = self
            .send(who, "POST", &format!("/api/docs/{doc}/short-link"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "short link of {doc}: {body}");
        body["url"].as_str().unwrap().to_string()
    }

    async fn graph(&self, who: &Session) -> BTreeSet<(String, String)> {
        let (status, body) = self.send(who, "GET", "/api/graph", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        pairs(&body)
    }
}

fn pairs(body: &Value) -> BTreeSet<(String, String)> {
    body["links"]
        .as_array()
        .unwrap_or_else(|| panic!("no links array: {body}"))
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap().to_string(),
                pair[1].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn pair(source: &str, target: &str) -> (String, String) {
    (source.to_string(), target.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn graph_lists_links_between_readable_pages() {
    let world = world().await;
    let a = world.create_doc(&world.owner, "A", None).await;
    let b = world.create_doc(&world.owner, "B", None).await;
    let c = world.create_doc(&world.owner, "C", None).await;
    world.link(&world.owner, &a, &[&b]).await;
    world.link(&world.owner, &b, &[&c]).await;

    let got = world.graph(&world.owner).await;

    assert_eq!(got, BTreeSet::from([pair(&a, &b), pair(&b, &c)]));
}

#[tokio::test(flavor = "multi_thread")]
async fn viewer_gets_the_graph() {
    let world = world().await;
    let viewer = world.member("bob@graph.test", "Bob", "viewer").await;
    let a = world.create_doc(&world.owner, "A", None).await;
    let b = world.create_doc(&world.owner, "B", None).await;
    let c = world.create_doc(&world.owner, "C", None).await;
    world.link(&world.owner, &a, &[&b]).await;
    world.link(&world.owner, &b, &[&c]).await;

    let got = world.graph(&viewer).await;

    assert_eq!(got, BTreeSet::from([pair(&a, &b), pair(&b, &c)]));
}

#[tokio::test(flavor = "multi_thread")]
async fn restricted_page_never_appears_at_either_end() {
    let world = world().await;
    let bob = world.member("bob@graph.test", "Bob", "viewer").await;
    let a = world.create_doc(&world.owner, "A", None).await;
    let r = world.create_doc(&world.owner, "R", None).await;
    world.link(&world.owner, &a, &[&r]).await;
    world.link(&world.owner, &r, &[&a]).await;
    world.restrict(&world.owner, &r).await;

    let (status, body) = world.send(&bob, "GET", "/api/graph", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"links": []}));
    // The owner can read both ends, so the pairs are there for them.
    assert_eq!(
        world.graph(&world.owner).await,
        BTreeSet::from([pair(&a, &r), pair(&r, &a)])
    );
}

/// bob's cached visibility predates S; the pass over the listed pages must
/// still catch it.
#[tokio::test(flavor = "multi_thread")]
async fn page_created_after_the_snapshot_is_checked_again() {
    let world = world().await;
    let bob = world.member("bob@graph.test", "Bob", "viewer").await;
    let r = world.create_doc(&world.owner, "R", None).await;
    let p = world.create_doc(&world.owner, "P", None).await;
    world.restrict(&world.owner, &r).await;
    assert!(world.graph(&bob).await.is_empty());

    let s = world.create_doc(&world.owner, "S", Some(&r)).await;
    world.link(&world.owner, &p, &[&s]).await;

    let (status, body) = world.send(&bob, "GET", "/api/graph", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(&s), "S leaked to bob: {body}");
    assert_eq!(body, json!({"links": []}));
}

/// As above with the new restricted page at the source end (S→P): pass 2
/// must check both ends, not only the target.
#[tokio::test(flavor = "multi_thread")]
async fn page_created_after_the_snapshot_is_checked_again_at_the_source_end() {
    let world = world().await;
    let bob = world.member("bob@graph.test", "Bob", "viewer").await;
    let r = world.create_doc(&world.owner, "R", None).await;
    let p = world.create_doc(&world.owner, "P", None).await;
    world.restrict(&world.owner, &r).await;
    assert!(world.graph(&bob).await.is_empty());

    let s = world.create_doc(&world.owner, "S", Some(&r)).await;
    world.link(&world.owner, &s, &[&p]).await;

    let (status, body) = world.send(&bob, "GET", "/api/graph", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(&s), "S leaked to bob: {body}");
    assert_eq!(body, json!({"links": []}));
}

/// Archived and template pages at the source end (B→A, T→A) are left out
/// too, and an archived source comes back when it is restored.
#[tokio::test(flavor = "multi_thread")]
async fn archived_and_template_sources_are_left_out() {
    let world = world().await;
    let a = world.create_doc(&world.owner, "A", None).await;
    let b = world.create_doc(&world.owner, "B", None).await;
    let t = world.create_doc(&world.owner, "T", None).await;
    world.link(&world.owner, &b, &[&a]).await;
    world.link(&world.owner, &t, &[&a]).await;
    assert_eq!(
        world.graph(&world.owner).await,
        BTreeSet::from([pair(&b, &a), pair(&t, &a)])
    );
    let (status, body) = world
        .send(
            &world.owner,
            "POST",
            &format!("/api/docs/{t}/template"),
            Some(json!({"is_template": true})),
        )
        .await;
    assert!(status.is_success(), "template: {status} {body}");
    let (status, body) = world
        .send(&world.owner, "DELETE", &format!("/api/docs/{b}"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "archive: {body}");

    let (status, body) = world.send(&world.owner, "GET", "/api/graph", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"links": []}));
}

#[tokio::test(flavor = "multi_thread")]
async fn archived_and_template_pages_are_left_out() {
    let world = world().await;
    let a = world.create_doc(&world.owner, "A", None).await;
    let b = world.create_doc(&world.owner, "B", None).await;
    let t = world.create_doc(&world.owner, "T", None).await;
    world.link(&world.owner, &a, &[&b, &t]).await;
    let (status, body) = world
        .send(
            &world.owner,
            "POST",
            &format!("/api/docs/{t}/template"),
            Some(json!({"is_template": true})),
        )
        .await;
    assert!(status.is_success(), "template: {status} {body}");
    let (status, body) = world
        .send(&world.owner, "DELETE", &format!("/api/docs/{b}"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "archive: {body}");

    let (status, body) = world.send(&world.owner, "GET", "/api/graph", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"links": []}));
}

#[tokio::test(flavor = "multi_thread")]
async fn subtree_key_sees_only_its_subtree() {
    let world = world().await;
    let top = world.create_doc(&world.owner, "Top", None).await;
    let x = world.create_doc(&world.owner, "X", Some(&top)).await;
    let x1 = world.create_doc(&world.owner, "X1", Some(&x)).await;
    let a = world.create_doc(&world.owner, "A", Some(&top)).await;
    world.link(&world.owner, &x, &[&x1]).await;
    world.link(&world.owner, &a, &[&x1]).await;
    let (status, body) = world
        .send(
            &world.owner,
            "POST",
            "/api/auth/api-keys",
            Some(json!({"name": "subtree", "scopes": ["read"], "root_doc_id": x})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let key = body["key"].as_str().unwrap();

    let (status, body) = world.bearer(key, "/api/graph").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(pairs(&body), BTreeSet::from([pair(&x, &x1)]));
}

/// Links to this instance's pages written as web addresses count: a
/// `/doc/<uuid>` address on any host or none, and a short link on the
/// instance's own origin. A short code on another origin and a share URL
/// don't.
#[tokio::test(flavor = "multi_thread")]
async fn page_addresses_and_short_links_count_as_links() {
    let world = world().await;
    let source_page = world.create_doc(&world.owner, "Source", None).await;
    let address_target = world.create_doc(&world.owner, "Address", None).await;
    let host_less_target = world.create_doc(&world.owner, "Host-less", None).await;
    let short_link_target = world.create_doc(&world.owner, "Short", None).await;
    let foreign_short_link_target = world.create_doc(&world.owner, "Foreign", None).await;
    let short_url = world.short_link(&world.owner, &short_link_target).await;
    let foreign_short_url = world
        .short_link(&world.owner, &foreign_short_link_target)
        .await;
    let foreign_code = foreign_short_url.rsplit('/').next().unwrap();
    let markdown = [
        format!(
            "[https://old.example/doc/{address_target}](https://old.example/doc/{address_target})"
        ),
        format!("[see](/doc/{host_less_target}#part)"),
        format!("[{short_url}]({short_url})"),
        format!("[e](https://elsewhere.example/{foreign_code})"),
        "[share](http://localhost:3000/p/sometoken)".to_string(),
    ]
    .join("\n\n");
    world
        .write_markdown(&world.owner, &source_page, markdown)
        .await;

    let got = world.graph(&world.owner).await;

    assert_eq!(
        got,
        BTreeSet::from([
            pair(&source_page, &address_target),
            pair(&source_page, &host_less_target),
            pair(&source_page, &short_link_target),
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_address_to_a_restricted_page_is_hidden_from_who_cannot_read_it() {
    let world = world().await;
    let bob = world.member("bob@graph.test", "Bob", "viewer").await;
    let source_page = world.create_doc(&world.owner, "Source", None).await;
    let restricted_page = world.create_doc(&world.owner, "Restricted", None).await;
    world
        .write_markdown(
            &world.owner,
            &source_page,
            format!("[x](https://knot.example/doc/{restricted_page})"),
        )
        .await;
    world.restrict(&world.owner, &restricted_page).await;

    assert!(world.graph(&bob).await.is_empty());
    assert_eq!(
        world.graph(&world.owner).await,
        BTreeSet::from([pair(&source_page, &restricted_page)])
    );
}
