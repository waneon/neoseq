//! Graph memberships, managed by the graph's owner.

use super::{
    AppState,
    authz::{Administer, GraphAccess},
    error::{ApiError, ApiResult},
};
use crate::{access::GraphRole, store::StoreError};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, put},
};
use serde::{Deserialize, Serialize};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/graphs/{graph_id}/members", get(list_memberships))
        .route(
            "/v1/graphs/{graph_id}/members/{username}",
            put(grant_membership).delete(revoke_membership),
        )
}

#[derive(Serialize)]
struct MembershipResponse {
    account_id: String,
    username: String,
    role: GraphRole,
    version: u64,
}

#[derive(Serialize)]
struct MembershipsResponse {
    memberships: Vec<MembershipResponse>,
}

#[derive(Deserialize)]
struct GrantRequest {
    role: String,
}

async fn list_memberships(
    State(state): State<AppState>,
    access: GraphAccess<Administer>,
) -> ApiResult {
    let memberships = state.store.list_memberships(&access.graph_id).await?;
    let mut response = Vec::with_capacity(memberships.len());
    for membership in memberships {
        let username = state
            .identity
            .username_for(&membership.account_id)
            .await?
            .ok_or_else(|| ApiError::status(StatusCode::INTERNAL_SERVER_ERROR))?;
        response.push(MembershipResponse {
            account_id: membership.account_id,
            username,
            role: membership.role,
            version: membership.version,
        });
    }
    Ok(Json(MembershipsResponse {
        memberships: response,
    })
    .into_response())
}

/// Target usernames are resolved only after the extractor has shown the
/// caller administers the graph, so outsiders cannot probe account names.
/// The store rechecks that authority in the transaction that changes the row.
async fn grant_membership(
    State(state): State<AppState>,
    access: GraphAccess<Administer>,
    Path((_, username)): Path<(String, String)>,
    Json(request): Json<GrantRequest>,
) -> ApiResult {
    let role = GraphRole::parse(&request.role)
        .filter(|role| role.is_grantable())
        .ok_or_else(|| ApiError::bad_request("role must be editor or viewer\n"))?;
    let account_id = state.identity.resolve_username(&username).await?;
    state
        .store
        .grant_membership(&access.graph_id, &access.principal.id, &account_id, role)
        .await
        .map_err(|error| match error {
            StoreError::InvalidMembershipRole => {
                ApiError::bad_request("owner membership cannot be changed\n")
            }
            error => error.into(),
        })?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn revoke_membership(
    State(state): State<AppState>,
    access: GraphAccess<Administer>,
    Path((_, username)): Path<(String, String)>,
) -> ApiResult {
    let account_id = state.identity.resolve_username(&username).await?;
    state
        .store
        .revoke_membership(&access.graph_id, &access.principal.id, &account_id)
        .await
        .map_err(|error| match error {
            StoreError::InvalidMembershipRole => {
                ApiError::bad_request("owner membership cannot be revoked\n")
            }
            error => error.into(),
        })?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
