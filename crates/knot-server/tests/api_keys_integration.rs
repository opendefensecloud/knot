//! Scoped API keys and bot accounts.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use knot_auth::{Hasher, Throttle};
use knot_server::{AppState, router_with_state};
use knot_storage::WorkspaceRole;
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A fresh workspace whose only member is a local owner.
async fn state_with_owner(email: &str, password: &str) -> AppState {
    let pool = knot_test_support::fresh_db().await.pool;

    let mut s = AppState::with_pool(pool.clone());
    s.hasher = Arc::new(Hasher::fast_for_tests());
    s.throttle = Arc::new(Throttle::new());
    s.session_key = b"test-key-32-bytes-aaaaaaaaaaaaaa".to_vec();

    let hash = s.hasher.hash(password).unwrap();
    let ws = s
        .workspaces
        .as_ref()
        .unwrap()
        .create("default", "Workspace")
        .await
        .unwrap();
    let user = s
        .users
        .as_ref()
        .unwrap()
        .create_local(email, "Owner", &hash)
        .await
        .unwrap();
    s.workspaces
        .as_ref()
        .unwrap()
        .add_member(ws.id, user.id, WorkspaceRole::Owner)
        .await
        .unwrap();
    s
}

async fn post_login(app: &axum::Router, email: &str, password: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"email": email, "password": password}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
}

/// Session cookie header value and CSRF token for a successful login.
struct Session {
    cookie: String,
    csrf: String,
}

async fn login(app: &axum::Router, email: &str, password: &str) -> Session {
    let r = post_login(app, email, password).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT, "login should succeed");
    let cookies: Vec<String> = r
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    let first = |name: &str| {
        cookies
            .iter()
            .find(|c| c.starts_with(&format!("{name}=")))
            .unwrap_or_else(|| panic!("{name} cookie"))
            .split(';')
            .next()
            .unwrap()
            .to_string()
    };
    let sid = first("sid");
    let csrf_kv = first("csrf");
    let csrf = csrf_kv.split_once('=').unwrap().1.to_string();
    Session {
        cookie: format!("{sid}; {csrf_kv}"),
        csrf,
    }
}

async fn send(
    app: &axum::Router,
    s: &Session,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", &s.cookie)
        .header("x-csrf-token", &s.csrf);
    let body = match body {
        Some(v) => {
            b = b.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let r = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = r.status();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

// ---------------------------------------------------------------------------
// Bot accounts
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn bot_invite_creates_a_credentialless_member() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;

    // A bot can never be owner: clean 422 before the KB001 trigger.
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({"email": "owner-bot@example.com", "role": "owner", "kind": "bot"})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "bot.owner_forbidden", "{body}");

    // Unknown kind.
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({"email": "x@example.com", "role": "editor", "kind": "robot"})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "member.kind_invalid", "{body}");

    // A supplied password is ignored, not rejected.
    let (st, _) = send(
        &app,
        &s,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({
            "email": "ci-bot@example.com",
            "role": "editor",
            "kind": "bot",
            "password": "botpass123",
            "display_name": "CI Bot",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let bot = state
        .users
        .as_ref()
        .unwrap()
        .find_by_email("ci-bot@example.com")
        .await
        .unwrap()
        .expect("bot user exists");
    assert_eq!(bot.kind, knot_storage::user_store::UserKind::Bot);
    assert!(bot.password_hash.is_none() && bot.oidc_subject.is_none());

    let (st, members) = send(&app, &s, "GET", "/api/workspace/members", None).await;
    assert_eq!(st, StatusCode::OK);
    let row = members
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["email"] == "ci-bot@example.com")
        .expect("bot listed");
    assert_eq!(row["kind"], "bot");
    assert_eq!(row["role"], "editor");
    assert_eq!(row["display_name"], "CI Bot");
    let owner_row = members
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["email"] == "owner@example.com")
        .unwrap();
    assert_eq!(owner_row["kind"], "human");

    // No interactive login, whatever password is tried.
    for pw in ["botpass123", "anything-else"] {
        let r = post_login(&app, "ci-bot@example.com", pw).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["code"], "auth.invalid_credentials", "{body}");
    }

    // The audit record names the kind.
    let kind: String = sqlx::query_scalar(
        "SELECT data->>'kind' FROM audit_events
         WHERE action = 'workspace.member.invite' AND target_id = $1",
    )
    .bind(bot.id)
    .fetch_one(state.pool.as_ref().unwrap())
    .await
    .unwrap();
    assert_eq!(kind, "bot");
}

// ---------------------------------------------------------------------------
// Bot ownership guards
// ---------------------------------------------------------------------------

/// A bot can work in the normal tree but never ends up an owner: no create
/// inside a restricted subtree (policy), no restricting, no owner grant, no
/// member management, no purge.
#[tokio::test(flavor = "multi_thread")]
async fn bot_ownership_guards() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;

    let (st, _) = send(
        &app,
        &s,
        "POST",
        "/api/workspace/members",
        Some(
            serde_json::json!({"email": "guard-bot@example.com", "role": "editor", "kind": "bot"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bot_id = state
        .users
        .as_ref()
        .unwrap()
        .find_by_email("guard-bot@example.com")
        .await
        .unwrap()
        .expect("bot user")
        .id;
    let key = guards_mint_all_scopes_key(&state, bot_id).await;

    // Normal tree: fine.
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "bot page"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let bot_doc = body["id"].as_str().unwrap().to_string();

    // A restricted page the bot may edit under.
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "secret"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let secret = body["id"].as_str().unwrap().to_string();
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("/api/docs/{secret}/restricted"),
        Some(serde_json::json!({"restricted": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("/api/docs/{secret}/grants/user:{bot_id}"),
        Some(serde_json::json!({"role": "editor", "inherit": true})),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");

    // Create inside the restricted subtree.
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "child", "parent_id": secret})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");

    // Duplicating a page inside the restricted subtree.
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "inner", "parent_id": secret})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let inner = body["id"].as_str().unwrap().to_string();
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{inner}/duplicate"),
        Some(serde_json::json!({"include_subpages": false})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");
    // So is restoring a version of it as a new page, before any replay:
    // `inner` has no entry 1, so a replay would answer 404.
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{inner}/history/entries/1/restore-as-new"),
        Some(serde_json::json!({"version_label": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");

    // Restricting a page: no key may, and a bot has nothing but keys (the
    // bot guard behind it is pinned in the handler's own tests).
    let (st, body) = guards_bearer(
        &app,
        &key,
        "PUT",
        &format!("/api/docs/{bot_doc}/restricted"),
        Some(serde_json::json!({"restricted": true})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.session_required", "{body}");

    // An owner grant for the bot, even from the page's owner.
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("/api/docs/{secret}/grants/user:{bot_id}"),
        Some(serde_json::json!({"role": "owner", "inherit": true})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "bot.owner_forbidden", "{body}");

    // Promoting the bot to workspace owner: clean 422 before KB001.
    let (st, body) = send(
        &app,
        &s,
        "PATCH",
        &format!("/api/workspace/members/{bot_id}"),
        Some(serde_json::json!({"role": "owner"})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "bot.owner_forbidden", "{body}");

    // Member management.
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({"email": "x@example.com", "role": "viewer", "kind": "bot"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");

    // Purge of its own archived page.
    let (st, body) =
        guards_bearer(&app, &key, "DELETE", &format!("/api/docs/{bot_doc}"), None).await;
    assert!(st.is_success(), "archive: {st} {body}");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{bot_doc}/purge"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
}

/// A live key with every scope for `user_id`, written through the store.
async fn guards_mint_all_scopes_key(state: &AppState, user_id: uuid::Uuid) -> String {
    let workspace_id = state
        .workspaces
        .as_ref()
        .unwrap()
        .get_singleton()
        .await
        .unwrap()
        .expect("workspace")
        .id;
    let secret = knot_auth::ApiKeySecret::generate();
    let names: Vec<String> = ["read", "create", "update", "delete"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let scopes = knot_storage::api_key_store::Scopes::from_names(&names).unwrap();
    state
        .api_keys
        .as_ref()
        .unwrap()
        .create(knot_storage::api_key_store::NewApiKey {
            workspace_id,
            user_id,
            name: "guards",
            key_hash: &knot_auth::api_key::hash(secret.as_str(), &state.session_key),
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

async fn guards_bearer(
    app: &axum::Router,
    key: &str,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {key}"));
    let body = match body {
        Some(v) => {
            b = b.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let r = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = r.status();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

// ---------------------------------------------------------------------------
// Key management endpoints
// ---------------------------------------------------------------------------

/// Invite a bot editor through the HTTP API and return its user id.
async fn invite_bot(app: &axum::Router, s: &Session, state: &AppState, email: &str) -> uuid::Uuid {
    let (st, body) = send(
        app,
        s,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({"email": email, "role": "editor", "kind": "bot"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    state
        .users
        .as_ref()
        .unwrap()
        .find_by_email(email)
        .await
        .unwrap()
        .expect("bot user")
        .id
}

/// Add a local human member and log them in.
async fn add_human(app: &axum::Router, owner: &Session, email: &str, password: &str) -> Session {
    let (st, body) = send(
        app,
        owner,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({"email": email, "role": "editor", "password": password})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    login(app, email, password).await
}

#[tokio::test(flavor = "multi_thread")]
async fn api_key_lifecycle() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;

    let (st, created) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "  ci  ", "scopes": ["read"], "expires_in_days": 30})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let key = created["key"].as_str().unwrap().to_string();
    let id = created["id"].as_str().unwrap().to_string();
    assert!(knot_auth::api_key::looks_like_api_key(&key));
    assert_eq!(created["name"], "ci");
    assert_eq!(created["scopes"], serde_json::json!(["read"]));
    assert!(created["expires_at"].is_string());

    // Listed without the secret or its hash.
    let (st, list) = send(&app, &s, "GET", "/api/auth/api-keys", None).await;
    assert_eq!(st, StatusCode::OK);
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["id"], id.as_str());
    assert!(row.get("key").is_none() && row.get("key_hash").is_none());
    assert!(!list.to_string().contains(&key), "secret never re-served");
    for f in ["created_at", "expires_at", "last_used_at", "revoked_at"] {
        assert!(row.get(f).is_some(), "{f}");
    }
    assert!(row["revoked_at"].is_null());

    // Audit row carries no secret material.
    let data: serde_json::Value =
        sqlx::query_scalar("SELECT data FROM audit_events WHERE action = 'api-key.create'")
            .fetch_one(state.pool.as_ref().unwrap())
            .await
            .unwrap();
    assert_eq!(data["key_id"], id.as_str());
    assert!(!data.to_string().contains(&key));
    assert!(data.get("key_hash").is_none());

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");

    let (st, _) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/auth/api-keys/{id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");

    let (_, list) = send(&app, &s, "GET", "/api/auth/api-keys", None).await;
    assert!(list[0]["revoked_at"].is_string());

    // Revoking twice is indistinguishable from an unknown key.
    let (st, body) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/auth/api-keys/{id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "api_key.not_found", "{body}");
}

/// The 201 carries the only copy of the secret, so nothing on the way may
/// store it; the listing gets the same header.
#[tokio::test(flavor = "multi_thread")]
async fn key_responses_are_never_cached() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    for (method, body) in [
        (
            "POST",
            Body::from(serde_json::json!({"name": "ci", "scopes": ["read"]}).to_string()),
        ),
        ("GET", Body::empty()),
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri("/api/auth/api-keys")
                    .header("cookie", &s.cookie)
                    .header("x-csrf-token", &s.csrf)
                    .header("content-type", "application/json")
                    .body(body)
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(r.status().is_success(), "{method}: {}", r.status());
        assert_eq!(
            r.headers()
                .get("cache-control")
                .map(|v| v.to_str().unwrap()),
            Some("no-store"),
            "{method}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn api_key_create_validates_name_and_scopes() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    for (body, code) in [
        (
            serde_json::json!({"name": "x", "scopes": []}),
            "api_key.scopes_invalid",
        ),
        (
            serde_json::json!({"name": "x", "scopes": ["read", "admin"]}),
            "api_key.scopes_invalid",
        ),
        (
            serde_json::json!({"name": "   ", "scopes": ["read"]}),
            "api_key.name_invalid",
        ),
        (
            serde_json::json!({"name": "n".repeat(101), "scopes": ["read"]}),
            "api_key.name_invalid",
        ),
    ] {
        let (st, resp) = send(&app, &s, "POST", "/api/auth/api-keys", Some(body)).await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{resp}");
        assert_eq!(resp["error"]["code"], code, "{resp}");
    }
}

/// Catches dropping the control-character check: a NUL would reach Postgres
/// and answer 500. Catches an over-broad check too (one that refuses spaces
/// or non-ASCII letters).
#[tokio::test(flavor = "multi_thread")]
async fn api_key_name_refuses_control_characters_but_not_spaces_or_letters() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    for name in ["a\u{0000}b", "a\nb", "a\tb", "a\u{007f}b", "a\u{0085}b"] {
        let (st, resp) = send(
            &app,
            &s,
            "POST",
            "/api/auth/api-keys",
            Some(serde_json::json!({"name": name, "scopes": ["read"]})),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{name:?}: {resp}");
        assert_eq!(resp["error"]["code"], "api_key.name_invalid", "{resp}");
    }
    let (st, resp) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "  CI läuft 日本語 bot ", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{resp}");
    assert_eq!(resp["name"], "CI läuft 日本語 bot");
}

/// S2: a key can never mint, list or revoke keys, whatever its scopes.
#[tokio::test(flavor = "multi_thread")]
async fn api_key_management_requires_a_session() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner_id = state
        .users
        .as_ref()
        .unwrap()
        .find_by_email("owner@example.com")
        .await
        .unwrap()
        .unwrap()
        .id;
    let key = guards_mint_all_scopes_key(&state, owner_id).await;
    let key_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM api_keys")
        .fetch_one(state.pool.as_ref().unwrap())
        .await
        .unwrap();

    for (method, uri, body) in [
        (
            "POST",
            "/api/auth/api-keys".to_string(),
            Some(serde_json::json!({"name": "escalate", "scopes": ["read"]})),
        ),
        ("GET", "/api/auth/api-keys".to_string(), None),
        ("DELETE", format!("/api/auth/api-keys/{key_id}"), None),
    ] {
        let (st, resp) = guards_bearer(&app, &key, method, &uri, body).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {resp}");
        assert_eq!(
            resp["error"]["code"], "api_key.session_required",
            "{method}"
        );
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys WHERE revoked_at IS NULL")
        .fetch_one(state.pool.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(n, 1, "nothing minted, nothing revoked");
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_can_manage_a_bot_key_but_not_a_human_key() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "ci-bot@example.com").await;
    let human = add_human(&app, &s, "eve@example.com", "evepass123").await;
    let human_id = state
        .users
        .as_ref()
        .unwrap()
        .find_by_email("eve@example.com")
        .await
        .unwrap()
        .unwrap()
        .id;

    // Owner mints, lists and revokes a bot key.
    let (st, created) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "bot", "scopes": ["read", "create"], "user_id": bot})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let bot_key = created["key"].as_str().unwrap().to_string();
    let bot_key_id = created["id"].as_str().unwrap().to_string();
    let (st, body) = guards_bearer(
        &app,
        &bot_key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "by bot"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");

    let (st, list) = send(
        &app,
        &s,
        "GET",
        &format!("/api/auth/api-keys?user_id={bot}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);
    // The owner's own list does not include the bot's key.
    let (_, own) = send(&app, &s, "GET", "/api/auth/api-keys", None).await;
    assert!(own.as_array().unwrap().is_empty());

    // Without ?user_id= the bot's key is not the owner's: no oracle.
    let (st, _) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/auth/api-keys/{bot_key_id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/auth/api-keys/{bot_key_id}?user_id={bot}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = guards_bearer(&app, &bot_key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // A human target is foreign, for every verb.
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "eve", "scopes": ["read"], "user_id": human_id})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "api_key.foreign_forbidden", "{body}");
    let (st, body) = send(
        &app,
        &s,
        "GET",
        &format!("/api/auth/api-keys?user_id={human_id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "api_key.foreign_forbidden", "{body}");
    let (st, body) = send(
        &app,
        &s,
        "DELETE",
        &format!(
            "/api/auth/api-keys/{}?user_id={human_id}",
            uuid::Uuid::new_v4()
        ),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "api_key.foreign_forbidden", "{body}");

    // An unknown user id is equally foreign.
    let (st, body) = send(
        &app,
        &s,
        "GET",
        &format!("/api/auth/api-keys?user_id={}", uuid::Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "api_key.foreign_forbidden", "{body}");

    // A non-owner cannot manage a bot's keys.
    let (st, body) = send(
        &app,
        &human,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "bot", "scopes": ["read"], "user_id": bot})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "api_key.foreign_forbidden", "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ttl_rules() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;

    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "short", "scopes": ["read"], "expires_in_days": 10})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "api_key.ttl_too_short", "{body}");

    // A local user has no upper bound, but an expiry past what a timestamp
    // holds is refused, without blaming single sign-on.
    for days in [i64::MAX, 100_000_000] {
        let (st, body) = send(
            &app,
            &s,
            "POST",
            "/api/auth/api-keys",
            Some(serde_json::json!({"name": "far", "scopes": ["read"], "expires_in_days": days})),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{days}: {body}");
        assert_eq!(body["error"]["code"], "api_key.ttl_too_long", "{body}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(!message.contains("sign-on"), "{message}");
    }

    // A password owner's bot key may never expire: S5 can revoke it.
    let bot = invite_bot(&app, &s, &state, "ci-bot@example.com").await;
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({
            "name": "forever", "scopes": ["read"], "expires_in_days": null, "user_id": bot,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert!(body["expires_at"].is_null());

    // Turn a logged-in human into a pure-OIDC user (the session survives).
    let oidc = add_human(&app, &s, "sso@example.com", "ssopass123").await;
    sqlx::query(
        "UPDATE users SET password_hash = NULL, oidc_issuer = 'https://idp.test',
                          oidc_subject = 'sub-1'
         WHERE email = 'sso@example.com'",
    )
    .execute(state.pool.as_ref().unwrap())
    .await
    .unwrap();
    for days in [serde_json::json!(120), serde_json::Value::Null] {
        let (st, body) = send(
            &app,
            &oidc,
            "POST",
            "/api/auth/api-keys",
            Some(serde_json::json!({"name": "sso", "scopes": ["read"], "expires_in_days": days})),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{days}: {body}");
        assert_eq!(body["error"]["code"], "api_key.ttl_too_long", "{body}");
    }
    let (st, body) = send(
        &app,
        &oidc,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "sso", "scopes": ["read"], "expires_in_days": 90})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn foreign_key_delete_is_not_found() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let eve = add_human(&app, &s, "eve@example.com", "evepass123").await;

    let (st, created) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "mine", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap();

    let (st, body) = send(
        &app,
        &eve,
        "DELETE",
        &format!("/api/auth/api-keys/{id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "api_key.not_found", "{body}");
    let (st, unknown) = send(
        &app,
        &eve,
        "DELETE",
        &format!("/api/auth/api-keys/{}", uuid::Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(unknown, body, "same answer as an unknown id");

    // The owner's key still works.
    let (st, _) = guards_bearer(
        &app,
        created["key"].as_str().unwrap(),
        "GET",
        "/api/docs",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

// ---------------------------------------------------------------------------
// Session fields
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn session_reports_auth_kind_and_max_api_key_ttl() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let (st, body) = send(&app, &s, "GET", "/auth/session", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["auth_kind"], "local", "{body}");
    assert!(body["max_api_key_ttl_days"].is_null(), "{body}");

    // A bot's key sees the bot's kind (and no cap).
    let bot_id = invite_bot(&app, &s, &state, "session-bot@example.com").await;
    let key = guards_mint_all_scopes_key(&state, bot_id).await;
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/session")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    // `/auth/session` is outside `/api/`, so a key does not authenticate it (S1).
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn session_caps_api_key_ttl_for_pure_oidc_users() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let pool = state.pool.clone().unwrap();
    // Turn the owner into a pure-OIDC human; the old session stays valid.
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    sqlx::query(
        "UPDATE users SET password_hash = NULL, oidc_subject = 'sub-1', oidc_issuer = 'https://idp' \
         WHERE email = 'owner@example.com'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (st, body) = send(&app, &s, "GET", "/auth/session", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["auth_kind"], "oidc", "{body}");
    assert_eq!(
        body["max_api_key_ttl_days"],
        knot_auth::api_key::SSO_MAX_TTL_DAYS
    );
}

/// Mint a key for `bot` and return the answer.
async fn mint_bot_key(
    app: &axum::Router,
    s: &Session,
    bot: uuid::Uuid,
    days: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    send(
        app,
        s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({
            "name": "ci", "scopes": ["read"], "expires_in_days": days, "user_id": bot,
        })),
    )
    .await
}

/// S6: S5 can't revoke a bot key of a minter with no password to change, so a
/// pure-OIDC owner's bot keys are capped; a local owner's are not. Catches the
/// cap following only the key's user, or being applied to every bot key.
#[tokio::test(flavor = "multi_thread")]
async fn pure_oidc_owner_mints_bot_keys_of_at_most_90_days() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let pool = state.pool.clone().unwrap();
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "ci-bot@example.com").await;

    let (st, body) = mint_bot_key(&app, &s, bot, serde_json::Value::Null).await;
    assert_eq!(st, StatusCode::CREATED, "local owner: {body}");
    assert!(body["expires_at"].is_null(), "{body}");

    // Turn the owner into a pure-OIDC human; the old session stays valid.
    sqlx::query(
        "UPDATE users SET password_hash = NULL, oidc_subject = 'sub-1', oidc_issuer = 'https://idp' \
         WHERE email = 'owner@example.com'",
    )
    .execute(&pool)
    .await
    .unwrap();

    let refused = async || {
        for days in [serde_json::Value::Null, serde_json::json!(91)] {
            let (st, body) = mint_bot_key(&app, &s, bot, days.clone()).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{days}: {body}");
            assert_eq!(body["error"]["code"], "api_key.ttl_too_long", "{body}");
        }
    };
    refused().await;

    let (st, body) = mint_bot_key(&app, &s, bot, serde_json::json!(90)).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert!(body["expires_at"].is_string(), "{body}");

    // The answers above could have come from the KB003 backstop alone: the
    // handler must refuse without it.
    sqlx::query("DROP TRIGGER api_keys_sso_ttl_guard ON api_keys")
        .execute(&pool)
        .await
        .unwrap();
    refused().await;
}

/// Delegates to the real store, but fails `find_by_id` for one user.
struct FailingFindById {
    inner: Arc<dyn knot_storage::UserStore>,
    fail_for: uuid::Uuid,
}

#[async_trait::async_trait]
impl knot_storage::UserStore for FailingFindById {
    async fn create_local(
        &self,
        email: &str,
        display_name: &str,
        password_hash: &str,
    ) -> Result<knot_storage::User, knot_storage::UserStoreError> {
        self.inner
            .create_local(email, display_name, password_hash)
            .await
    }
    async fn create_oidc(
        &self,
        email: &str,
        display_name: &str,
        issuer: &str,
        subject: &str,
    ) -> Result<knot_storage::User, knot_storage::UserStoreError> {
        self.inner
            .create_oidc(email, display_name, issuer, subject)
            .await
    }
    async fn create_bot(
        &self,
        email: &str,
        display_name: &str,
    ) -> Result<knot_storage::User, knot_storage::UserStoreError> {
        self.inner.create_bot(email, display_name).await
    }
    async fn create_bot_member(
        &self,
        workspace_id: uuid::Uuid,
        email: &str,
        display_name: &str,
        role: WorkspaceRole,
    ) -> Result<knot_storage::User, knot_storage::UserStoreError> {
        self.inner
            .create_bot_member(workspace_id, email, display_name, role)
            .await
    }
    async fn find_by_email(
        &self,
        email: &str,
    ) -> Result<Option<knot_storage::User>, knot_storage::UserStoreError> {
        self.inner.find_by_email(email).await
    }
    async fn find_by_oidc(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<knot_storage::User>, knot_storage::UserStoreError> {
        self.inner.find_by_oidc(issuer, subject).await
    }
    async fn find_by_id(
        &self,
        id: uuid::Uuid,
    ) -> Result<Option<knot_storage::User>, knot_storage::UserStoreError> {
        if id == self.fail_for {
            return Err(knot_storage::UserStoreError::InvalidKind("test".into()));
        }
        self.inner.find_by_id(id).await
    }
    async fn count(&self) -> Result<i64, knot_storage::UserStoreError> {
        self.inner.count().await
    }
    async fn last_seen_version(
        &self,
        id: uuid::Uuid,
    ) -> Result<Option<String>, knot_storage::UserStoreError> {
        self.inner.last_seen_version(id).await
    }
    async fn set_last_seen_version(
        &self,
        id: uuid::Uuid,
        current: Option<&str>,
        version: &str,
    ) -> Result<bool, knot_storage::UserStoreError> {
        self.inner.set_last_seen_version(id, current, version).await
    }
    async fn set_sidebar_layout(
        &self,
        id: uuid::Uuid,
        layout: &str,
    ) -> Result<bool, knot_storage::UserStoreError> {
        self.inner.set_sidebar_layout(id, layout).await
    }
}

/// S6: not knowing the minter must not mean uncapped. Catches a lookup failure
/// falling back to the bot's own (uncapped) policy: a 201 instead of the 500.
#[tokio::test(flavor = "multi_thread")]
async fn bot_key_mint_fails_when_the_minter_cannot_be_looked_up() {
    let mut state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "ci-bot@example.com").await;

    let owner = user_id(&state, "owner@example.com").await;
    state.users = Some(Arc::new(FailingFindById {
        inner: state.users.clone().unwrap(),
        fail_for: owner,
    }));
    let app = router_with_state(state.clone());

    let (st, body) = mint_bot_key(&app, &s, bot, serde_json::Value::Null).await;
    assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(live_keys_of(&state, bot).await, 0);
}

// ---------------------------------------------------------------------------
// Scope matrix (S3)
// ---------------------------------------------------------------------------

/// Mint a key for the logged-in user through the HTTP API.
async fn matrix_key(app: &axum::Router, s: &Session, scopes: &[&str]) -> String {
    let (st, body) = send(
        app,
        s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "matrix", "scopes": scopes})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    body["key"].as_str().unwrap().to_string()
}

/// A page created through the session.
async fn matrix_doc(app: &axum::Router, s: &Session, title: &str) -> String {
    let (st, body) = send(
        app,
        s,
        "POST",
        "/api/docs",
        Some(serde_json::json!({ "title": title })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

/// A page created and archived through the session, ready to purge.
async fn matrix_archived_doc(app: &axum::Router, s: &Session, title: &str) -> String {
    let id = matrix_doc(app, s, title).await;
    let (st, body) = send(app, s, "DELETE", &format!("/api/docs/{id}"), None).await;
    assert!(st.is_success(), "archive: {st} {body}");
    id
}

/// Export snapshots the live room, so it needs a real rooms registry
/// (as in `export_integration.rs`).
async fn matrix_wire_rooms(state: &mut AppState) {
    use knot_storage::{PgSnapshotStore, PgUpdatesStore, SnapshotStore, UpdatesStore};
    let pool = state.pool.as_ref().unwrap().clone();
    let db: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await
        .unwrap();
    let admin = knot_test_support::admin_url();
    let url = format!("{}/{db}", &admin[..admin.rfind('/').unwrap()]);
    let bus = Arc::new(knot_crdt::PgBus::connect(&url).await.unwrap());
    let updates: Arc<dyn UpdatesStore> = Arc::new(PgUpdatesStore::new(pool.clone()));
    let snaps: Arc<dyn SnapshotStore> = Arc::new(PgSnapshotStore::new(pool.clone()));
    let policy = knot_crdt::SnapshotPolicy {
        every_n: 1000,
        idle: std::time::Duration::from_secs(3600),
    };
    let rooms = Arc::new(knot_crdt::Rooms::new(
        Arc::new(knot_crdt::YrsEngine),
        bus.clone(),
        updates,
        snaps,
        policy,
        std::time::Duration::from_secs(3600),
    ));
    state.bus = Some(bus);
    state.rooms_v2 = Some(rooms);
}

#[track_caller]
fn assert_scope_denied(st: StatusCode, body: &serde_json::Value, scope: &str) {
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.scope_denied", "{body}");
    assert_eq!(body["error"]["details"]["scope"], scope, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn read_key_scope_matrix() {
    let mut state = state_with_owner("owner@example.com", "ownerpass1").await;
    matrix_wire_rooms(&mut state).await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["read"]).await;
    let doc = matrix_doc(&app, &s, "page").await;
    let archived = matrix_archived_doc(&app, &s, "old").await;

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "nope"})),
    )
    .await;
    assert_scope_denied(st, &body, "create");

    // The POST that only renders.
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/docs/{doc}/export/docx"))
                .header("authorization", format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK, "export with a read key");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{archived}/purge"),
        None,
    )
    .await;
    assert_scope_denied(st, &body, "delete");
}

#[tokio::test(flavor = "multi_thread")]
async fn create_key_scope_matrix() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["create"]).await;
    let doc = matrix_doc(&app, &s, "page").await;

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "made by key"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "PATCH",
        &format!("/api/docs/{doc}"),
        Some(serde_json::json!({"title": "renamed"})),
    )
    .await;
    assert_scope_denied(st, &body, "update");

    let (st, body) = guards_bearer(&app, &key, "DELETE", &format!("/api/docs/{doc}"), None).await;
    assert_scope_denied(st, &body, "delete");
}

#[tokio::test(flavor = "multi_thread")]
async fn update_key_scope_matrix() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["update"]).await;
    let doc = matrix_doc(&app, &s, "page").await;
    let parent = matrix_doc(&app, &s, "parent").await;

    let (st, body) = guards_bearer(
        &app,
        &key,
        "PATCH",
        &format!("/api/docs/{doc}"),
        Some(serde_json::json!({"title": "renamed"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["title"], "renamed", "{body}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{doc}/move"),
        Some(serde_json::json!({"parent_id": parent})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "move is an update: {body}");

    let (st, body) = guards_bearer(&app, &key, "DELETE", &format!("/api/docs/{doc}"), None).await;
    assert_scope_denied(st, &body, "delete");
}

/// Restrict a page through the session.
async fn restrict_doc(app: &axum::Router, s: &Session, doc: &str) {
    let (st, body) = send(
        app,
        s,
        "PUT",
        &format!("/api/docs/{doc}/restricted"),
        Some(serde_json::json!({"restricted": true})),
    )
    .await;
    assert!(st.is_success(), "restrict {doc}: {st} {body}");
}

/// Move a page through the session; it must succeed.
async fn session_move(app: &axum::Router, s: &Session, doc: &str, parent: serde_json::Value) {
    let (st, body) = send(
        app,
        s,
        "POST",
        &format!("/api/docs/{doc}/move"),
        Some(serde_json::json!({ "parent_id": parent })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "session move of {doc}: {body}");
}

/// The page's parent as the session sees it.
async fn parent_of(app: &axum::Router, s: &Session, doc: &str) -> serde_json::Value {
    let (st, body) = send(app, s, "GET", &format!("/api/docs/{doc}"), None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    body["parent_id"].clone()
}

/// A move across a restriction boundary changes who can reach the page, like
/// `PUT /restricted` or a grant, and that outlives the key (S2). So even a
/// page owner's key may not do it: out of a restricted subtree, into one, or
/// between two. Moves inside one subtree, or between open pages, stay open
/// to an `update` key, and the owner's session may still cross.
#[tokio::test(flavor = "multi_thread")]
async fn key_cannot_move_a_page_across_a_restriction_boundary() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner = login(&app, "owner@example.com", "ownerpass1").await;
    let colleague = add_human(&app, &owner, "colleague@example.com", "colleaguepass1").await;

    // Two restricted folders; R holds two subpages.
    let folder_r = matrix_doc(&app, &owner, "R").await;
    let folder_s = matrix_doc(&app, &owner, "S").await;
    restrict_doc(&app, &owner, &folder_r).await;
    restrict_doc(&app, &owner, &folder_s).await;
    let inside_r = matrix_doc(&app, &owner, "inside R").await;
    let sibling_in_r = matrix_doc(&app, &owner, "sibling in R").await;
    let outside = matrix_doc(&app, &owner, "outside").await;
    let other_outside = matrix_doc(&app, &owner, "other outside").await;
    session_move(&app, &owner, &inside_r, serde_json::json!(folder_r)).await;
    session_move(&app, &owner, &sibling_in_r, serde_json::json!(folder_r)).await;

    let key = matrix_key(&app, &owner, &["read", "update"]).await;

    for (what, doc, target) in [
        (
            "out of R to the top level",
            &inside_r,
            serde_json::Value::Null,
        ),
        (
            "out of R under an open page",
            &inside_r,
            serde_json::json!(outside),
        ),
        ("into R", &outside, serde_json::json!(folder_r)),
        ("from R into S", &inside_r, serde_json::json!(folder_s)),
    ] {
        let before = parent_of(&app, &owner, doc).await;
        let (st, body) = guards_bearer(
            &app,
            &key,
            "POST",
            &format!("/api/docs/{doc}/move"),
            Some(serde_json::json!({ "parent_id": target })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{what}: {body}");
        assert_eq!(
            body["error"]["code"], "api_key.session_required",
            "{what}: {body}"
        );
        assert_eq!(
            parent_of(&app, &owner, doc).await,
            before,
            "{what}: the page moved"
        );
    }
    // The page stayed out of the colleague's reach.
    let (st, body) = send(
        &app,
        &colleague,
        "GET",
        &format!("/api/docs/{inside_r}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");

    // Inside one subtree, and between open pages, a key still moves pages.
    for (what, doc, target) in [
        ("within R", &inside_r, serde_json::json!(sibling_in_r)),
        (
            "between open pages",
            &outside,
            serde_json::json!(other_outside),
        ),
    ] {
        let (st, body) = guards_bearer(
            &app,
            &key,
            "POST",
            &format!("/api/docs/{doc}/move"),
            Some(serde_json::json!({ "parent_id": target })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{what}: {body}");
    }

    // The owner's session may still cross.
    session_move(&app, &owner, &inside_r, serde_json::Value::Null).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_key_scope_matrix() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["delete"]).await;
    let doc = matrix_doc(&app, &s, "page").await;
    let other = matrix_doc(&app, &s, "other").await;
    let parent = matrix_doc(&app, &s, "parent").await;
    let archived = matrix_archived_doc(&app, &s, "old").await;

    let (st, body) = guards_bearer(&app, &key, "DELETE", &format!("/api/docs/{doc}"), None).await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{other}/move"),
        Some(serde_json::json!({"parent_id": parent})),
    )
    .await;
    assert_scope_denied(st, &body, "update");

    // Purge maps to `delete`, not the POST default `create`: a delete key may
    // purge an archived page.
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{archived}/purge"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");

    // And a create key may not, although purge is a POST.
    let create_key = matrix_key(&app, &s, &["create"]).await;
    let archived2 = matrix_archived_doc(&app, &s, "older").await;
    let (st, body) = guards_bearer(
        &app,
        &create_key,
        "POST",
        &format!("/api/docs/{archived2}/purge"),
        None,
    )
    .await;
    assert_scope_denied(st, &body, "delete");
}

// ---------------------------------------------------------------------------
// Invariants
// ---------------------------------------------------------------------------

/// S1: a key authenticates nothing outside `/api/`.
#[tokio::test(flavor = "multi_thread")]
async fn bearer_is_rejected_outside_api() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["read", "create", "update", "delete"]).await;
    let doc = matrix_doc(&app, &s, "page").await;

    // A real socket: `oneshot` cannot upgrade, so it would answer 426
    // before the auth check runs.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let served = app.clone();
    tokio::spawn(async move {
        axum::serve(listener, served).await.unwrap();
    });
    let mut request =
        tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(format!(
            "ws://{addr}/collab/doc/{doc}"
        ))
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {key}").parse().unwrap());
    match tokio_tungstenite::connect_async(request).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "collab with a key");
        }
        Err(e) => panic!("collab with a key: unexpected error {e}"),
        Ok(_) => panic!("collab with a key: upgraded"),
    }

    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/password")
                .header("authorization", format!("Bearer {key}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"current": "ownerpass1", "new": "hijacked99"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "password with a key");

    // The password is unchanged.
    assert_eq!(
        post_login(&app, "owner@example.com", "ownerpass1")
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
}

/// Session cookie and CSRF token from a response's `set-cookie` headers.
fn matrix_session_from(r: &axum::response::Response) -> Session {
    let cookies: Vec<String> = r
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
        .collect();
    let sid = cookies
        .iter()
        .find(|c| c.starts_with("sid="))
        .expect("sid cookie")
        .clone();
    let csrf_kv = cookies
        .iter()
        .find(|c| c.starts_with("csrf="))
        .expect("csrf cookie")
        .clone();
    let csrf = csrf_kv.split_once('=').unwrap().1.to_string();
    Session {
        cookie: format!("{sid}; {csrf_kv}"),
        csrf,
    }
}

/// S5 via the HTTP handler.
#[tokio::test(flavor = "multi_thread")]
async fn password_change_revokes_api_keys() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["read"]).await;
    let (st, _) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK);

    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/password")
                .header("content-type", "application/json")
                .header("cookie", &s.cookie)
                .header("x-csrf-token", &s.csrf)
                .body(Body::from(
                    serde_json::json!({"current": "ownerpass1", "new": "newpass999"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let fresh = matrix_session_from(&r);

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");

    let (st, body) = send(&app, &fresh, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "fresh session still works: {body}");
}

/// S5 via a direct database UPDATE: the trigger covers every writer.
#[tokio::test(flavor = "multi_thread")]
async fn direct_password_update_revokes_api_keys() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["read"]).await;
    let (st, _) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK);

    let new_hash = state.hasher.hash("adminreset1").unwrap();
    sqlx::query("UPDATE users SET password_hash = $1 WHERE email = 'owner@example.com'")
        .bind(new_hash)
        .execute(state.pool.as_ref().unwrap())
        .await
        .unwrap();

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");
    let revoked: i64 =
        sqlx::query_scalar("SELECT count(*) FROM api_keys WHERE revoked_at IS NOT NULL")
            .fetch_one(state.pool.as_ref().unwrap())
            .await
            .unwrap();
    assert_eq!(revoked, 1, "revoked in the DB, not just refused");
}

/// S8: membership is checked at auth time.
#[tokio::test(flavor = "multi_thread")]
async fn removed_member_key_is_inert() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner = login(&app, "owner@example.com", "ownerpass1").await;
    let eve = add_human(&app, &owner, "eve@example.com", "evepass123").await;
    let key = matrix_key(&app, &eve, &["read"]).await;
    let (st, _) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK);

    let eve_id = state
        .users
        .as_ref()
        .unwrap()
        .find_by_email("eve@example.com")
        .await
        .unwrap()
        .unwrap()
        .id;
    let (st, body) = send(
        &app,
        &owner,
        "DELETE",
        &format!("/api/workspace/members/{eve_id}"),
        None,
    )
    .await;
    assert!(st.is_success(), "remove member: {st} {body}");

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");
}

/// S5: a bot key the session minted before the password change must die with
/// it, or a stolen owner session outlives the reset it provoked.
#[tokio::test(flavor = "multi_thread")]
async fn password_change_revokes_bot_keys_the_user_minted() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "ci-bot@example.com").await;
    let (st, created) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "bot", "scopes": ["read"], "user_id": bot})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let bot_key = created["key"].as_str().unwrap();
    let (st, _) = guards_bearer(&app, bot_key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK);

    assert_eq!(
        change_password(&app, &s, "ownerpass1", "newpass999").await,
        StatusCode::NO_CONTENT
    );

    let (st, body) = guards_bearer(&app, bot_key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn csrf_does_not_apply_to_api_keys() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["create"]).await;

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "no cookie"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");

    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/docs")
                .header("cookie", &s.cookie)
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"title": "no csrf"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"]["code"], "auth.csrf", "{body}");
}

// ---------------------------------------------------------------------------
// Review fixes
// ---------------------------------------------------------------------------

async fn user_id(state: &AppState, email: &str) -> uuid::Uuid {
    state
        .users
        .as_ref()
        .unwrap()
        .find_by_email(email)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("{email} exists"))
        .id
}

async fn member_role(state: &AppState, user: uuid::Uuid) -> Option<String> {
    sqlx::query_scalar("SELECT role FROM workspace_members WHERE user_id = $1")
        .bind(user)
        .fetch_optional(state.pool.as_ref().unwrap())
        .await
        .unwrap()
}

/// S2: member management changes who holds which role, so a key that
/// reached it could mint itself an owner with a known password. Refused for
/// every key, whatever its scopes; listing members stays readable.
#[tokio::test(flavor = "multi_thread")]
async fn api_key_cannot_manage_members_whatever_its_scopes() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["read", "create", "update", "delete"]).await;
    add_human(&app, &s, "viewer@example.com", "viewerpass1").await;
    let viewer = user_id(&state, "viewer@example.com").await;
    let bot = invite_bot(&app, &s, &state, "member-bot@example.com").await;
    let users_before: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(state.pool.as_ref().unwrap())
        .await
        .unwrap();

    for (method, uri, body) in [
        (
            "POST",
            "/api/workspace/members".to_string(),
            Some(serde_json::json!({
                "email": "evil@example.com", "password": "evilpass123", "role": "owner",
            })),
        ),
        (
            "PATCH",
            format!("/api/workspace/members/{viewer}"),
            Some(serde_json::json!({"role": "owner"})),
        ),
        ("DELETE", format!("/api/workspace/members/{bot}"), None),
    ] {
        let (st, resp) = guards_bearer(&app, &key, method, &uri, body).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {uri}: {resp}");
        assert_eq!(
            resp["error"]["code"], "api_key.session_required",
            "{method} {uri}"
        );
    }

    let users_after: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(state.pool.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(users_after, users_before, "no user was written");
    assert_eq!(member_role(&state, viewer).await.as_deref(), Some("editor"));
    assert_eq!(member_role(&state, bot).await.as_deref(), Some("editor"));
    assert_eq!(
        post_login(&app, "evil@example.com", "evilpass123")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/workspace/members", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
}

/// Defence in depth behind the OIDC refusal: should a session for a bot
/// ever exist, it still cannot mint keys for itself.
#[tokio::test(flavor = "multi_thread")]
async fn bot_session_cannot_manage_keys() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "session-bot@example.com").await;
    let ws = state
        .workspaces
        .as_ref()
        .unwrap()
        .get_singleton()
        .await
        .unwrap()
        .unwrap()
        .id;
    let token = knot_auth::SessionToken::generate();
    let sid = knot_auth::csrf::hash_session_id(&state.session_key, token.as_bytes());
    state
        .sessions
        .as_ref()
        .unwrap()
        .create(
            &sid,
            bot,
            ws,
            chrono::Utc::now() + chrono::Duration::hours(1),
            None,
            None,
        )
        .await
        .unwrap();
    let (sid_cookie, csrf_cookie) =
        knot_server::auth::cookies::build_session_cookies(&state, &token);
    let sid_pair = sid_cookie.split(';').next().unwrap().to_string();
    let csrf_pair = csrf_cookie.split(';').next().unwrap().to_string();
    let bot_session = Session {
        csrf: csrf_pair.trim_start_matches("csrf=").to_string(),
        cookie: format!("{sid_pair}; {csrf_pair}"),
    };

    let (st, body) = send(
        &app,
        &bot_session,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "self", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.forbidden", "{body}");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys")
        .fetch_one(state.pool.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// S8: removal revokes in the DB, so a re-invite does not revive old keys;
/// a removed bot cannot be re-added through the human invite path.
#[tokio::test(flavor = "multi_thread")]
async fn removed_member_keys_stay_dead_after_reinvite() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner = login(&app, "owner@example.com", "ownerpass1").await;
    let eve = add_human(&app, &owner, "eve@example.com", "evepass123").await;
    let eve_key = matrix_key(&app, &eve, &["read"]).await;
    let eve_id = user_id(&state, "eve@example.com").await;
    let bot = invite_bot(&app, &owner, &state, "gone-bot@example.com").await;
    let (st, created) = send(
        &app,
        &owner,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "bot", "scopes": ["read"], "user_id": bot})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let bot_key = created["key"].as_str().unwrap().to_string();

    for id in [eve_id, bot] {
        let (st, body) = send(
            &app,
            &owner,
            "DELETE",
            &format!("/api/workspace/members/{id}"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    }

    // Eve comes back as an existing user, without her old key.
    let (st, body) = send(
        &app,
        &owner,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({"email": "eve@example.com", "role": "editor"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let (st, body) = guards_bearer(&app, &eve_key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");

    // The bot cannot be re-added, through either path.
    for body in [
        serde_json::json!({"email": "gone-bot@example.com", "role": "editor"}),
        serde_json::json!({"email": "gone-bot@example.com", "role": "editor", "kind": "bot"}),
    ] {
        let (st, resp) = send(&app, &owner, "POST", "/api/workspace/members", Some(body)).await;
        assert_eq!(st, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["error"]["code"], "workspace.email_taken", "{resp}");
    }
    assert_eq!(member_role(&state, bot).await, None);
    let (st, _) = guards_bearer(&app, &bot_key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

/// A departing or demoted owner keeps no bot access through keys it minted;
/// the key list names who minted each key.
#[tokio::test(flavor = "multi_thread")]
async fn bot_keys_minted_by_an_owner_die_with_its_ownership() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &owner, &state, "shared-bot@example.com").await;
    let mut minted = Vec::new();
    for email in ["leaver@example.com", "demoted@example.com"] {
        let (st, body) = send(
            &app,
            &owner,
            "POST",
            "/api/workspace/members",
            Some(serde_json::json!({"email": email, "role": "owner", "password": "ownerpass2"})),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{body}");
        let s = login(&app, email, "ownerpass2").await;
        let (st, created) = send(
            &app,
            &s,
            "POST",
            "/api/auth/api-keys",
            Some(serde_json::json!({"name": email, "scopes": ["read"], "user_id": bot})),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{created}");
        let key = created["key"].as_str().unwrap().to_string();
        let (st, _) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
        assert_eq!(st, StatusCode::OK);
        minted.push((user_id(&state, email).await, key));
    }

    let (st, list) = send(
        &app,
        &owner,
        "GET",
        &format!("/api/auth/api-keys?user_id={bot}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{list}");
    let creators: std::collections::BTreeSet<String> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["created_by"].as_str().unwrap().to_string())
        .collect();
    let want: std::collections::BTreeSet<String> =
        minted.iter().map(|(id, _)| id.to_string()).collect();
    assert_eq!(creators, want, "{list}");

    let (leaver, leaver_key) = &minted[0];
    let (st, body) = send(
        &app,
        &owner,
        "DELETE",
        &format!("/api/workspace/members/{leaver}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    let (demoted, demoted_key) = &minted[1];
    let (st, body) = send(
        &app,
        &owner,
        "PATCH",
        &format!("/api/workspace/members/{demoted}"),
        Some(serde_json::json!({"role": "editor"})),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");

    for key in [leaver_key, demoted_key] {
        let (st, body) = guards_bearer(&app, key, "GET", "/api/docs", None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    }
}

/// S4: a bot import never creates a page it would own; refused up front
/// instead of skipping restricted pages one by one.
#[tokio::test(flavor = "multi_thread")]
async fn bot_import_of_restricted_pages_is_refused() {
    use std::io::Write;
    let mut state = state_with_owner("owner@example.com", "ownerpass1").await;
    matrix_wire_rooms(&mut state).await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "import-bot@example.com").await;
    let key = guards_mint_all_scopes_key(&state, bot).await;
    let target = matrix_doc(&app, &s, "target").await;
    let secret = matrix_doc(&app, &s, "secret").await;
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("/api/docs/{secret}/restricted"),
        Some(serde_json::json!({"restricted": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("/api/docs/{secret}/grants/user:{bot}"),
        Some(serde_json::json!({"role": "editor", "inherit": true})),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");

    let zip = |restricted: bool| {
        let manifest = serde_json::json!({
            "knot_export_version": "2",
            "docs": [{
                "id": uuid::Uuid::new_v4().to_string(),
                "parent_id": null,
                "title": "imported",
                "sort_key": "a0",
                "path": "docs/page-0.md",
                "restricted": restricted,
            }],
            "attachments": [],
            "boards": [],
        });
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("index.json", options).unwrap();
        zip.write_all(manifest.to_string().as_bytes()).unwrap();
        zip.start_file("docs/page-0.md", options).unwrap();
        zip.write_all(b"# imported\n").unwrap();
        zip.finish().unwrap().into_inner()
    };
    let import = |parent: String, body: Vec<u8>| {
        let app = app.clone();
        let key = key.clone();
        async move {
            let r = app
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/workspace/import?parent_id={parent}"))
                        .header("authorization", format!("Bearer {key}"))
                        .header("content-type", "application/zip")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = r.status();
            let bytes = r.into_body().collect().await.unwrap().to_bytes();
            let json: serde_json::Value =
                serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
            (status, json)
        }
    };
    let imported = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents WHERE title = 'imported'")
            .fetch_one(state.pool.as_ref().unwrap())
            .await
            .unwrap()
    };

    // A restricted page in the manifest, under a normal page.
    let (st, body) = import(target.clone(), zip(true)).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");
    // A normal page into a restricted subtree.
    let (st, body) = import(secret.clone(), zip(false)).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");
    assert_eq!(imported().await, 0, "nothing was created");

    // A normal page under a normal page is fine.
    let (st, body) = import(target, zip(false)).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["imported_docs"], 1, "{body}");
}

/// A bot whose only write access to the parent is a non-inheriting grant
/// can still create below it: the creator grant is editor, never owner.
#[tokio::test(flavor = "multi_thread")]
async fn bot_create_under_a_non_inheriting_grant_gets_an_editor_grant() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/workspace/members",
        Some(
            serde_json::json!({"email": "viewer-bot@example.com", "role": "viewer", "kind": "bot"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let bot = user_id(&state, "viewer-bot@example.com").await;
    let key = guards_mint_all_scopes_key(&state, bot).await;
    let parent = matrix_doc(&app, &s, "parent").await;
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("/api/docs/{parent}/grants/user:{bot}"),
        Some(serde_json::json!({"role": "editor", "inherit": false})),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "by bot", "parent_id": parent})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let child = body["id"].as_str().unwrap().to_string();
    let (st, body) = guards_bearer(
        &app,
        &key,
        "PATCH",
        &format!("/api/docs/{child}"),
        Some(serde_json::json!({"title": "edited by bot"})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "the bot can edit what it created: {body}"
    );
    let role: String = sqlx::query_scalar(
        "SELECT role FROM document_grants WHERE doc_id = $1::uuid AND principal = $2",
    )
    .bind(&child)
    .bind(format!("user:{bot}"))
    .fetch_one(state.pool.as_ref().unwrap())
    .await
    .unwrap();
    assert_eq!(role, "editor");
}

/// The agent flow a read+update key is meant for: read tasks and pages,
/// write progress into a page (markdown import is an update), tick tasks.
/// New pages and comments are creates, so they need `create`.
#[tokio::test(flavor = "multi_thread")]
async fn agent_with_read_update_key_can_work_tasks() {
    let mut state = state_with_owner("owner@example.com", "ownerpass1").await;
    matrix_wire_rooms(&mut state).await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "agent@example.com").await;
    let (st, created) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "agent", "scopes": ["read", "update"], "user_id": bot})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let key = created["key"].as_str().unwrap().to_string();
    let doc = matrix_doc(&app, &s, "work log").await;

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/workspace/tasks", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");

    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/docs/{doc}/markdown"))
                .header("authorization", format!("Bearer {key}"))
                .header("content-type", "text/markdown")
                .body(Body::from("- [ ] hand off to the review agent\n"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(r.status().is_success(), "markdown import: {}", r.status());

    let (st, body) = guards_bearer(
        &app,
        &key,
        "PATCH",
        &format!("/api/docs/{doc}/tasks/0"),
        Some(serde_json::json!({"checked": true})),
    )
    .await;
    assert!(st.is_success(), "tick the task: {st} {body}");

    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/docs/{doc}/markdown"))
                .header("authorization", format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let md = String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(md.contains("[x] hand off to the review agent"), "{md}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{doc}/comments"),
        Some(serde_json::json!({"body": "done"})),
    )
    .await;
    assert_scope_denied(st, &body, "create");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "handoff"})),
    )
    .await;
    assert_scope_denied(st, &body, "create");
}

/// S3: every override row names a real route. A key holding only the
/// mapped scope passes the scope check on each; were a route renamed, its
/// row would stop matching and the POST default (`create`) would deny it.
#[tokio::test(flavor = "multi_thread")]
async fn every_scope_override_matches_a_real_route() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let doc = matrix_doc(&app, &s, "page").await;
    let id = uuid::Uuid::new_v4().to_string();

    // The override matched and the handler ran: neither a router miss (405)
    // nor the method default's denial.
    let reached = |st: StatusCode, body: &serde_json::Value| {
        st != StatusCode::METHOD_NOT_ALLOWED && body["error"]["code"] != "api_key.scope_denied"
    };
    // A path no route has fails that test: proves the loop can tell a
    // matched override from a renamed route.
    let update_key = matrix_key(&app, &s, &["update"]).await;
    let (st, body) = guards_bearer(
        &app,
        &update_key,
        "POST",
        &format!("/api/docs/{doc}/no-such-route"),
        None,
    )
    .await;
    assert!(
        !reached(st, &body),
        "a miss looked like a match: {st} {body}"
    );

    for (method, template, scope) in knot_server::auth::scope::OVERRIDES {
        assert_ne!(*scope, knot_storage::Scope::Create, "{template}");
        let key = matrix_key(&app, &s, &[scope.as_str()]).await;
        let uri = template
            .replace("{id}", &doc)
            .replace("{thread_id}", &id)
            .replace("{suggestion_id}", &id)
            .replace("{seq}", "1")
            .replace("{eid}", "1")
            .replace("{format}", "docx");
        assert!(!uri.contains('{'), "unsubstituted parameter in {template}");
        let (st, body) = guards_bearer(&app, &key, method.as_str(), &uri, None).await;
        assert!(
            reached(st, &body),
            "{method} {template} with only `{}`: {st} {body}",
            scope.as_str()
        );
    }
}

/// Move to subpage cuts blocks out of an existing page and opens a new one,
/// so it is an update and a create: a key with only one of the two scopes is
/// denied, naming the other. A key with both reaches the handler (which then
/// refuses the bogus anchors).
#[tokio::test(flavor = "multi_thread")]
async fn move_to_subpage_needs_create_and_update() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let doc = matrix_doc(&app, &s, "page").await;
    let uri = format!("/api/docs/{doc}/move-to-subpage");
    let body = serde_json::json!({"start": "!", "end": "!", "title": "sub"});

    for (held, missing) in [("create", "update"), ("update", "create")] {
        let key = matrix_key(&app, &s, &[held]).await;
        let (st, res) = guards_bearer(&app, &key, "POST", &uri, Some(body.clone())).await;
        assert_scope_denied(st, &res, missing);
    }

    let key = matrix_key(&app, &s, &["create", "update"]).await;
    let (st, res) = guards_bearer(&app, &key, "POST", &uri, Some(body)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{res}");
    assert_eq!(res["error"]["code"], "move.invalid_anchor", "{res}");
}

/// Bots view and restore history entries under their page role, as
/// people do (Rulings): a bot Editor's key with `read`, `update` and
/// `create` reaches the three handlers, which answer for the missing
/// entry (Restore as new page after Duplicate's checks, which a bot
/// editor of a top-level, unrestricted page passes).
#[tokio::test(flavor = "multi_thread")]
async fn a_bot_editor_reaches_history_views_and_restores() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "history-bot@example.com").await;
    let (st, minted) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({
            "name": "ci", "scopes": ["read", "update", "create"], "user_id": bot,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{minted}");
    let key = minted["key"].as_str().unwrap().to_string();
    let doc = matrix_doc(&app, &s, "page").await;

    for (method, uri) in [
        ("GET", format!("/api/docs/{doc}/history/entries/1/view")),
        ("POST", format!("/api/docs/{doc}/history/entries/1/restore")),
    ] {
        let (st, body) = guards_bearer(&app, &key, method, &uri, None).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
        assert_eq!(body["error"]["code"], "history.not_found", "{body}");
    }
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{doc}/history/entries/1/restore-as-new"),
        Some(serde_json::json!({"version_label": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "history.not_found", "{body}");
}

// ---------------------------------------------------------------------------
// A mint racing what revokes keys (S5, S8)
// ---------------------------------------------------------------------------

/// Start `POST /api/auth/api-keys` and deliver its body only when the
/// returned sender fires. Returns once `create_key` starts reading the body,
/// which nothing does before authentication, so whatever runs next happens
/// between the request's authentication and its insert. A request answered
/// or stuck before that point fails here, so a race test cannot mistake a
/// late auth rejection for the store's re-check.
async fn held_create_key(
    app: &axum::Router,
    s: &Session,
) -> (
    tokio::sync::oneshot::Sender<serde_json::Value>,
    tokio::task::JoinHandle<(StatusCode, serde_json::Value)>,
) {
    let (polled_tx, polled_rx) = tokio::sync::oneshot::channel::<()>();
    let (tx, rx) = tokio::sync::oneshot::channel::<serde_json::Value>();
    let stream = futures_util::stream::once(async move {
        polled_tx.send(()).unwrap();
        let body = rx.await.unwrap().to_string();
        Ok::<_, std::io::Error>(axum::body::Bytes::from(body))
    });
    let req = Request::builder()
        .method("POST")
        .uri("/api/auth/api-keys")
        .header("cookie", &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .header("content-type", "application/json")
        .body(Body::from_stream(stream))
        .unwrap();
    let app = app.clone();
    let task = tokio::spawn(async move {
        let r = app.oneshot(req).await.unwrap();
        let st = r.status();
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        (
            st,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    });
    match tokio::time::timeout(std::time::Duration::from_secs(30), polled_rx).await {
        Ok(Ok(())) => (tx, task),
        Ok(Err(_)) => panic!("answered without reading the body: {:?}", task.await),
        Err(_) => panic!("the mint never started reading its body"),
    }
}

async fn live_keys_of(state: &AppState, user: uuid::Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM api_keys
          WHERE user_id = $1 AND revoked_at IS NULL
            AND (expires_at IS NULL OR expires_at > now())",
    )
    .bind(user)
    .fetch_one(state.pool.as_ref().unwrap())
    .await
    .unwrap()
}

async fn change_password(app: &axum::Router, s: &Session, current: &str, new: &str) -> StatusCode {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/password")
                .header("content-type", "application/json")
                .header("cookie", &s.cookie)
                .header("x-csrf-token", &s.csrf)
                .body(Body::from(
                    serde_json::json!({"current": current, "new": new}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

const ALL_SCOPES: [&str; 4] = ["read", "create", "update", "delete"];

/// S5: a stolen cookie that starts a mint before the victim changes the
/// password gets no key that outlives the change.
#[tokio::test(flavor = "multi_thread")]
async fn mint_authenticated_before_a_password_change_is_refused() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let stolen = login(&app, "owner@example.com", "ownerpass1").await;
    let victim = login(&app, "owner@example.com", "ownerpass1").await;
    let owner = user_id(&state, "owner@example.com").await;

    let (tx, held) = held_create_key(&app, &stolen).await;
    assert_eq!(
        change_password(&app, &victim, "ownerpass1", "newpass999").await,
        StatusCode::NO_CONTENT
    );
    tx.send(serde_json::json!({"name": "persist", "scopes": ALL_SCOPES}))
        .unwrap();
    let (st, body) = held.await.unwrap();
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "auth.session_required", "{body}");
    assert_eq!(live_keys_of(&state, owner).await, 0);
}

/// S5: the new hash (whose trigger revokes the keys) and the end of every
/// session commit together. Were they two statements, a mint could run in
/// between: keys already revoked, its session still there.
#[tokio::test(flavor = "multi_thread")]
async fn password_change_commits_the_hash_and_the_session_purge_together() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let owner = user_id(&state, "owner@example.com").await;
    let pool = state.pool.as_ref().unwrap().clone();
    let hash_now = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT password_hash FROM users WHERE id = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let old = hash_now().await;

    // Hold the session rows: the purge has to wait for them.
    let mut lock = knot_storage::begin(&pool).await.unwrap();
    sqlx::query("SELECT 1 FROM sessions WHERE user_id = $1 FOR UPDATE")
        .bind(owner)
        .fetch_all(&mut *lock)
        .await
        .unwrap();
    let change = {
        let app = app.clone();
        let s = Session {
            cookie: s.cookie.clone(),
            csrf: s.csrf.clone(),
        };
        tokio::spawn(async move { change_password(&app, &s, "ownerpass1", "newpass999").await })
    };
    // Time for the change to reach the lock. A body signal, as in
    // held_create_key, would fire before the handler gets there: it reads the
    // body first and hashes the password next. Too short a sleep can only let
    // the checks below pass.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!change.is_finished(), "the purge did not wait for the lock");
    assert_eq!(
        hash_now().await,
        old,
        "the new hash committed while the old sessions were still there"
    );
    lock.commit().await.unwrap();
    assert_eq!(change.await.unwrap(), StatusCode::NO_CONTENT);
    assert_ne!(hash_now().await, old);
}

/// S8: an owner removed while minting a bot key keeps no bot access.
#[tokio::test(flavor = "multi_thread")]
async fn bot_key_mint_by_an_owner_removed_meanwhile_is_refused() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &owner, &state, "bot@example.com").await;
    let (st, body) = send(
        &app,
        &owner,
        "POST",
        "/api/workspace/members",
        Some(
            serde_json::json!({"email": "leaver@example.com", "role": "owner", "password": "ownerpass2"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let leaver_id = user_id(&state, "leaver@example.com").await;
    let leaver = login(&app, "leaver@example.com", "ownerpass2").await;

    let (tx, held) = held_create_key(&app, &leaver).await;
    let (st, body) = send(
        &app,
        &owner,
        "DELETE",
        &format!("/api/workspace/members/{leaver_id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    tx.send(serde_json::json!({"name": "after", "scopes": ALL_SCOPES, "user_id": bot}))
        .unwrap();
    let (st, body) = held.await.unwrap();
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "auth.session_required", "{body}");
    assert_eq!(live_keys_of(&state, bot).await, 0);
}

/// S8: an owner demoted while minting a bot key gets none.
#[tokio::test(flavor = "multi_thread")]
async fn bot_key_mint_by_an_owner_demoted_meanwhile_is_refused() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &owner, &state, "bot@example.com").await;
    let (st, body) = send(
        &app,
        &owner,
        "POST",
        "/api/workspace/members",
        Some(
            serde_json::json!({"email": "second@example.com", "role": "owner", "password": "ownerpass2"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let second_id = user_id(&state, "second@example.com").await;
    let second = login(&app, "second@example.com", "ownerpass2").await;

    let (tx, held) = held_create_key(&app, &second).await;
    let (st, body) = send(
        &app,
        &owner,
        "PATCH",
        &format!("/api/workspace/members/{second_id}"),
        Some(serde_json::json!({"role": "editor"})),
    )
    .await;
    assert!(st.is_success(), "{st} {body}");
    tx.send(serde_json::json!({"name": "after", "scopes": ALL_SCOPES, "user_id": bot}))
        .unwrap();
    let (st, body) = held.await.unwrap();
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.foreign_forbidden", "{body}");
    assert_eq!(live_keys_of(&state, bot).await, 0);
}

/// S8: a member removed while minting their own key gets none, so a
/// re-invite brings nothing back.
#[tokio::test(flavor = "multi_thread")]
async fn own_key_mint_by_a_member_removed_meanwhile_stays_dead_after_reinvite() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let owner = login(&app, "owner@example.com", "ownerpass1").await;
    let ed = add_human(&app, &owner, "ed@example.com", "edpass123").await;
    let ed_id = user_id(&state, "ed@example.com").await;

    let (tx, held) = held_create_key(&app, &ed).await;
    let (st, _) = send(
        &app,
        &owner,
        "DELETE",
        &format!("/api/workspace/members/{ed_id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    tx.send(serde_json::json!({"name": "x", "scopes": ["read"]}))
        .unwrap();
    let (st, body) = held.await.unwrap();
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "auth.session_required", "{body}");

    let (st, body) = send(
        &app,
        &owner,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({"email": "ed@example.com", "role": "editor"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(live_keys_of(&state, ed_id).await, 0);
}

// ---------------------------------------------------------------------------
// Public share links are session-only (S2)
// ---------------------------------------------------------------------------

/// A public link outlives the key, its user's password and membership, so
/// no key may mint one or read the existing tokens. Revoking one is fine.
#[tokio::test(flavor = "multi_thread")]
async fn keys_cannot_mint_or_read_share_links() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let doc = matrix_doc(&app, &s, "secret plans").await;
    let key = matrix_key(&app, &s, &ALL_SCOPES).await;

    let (st, body) =
        guards_bearer(&app, &key, "POST", &format!("/api/docs/{doc}/shares"), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.session_required", "{body}");
    let shares: i64 = sqlx::query_scalar("SELECT count(*) FROM share_tokens")
        .fetch_one(state.pool.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(shares, 0);

    let (st, share) = send(&app, &s, "POST", &format!("/api/docs/{doc}/shares"), None).await;
    assert_eq!(st, StatusCode::CREATED, "{share}");
    let token = share["token"].as_str().unwrap().to_string();
    let (st, body) =
        guards_bearer(&app, &key, "GET", &format!("/api/docs/{doc}/shares"), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.session_required", "{body}");
    assert!(!body.to_string().contains(&token));

    let share_id = share["id"].as_str().unwrap();
    let (st, body) = guards_bearer(
        &app,
        &key,
        "DELETE",
        &format!("/api/docs/{doc}/shares/{share_id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    assert!(
        state
            .shares
            .as_ref()
            .unwrap()
            .find_alive(&token)
            .await
            .unwrap()
            .is_none()
    );
}

/// S2: every session-only row names a real route. A key with every scope
/// is refused on each; were a route renamed, its row would stop matching
/// and the key would reach the handler.
#[tokio::test(flavor = "multi_thread")]
async fn every_session_only_row_matches_a_real_route() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let doc = matrix_doc(&app, &s, "page").await;
    let key = matrix_key(&app, &s, &ALL_SCOPES).await;
    let id = uuid::Uuid::new_v4().to_string();
    for (method, template) in knot_server::auth::scope::SESSION_ONLY {
        let path_id = if template.starts_with("/api/docs/") {
            &doc
        } else {
            &id
        };
        let uri = template
            .replace("{doc_id}", &doc)
            .replace("{id}", path_id)
            .replace("{principal}", &format!("user:{id}"));
        assert!(!uri.contains('{'), "unsubstituted parameter in {template}");
        let body = (*method == axum::http::Method::POST).then(|| serde_json::json!({}));
        let (st, body) = guards_bearer(&app, &key, method.as_str(), &uri, body).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {template}: {body}");
        assert_eq!(
            body["error"]["code"], "api_key.session_required",
            "{method} {template}: {body}"
        );
        // axum serves HEAD from the GET handler. A HEAD answer has no body,
        // so only the status can be checked; the shares row is the one that
        // would answer 200 here if HEAD slipped past the table.
        if *method == axum::http::Method::GET {
            let (st, _) = guards_bearer(&app, &key, "HEAD", &uri, None).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "HEAD {template}");
        }
    }
}

/// S2: a grant or a lifted restriction would survive revoking the key that
/// made it, so no key may change who can reach a page, whatever its scopes
/// and even when its user owns the page. Reading who has access stays open.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_cannot_change_who_can_reach_a_page() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    add_human(&app, &s, "member@example.com", "memberpass1").await;
    let member = user_id(&state, "member@example.com").await;
    let doc = matrix_doc(&app, &s, "page").await;
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("/api/docs/{doc}/grants/user:{member}"),
        Some(serde_json::json!({"role": "viewer", "inherit": true})),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    let key = matrix_key(&app, &s, &ALL_SCOPES).await;
    let grants_uri = format!("/api/docs/{doc}/grants");
    let (_, grants_before) = send(&app, &s, "GET", &grants_uri, None).await;

    for (method, uri, body) in [
        (
            "PUT",
            format!("{grants_uri}/user:{member}"),
            Some(serde_json::json!({"role": "owner", "inherit": true})),
        ),
        ("DELETE", format!("{grants_uri}/user:{member}"), None),
        (
            "PUT",
            format!("/api/docs/{doc}/restricted"),
            Some(serde_json::json!({"restricted": true})),
        ),
    ] {
        let (st, resp) = guards_bearer(&app, &key, method, &uri, body).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {uri}: {resp}");
        assert_eq!(
            resp["error"]["code"], "api_key.session_required",
            "{method} {uri}"
        );
    }

    let (_, grants_after) = send(&app, &s, "GET", &grants_uri, None).await;
    assert_eq!(grants_after, grants_before, "a grant changed");
    let (st, meta) = send(&app, &s, "GET", &format!("/api/docs/{doc}"), None).await;
    assert_eq!(st, StatusCode::OK, "{meta}");
    assert_eq!(meta["restricted"], false, "the page was restricted");

    let (st, body) = guards_bearer(&app, &key, "GET", &grants_uri, None).await;
    assert_eq!(st, StatusCode::OK, "listing grants with a key: {body}");
    let (st, body) =
        guards_bearer(&app, &key, "GET", &format!("/api/docs/{doc}/access"), None).await;
    assert_eq!(st, StatusCode::OK, "reading access with a key: {body}");
}

/// A request carrying a session cookie (and its CSRF token) and an
/// `Authorization` header, as a script with a stale cookie jar sends.
async fn cookie_and_authorization(
    app: &axum::Router,
    s: &Session,
    authorization: &str,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .header("authorization", authorization);
    let body = match body {
        Some(v) => {
            b = b.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let r = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = r.status();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// S9: next to a valid session, the Bearer header still decides the request.
/// A broken key is refused rather than served from the cookie, and a working
/// key keeps its scope limit.
#[tokio::test(flavor = "multi_thread")]
async fn a_bearer_header_wins_over_a_valid_cookie() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let (st, minted) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "ro", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{minted}");
    let key = minted["key"].as_str().unwrap();
    let id = minted["id"].as_str().unwrap();
    let new_doc = serde_json::json!({"title": "by whom"});

    let (st, body) = cookie_and_authorization(
        &app,
        &s,
        &format!("Bearer {key}"),
        "POST",
        "/api/docs",
        Some(new_doc.clone()),
    )
    .await;
    assert_scope_denied(st, &body, "create");

    let (st, body) =
        cookie_and_authorization(&app, &s, "Bearer knot_nope", "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");

    let (st, _) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/auth/api-keys/{id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, body) =
        cookie_and_authorization(&app, &s, &format!("Bearer {key}"), "GET", "/api/docs", None)
            .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "api_key.invalid", "{body}");

    // The cookie alone is still a working session: the refusals above came
    // from the header.
    let (st, body) = send(&app, &s, "POST", "/api/docs", Some(new_doc)).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
}

/// A Bearer token that isn't a knot key, as an auth proxy in front of knot
/// forwards with every request, is ignored: the cookie session answers, as it
/// did before API keys existed, and so do the health checks.
#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_bearer_token_next_to_a_cookie_is_ignored() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let jwt = "Bearer eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ4In0.c2ln";

    let (st, body) = cookie_and_authorization(&app, &s, jwt, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = cookie_and_authorization(
        &app,
        &s,
        jwt,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "through the proxy"})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "a write is served from the cookie: {body}"
    );
    for path in ["/api/healthz", "/api/readyz", "/api/version"] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("authorization", jwt)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{path}");
    }
}

/// S9, over a real socket: the HTTP parser trims trailing whitespace, so
/// `curl -H "Authorization: Bearer $UNSET"` reaches the server as `Bearer`,
/// which an in-process request never shows.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_bearer_over_a_real_socket_is_refused_not_served_from_the_cookie() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let get = |extra_header: String| {
        let cookie = s.cookie.clone();
        async move {
            let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
            let request = format!(
                "GET /api/docs HTTP/1.1\r\nHost: knot.test\r\nCookie: {cookie}\r\n\
                 {extra_header}Connection: close\r\n\r\n"
            );
            conn.write_all(request.as_bytes()).await.unwrap();
            let mut response = String::new();
            conn.read_to_string(&mut response).await.unwrap();
            response
        }
    };

    let control = get(String::new()).await;
    assert!(control.starts_with("HTTP/1.1 200"), "{control}");

    for value in ["Bearer ", "Bearer", "bearer  "] {
        let response = get(format!("Authorization: {value}\r\n")).await;
        assert!(
            response.starts_with("HTTP/1.1 401"),
            "{value:?} was served from the cookie: {response}"
        );
        assert!(
            response.contains("api_key.invalid"),
            "{value:?}: {response}"
        );
    }
}

/// The audit trail must say which key went: a bot can hold up to 50.
#[tokio::test(flavor = "multi_thread")]
async fn the_revoke_audit_row_names_the_key() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let mut ids = Vec::new();
    for name in ["kept", "revoked"] {
        let (st, minted) = send(
            &app,
            &s,
            "POST",
            "/api/auth/api-keys",
            Some(serde_json::json!({"name": name, "scopes": ["read"]})),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{minted}");
        ids.push(minted["id"].as_str().unwrap().to_string());
    }
    let revoked = &ids[1];
    let (st, _) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/auth/api-keys/{revoked}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let data: serde_json::Value =
        sqlx::query_scalar("SELECT data FROM audit_events WHERE action = 'api-key.revoke'")
            .fetch_one(state.pool.as_ref().unwrap())
            .await
            .unwrap();
    assert_eq!(data["key_id"], revoked.as_str());
}

// ---------------------------------------------------------------------------
// Resource bounds and workspace isolation of key management
// ---------------------------------------------------------------------------

/// At most 50 live keys per user; the 51st answers 409 until one goes.
#[tokio::test(flavor = "multi_thread")]
async fn the_51st_live_key_is_refused() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let mint = || {
        send(
            &app,
            &s,
            "POST",
            "/api/auth/api-keys",
            Some(serde_json::json!({"name": "k", "scopes": ["read"]})),
        )
    };
    let mut first = None;
    for i in 0..50 {
        let (st, body) = mint().await;
        assert_eq!(st, StatusCode::CREATED, "key {i}: {body}");
        first.get_or_insert(body["id"].as_str().unwrap().to_string());
    }
    let (st, body) = mint().await;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "api_key.limit_reached", "{body}");

    let (st, _) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/auth/api-keys/{}", first.unwrap()),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, body) = mint().await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
}

/// An owner manages the bots of their own workspace only.
#[tokio::test(flavor = "multi_thread")]
async fn owner_cannot_manage_the_keys_of_another_workspaces_bot() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;

    let wss = state.workspaces.as_ref().unwrap();
    let users = state.users.as_ref().unwrap();
    let other = wss.create("other", "Other").await.unwrap().id;
    let other_owner = users
        .create_local("o2@example.com", "O2", "$h$")
        .await
        .unwrap()
        .id;
    wss.add_member(other, other_owner, WorkspaceRole::Owner)
        .await
        .unwrap();
    let bot = users.create_bot("b2@example.com", "B2").await.unwrap().id;
    wss.add_member(other, bot, WorkspaceRole::Editor)
        .await
        .unwrap();
    let scopes = knot_storage::api_key_store::Scopes::from_names(&["read".to_string()]).unwrap();
    let key = state
        .api_keys
        .as_ref()
        .unwrap()
        .create(knot_storage::api_key_store::NewApiKey {
            workspace_id: other,
            user_id: bot,
            name: "theirs",
            key_hash: &[42u8; 32],
            scopes: &scopes,
            created_by: other_owner,
            expires_at: None,
            session_hash: None,
            root_doc_id: None,
        })
        .await
        .unwrap();

    for (method, uri, body) in [
        ("GET", format!("/api/auth/api-keys?user_id={bot}"), None),
        (
            "POST",
            "/api/auth/api-keys".to_string(),
            Some(serde_json::json!({"name": "mine", "scopes": ["read"], "user_id": bot})),
        ),
        (
            "DELETE",
            format!("/api/auth/api-keys/{}?user_id={bot}", key.id),
            None,
        ),
    ] {
        let (st, resp) = send(&app, &s, method, &uri, body).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {uri}: {resp}");
        assert_eq!(
            resp["error"]["code"], "api_key.foreign_forbidden",
            "{method} {uri}: {resp}"
        );
    }
    assert_eq!(live_keys_of(&state, bot).await, 1, "their bot key stays");
}

// ---------------------------------------------------------------------------
// Grant principals (S4)
// ---------------------------------------------------------------------------

/// Every spelling `Uuid::parse_str` takes for a user (canonical, upper
/// case, simple, braced, urn) names the same principal: a bot owner grant
/// is refused under each, and a grant is stored, and removed, as one
/// canonical row.
#[tokio::test(flavor = "multi_thread")]
async fn grant_principals_are_canonical_whatever_the_uuid_spelling() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "bot@example.com").await;
    let doc = matrix_doc(&app, &s, "page").await;
    let simple = bot.simple().to_string();
    let spellings = [
        bot.to_string(),
        bot.to_string().to_uppercase(),
        simple.clone(),
        simple.to_uppercase(),
        format!("%7B{bot}%7D"),
        format!("urn:uuid:{bot}"),
    ];
    let pool = state.pool.as_ref().unwrap().clone();
    let bot_rows = || {
        let pool = pool.clone();
        let doc = doc.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT principal FROM document_grants
                  WHERE doc_id = $1::uuid AND lower(replace(principal, '-', '')) LIKE '%' || $2 || '%'
                  ORDER BY principal",
            )
            .bind(doc)
            .bind(bot.simple().to_string())
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    let put = |spelling: String, role: &'static str| {
        let uri = format!("/api/docs/{doc}/grants/user:{spelling}");
        let (app, s) = (&app, &s);
        async move {
            send(
                app,
                s,
                "PUT",
                &uri,
                Some(serde_json::json!({"role": role, "inherit": true})),
            )
            .await
        }
    };

    for spelling in &spellings {
        let (st, body) = put(spelling.clone(), "owner").await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{spelling}: {body}");
        assert_eq!(
            body["error"]["code"], "bot.owner_forbidden",
            "{spelling}: {body}"
        );
    }
    assert!(bot_rows().await.is_empty());

    for spelling in &spellings {
        let (st, body) = put(spelling.clone(), "editor").await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{spelling}: {body}");
    }
    assert_eq!(bot_rows().await, vec![format!("user:{bot}")]);

    // Removal takes any spelling too.
    let (st, body) = send(
        &app,
        &s,
        "DELETE",
        &format!(
            "/api/docs/{doc}/grants/user:%7B{}%7D",
            bot.to_string().to_uppercase()
        ),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    assert!(bot_rows().await.is_empty());

    // A row stored under another spelling before canonicalisation is
    // still removed by that spelling.
    let owner = user_id(&state, "owner@example.com").await;
    sqlx::query(
        "INSERT INTO document_grants (doc_id, principal, role, granted_by)
         VALUES ($1::uuid, $2, 'editor', $3)",
    )
    .bind(&doc)
    .bind(format!("user:{simple}"))
    .bind(owner)
    .execute(&pool)
    .await
    .unwrap();
    let (st, body) = send(
        &app,
        &s,
        "DELETE",
        &format!("/api/docs/{doc}/grants/user:{simple}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    assert!(bot_rows().await.is_empty());
}

// ---------------------------------------------------------------------------
// Bots and restricted subtrees: template, duplicate (S4)
// ---------------------------------------------------------------------------

/// A page from a template inside a restricted subtree (policy), a copy of a
/// restricted page and a copy of a tree holding one (each copy would give the
/// bot an owner grant): each is a clean 403, the copies before the KB002
/// trigger.
#[tokio::test(flavor = "multi_thread")]
async fn bot_is_refused_template_into_restricted_and_restricted_duplicates() {
    let mut state = state_with_owner("owner@example.com", "ownerpass1").await;
    matrix_wire_rooms(&mut state).await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "bot@example.com").await;
    let key = guards_mint_all_scopes_key(&state, bot).await;

    let restrict_and_grant = |doc: String| {
        let app = app.clone();
        let s = Session {
            cookie: s.cookie.clone(),
            csrf: s.csrf.clone(),
        };
        async move {
            let (st, body) = send(
                &app,
                &s,
                "PUT",
                &format!("/api/docs/{doc}/restricted"),
                Some(serde_json::json!({"restricted": true})),
            )
            .await;
            assert_eq!(st, StatusCode::OK, "{body}");
            let (st, body) = send(
                &app,
                &s,
                "PUT",
                &format!("/api/docs/{doc}/grants/user:{bot}"),
                Some(serde_json::json!({"role": "editor", "inherit": true})),
            )
            .await;
            assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
        }
    };
    let secret = matrix_doc(&app, &s, "secret").await;
    restrict_and_grant(secret.clone()).await;

    // 1. From a template into the restricted subtree.
    let tpl = matrix_doc(&app, &s, "tpl").await;
    let (st, body) = send(
        &app,
        &s,
        "POST",
        &format!("/api/docs/{tpl}/template"),
        Some(serde_json::json!({"is_template": true})),
    )
    .await;
    assert!(st.is_success(), "{st} {body}");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/from-template/{tpl}"),
        Some(serde_json::json!({"parent_id": secret})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");

    // 2. A copy of the restricted page itself.
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{secret}/duplicate"),
        Some(serde_json::json!({"include_subpages": false})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");

    // 3. A copy of an open tree with a restricted subpage.
    let top = matrix_doc(&app, &s, "top").await;
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "inner", "parent_id": top})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let inner = body["id"].as_str().unwrap().to_string();
    restrict_and_grant(inner).await;
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{top}/duplicate"),
        Some(serde_json::json!({"include_subpages": true})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "bot.restricted_forbidden", "{body}");

    // 4. Nothing was created.
    let docs: i64 = sqlx::query_scalar("SELECT count(*) FROM documents")
        .fetch_one(state.pool.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(docs, 4, "secret, tpl, top, inner");
}

// ---------------------------------------------------------------------------
// last_used_at through a real request
// ---------------------------------------------------------------------------

/// Catches the loader no longer touching the key that authenticated. The
/// touch is fire-and-forget, so the listing is polled, with a bound.
#[tokio::test(flavor = "multi_thread")]
async fn a_bearer_request_shows_up_as_last_used_at_in_the_listing() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let key = matrix_key(&app, &s, &["read"]).await;

    let (st, body) = send(&app, &s, "GET", "/api/auth/api-keys", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body[0]["last_used_at"], serde_json::Value::Null, "{body}");

    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let (st, body) = send(&app, &s, "GET", "/api/auth/api-keys", None).await;
        assert_eq!(st, StatusCode::OK, "{body}");
        if !body[0]["last_used_at"].is_null() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "last_used_at stayed null: {body}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

// ---------------------------------------------------------------------------
// Scopes only narrow what the key's user may do
// ---------------------------------------------------------------------------

/// The ids of a list of objects under `field`, sorted.
fn sorted_ids(items: &serde_json::Value, field: &str) -> Vec<String> {
    let mut ids: Vec<String> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item[field].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

/// Catches a key's scopes standing in for its user's rights: a viewer's
/// every-scope key writing, or a key reading, listing or finding a restricted
/// page its user has no grant on.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_stays_limited_by_its_users_role_and_page_acl() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;

    // A viewer bot's key reads, and its scopes do not make it an editor.
    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/workspace/members",
        Some(serde_json::json!({
            "email": "viewer-bot@example.com", "role": "viewer", "kind": "bot"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let viewer = user_id(&state, "viewer-bot@example.com").await;
    let viewer_key = guards_mint_all_scopes_key(&state, viewer).await;
    let open = matrix_doc(&app, &s, "zanzibar open").await;
    let open_uri = format!("/api/docs/{open}");

    let (st, body) = guards_bearer(&app, &viewer_key, "GET", &open_uri, None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = guards_bearer(
        &app,
        &viewer_key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "nope"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "acl.editor_required", "{body}");
    let (st, body) = guards_bearer(
        &app,
        &viewer_key,
        "PATCH",
        &open_uri,
        Some(serde_json::json!({"title": "renamed"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "acl.editor_required", "{body}");
    let (st, meta) = send(&app, &s, "GET", &open_uri, None).await;
    assert_eq!(st, StatusCode::OK, "{meta}");
    assert_eq!(meta["title"], "zanzibar open", "the page was renamed");

    // An editor bot's key reaches a page until it is restricted.
    let bot = invite_bot(&app, &s, &state, "bot@example.com").await;
    let key = guards_mint_all_scopes_key(&state, bot).await;
    let member = add_human(&app, &s, "member@example.com", "memberpass1").await;
    let secret = matrix_doc(&app, &s, "zanzibar secret").await;
    let secret_uri = format!("/api/docs/{secret}");
    let search_uri = "/api/search?q=zanzibar";
    let mut both = vec![open.clone(), secret.clone()];
    both.sort();

    let (st, body) = guards_bearer(&app, &key, "GET", &secret_uri, None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (_, listed) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(sorted_ids(&listed, "id"), both, "{listed}");
    let (_, found) = guards_bearer(&app, &key, "GET", search_uri, None).await;
    assert_eq!(sorted_ids(&found["results"], "doc_id"), both, "{found}");

    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("{secret_uri}/restricted"),
        Some(serde_json::json!({"restricted": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");

    // The same answer a session user with no grant gets.
    let (st, session_body) = send(&app, &member, "GET", &secret_uri, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{session_body}");
    assert_eq!(session_body["error"]["code"], "acl.no_grant");
    let (st, key_body) = guards_bearer(&app, &key, "GET", &secret_uri, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{key_body}");
    assert_eq!(key_body, session_body);

    let (st, listed) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "{listed}");
    assert_eq!(sorted_ids(&listed, "id"), [open.as_str()], "{listed}");
    let (st, found) = guards_bearer(&app, &key, "GET", search_uri, None).await;
    assert_eq!(st, StatusCode::OK, "{found}");
    assert_eq!(
        sorted_ids(&found["results"], "doc_id"),
        [open.as_str()],
        "{found}"
    );

    // The missing grant was the reason.
    let (st, body) = send(
        &app,
        &s,
        "PUT",
        &format!("{secret_uri}/grants/user:{bot}"),
        Some(serde_json::json!({"role": "viewer", "inherit": true})),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{body}");
    let (st, body) = guards_bearer(&app, &key, "GET", &secret_uri, None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
}

// ---------------------------------------------------------------------------
// Subtree-scoped keys (S10)
// ---------------------------------------------------------------------------

/// A key limited to `root` with the given scopes.
async fn subtree_key(app: &axum::Router, s: &Session, root: &str, scopes: &[&str]) -> String {
    let (st, body) = send(
        app,
        s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "subtree", "scopes": scopes, "root_doc_id": root})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["root_doc_id"], root);
    body["key"].as_str().unwrap().to_string()
}

/// A page under `parent`, created through the session.
async fn child_doc(app: &axum::Router, s: &Session, parent: &str, title: &str) -> String {
    let (st, body) = send(
        app,
        s,
        "POST",
        "/api/docs",
        Some(serde_json::json!({ "title": title, "parent_id": parent })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn subtree_key_reaches_only_its_subtree() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let top = matrix_doc(&app, &s, "top").await;
    let root = child_doc(&app, &s, &top, "root").await;
    let child = child_doc(&app, &s, &root, "child").await;
    let sibling = child_doc(&app, &s, &top, "sibling").await;
    let key = subtree_key(&app, &s, &root, &["read", "create", "update"]).await;

    for inside in [&root, &child] {
        let (st, body) =
            guards_bearer(&app, &key, "GET", &format!("/api/docs/{inside}"), None).await;
        assert_eq!(st, StatusCode::OK, "{inside}: {body}");
    }
    for outside in [&top, &sibling] {
        let (st, body) =
            guards_bearer(&app, &key, "GET", &format!("/api/docs/{outside}"), None).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{outside}: {body}");
    }
    // The root's parent is outside: blanked, not leaked.
    let (_, body) = guards_bearer(&app, &key, "GET", &format!("/api/docs/{root}"), None).await;
    assert!(body["parent_id"].is_null(), "{body}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "PATCH",
        &format!("/api/docs/{child}"),
        Some(serde_json::json!({"title": "renamed"})),
    )
    .await;
    assert!(st.is_success(), "{body}");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "PATCH",
        &format!("/api/docs/{sibling}"),
        Some(serde_json::json!({"title": "renamed"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "new", "parent_id": child})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "new", "parent_id": sibling})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");

    // The tree lists the subtree only.
    let (st, body) = guards_bearer(&app, &key, "GET", "/api/docs", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let listed: Vec<&str> = body
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert!(
        listed.contains(&root.as_str()) && listed.contains(&child.as_str()),
        "{body}"
    );
    assert!(
        !listed.contains(&top.as_str()) && !listed.contains(&sibling.as_str()),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn subtree_key_mint_needs_a_readable_root_and_lists_it() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let root = matrix_doc(&app, &s, "Project X").await;

    let (st, body) = send(
        &app,
        &s,
        "POST",
        "/api/auth/api-keys",
        Some(serde_json::json!({"name": "k", "scopes": ["read"],
                                "root_doc_id": uuid::Uuid::new_v4()})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "doc.not_found");

    subtree_key(&app, &s, &root, &["read"]).await;
    let (st, body) = send(&app, &s, "GET", "/api/auth/api-keys", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let listed = body
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["name"] == "subtree")
        .unwrap();
    assert_eq!(listed["root_doc_id"], root);
    assert_eq!(listed["root_title"], "Project X");
}

#[tokio::test(flavor = "multi_thread")]
async fn bot_subtree_key_needs_a_root_the_bot_can_read() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let bot = invite_bot(&app, &s, &state, "bot@example.com").await;
    let secret = matrix_doc(&app, &s, "secret").await;
    restrict_doc(&app, &s, &secret).await;
    let open = matrix_doc(&app, &s, "open").await;

    let mint = |root: String| {
        send(
            &app,
            &s,
            "POST",
            "/api/auth/api-keys",
            Some(serde_json::json!({"name": "b", "scopes": ["read"],
                                "user_id": bot, "root_doc_id": root})),
        )
    };
    let (st, body) = mint(secret).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "doc.not_found");
    let (st, body) = mint(open).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
}

/// S10: every SUBTREE_DENIED path names a real route and refuses a subtree
/// key with every scope, whatever the method.
#[tokio::test(flavor = "multi_thread")]
async fn every_subtree_denied_route_refuses_a_subtree_key() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let root = matrix_doc(&app, &s, "root").await;
    let key = subtree_key(&app, &s, &root, &ALL_SCOPES).await;
    let id = uuid::Uuid::new_v4().to_string();
    for template in knot_server::auth::scope::SUBTREE_DENIED {
        let uri = template.replace("{id}", &id);
        for method in ["GET", "POST", "PATCH", "DELETE"] {
            let body = (method != "GET").then(|| serde_json::json!({}));
            let (st, body) = guards_bearer(&app, &key, method, &uri, body).await;
            if st == StatusCode::METHOD_NOT_ALLOWED {
                continue;
            }
            assert_eq!(st, StatusCode::FORBIDDEN, "{method} {template}: {body}");
            assert!(
                body["error"]["code"] == "api_key.subtree_denied"
                    || body["error"]["code"] == "api_key.session_required",
                "{method} {template}: {body}"
            );
        }
    }
    // An unscoped key still reaches them, as before.
    let unscoped = matrix_key(&app, &s, &["read"]).await;
    let (st, body) = guards_bearer(&app, &unscoped, "GET", "/api/workspace/templates", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
}

/// S10: `SUBTREE_OK` is keyed by method and enforced as an allow-list, and the
/// real router is the source of truth. For every path in the table and each
/// of GET/POST/PUT/PATCH/DELETE, with a key WITHOUT a root: a method without
/// a row has no handler (405), so nothing new can appear unnoticed; a method
/// with a row is a real route (not 405, which also catches stale rows). With
/// a subtree key: a method without a row is `403 api_key.subtree_denied`
/// (before the router sees it), a listed row never is.
#[tokio::test(flavor = "multi_thread")]
async fn subtree_ok_rows_match_the_real_router_methods() {
    use axum::http::Method;
    use knot_server::auth::scope::SUBTREE_OK;
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let root = matrix_doc(&app, &s, "root").await;
    let key = subtree_key(&app, &s, &root, &ALL_SCOPES).await;
    let plain = matrix_key(&app, &s, &ALL_SCOPES).await;
    let id = uuid::Uuid::new_v4().to_string();
    let mut paths: Vec<&str> = SUBTREE_OK.iter().map(|(_, p)| *p).collect();
    paths.sort_unstable();
    paths.dedup();
    for template in paths {
        let uri_for = |inner: &str| {
            template
                .replace("{id}", inner)
                .replace("{doc_id}", inner)
                .replace("{principal}", &format!("user:{id}"))
                .replace("{seq}", "1")
                .replace("{eid}", "1")
                .replace("{item_index}", "0")
                .replace("{format}", "md")
                .replace("{emoji}", "x")
                .replace("{code}", "abc")
                .replace("{thread_id}", &id)
                .replace("{comment_id}", &id)
                .replace("{share_id}", &id)
                .replace("{suggestion_id}", &id)
                .replace("{reply_id}", &id)
        };
        assert!(
            !uri_for(&id).contains('{'),
            "unsubstituted parameter in {template}"
        );
        for method in [
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ] {
            // A fresh page each time: archive, purge and restore would
            // otherwise change what the next request meets.
            let inner = child_doc(&app, &s, &root, "inner").await;
            let uri = uri_for(&inner);
            let other = child_doc(&app, &s, &root, "other").await;
            let other_uri = uri_for(&other);
            let listed = SUBTREE_OK
                .iter()
                .any(|(m, p)| *m == method && *p == template);
            // A create needs a parent inside the subtree: at the top level the
            // handler itself answers `subtree_denied`, not the middleware
            // under test.
            let body = (method != Method::GET).then(|| serde_json::json!({ "parent_id": root }));
            let (st, sub_body) =
                guards_bearer(&app, &key, method.as_str(), &uri, body.clone()).await;
            let denied = sub_body["error"]["code"] == "api_key.subtree_denied";
            if listed {
                assert!(
                    !denied,
                    "{method} {template} is a SUBTREE_OK row: {st} {sub_body}"
                );
            } else if matches!(
                template,
                "/api/healthz" | "/api/readyz" | "/api/version" | "/api/mcp"
            ) {
                // Mounted outside the scope layer (see `lib.rs` and
                // `routes::api::router`), so the router answers: no handler,
                // 405.
                assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED, "{method} {template}");
            } else {
                assert!(
                    st == StatusCode::FORBIDDEN && denied,
                    "{method} {template} has no SUBTREE_OK row: {st} {sub_body}"
                );
            }
            let (st, body) = guards_bearer(&app, &plain, method.as_str(), &other_uri, body).await;
            if listed {
                assert_ne!(
                    st,
                    StatusCode::METHOD_NOT_ALLOWED,
                    "stale SUBTREE_OK row {method} {template}: {body}"
                );
            } else {
                assert_eq!(
                    st,
                    StatusCode::METHOD_NOT_ALLOWED,
                    "{method} {template} has a handler but no SUBTREE_OK row: {body}"
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn subtree_key_cannot_reach_the_top_level_or_move_its_root() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let top = matrix_doc(&app, &s, "top").await;
    let root = child_doc(&app, &s, &top, "root").await;
    let child = child_doc(&app, &s, &root, "child").await;
    let key = subtree_key(&app, &s, &root, &ALL_SCOPES).await;
    let denied = |st: StatusCode, body: &serde_json::Value| {
        st == StatusCode::FORBIDDEN && body["error"]["code"] == "api_key.subtree_denied"
    };

    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        "/api/docs",
        Some(serde_json::json!({"title": "top-level"})),
    )
    .await;
    assert!(denied(st, &body), "create at top level: {st} {body}");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{child}/move"),
        Some(serde_json::json!({"parent_id": null})),
    )
    .await;
    assert!(denied(st, &body), "move to top level: {st} {body}");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{root}/move"),
        Some(serde_json::json!({"parent_id": top})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "move root under its parent: {body}"
    );
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{root}/duplicate"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "duplicate root next to itself: {body}"
    );
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{child}/duplicate"),
        Some(serde_json::json!({})),
    )
    .await;
    assert!(st.is_success(), "duplicate inside: {body}");

    // A key rooted at a top-level page cannot copy it either.
    let top_key = subtree_key(&app, &s, &top, &ALL_SCOPES).await;
    let (st, body) = guards_bearer(
        &app,
        &top_key,
        "POST",
        &format!("/api/docs/{top}/duplicate"),
        Some(serde_json::json!({})),
    )
    .await;
    assert!(denied(st, &body), "duplicate a top-level root: {st} {body}");

    // Search stays inside too.
    let (st, body) = guards_bearer(&app, &key, "GET", "/api/search?q=top", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        !body.to_string().contains(&top),
        "search leaked the parent: {body}"
    );
}

/// S10: restore puts a page at the top level when its parent is still
/// archived; a subtree key may not do that, but restores under a live parent.
#[tokio::test(flavor = "multi_thread")]
async fn subtree_key_cannot_restore_a_page_to_the_top_level() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let top = matrix_doc(&app, &s, "top").await;
    let root = child_doc(&app, &s, &top, "root").await;
    let a = child_doc(&app, &s, &root, "a").await;
    let b = child_doc(&app, &s, &a, "b").await;
    let key = subtree_key(&app, &s, &root, &ALL_SCOPES).await;

    for id in [&b, &a] {
        let (st, body) =
            guards_bearer(&app, &key, "DELETE", &format!("/api/docs/{id}"), None).await;
        assert!(st.is_success(), "archive: {st} {body}");
    }
    let (st, body) =
        guards_bearer(&app, &key, "POST", &format!("/api/docs/{b}/restore"), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.subtree_denied", "{body}");
    // B is still archived: its restore as the owner is still a restore root.
    let (st, body) = send(&app, &s, "GET", &format!("/api/docs/{b}"), None).await;
    assert!(
        st == StatusCode::OK && !body["archived_at"].is_null(),
        "B must stay archived: {st} {body}"
    );

    // With the parent live again, the key restores under it.
    let (st, body) =
        guards_bearer(&app, &key, "POST", &format!("/api/docs/{a}/restore"), None).await;
    assert!(st.is_success(), "restore under a live parent: {st} {body}");
}

/// S10: Restore as new page runs Duplicate's destination check before any
/// replay, so with no entry to copy the answer still shows where the copy
/// would go: beside the root is outside (404), beside a top-level root is
/// the top level (403 `api_key.subtree_denied`), beside a page inside
/// passes and only the missing entry answers. The 201 cases live in
/// `history_view_integration.rs` and `move_to_subpage_integration.rs`.
#[tokio::test(flavor = "multi_thread")]
async fn subtree_key_restores_as_new_only_beside_pages_inside() {
    let state = state_with_owner("owner@example.com", "ownerpass1").await;
    let app = router_with_state(state.clone());
    let s = login(&app, "owner@example.com", "ownerpass1").await;
    let top = matrix_doc(&app, &s, "top").await;
    let root = child_doc(&app, &s, &top, "root").await;
    let inside = child_doc(&app, &s, &root, "inside").await;
    let key = subtree_key(&app, &s, &root, &ALL_SCOPES).await;
    let top_key = subtree_key(&app, &s, &top, &ALL_SCOPES).await;
    let restore_as_new = |key: String, doc: String| {
        let app = app.clone();
        async move {
            guards_bearer(
                &app,
                &key,
                "POST",
                &format!("/api/docs/{doc}/history/entries/1/restore-as-new"),
                Some(serde_json::json!({"version_label": "x"})),
            )
            .await
        }
    };

    let (st, body) = restore_as_new(key.clone(), root.clone()).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "doc.not_found", "{body}");
    let (st, body) = restore_as_new(top_key, top.clone()).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "api_key.subtree_denied", "{body}");
    let (st, body) = restore_as_new(key.clone(), inside).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "history.not_found", "{body}");
    // A page outside is out of reach before any of that.
    let (st, body) = restore_as_new(key.clone(), top.clone()).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "acl.no_grant", "{body}");
    let (st, body) = guards_bearer(
        &app,
        &key,
        "POST",
        &format!("/api/docs/{top}/move-to-subpage"),
        Some(serde_json::json!({"start": "", "end": "", "title": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "acl.no_grant", "{body}");
}
