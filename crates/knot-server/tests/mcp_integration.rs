//! `POST /api/mcp`: the protocol, who may connect, and that each tool call is
//! held to the API key's scopes, pages and rate limits.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use knot_auth::api_key::{ApiKeySecret, hash};
use knot_auth::{Hasher, Throttle};
use knot_server::{AppState, router_with_state};
use knot_storage::{
    NewApiKey, PgSnapshotStore, PgUpdatesStore, Scopes, WorkspaceRole, sort_key_between,
};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

const KEY: &[u8] = b"test-key-32-bytes-aaaaaaaaaaaaaa";
const ALL_SCOPES: &[&str] = &["read", "create", "update", "delete"];

struct Fixture {
    state: AppState,
    app: axum::Router,
    workspace: Uuid,
    user: Uuid,
}

/// A workspace with one editor (whose keys the tests mint) and live rooms.
async fn fixture() -> Fixture {
    fixture_with(|_| {}).await
}

async fn fixture_with(configure: impl FnOnce(&mut knot_config::Config)) -> Fixture {
    let db = knot_test_support::fresh_db().await;
    let mut state = AppState::with_pool(db.pool.clone());
    state.hasher = Arc::new(Hasher::fast_for_tests());
    state.throttle = Arc::new(Throttle::new());
    state.session_key = KEY.to_vec();
    state.base_url = "https://knot.example.com".into();
    let mut config = (*state.config).clone();
    configure(&mut config);
    state.config = Arc::new(config);

    let bus = Arc::new(knot_crdt::PgBus::connect(&db.url).await.unwrap());
    state.rooms_v2 = Some(Arc::new(knot_crdt::Rooms::new(
        Arc::new(knot_crdt::YrsEngine),
        bus.clone(),
        Arc::new(PgUpdatesStore::new(db.pool.clone())),
        Arc::new(PgSnapshotStore::new(db.pool.clone())),
        knot_crdt::SnapshotPolicy {
            every_n: 1000,
            idle: Duration::from_secs(3600),
        },
        Duration::from_secs(3600),
    )));
    state.bus = Some(bus);

    let workspaces = state.workspaces.clone().unwrap();
    let workspace = workspaces.create("default", "Workspace").await.unwrap().id;
    let password = state.hasher.hash("hunter22").unwrap();
    let user = state
        .users
        .as_ref()
        .unwrap()
        .create_local("agent@example.com", "Agent", &password)
        .await
        .unwrap()
        .id;
    workspaces
        .add_member(workspace, user, WorkspaceRole::Editor)
        .await
        .unwrap();
    Fixture {
        app: router_with_state(state.clone()),
        state,
        workspace,
        user,
    }
}

impl Fixture {
    async fn key(&self, scopes: &[&str], root_doc_id: Option<Uuid>) -> String {
        let names: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
        let secret = ApiKeySecret::generate();
        self.state
            .api_keys
            .as_ref()
            .unwrap()
            .create(NewApiKey {
                workspace_id: self.workspace,
                user_id: self.user,
                name: "agent",
                key_hash: &hash(secret.as_str(), KEY),
                scopes: &Scopes::from_names(&names).unwrap(),
                created_by: self.user,
                expires_at: None,
                session_hash: None,
                root_doc_id,
            })
            .await
            .unwrap();
        secret.as_str().to_string()
    }

    async fn page(&self, parent: Option<Uuid>, title: &str) -> Uuid {
        let docs = self.state.docs.as_ref().unwrap();
        let last = docs.siblings(self.workspace, parent).await.unwrap().pop();
        let sort_key = sort_key_between(last.as_ref().map(|d| d.sort_key.as_str()), None);
        docs.create(self.workspace, parent, title, &sort_key, self.user)
            .await
            .unwrap()
            .id
    }

    async fn page_count(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM documents")
            .fetch_one(self.state.pool.as_ref().unwrap())
            .await
            .unwrap()
    }

    /// POSTs `body` with `headers`; the answer's status and JSON.
    async fn post(&self, headers: &[(&str, &str)], body: impl Into<Body>) -> (StatusCode, Value) {
        let mut request = Request::post("/api/mcp").header("content-type", "application/json");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(body.into()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn rpc(&self, key: &str, method: &str, params: Value) -> Value {
        let body = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        let bearer = format!("Bearer {key}");
        let headers = [
            ("authorization", bearer.as_str()),
            ("mcp-protocol-version", "2025-11-25"),
        ];
        let (status, answer) = self.post(&headers, body.to_string()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["id"], 7);
        answer
    }

    /// Calls a tool; its text blocks, as `Err` when the tool failed.
    async fn tool(&self, key: &str, name: &str, args: Value) -> Result<Vec<String>, String> {
        let params = json!({ "name": name, "arguments": args });
        let answer = self.rpc(key, "tools/call", params).await;
        let result = &answer["result"];
        let texts: Vec<String> = result["content"]
            .as_array()
            .unwrap_or_else(|| panic!("no content: {answer}"))
            .iter()
            .map(|block| block["text"].as_str().unwrap().to_string())
            .collect();
        match result["isError"].as_bool() {
            Some(false) => Ok(texts),
            Some(true) => Err(texts.join("\n")),
            None => panic!("no isError: {answer}"),
        }
    }

    /// [`Self::tool`] for the tools that answer JSON in their first block.
    async fn tool_json(&self, key: &str, name: &str, args: Value) -> Value {
        let texts = self.tool(key, name, args).await.unwrap();
        serde_json::from_str(&texts[0]).unwrap_or_else(|e| panic!("{e}: {texts:?}"))
    }
}

fn titles(pages: &Value) -> Vec<&str> {
    let pages = pages.as_array().unwrap();
    pages.iter().map(|p| p["title"].as_str().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn speaks_the_protocol() {
    let f = fixture().await;
    let key = f.key(ALL_SCOPES, None).await;

    // The client's version when it is spoken here, else the newest one.
    for (asked, answered) in [
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2024-11-05", "2025-11-25"),
    ] {
        let answer = f
            .rpc(&key, "initialize", json!({ "protocolVersion": asked }))
            .await;
        assert_eq!(answer["result"]["protocolVersion"], answered);
        assert_eq!(answer["result"]["serverInfo"]["name"], "knot");
        assert!(answer["result"]["capabilities"]["tools"].is_object());
    }
    assert_eq!(f.rpc(&key, "ping", json!({})).await["result"], json!({}));
    let unknown = f.rpc(&key, "resources/list", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);
    let unknown = f.rpc(&key, "tools/call", json!({ "name": "nope" })).await;
    assert_eq!(unknown["error"]["code"], -32602);

    let listed = f.rpc(&key, "tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "search",
            "list_pages",
            "read_page",
            "create_page",
            "append_to_page",
            "add_comment"
        ]
    );
    assert!(tools.iter().all(|t| t["inputSchema"]["type"] == "object"));

    let bearer = format!("Bearer {key}");
    let auth = ("authorization", bearer.as_str());
    let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let (status, body) = f.post(&[auth], notification.to_string()).await;
    assert_eq!((status, body), (StatusCode::ACCEPTED, Value::Null));
    for (body, code) in [
        ("{", -32700),
        ("[]", -32600),
        (r#"{"id":null,"method":"ping"}"#, -32600),
    ] {
        let (status, answer) = f.post(&[auth], body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer["error"]["code"], code, "{body}");
    }
    // A client of the newer revision falls back to `initialize` on a 400
    // without one of that revision's error codes.
    let discover = json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover" });
    let newer = ("mcp-protocol-version", "2026-07-28");
    let (status, answer) = f.post(&[auth, newer], discover.to_string()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"]["code"], -32600);

    // No stream to open.
    let get = Request::get("/api/mcp").header("authorization", &bearer);
    let response = f
        .app
        .clone()
        .oneshot(get.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test(flavor = "multi_thread")]
async fn tells_agents_how_to_link_pages() {
    let f = fixture().await;
    let key = f.key(ALL_SCOPES, None).await;
    let link_form = "[Title](knot://doc/<id>)";

    let initialized = f
        .rpc(
            &key,
            "initialize",
            json!({ "protocolVersion": "2025-11-25" }),
        )
        .await;
    let instructions = initialized["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains(link_form), "{instructions}");

    let listed = f.rpc(&key, "tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    for tool_name in ["create_page", "append_to_page"] {
        let tool = tools.iter().find(|t| t["name"] == tool_name).unwrap();
        let description = tool["description"].as_str().unwrap();
        assert!(
            description.contains(link_form),
            "{tool_name}: {description}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_api_key_connects() {
    let f = fixture().await;
    let key = f.key(&["read"], None).await;
    let bearer = format!("Bearer {key}");
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();

    let (status, body) = f.post(&[], ping.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "api_key.required");

    let login = json!({ "email": "agent@example.com", "password": "hunter22" });
    let request = Request::post("/auth/login").header("content-type", "application/json");
    let response = f
        .app
        .clone()
        .oneshot(request.body(Body::from(login.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let cookies: Vec<&str> = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|c| c.to_str().unwrap().split(';').next().unwrap())
        .collect();
    let (status, body) = f
        .post(&[("cookie", &cookies.join("; "))], ping.clone())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a session: {body}");
    assert_eq!(body["error"]["code"], "api_key.required");

    let dead = format!("Bearer {}", ApiKeySecret::generate().as_str());
    let (status, body) = f.post(&[("authorization", &dead)], ping.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "api_key.invalid");

    for (origin, expected) in [
        ("https://knot.example.com", StatusCode::OK),
        ("https://evil.example.com", StatusCode::FORBIDDEN),
        ("null", StatusCode::FORBIDDEN),
    ] {
        let headers = [("authorization", bearer.as_str()), ("origin", origin)];
        let (status, _) = f.post(&headers, ping.clone()).await;
        assert_eq!(status, expected, "{origin}");
    }
}

/// What the endpoint is for: one agent writes down what it learned, and
/// another finds it.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_writes_what_another_finds() {
    let f = fixture().await;
    let writer = f.key(&["read", "create", "update"], None).await;
    let reader = f.key(&["read"], None).await;
    let area = f.page(None, "Betrieb").await;

    let created = f
        .tool_json(
            &writer,
            "create_page",
            json!({
                "title": "Schlüssel rotieren",
                "markdown": "Der Übergabe-Schlüssel liegt im Tresor.",
                "parent_id": area,
            }),
        )
        .await;
    let page = &created["page_id"];
    for note in ["erst prüfen", "dann tauschen"] {
        f.tool(
            &writer,
            "append_to_page",
            json!({ "page_id": page, "markdown": note }),
        )
        .await
        .unwrap();
    }

    let hits = f
        .tool_json(&reader, "search", json!({ "query": "Übergabe Tresor" }))
        .await;
    assert_eq!(titles(&hits), ["Schlüssel rotieren"]);
    assert_eq!(hits[0]["page_id"], *page);
    let snippet = hits[0]["snippet"].as_str().unwrap();
    assert!(snippet.contains("Tresor") && !snippet.contains("<b>"));
    let url = format!("https://knot.example.com/doc/{}", page.as_str().unwrap());
    assert_eq!(hits[0]["url"], url);
    let nothing = f
        .tool(&reader, "search", json!({ "query": "xyzzy" }))
        .await
        .unwrap();
    assert!(nothing[0].starts_with("No page matches"), "{nothing:?}");

    let read = f
        .tool(&reader, "read_page", json!({ "page_id": page }))
        .await
        .unwrap();
    assert!(read[0].contains("Schlüssel rotieren"), "{read:?}");
    let lines: Vec<&str> = read[1].lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(
        lines,
        [
            "Der Übergabe-Schlüssel liegt im Tresor.",
            "erst prüfen",
            "dann tauschen"
        ]
    );

    let top = f.tool_json(&reader, "list_pages", json!({})).await;
    assert_eq!(
        top,
        json!([{ "page_id": area, "title": "Betrieb", "subpages": 1 }])
    );
    let below = f
        .tool_json(&reader, "list_pages", json!({ "parent_id": area }))
        .await;
    assert_eq!(titles(&below), ["Schlüssel rotieren"]);

    f.tool(
        &writer,
        "add_comment",
        json!({ "page_id": page, "text": "Stimmt das noch?" }),
    )
    .await
    .unwrap();
    let comments = f.state.comments.as_ref().unwrap();
    let page: Uuid = page.as_str().unwrap().parse().unwrap();
    let stored = comments.list(page, true).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].body, "Stimmt das noch?");
    assert_eq!(stored[0].author_id, f.user);
}

/// Each tool needs the scopes of the API calls it makes, and a refused one
/// writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn tools_are_held_to_the_keys_scopes() {
    let f = fixture().await;
    let page = f.page(None, "Page").await;
    let read = f.key(&["read"], None).await;
    let create = f.key(&["create"], None).await;

    let append = json!({ "page_id": page, "markdown": "x" });
    let comment = json!({ "page_id": page, "text": "x" });
    let new_page = json!({ "title": "New", "markdown": "x" });
    for (key, tool, args, scope) in [
        (&read, "create_page", json!({ "title": "New" }), "create"),
        (&read, "append_to_page", append, "update"),
        (&read, "add_comment", comment, "create"),
        // The page alone needs only `create`, its content `update` as well.
        (&create, "create_page", new_page, "update"),
        (&create, "search", json!({ "query": "Page" }), "read"),
        (&create, "list_pages", json!({}), "read"),
        (&create, "read_page", json!({ "page_id": page }), "read"),
    ] {
        let refused = f.tool(key, tool, args).await.unwrap_err();
        assert!(refused.contains(&format!("`{scope}`")), "{tool}: {refused}");
    }
    assert_eq!(f.page_count().await, 1);
    f.tool(&create, "create_page", json!({ "title": "Empty" }))
        .await
        .unwrap();
    assert_eq!(f.page_count().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_reach_only_the_pages_the_key_does() {
    let f = fixture().await;
    let root = f.page(None, "Project").await;
    let inside = f.page(Some(root), "Inside").await;
    let outside = f.page(None, "Outside").await;
    // Restricted by somebody else: the key's user has no access.
    let other = f
        .state
        .users
        .as_ref()
        .unwrap()
        .create_local("owner@example.com", "Owner", "$h$")
        .await
        .unwrap()
        .id;
    let workspaces = f.state.workspaces.as_ref().unwrap();
    workspaces
        .add_member(f.workspace, other, WorkspaceRole::Owner)
        .await
        .unwrap();
    let secret = f.page(None, "Secret").await;
    let docs = f.state.docs.as_ref().unwrap();
    docs.set_restricted(f.workspace, secret, other, true)
        .await
        .unwrap();

    let whole = f.key(ALL_SCOPES, None).await;
    let subtree = f.key(ALL_SCOPES, Some(root)).await;

    let top = f.tool_json(&whole, "list_pages", json!({})).await;
    assert_eq!(titles(&top), ["Project", "Outside"]);
    let top = f.tool_json(&subtree, "list_pages", json!({})).await;
    assert_eq!(titles(&top), ["Project"]);
    let hits = f
        .tool(&subtree, "search", json!({ "query": "Outside" }))
        .await
        .unwrap();
    assert!(hits[0].starts_with("No page matches"), "{hits:?}");
    let inner = f
        .tool(&subtree, "read_page", json!({ "page_id": inside }))
        .await;
    assert!(inner.is_ok(), "{inner:?}");

    for (key, page) in [
        (&subtree, outside),
        (&whole, secret),
        (&whole, Uuid::new_v4()),
    ] {
        for (tool, args) in [
            ("read_page", json!({ "page_id": page })),
            ("list_pages", json!({ "parent_id": page })),
            (
                "append_to_page",
                json!({ "page_id": page, "markdown": "x" }),
            ),
            ("add_comment", json!({ "page_id": page, "text": "x" })),
            ("create_page", json!({ "title": "x", "parent_id": page })),
        ] {
            let refused = f.tool(key, tool, args).await.unwrap_err();
            assert!(
                refused.contains("no page with this id"),
                "{tool}: {refused}"
            );
        }
    }
    let refused = f
        .tool(&subtree, "create_page", json!({ "title": "x" }))
        .await
        .unwrap_err();
    assert!(refused.contains("only one page"), "{refused}");
    assert_eq!(f.page_count().await, 4);
}

/// Wrong arguments are told to the agent, and an id never becomes a path.
#[tokio::test(flavor = "multi_thread")]
async fn wrong_arguments_are_explained() {
    let f = fixture().await;
    let key = f.key(ALL_SCOPES, None).await;
    for (tool, args) in [
        ("read_page", json!({ "page_id": "../workspace/members" })),
        ("read_page", json!({})),
        ("search", json!({ "query": 5 })),
        ("search", json!({ "query": "x", "Limit": 5 })),
        ("list_pages", json!("x")),
    ] {
        let refused = f.tool(&key, tool, args.clone()).await.unwrap_err();
        assert!(
            refused.starts_with("Invalid arguments"),
            "{args}: {refused}"
        );
    }
}

/// Writes take from the user's bucket, once each; connecting and reading,
/// though they are POSTs here too, take nothing.
#[tokio::test(flavor = "multi_thread")]
async fn only_writes_are_rate_limited() {
    let f = fixture_with(|config| {
        config.rate_limit_enabled = true;
        // Two writes, then about one a minute.
        config.rate_limit_scale = 2.0 / 120.0;
    })
    .await;
    let key = f.key(ALL_SCOPES, None).await;
    let page = f.page(None, "Page").await;
    for _ in 0..5 {
        f.rpc(&key, "tools/list", json!({})).await;
        f.tool(&key, "read_page", json!({ "page_id": page }))
            .await
            .unwrap();
    }
    let note = json!({ "page_id": page, "markdown": "note" });
    for _ in 0..2 {
        f.tool(&key, "append_to_page", note.clone()).await.unwrap();
    }
    let refused = f.tool(&key, "append_to_page", note).await.unwrap_err();
    assert!(refused.starts_with("Too many writes. Wait "), "{refused}");
}
