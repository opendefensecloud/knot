//! The caller's sidebar layout:
//! PUT /api/me/sidebar-layout {"layout": "classic" | "tabs"} → 204
//!
//! A person's UI preference, read back through `GET /auth/session`
//! (`sidebar_layout`). Only the caller's own row: the user comes from the
//! session, never from the request. Session only (`auth::scope::SESSION_ONLY`):
//! no script needs it, so no API key may call it. There is no way back to
//! "not chosen"; the web offers the new sidebar once.

use axum::{
    Router,
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::put,
};
use serde::Deserialize;

use crate::AppState;
use crate::auth::AuthContext;
use crate::http_error::json_err;

/// The layouts the web knows. The database CHECK holds the same list.
pub const LAYOUTS: &[&str] = &["classic", "tabs"];

/// Far more than `{"layout":"classic"}` needs.
const BODY_LIMIT: usize = 1024;

pub fn router() -> Router<AppState> {
    Router::new().route("/api/me/sidebar-layout", put(set_layout))
}

#[derive(Deserialize)]
struct SetLayout {
    layout: String,
}

fn bad_value() -> Response {
    json_err(
        StatusCode::BAD_REQUEST,
        "validation.sidebar_layout",
        "layout must be \"classic\" or \"tabs\"",
    )
}

async fn set_layout(State(state): State<AppState>, req: Request) -> Response {
    let Some(ctx) = req.extensions().get::<AuthContext>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "auth.session_required", "");
    };
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), BODY_LIMIT).await else {
        return bad_value();
    };
    let Ok(body) = serde_json::from_slice::<SetLayout>(&bytes) else {
        return bad_value();
    };
    if !LAYOUTS.contains(&body.layout.as_str()) {
        return bad_value();
    }
    let Some(users) = state.users.clone() else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "");
    };
    match users.set_sidebar_layout(ctx.user_id, &body.layout).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => {
            tracing::error!(error=?e, "set sidebar layout");
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "")
        }
    }
}
