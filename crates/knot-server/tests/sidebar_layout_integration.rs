//! The sidebar layout a person picked: `sidebar_layout` in
//! `GET /auth/session`, and `PUT /api/me/sidebar-layout` to change it.
//! Session only: the caller's own row, never one named in the request, and
//! no API key may call it.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use knot_auth::{Hasher, Throttle};
use knot_server::{AppState, router_with_state};
use knot_storage::WorkspaceRole;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "hunter22";

struct Login {
    user_id: Uuid,
    /// `sid=…; csrf=…`
    cookie: String,
    csrf: String,
}

struct World {
    state: AppState,
    ws: Uuid,
}

async fn world() -> World {
    let pool = knot_test_support::fresh_db().await.pool;
    let mut s = AppState::with_pool(pool);
    s.hasher = Arc::new(Hasher::fast_for_tests());
    s.throttle = Arc::new(Throttle::new());
    s.session_key = b"test-key-32-bytes-aaaaaaaaaaaaaa".to_vec();
    let ws = s
        .workspaces
        .as_ref()
        .unwrap()
        .create("default", "W")
        .await
        .unwrap();
    World {
        state: s,
        ws: ws.id,
    }
}

impl World {
    async fn member(&self, email: &str, role: WorkspaceRole) -> Login {
        let hash = self.state.hasher.hash(PASSWORD).unwrap();
        let user = self
            .state
            .users
            .as_ref()
            .unwrap()
            .create_local(email, "Someone", &hash)
            .await
            .unwrap();
        self.state
            .workspaces
            .as_ref()
            .unwrap()
            .add_member(self.ws, user.id, role)
            .await
            .unwrap();
        let r = router_with_state(self.state.clone())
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
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "login failed");
        let kvs: Vec<String> = r
            .headers()
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
            .filter(|kv| kv.starts_with("sid=") || kv.starts_with("csrf="))
            .collect();
        let csrf = kvs
            .iter()
            .find_map(|kv| kv.strip_prefix("csrf="))
            .expect("login set no csrf cookie")
            .to_string();
        Login {
            user_id: user.id,
            cookie: kvs.join("; "),
            csrf,
        }
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, Value) {
        let r = router_with_state(self.state.clone())
            .oneshot(req)
            .await
            .unwrap();
        let status = r.status();
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn session(&self, who: &Login) -> Value {
        let (status, body) = self
            .send(
                Request::builder()
                    .uri("/auth/session")
                    .header("cookie", &who.cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn put_layout(&self, who: &Login, body: &str) -> (StatusCode, Value) {
        self.send(
            Request::builder()
                .method("PUT")
                .uri("/api/me/sidebar-layout")
                .header("cookie", &who.cookie)
                .header("x-csrf-token", &who.csrf)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn stored(&self, user_id: Uuid) -> Option<String> {
        self.state
            .users
            .as_ref()
            .unwrap()
            .find_by_id(user_id)
            .await
            .unwrap()
            .unwrap()
            .sidebar_layout
    }

    async fn mint_key(&self, user_id: Uuid, scopes: &[&str]) -> String {
        let secret = knot_auth::ApiKeySecret::generate();
        let names: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
        let scopes = knot_storage::api_key_store::Scopes::from_names(&names).unwrap();
        self.state
            .api_keys
            .as_ref()
            .unwrap()
            .create(knot_storage::api_key_store::NewApiKey {
                workspace_id: self.ws,
                user_id,
                name: "layout",
                key_hash: &knot_auth::api_key::hash(secret.as_str(), &self.state.session_key),
                scopes: &scopes,
                created_by: user_id,
                expires_at: None,
                session_hash: None,
                root_doc_id: None,
            })
            .await
            .unwrap();
        secret.as_str().to_string()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_user_has_no_layout_yet() {
    let w = world().await;
    let alice = w.member("alice@example.com", WorkspaceRole::Viewer).await;
    let body = w.session(&alice).await;
    assert!(
        body.get("sidebar_layout").is_some_and(Value::is_null),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn put_tabs_is_returned_by_the_session() {
    let w = world().await;
    // A viewer may pick their own sidebar: it is no page content.
    let alice = w.member("alice@example.com", WorkspaceRole::Viewer).await;
    let (status, body) = w.put_layout(&alice, r#"{"layout":"tabs"}"#).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(w.session(&alice).await["sidebar_layout"], "tabs");

    let (status, _) = w.put_layout(&alice, r#"{"layout":"classic"}"#).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(w.session(&alice).await["sidebar_layout"], "classic");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bogus_layout_is_rejected_and_nothing_stored() {
    let w = world().await;
    let alice = w.member("alice@example.com", WorkspaceRole::Editor).await;
    for bad in [
        r#"{"layout":"bogus"}"#,
        r#"{"layout":"Tabs"}"#,
        r#"{"layout":1}"#,
        r#"{"layout":null}"#,
        r#"{}"#,
        "not json",
    ] {
        let (status, body) = w.put_layout(&alice, bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert_eq!(
            body["error"]["code"], "validation.sidebar_layout",
            "{bad}: {body}"
        );
    }
    assert_eq!(w.stored(alice.user_id).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_session_it_is_401() {
    let w = world().await;
    let (status, _) = w
        .send(
            Request::builder()
                .method("PUT")
                .uri("/api/me/sidebar-layout")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"layout":"tabs"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_csrf_it_is_refused() {
    let w = world().await;
    let alice = w.member("alice@example.com", WorkspaceRole::Editor).await;
    let (status, _) = w
        .send(
            Request::builder()
                .method("PUT")
                .uri("/api/me/sidebar-layout")
                .header("cookie", &alice.cookie)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"layout":"tabs"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(w.stored(alice.user_id).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_api_key_is_refused() {
    let w = world().await;
    let owner = w.member("owner@example.com", WorkspaceRole::Owner).await;
    // Unscoped, workspace-wide, every scope: still no way in.
    let key = w
        .mint_key(owner.user_id, &["read", "create", "update", "delete"])
        .await;
    let (status, body) = w
        .send(
            Request::builder()
                .method("PUT")
                .uri("/api/me/sidebar-layout")
                .header("authorization", format!("Bearer {key}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"layout":"tabs"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.session_required", "{body}");
    assert_eq!(w.stored(owner.user_id).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_callers_own_row_changes() {
    let w = world().await;
    let alice = w.member("alice@example.com", WorkspaceRole::Editor).await;
    let bob = w.member("bob@example.com", WorkspaceRole::Owner).await;
    let body = json!({"layout": "tabs", "user_id": bob.user_id}).to_string();
    let (status, resp) = w.put_layout(&alice, &body).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{resp}");
    assert_eq!(w.stored(alice.user_id).await.as_deref(), Some("tabs"));
    assert_eq!(w.stored(bob.user_id).await, None);
}
