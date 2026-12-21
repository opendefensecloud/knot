//! GET /api/graph — the links between the pages the caller can read.
//!
//! The pairs come from the `doc_links` index, which every Markdown refresh
//! keeps up to date. A pair is sent only when both of its pages are readable
//! by the caller, so no id of a page they cannot see leaves the server.

use axum::{
    Router,
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use uuid::Uuid;

use crate::AppState;
use crate::auth::AuthContext;
use crate::http_error::json_err;

pub fn router() -> Router<AppState> {
    Router::new().route("/api/graph", get(graph))
}

#[derive(Debug, Serialize)]
struct GraphResponse {
    /// `[source_id, target_id]` pairs, in no particular order.
    links: Vec<[Uuid; 2]>,
}

async fn graph(State(state): State<AppState>, req: Request) -> Response {
    let Some(ctx) = req.extensions().get::<AuthContext>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "auth.session_required", "");
    };
    let Some(links) = state.links.clone() else {
        return internal();
    };
    let Some(acl) = state.acl.clone() else {
        return internal();
    };

    // Pairs with a page the caller can't read are left out in SQL. A cached
    // snapshot may predate a page and miss it from the hidden set, so the
    // pairs are checked again against one that covers both of their ends.
    let hidden_ids = match acl
        .visibility(ctx.workspace_id, ctx.user_id, ctx.root_doc_id)
        .await
    {
        Ok(visibility) => visibility.hidden_ids(),
        Err(e) => {
            tracing::error!(error=?e, "graph visibility");
            return internal();
        }
    };
    let pairs = match links
        .list_for_workspace(ctx.workspace_id, &hidden_ids)
        .await
    {
        Ok(pairs) => pairs,
        Err(e) => {
            tracing::error!(error=?e, "graph list_for_workspace");
            return internal();
        }
    };
    let listed_doc_ids: Vec<Uuid> = pairs
        .iter()
        .flat_map(|(source, target)| [*source, *target])
        .collect();
    let visibility = match acl
        .visibility_covering(
            ctx.workspace_id,
            ctx.user_id,
            ctx.root_doc_id,
            &listed_doc_ids,
        )
        .await
    {
        Ok(visibility) => visibility,
        Err(e) => {
            tracing::error!(error=?e, "graph visibility");
            return internal();
        }
    };

    let links: Vec<[Uuid; 2]> = pairs
        .into_iter()
        .filter(|(source, target)| visibility.readable(*source) && visibility.readable(*target))
        .map(|(source, target)| [source, target])
        .collect();

    axum::Json(GraphResponse { links }).into_response()
}

fn internal() -> Response {
    json_err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "")
}
