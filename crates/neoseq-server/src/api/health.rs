//! Liveness, readiness, and metrics.

use super::AppState;
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderValue, Response, StatusCode, header},
    response::IntoResponse,
    routing::get,
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/livez", get(liveness))
        .route("/readyz", get(readiness))
        .route("/metrics", get(metrics))
}

async fn liveness() -> &'static str {
    "ok\n"
}

/// Ready means the database answers; the appliance and ingress probe this.
async fn readiness(State(state): State<AppState>) -> impl IntoResponse {
    let request_id = state.metrics.next_request_id();
    match state.store.ready().await {
        Ok(()) => {
            tracing::info!(request_id, endpoint = "readyz", result = "ready");
            (StatusCode::OK, "ready\n")
        }
        Err(_) => {
            tracing::warn!(request_id, endpoint = "readyz", result = "not_ready");
            (StatusCode::SERVICE_UNAVAILABLE, "not ready\n")
        }
    }
}

async fn metrics(State(state): State<AppState>) -> Response<Body> {
    let mut response = Response::new(Body::from(state.metrics.render()));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/openmetrics-text; version=1.0.0; charset=utf-8"),
    );
    response
}
