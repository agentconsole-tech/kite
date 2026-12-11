//! The webhook listener (feature `routines/triggers`): `POST /hooks/<public_id>`
//! on `127.0.0.1` only, so nothing outside this Mac reaches it unless the
//! person puts a tunnel in front. Transport only: the engine
//! (`org_engine::webhooks`) checks the signature, replay and routine, and
//! fires it. Answers: 202 fired, 200 replayed (already handled), 401 bad
//! signature, 404 unknown URL, 409 routine not active, 413 too large.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use org_core::webhooks::{Delivery, MAX_BODY};
use org_core::OrgError;
use org_engine::Engine;
use serde_json::json;

/// Default port; `serve` falls back to any free port when it's taken.
pub const DEFAULT_PORT: u16 = 4747;

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

async fn hook(
    State(engine): State<Arc<Engine>>,
    Path(public_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let d = Delivery {
        authorization: header(&headers, "authorization"),
        signature: header(&headers, "x-kite-signature"),
        hub_signature: header(&headers, "x-hub-signature-256"),
        timestamp: header(&headers, "x-kite-timestamp"),
        body: &body,
    };
    match engine.receive_webhook(&public_id, d).await {
        Ok(out) if out.status == "replayed" => {
            (StatusCode::OK, Json(json!({ "status": "replayed" })))
        }
        Ok(out) => (
            StatusCode::ACCEPTED,
            Json(
                json!({ "status": out.status, "runId": out.run.as_ref().map(|r| r.id.clone()), "runStatus": out.run.map(|r| r.status) }),
            ),
        ),
        Err(e) => {
            let code = match &e {
                OrgError::NotFound { .. } => StatusCode::NOT_FOUND,
                OrgError::Forbidden { .. } => StatusCode::UNAUTHORIZED,
                OrgError::Conflict { .. } => StatusCode::CONFLICT,
                OrgError::Invalid { .. } if e.to_string().contains("too large") => {
                    StatusCode::PAYLOAD_TOO_LARGE
                }
                OrgError::Invalid { .. } => StatusCode::BAD_REQUEST,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            // Unknown URLs say nothing more than "not found".
            (
                code,
                Json(
                    json!({ "error": if code == StatusCode::NOT_FOUND { "Not found".to_string() } else { e.to_string() } }),
                ),
            )
        }
    }
}

/// The router, for tests and for `serve`.
pub fn router(engine: Arc<Engine>) -> Router {
    Router::new()
        .route("/hooks/{public_id}", post(hook))
        .layer(DefaultBodyLimit::max(MAX_BODY + 1))
        .with_state(engine)
}

/// Listen on `127.0.0.1:port` (or a free port if it's taken), tell the engine
/// its base URL, and serve until the runtime stops. Returns the address.
pub async fn serve(engine: Arc<Engine>, port: u16) -> std::io::Result<SocketAddr> {
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => l,
        Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?,
    };
    let addr = listener.local_addr()?;
    engine.set_webhook_base(Some(format!("http://{addr}")));
    let app = router(engine);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::warn!(target: "kite::org", "webhook listener stopped: {e}");
        }
    });
    Ok(addr)
}
