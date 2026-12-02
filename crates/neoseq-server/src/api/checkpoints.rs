//! Bulk checkpoint download for initial bootstrap and large catch-up.

use super::{
    AppState,
    authz::{GraphAccess, Read},
    error::{ApiError, ApiResult},
};
use crate::room::RoomError;
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderName, HeaderValue, Response, StatusCode, header},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

const EPOCH_HEADER: &str = "x-neoseq-history-epoch";
const VERSION_HEADER: &str = "x-neoseq-version-vector";
const CHECKSUM_HEADER: &str = "x-neoseq-checkpoint-checksum";

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/graphs/{graph_id}/checkpoint", get(download_checkpoint))
}

/// Metadata headers a cross-origin client must be able to read.
pub(super) fn exposed_headers() -> [HeaderName; 3] {
    [
        HeaderName::from_static(EPOCH_HEADER),
        HeaderName::from_static(VERSION_HEADER),
        HeaderName::from_static(CHECKSUM_HEADER),
    ]
}

/// The bytes, checksum, epoch, and version vector describe one room snapshot
/// taken under the room lock, so a client never mixes generations.
async fn download_checkpoint(
    State(state): State<AppState>,
    access: GraphAccess<Read>,
) -> ApiResult {
    let checkpoint = state
        .rooms
        .export_checkpoint(&access.graph_id, &access.principal.id)
        .await
        .map_err(|error| match error {
            RoomError::Store(error) => error.into(),
            _ => ApiError::status(StatusCode::SERVICE_UNAVAILABLE),
        })?;
    let metadata = [
        (EPOCH_HEADER, checkpoint.history_epoch.to_string()),
        (
            VERSION_HEADER,
            URL_SAFE_NO_PAD.encode(&checkpoint.server_version_vector),
        ),
        (CHECKSUM_HEADER, checkpoint.checksum),
    ];
    let mut response = Response::new(Body::from(checkpoint.bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.neoseq.checkpoint"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    for (name, value) in metadata {
        let value = HeaderValue::from_str(&value)
            .map_err(|_| ApiError::status(StatusCode::INTERNAL_SERVER_ERROR))?;
        response
            .headers_mut()
            .insert(HeaderName::from_static(name), value);
    }
    Ok(response)
}
