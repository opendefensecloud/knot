//! Per-request scope check for API-key principals.
//!
//! Runs on every route of `routes::api::router` (layered there between
//! `require_session` and `csrf`). Cookie sessions carry no [`ApiPrincipal`]
//! and are not scope-limited.
//!
//! `/api/mcp` is merged outside this layer too. It takes API keys only, and its
//! tools call the routes inside, where this check runs for each call.
//!
//! The health routes (`/api/healthz`, `/api/readyz`, `/api/version`) are merged
//! separately in `lib.rs`, outside this layer, so they need no scope. They are
//! still behind the session loader, so a broken or stale Bearer gets a 401
//! `api_key.invalid` there too.
//!
//! The required scope comes from the HTTP method, except for the routes in
//! [`OVERRIDES`]: that table is the single auditable place for exceptions.
//! Routes in [`ALSO_REQUIRED`] need a second scope on top.
//! Routes in [`SESSION_ONLY`] refuse every key, whatever its scopes.
//! Routes in [`SUBTREE_DENIED`] refuse every key that has a scope root (S10).

use axum::{
    Json,
    body::Body,
    extract::{MatchedPath, Request},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use knot_storage::Scope;
use serde_json::json;

use super::api_key_loader::ApiPrincipal;
use super::context::AuthContext;
use crate::http_error::json_err;

/// Routes no API key may call, keyed by the exact axum `MatchedPath`: they
/// mint credentials or change who is a member and with which role, so a
/// scoped key reaching them could turn itself into an unscoped owner
/// (S2). The handlers of `/api/auth/api-keys*` refuse keys as well.
///
/// A public share link is a credential too, an anonymous one that outlives
/// the key, its user's password and membership: no key may mint one or
/// read the existing tokens. Revoking a link (DELETE) stays open to keys.
///
/// Page grants and restriction decide who can reach a page, and those
/// decisions outlive the key that made them: a leaked key of a page's owner
/// could otherwise hand the page to another account, or lift its
/// restriction, for good. Reading grants and access stays open to keys.
///
/// The sidebar layout is a person's UI preference: no script needs it, so
/// no key may change it.
pub const SESSION_ONLY: &[(Method, &str)] = &[
    (Method::GET, "/api/auth/api-keys"),
    (Method::POST, "/api/auth/api-keys"),
    (Method::DELETE, "/api/auth/api-keys/{id}"),
    (Method::POST, "/api/workspace/members"),
    (Method::PATCH, "/api/workspace/members/{id}"),
    (Method::DELETE, "/api/workspace/members/{id}"),
    (Method::POST, "/api/docs/{doc_id}/shares"),
    (Method::GET, "/api/docs/{doc_id}/shares"),
    (Method::PUT, "/api/docs/{id}/grants/{principal}"),
    (Method::DELETE, "/api/docs/{id}/grants/{principal}"),
    (Method::PUT, "/api/docs/{id}/restricted"),
    (Method::PUT, "/api/me/sidebar-layout"),
];

/// S10: routes a key with a scope root may not call, whatever the method:
/// they are workspace-wide, or they change the user's own state. Keyed by
/// the exact axum `MatchedPath`. Routes that filter through the doc ACL
/// narrow on their own and are listed in [`SUBTREE_OK`].
pub const SUBTREE_DENIED: &[&str] = &[
    // Who is in the workspace is not page content.
    "/api/workspace/members",
    "/api/workspace/members/{id}",
    // Workspace-wide by definition.
    "/api/workspace/templates",
    "/api/workspace/export",
    "/api/workspace/import",
    "/api/workspace/archive",
    // The user's inbox: doc-less notifications pass the visibility filter,
    // and marking read checks no ACL.
    "/api/notifications",
    "/api/notifications/unread_count",
    "/api/notifications/read",
    // Changes the user's own state.
    "/api/whats-new/seen",
    // The user's stars across the workspace: per-user state, and DELETE
    // checks no ACL.
    "/api/me/favorites",
    "/api/me/favorites/{doc_id}",
    // The user's own sidebar layout (SESSION_ONLY anyway).
    "/api/me/sidebar-layout",
];

/// S10: routes open to a subtree key, each with why that is safe. Every
/// `/api` route path is in SUBTREE_DENIED or has a row here (tested). Rows
/// carry the method. The list is an allow-list enforced at runtime (fail
/// closed): `scope_mw` refuses a subtree key on any route or method not
/// listed, and an integration test pins the rows against the real router.
pub const SUBTREE_OK: &[(Method, &str)] = &[
    // Resolved through the doc ACL (route layer or handler), which masks
    // everything outside the root. Destinations are checked separately.
    (Method::GET, "/api/docs/{id}"),
    (Method::PATCH, "/api/docs/{id}"),
    (Method::DELETE, "/api/docs/{id}"),
    (Method::POST, "/api/docs/{id}/purge"),
    // The handler refuses a restore that would land at the top level.
    (Method::POST, "/api/docs/{id}/restore"),
    (Method::POST, "/api/docs/{id}/template"),
    (Method::POST, "/api/docs/{id}/duplicate"),
    (Method::POST, "/api/docs/{id}/move"),
    (Method::GET, "/api/docs/{id}/markdown"),
    (Method::POST, "/api/docs/{id}/markdown"),
    (Method::POST, "/api/docs/from-template/{id}"),
    (Method::GET, "/api/docs/{id}/grants"),
    (Method::PUT, "/api/docs/{id}/grants/{principal}"),
    (Method::DELETE, "/api/docs/{id}/grants/{principal}"),
    (Method::PUT, "/api/docs/{id}/restricted"),
    (Method::GET, "/api/docs/{id}/access"),
    (Method::GET, "/api/docs/{id}/history"),
    (Method::GET, "/api/docs/{id}/history/entries"),
    (Method::GET, "/api/docs/{id}/history/{seq}/markdown"),
    (Method::POST, "/api/docs/{id}/history/{seq}/restore"),
    (Method::GET, "/api/docs/{id}/history/entries/{eid}/view"),
    (Method::POST, "/api/docs/{id}/history/entries/{eid}/restore"),
    // Duplicate's checks: the copy goes beside the page, so a parent
    // outside the root is refused by the ACL and the top level here.
    (
        Method::POST,
        "/api/docs/{id}/history/entries/{eid}/restore-as-new",
    ),
    // The new page goes under `{id}`, inside the root.
    (Method::POST, "/api/docs/{id}/move-to-subpage"),
    (Method::GET, "/api/docs/{id}/contributors"),
    (Method::GET, "/api/docs/{id}/audit"),
    (Method::GET, "/api/docs/{id}/short-link"),
    (Method::POST, "/api/docs/{id}/short-link"),
    (Method::GET, "/api/docs/{id}/export/diagrams"),
    (Method::POST, "/api/docs/{id}/export/{format}"),
    (Method::GET, "/api/docs/{doc_id}/export"),
    (Method::GET, "/api/docs/{doc_id}/shares"),
    (Method::POST, "/api/docs/{doc_id}/shares"),
    (Method::DELETE, "/api/docs/{doc_id}/shares/{share_id}"),
    (Method::PATCH, "/api/docs/{doc_id}/tasks/{item_index}"),
    // Comments and suggestions of a page: same doc ACL.
    (Method::GET, "/api/docs/{id}/comments"),
    (Method::POST, "/api/docs/{id}/comments"),
    (Method::POST, "/api/docs/{id}/comments/{thread_id}/replies"),
    (Method::POST, "/api/docs/{id}/comments/{thread_id}/resolve"),
    (
        Method::POST,
        "/api/docs/{id}/comments/{thread_id}/unresolve",
    ),
    (
        Method::POST,
        "/api/docs/{id}/comments/{comment_id}/reactions",
    ),
    (
        Method::DELETE,
        "/api/docs/{id}/comments/{comment_id}/reactions/{emoji}",
    ),
    (Method::PATCH, "/api/docs/{id}/comments/{comment_id}"),
    (Method::DELETE, "/api/docs/{id}/comments/{comment_id}"),
    (Method::GET, "/api/docs/{id}/suggestions"),
    (Method::POST, "/api/docs/{id}/suggestions"),
    (
        Method::POST,
        "/api/docs/{id}/suggestions/{suggestion_id}/accept",
    ),
    (
        Method::POST,
        "/api/docs/{id}/suggestions/{suggestion_id}/reject",
    ),
    (
        Method::POST,
        "/api/docs/{id}/suggestions/{suggestion_id}/withdraw",
    ),
    (
        Method::POST,
        "/api/docs/{id}/suggestions/{suggestion_id}/replies",
    ),
    (
        Method::PATCH,
        "/api/docs/{id}/suggestions/{suggestion_id}/replies/{reply_id}",
    ),
    (
        Method::DELETE,
        "/api/docs/{id}/suggestions/{suggestion_id}/replies/{reply_id}",
    ),
    // Blobs, boards and short links resolve to their page's ACL.
    (Method::POST, "/api/docs/{doc_id}/blobs"),
    (Method::GET, "/api/blobs/{id}"),
    (Method::DELETE, "/api/blobs/{id}"),
    (Method::GET, "/api/docs/{doc_id}/boards"),
    (Method::POST, "/api/docs/{doc_id}/boards"),
    (Method::DELETE, "/api/boards/{id}"),
    (Method::GET, "/api/boards/{id}/svg"),
    (Method::PUT, "/api/boards/{id}/svg"),
    (Method::GET, "/api/short-links/{code}"),
    // Outside the scope layer: each tool call is a request to one of the
    // routes of this list, checked there.
    (Method::POST, "/api/mcp"),
    // Filtered by Visibility or the doc ACL; every row has a doc.
    (Method::GET, "/api/docs"),
    (Method::POST, "/api/docs"),
    (Method::GET, "/api/search"),
    // Pairs of ids, both ends filtered by Visibility; no page content.
    (Method::GET, "/api/graph"),
    (Method::GET, "/api/workspace/tasks"),
    // Workspace id, slug, name, role, retention: no page content.
    (Method::GET, "/api/workspace"),
    // Key management is SESSION_ONLY anyway; the handlers refuse keys.
    (Method::GET, "/api/auth/api-keys"),
    (Method::POST, "/api/auth/api-keys"),
    (Method::DELETE, "/api/auth/api-keys/{id}"),
    // No page content. GET /api/whats-new initialises the user's
    // `last_seen_version` once (harmless); POST /api/whats-new/seen is denied.
    (Method::GET, "/api/version"),
    (Method::GET, "/api/release-notes"),
    (Method::GET, "/api/whats-new"),
    (Method::GET, "/api/healthz"),
    (Method::GET, "/api/readyz"),
];

/// The answer to a subtree key on a workspace-wide route or destination.
pub fn subtree_denied() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "api_key.subtree_denied",
        "this API key is limited to one page and its subpages",
    )
}

/// POST routes that are not creates, keyed by the exact axum `MatchedPath`.
/// The ONLY place scope exceptions live.
pub const OVERRIDES: &[(Method, &str, Scope)] = &[
    (Method::POST, "/api/docs/{id}/move", Scope::Update),
    (Method::POST, "/api/docs/{id}/markdown", Scope::Update),
    (Method::POST, "/api/docs/{id}/restore", Scope::Update),
    (
        Method::POST,
        "/api/docs/{id}/history/{seq}/restore",
        Scope::Update,
    ),
    (
        Method::POST,
        "/api/docs/{id}/history/entries/{eid}/restore",
        Scope::Update,
    ),
    (Method::POST, "/api/docs/{id}/template", Scope::Update),
    (
        Method::POST,
        "/api/docs/{id}/comments/{thread_id}/resolve",
        Scope::Update,
    ),
    (
        Method::POST,
        "/api/docs/{id}/comments/{thread_id}/unresolve",
        Scope::Update,
    ),
    (Method::POST, "/api/notifications/read", Scope::Update),
    (Method::POST, "/api/whats-new/seen", Scope::Update),
    (
        Method::POST,
        "/api/docs/{id}/suggestions/{suggestion_id}/accept",
        Scope::Update,
    ),
    (
        Method::POST,
        "/api/docs/{id}/suggestions/{suggestion_id}/reject",
        Scope::Update,
    ),
    (
        Method::POST,
        "/api/docs/{id}/suggestions/{suggestion_id}/withdraw",
        Scope::Update,
    ),
    // Renders a file; writes nothing but its `doc.export` audit row.
    (Method::POST, "/api/docs/{id}/export/{format}", Scope::Read),
    (Method::POST, "/api/docs/{id}/purge", Scope::Delete),
];

/// Scope implied by the method alone. Unknown methods need `update`
/// (conservative: never `read`).
fn method_default(method: &Method) -> Scope {
    match *method {
        Method::GET | Method::HEAD | Method::OPTIONS => Scope::Read,
        Method::POST => Scope::Create,
        Method::PATCH | Method::PUT => Scope::Update,
        Method::DELETE => Scope::Delete,
        _ => Scope::Update,
    }
}

/// The scope an API key needs for `method` on the axum route template
/// `matched`: the override table first, then the method default.
pub fn required_scope(method: &Method, matched: &str) -> Scope {
    OVERRIDES
        .iter()
        .find(|(m, p, _)| m == method && *p == matched)
        .map(|(_, _, s)| *s)
        .unwrap_or_else(|| method_default(method))
}

/// Routes that do two things, with the scope they need besides
/// [`required_scope`]. A key must hold both.
pub const ALSO_REQUIRED: &[(Method, &str, Scope)] = &[
    // Opens a page (the POST default, `create`) with blocks it cuts out of an
    // existing one.
    (
        Method::POST,
        "/api/docs/{id}/move-to-subpage",
        Scope::Update,
    ),
];

/// The second scope `method` on `matched` needs, if any.
fn also_required(method: &Method, matched: &str) -> Option<Scope> {
    ALSO_REQUIRED
        .iter()
        .find(|(m, p, _)| m == method && *p == matched)
        .map(|(_, _, s)| *s)
}

/// axum answers HEAD with the GET handler, so HEAD is looked up as GET.
fn head_as_get(method: &Method) -> &Method {
    if method == Method::HEAD {
        &Method::GET
    } else {
        method
    }
}

/// Whether a key with a scope root may call `method` on `matched`: only the
/// rows of [`SUBTREE_OK`] (an allow-list, so a route or method added later
/// is refused until listed).
fn subtree_ok(method: &Method, matched: &str) -> bool {
    let method = head_as_get(method);
    SUBTREE_OK.iter().any(|(m, p)| m == method && *p == matched)
}

/// Whether `method` on the route template `matched` refuses API keys. axum
/// answers HEAD with the GET handler, so a GET row covers HEAD as well.
pub fn session_only(method: &Method, matched: &str) -> bool {
    let method = head_as_get(method);
    SESSION_ONLY
        .iter()
        .any(|(m, p)| m == method && *p == matched)
}

/// Logged in place of the raw path, which is whatever the client sent.
const UNMATCHED_ROUTE: &str = "<unmatched>";

/// Logs denials and successful writes by key id, so an incident can be
/// narrowed to the key. Audit rows still name only the key's user. Never the
/// secret nor its hash, and no line for reads: too noisy.
pub async fn scope_mw(req: Request<Body>, next: Next) -> Response {
    let Some(principal) = req.extensions().get::<ApiPrincipal>().copied() else {
        return next.run(req).await;
    };
    let key_id = principal.key_id;
    let method = req.method().clone();
    let matched = req.extensions().get::<MatchedPath>().cloned();
    let matched = matched.as_ref().map(MatchedPath::as_str);
    let route = matched.unwrap_or(UNMATCHED_ROUTE);
    if matched.is_some_and(|m| session_only(&method, m)) {
        tracing::info!(
            %key_id,
            %method,
            %route,
            required = %"session",
            "api key refused on a session-only route"
        );
        return json_err(
            StatusCode::FORBIDDEN,
            "api_key.session_required",
            "this route needs a signed-in session, not an API key",
        );
    }
    let has_root = req
        .extensions()
        .get::<AuthContext>()
        .is_some_and(|ctx| ctx.root_doc_id.is_some());
    if has_root && matched.is_some_and(|m| SUBTREE_DENIED.contains(&m) || !subtree_ok(&method, m)) {
        tracing::info!(
            %key_id,
            %method,
            %route,
            required = %"subtree",
            "api key refused outside its subtree"
        );
        return subtree_denied();
    }
    // Without a MatchedPath (no route matched) the tables cannot apply, so
    // only the method default counts.
    let (required, also) = match matched {
        Some(m) => (required_scope(&method, m), also_required(&method, m)),
        None => (method_default(&method), None),
    };
    let missing = std::iter::once(required)
        .chain(also)
        .find(|scope| !principal.scopes.contains(*scope));
    let Some(missing) = missing else {
        let response = next.run(req).await;
        if !method.is_safe() && response.status().is_success() {
            tracing::info!(%key_id, %method, %route, "api key write");
        }
        return response;
    };
    tracing::info!(
        %key_id,
        %method,
        %route,
        required = %missing.as_str(),
        "api key scope denied"
    );
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": {
                "code": "api_key.scope_denied",
                "message": "",
                "details": { "scope": missing.as_str() },
            }
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use axum::{
        Router,
        http::Request as HttpRequest,
        middleware,
        routing::{get, post},
    };
    use knot_storage::{Scopes, WorkspaceRole};
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::*;
    use crate::auth::{AuthContext, csrf_mw, log_capture};

    fn up(p: &str) -> Scope {
        required_scope(&Method::POST, p)
    }

    #[test]
    fn move_requires_update() {
        assert_eq!(up("/api/docs/{id}/move"), Scope::Update);
    }
    #[test]
    fn move_to_subpage_requires_create_and_update() {
        let p = "/api/docs/{id}/move-to-subpage";
        assert_eq!(up(p), Scope::Create);
        assert_eq!(also_required(&Method::POST, p), Some(Scope::Update));
        assert_eq!(also_required(&Method::POST, "/api/docs/{id}/move"), None);
    }
    #[test]
    fn markdown_import_requires_update() {
        assert_eq!(up("/api/docs/{id}/markdown"), Scope::Update);
    }
    #[test]
    fn archive_restore_requires_update() {
        assert_eq!(up("/api/docs/{id}/restore"), Scope::Update);
    }
    #[test]
    fn history_restore_requires_update() {
        assert_eq!(up("/api/docs/{id}/history/{seq}/restore"), Scope::Update);
    }
    #[test]
    fn set_template_requires_update() {
        assert_eq!(up("/api/docs/{id}/template"), Scope::Update);
    }
    #[test]
    fn comment_resolve_requires_update() {
        assert_eq!(
            up("/api/docs/{id}/comments/{thread_id}/resolve"),
            Scope::Update
        );
    }
    #[test]
    fn comment_unresolve_requires_update() {
        assert_eq!(
            up("/api/docs/{id}/comments/{thread_id}/unresolve"),
            Scope::Update
        );
    }
    #[test]
    fn notifications_read_requires_update() {
        assert_eq!(up("/api/notifications/read"), Scope::Update);
    }
    #[test]
    fn whats_new_seen_requires_update() {
        assert_eq!(up("/api/whats-new/seen"), Scope::Update);
    }
    #[test]
    fn suggestion_accept_requires_update() {
        assert_eq!(
            up("/api/docs/{id}/suggestions/{suggestion_id}/accept"),
            Scope::Update
        );
    }
    #[test]
    fn suggestion_reject_requires_update() {
        assert_eq!(
            up("/api/docs/{id}/suggestions/{suggestion_id}/reject"),
            Scope::Update
        );
    }
    #[test]
    fn suggestion_withdraw_requires_update() {
        assert_eq!(
            up("/api/docs/{id}/suggestions/{suggestion_id}/withdraw"),
            Scope::Update
        );
    }
    #[test]
    fn export_file_requires_read() {
        assert_eq!(up("/api/docs/{id}/export/{format}"), Scope::Read);
    }
    #[test]
    fn purge_requires_delete() {
        assert_eq!(up("/api/docs/{id}/purge"), Scope::Delete);
    }

    #[test]
    fn member_management_and_key_management_are_session_only() {
        for (m, p) in [
            (Method::POST, "/api/workspace/members"),
            (Method::PATCH, "/api/workspace/members/{id}"),
            (Method::DELETE, "/api/workspace/members/{id}"),
            (Method::GET, "/api/auth/api-keys"),
            (Method::POST, "/api/auth/api-keys"),
            (Method::DELETE, "/api/auth/api-keys/{id}"),
        ] {
            assert!(session_only(&m, p), "{m} {p}");
        }
        // Listing members stays readable to keys (agents look up assignees).
        assert!(!session_only(&Method::GET, "/api/workspace/members"));
        assert_eq!(SESSION_ONLY.len(), 12);
    }

    #[test]
    fn changing_who_can_reach_a_page_is_session_only() {
        for (m, p) in [
            (Method::PUT, "/api/docs/{id}/grants/{principal}"),
            (Method::DELETE, "/api/docs/{id}/grants/{principal}"),
            (Method::PUT, "/api/docs/{id}/restricted"),
        ] {
            assert!(session_only(&m, p), "{m} {p}");
        }
        // Seeing who has access stays readable to keys.
        assert!(!session_only(&Method::GET, "/api/docs/{id}/grants"));
        assert!(!session_only(&Method::GET, "/api/docs/{id}/access"));
    }

    /// The page audit log only reads: `read`, like the grants and access
    /// listings, with the user's page role still deciding in the handler.
    #[test]
    fn the_page_audit_log_is_a_read_open_to_keys() {
        let p = "/api/docs/{id}/audit";
        assert_eq!(required_scope(&Method::GET, p), Scope::Read);
        assert!(!session_only(&Method::GET, p));
        assert!(!session_only(&Method::HEAD, p));
    }

    /// A history version's view only reads: `read` by the GET default, no
    /// `OVERRIDES` row, open to keys (Rulings); the page role still
    /// decides in the handler (editor+).
    #[test]
    fn the_history_entry_view_is_a_read_open_to_keys() {
        let p = "/api/docs/{id}/history/entries/{eid}/view";
        assert_eq!(required_scope(&Method::GET, p), Scope::Read);
        assert!(!session_only(&Method::GET, p));
        assert!(!session_only(&Method::HEAD, p));
    }

    /// A history entry's restore replaces the page's content, as the seq
    /// restore and the Markdown import do: `update` through its
    /// `OVERRIDES` row, open to keys (Rulings).
    #[test]
    fn the_history_entry_restore_requires_update() {
        let p = "/api/docs/{id}/history/entries/{eid}/restore";
        assert_eq!(up(p), Scope::Update);
        assert!(!session_only(&Method::POST, p));
    }

    /// Restore as new page creates a page and copies boards and files, as
    /// Duplicate does: `create` by the POST default, no `OVERRIDES` row,
    /// open to keys (Rulings).
    #[test]
    fn the_history_restore_as_new_is_a_create() {
        let p = "/api/docs/{id}/history/entries/{eid}/restore-as-new";
        assert_eq!(required_scope(&Method::POST, p), Scope::Create);
        assert!(!session_only(&Method::POST, p));
    }

    /// axum answers HEAD with the GET handler, so a GET row covers HEAD too.
    #[test]
    fn head_on_a_session_only_get_route_is_session_only() {
        assert!(session_only(&Method::HEAD, "/api/docs/{doc_id}/shares"));
        assert!(session_only(&Method::HEAD, "/api/auth/api-keys"));
        assert!(!session_only(&Method::HEAD, "/api/workspace/members"));
    }

    #[test]
    fn share_links_cannot_be_minted_or_read_with_a_key() {
        assert!(session_only(&Method::POST, "/api/docs/{doc_id}/shares"));
        assert!(session_only(&Method::GET, "/api/docs/{doc_id}/shares"));
        // Revoking a public link only narrows access.
        assert!(!session_only(
            &Method::DELETE,
            "/api/docs/{doc_id}/shares/{share_id}"
        ));
    }

    #[test]
    fn short_link_scopes_follow_the_method() {
        // Get-or-create writes a permanent row, so it is a create; the
        // short-link reads need only `read`.
        let p = "/api/docs/{id}/short-link";
        assert_eq!(required_scope(&Method::POST, p), Scope::Create);
        assert_eq!(required_scope(&Method::GET, p), Scope::Read);
        assert_eq!(
            required_scope(&Method::GET, "/api/short-links/{code}"),
            Scope::Read
        );
        assert!(!session_only(&Method::POST, p));
    }

    #[test]
    fn every_override_row_is_covered_by_a_test_above() {
        // Guards against adding a row without its dedicated test.
        assert_eq!(OVERRIDES.len(), 15);
        assert_eq!(ALSO_REQUIRED.len(), 1);
    }

    #[test]
    fn subtree_tables_have_their_rows() {
        assert_eq!(SUBTREE_DENIED.len(), 13);
        assert!(
            SUBTREE_DENIED
                .iter()
                .all(|p| SUBTREE_OK.iter().all(|(_, o)| o != p))
        );
    }

    /// S10: every `/api` route is classified for subtree keys. A new route
    /// fails here until it is added to SUBTREE_DENIED or SUBTREE_OK.
    #[test]
    fn every_api_route_is_classified_for_subtree_keys() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut routes = Vec::new();
        collect_route_paths(&src, &mut routes);
        assert!(routes.len() > 40, "route scan found too little: {routes:?}");
        // Routes mounted through constants count, test-only routers do not.
        for p in ["/api/docs/{id}/restore", "/api/docs/{id}/purge"] {
            assert!(routes.iter().any(|r| r == p), "scan missed {p}");
        }
        let unclassified: Vec<_> = routes
            .iter()
            .filter(|p| {
                !SUBTREE_DENIED.contains(&p.as_str()) && !SUBTREE_OK.iter().any(|(_, o)| o == p)
            })
            .collect();
        assert!(
            unclassified.is_empty(),
            "classify for subtree keys: {unclassified:?}"
        );
    }

    /// The first string argument of every `.route(` call under `dir`, when
    /// it starts with `/api/`.
    fn collect_route_paths(dir: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_route_paths(&path, out);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // Test modules sit at the end of a file, at column 0.
            let text = text.split("\n#[cfg(test)]").next().unwrap();
            for opener in [".route(", ": &str = "] {
                for (at, _) in text.match_indices(opener) {
                    let rest = text[at + opener.len()..].trim_start();
                    let Some(rest) = rest.strip_prefix('"') else {
                        continue;
                    };
                    let Some(end) = rest.find('"') else {
                        continue;
                    };
                    let literal = &rest[..end];
                    if literal.len() > "/api/".len()
                        && literal.starts_with("/api/")
                        && !out.iter().any(|p| p == literal)
                    {
                        out.push(literal.to_string());
                    }
                }
            }
        }
    }

    #[test]
    fn method_defaults_apply_outside_the_table() {
        let p = "/api/docs/{id}";
        assert_eq!(required_scope(&Method::GET, p), Scope::Read);
        assert_eq!(required_scope(&Method::HEAD, p), Scope::Read);
        assert_eq!(required_scope(&Method::OPTIONS, p), Scope::Read);
        assert_eq!(required_scope(&Method::POST, "/api/docs"), Scope::Create);
        assert_eq!(required_scope(&Method::PATCH, p), Scope::Update);
        assert_eq!(required_scope(&Method::PUT, p), Scope::Update);
        assert_eq!(required_scope(&Method::DELETE, p), Scope::Delete);
        // Overrides are per method: GET on an overridden path stays read.
        assert_eq!(
            required_scope(&Method::GET, "/api/docs/{id}/markdown"),
            Scope::Read
        );
    }

    #[test]
    fn unknown_method_requires_update_never_read() {
        let m = Method::from_bytes(b"PROPFIND").unwrap();
        assert_eq!(required_scope(&m, "/api/docs/{id}"), Scope::Update);
        assert_eq!(required_scope(&Method::TRACE, "/api/x"), Scope::Update);
    }

    /// Mirrors the layer order of `routes::api::router` (scope outside csrf)
    /// with a key principal injected by an outer layer, like
    /// `require_session` sees it after the API-key loader.
    fn app(scopes: &[&str]) -> Router {
        keyed(
            Router::new()
                .route("/api/docs", post(|| async { "created" }))
                .route("/api/docs/{id}/purge", post(|| async { "purged" })),
            scopes,
        )
    }

    fn keyed(routes: Router, scopes: &[&str]) -> Router {
        keyed_with_root(routes, scopes, None)
    }

    fn keyed_with_root(routes: Router, scopes: &[&str], root_doc_id: Option<Uuid>) -> Router {
        let scopes =
            Scopes::from_names(&scopes.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
        routes
            .layer(middleware::from_fn(csrf_mw))
            .layer(middleware::from_fn(scope_mw))
            .layer(middleware::from_fn(
                move |mut req: Request<Body>, next: Next| async move {
                    req.extensions_mut().insert(AuthContext {
                        user_id: Uuid::nil(),
                        workspace_id: Uuid::nil(),
                        role: WorkspaceRole::Editor,
                        root_doc_id,
                    });
                    req.extensions_mut().insert(ApiPrincipal {
                        key_id: Uuid::nil(),
                        scopes,
                    });
                    next.run(req).await
                },
            ))
    }

    async fn call(app: Router, path: &str) -> (StatusCode, serde_json::Value) {
        let req = HttpRequest::post(path).body(Body::empty()).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        (
            status,
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
        )
    }

    #[tokio::test]
    async fn key_with_scope_passes_scope_and_skips_csrf_without_token() {
        let (status, _) = call(app(&["create"]), "/api/docs").await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn key_lacking_scope_gets_scope_denied_with_required_scope() {
        let (status, v) = call(app(&["read", "create"]), "/api/docs/x/purge").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(v["error"]["code"], "api_key.scope_denied");
        assert_eq!(v["error"]["details"]["scope"], "delete");
    }

    const NIL: &str = "00000000-0000-0000-0000-000000000000";

    /// Routes the log tests need beyond `app`: a read, a write the handler
    /// refuses and a session-only write.
    fn logging_app(scopes: &[&str]) -> Router {
        keyed(
            Router::new()
                .route("/api/docs/{id}", get(|| async { "doc" }))
                .route(
                    "/api/docs/{id}/template",
                    post(|| async { StatusCode::UNPROCESSABLE_ENTITY }),
                )
                .route("/api/workspace/members", post(|| async { "invited" })),
            scopes,
        )
    }

    fn request(method: Method, path: &str) -> HttpRequest<Body> {
        HttpRequest::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap()
    }

    /// Catches a scope denial going unlogged, or losing a field. The whole
    /// line is compared, so a new field (a secret, say) fails it too.
    #[tokio::test]
    async fn scope_denial_is_logged_with_key_method_route_and_scope() {
        let (logs, _guard) = log_capture::capture();
        let (status, _) = call(app(&["read"]), "/api/docs/x/purge").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            logs.text(),
            format!(
                " INFO api key scope denied key_id={NIL} method=POST \
                 route=/api/docs/{{id}}/purge required=delete\n"
            )
        );
    }

    /// Catches a denial on an unrouted path going unlogged, or logging the
    /// raw path, which is whatever the client sent.
    #[tokio::test]
    async fn scope_denial_without_a_route_does_not_log_the_raw_path() {
        let (logs, _guard) = log_capture::capture();
        let (status, _) = call(app(&["read"]), "/api/not-a-route").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            logs.text(),
            format!(
                " INFO api key scope denied key_id={NIL} method=POST \
                 route=<unmatched> required=create\n"
            )
        );
    }

    /// Catches the session-only refusal going unlogged.
    #[tokio::test]
    async fn session_only_refusal_is_logged_with_key_method_route_and_scope() {
        let (logs, _guard) = log_capture::capture();
        let (status, v) = call(logging_app(&["create"]), "/api/workspace/members").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(v["error"]["code"], "api_key.session_required");
        assert_eq!(
            logs.text(),
            format!(
                " INFO api key refused on a session-only route key_id={NIL} method=POST \
                 route=/api/workspace/members required=session\n"
            )
        );
    }

    /// Catches a successful write by a key going unlogged.
    #[tokio::test]
    async fn successful_write_is_logged_with_key_method_and_route() {
        let (logs, _guard) = log_capture::capture();
        let (status, _) = call(app(&["delete"]), "/api/docs/x/purge").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            logs.text(),
            format!(" INFO api key write key_id={NIL} method=POST route=/api/docs/{{id}}/purge\n")
        );
    }

    /// Catches logging every request by a key: reads are too noisy.
    #[tokio::test]
    async fn successful_read_is_not_logged() {
        let (logs, _guard) = log_capture::capture();
        let resp = logging_app(&["read"])
            .oneshot(request(Method::GET, "/api/docs/x"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(logs.text(), "");
    }

    /// Catches logging a write the handler refused as if it had happened.
    #[tokio::test]
    async fn refused_write_is_not_logged_as_a_write() {
        let (logs, _guard) = log_capture::capture();
        let resp = logging_app(&["update"])
            .oneshot(request(Method::POST, "/api/docs/x/template"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(logs.text(), "");
    }

    /// S10: a route or method outside SUBTREE_OK is refused for a key with a
    /// root, at runtime; a key without one reaches the handler.
    #[tokio::test]
    async fn subtree_key_is_refused_outside_subtree_ok() {
        let routes = || Router::new().route("/api/not-listed", post(|| async { "ran" }));
        let (status, v) = call(
            keyed_with_root(routes(), &["create"], Some(Uuid::nil())),
            "/api/not-listed",
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(v["error"]["code"], "api_key.subtree_denied");
        let (status, _) = call(keyed(routes(), &["create"]), "/api/not-listed").await;
        assert_eq!(status, StatusCode::OK);
        // A listed row passes; the same path with another method does not.
        let listed = || {
            Router::new().route(
                "/api/docs",
                post(|| async { "ran" })
                    .get(|| async { "ran" })
                    .delete(|| async { "ran" }),
            )
        };
        let root = Some(Uuid::nil());
        let (status, _) = call(keyed_with_root(listed(), &["create"], root), "/api/docs").await;
        assert_eq!(status, StatusCode::OK);
        let req = request(Method::DELETE, "/api/docs");
        let resp = keyed_with_root(listed(), &["delete"], root)
            .oneshot(req)
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn cookie_session_without_principal_is_not_scope_limited_but_csrf_checked() {
        let app = Router::new()
            .route("/api/docs", post(|| async { "created" }))
            .layer(middleware::from_fn(csrf_mw))
            .layer(middleware::from_fn(scope_mw))
            .layer(middleware::from_fn(
                |mut req: Request<Body>, next: Next| async move {
                    req.extensions_mut().insert(AuthContext {
                        user_id: Uuid::nil(),
                        workspace_id: Uuid::nil(),
                        role: WorkspaceRole::Editor,
                        root_doc_id: None,
                    });
                    next.run(req).await
                },
            ));
        let (status, v) = call(app, "/api/docs").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(v["error"]["code"], "auth.csrf");
    }
}
