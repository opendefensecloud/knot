//! `/api/*` routes. RequireSession + Scope + Csrf layered here.

use axum::{Router, middleware};

use crate::AppState;
use crate::auth::{csrf_mw, require_session_mw};

pub mod api_keys;
pub mod audit;
pub mod blobs;
pub mod boards;
pub mod comments;
pub mod contributors;
pub mod docs;
pub mod export;
pub mod export_import;
pub mod favorites;
pub mod grants;
pub mod graph;
pub mod history;
pub mod markdown;
pub mod mcp;
pub mod me_sidebar_layout;
pub mod notifications;
pub mod search;
pub mod shares;
pub mod short_links;
pub mod suggestions;
pub mod tasks;
pub mod whats_new;
pub mod workspace;

pub fn router(state: AppState) -> Router<AppState> {
    // Inside the session and CSRF layers (a 401 or a CSRF failure costs no
    // token), outside the doc-role layer and the handlers (a refused request
    // costs no ACL lookup).
    let rate_limit = middleware::from_fn_with_state(state.clone(), crate::rate_limit::http::api_mw);
    let api = Router::new()
        .merge(workspace::router())
        .merge(api_keys::router())
        .merge(docs::router(state.clone()))
        .merge(blobs::router())
        .merge(search::router())
        .merge(shares::router())
        .merge(short_links::router())
        .merge(boards::router())
        .merge(tasks::router())
        .merge(graph::router())
        .merge(notifications::router())
        .merge(favorites::router())
        .merge(me_sidebar_layout::router())
        .merge(export_import::router())
        .merge(whats_new::router())
        // Last layer is outermost: require_session -> scope -> csrf ->
        // rate limit -> handler.
        .layer(rate_limit)
        .layer(middleware::from_fn(csrf_mw))
        .layer(middleware::from_fn(crate::auth::scope_mw))
        .layer(middleware::from_fn(require_session_mw));
    // Its tools call `api`, so each call passes the layers above there.
    let mcp = mcp::router(api.clone().with_state(state));
    api.merge(mcp)
}
