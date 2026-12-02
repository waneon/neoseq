//! Server-wide account administration.

use super::{
    AppState,
    authz::AdminSession,
    error::{ApiError, ApiResult},
};
use crate::identity::{AccountPatch, AccountStatus, AccountView, AuthError, ServerRole};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{delete, get, patch, put},
};
use serde::{Deserialize, Serialize};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/admin/accounts",
            get(list_accounts).post(create_account),
        )
        .route("/v1/admin/accounts/{account_id}", patch(update_account))
        .route(
            "/v1/admin/accounts/{account_id}/password",
            put(reset_account_password),
        )
        .route(
            "/v1/admin/accounts/{account_id}/sessions",
            delete(revoke_account_sessions),
        )
}

#[derive(Serialize)]
struct AccountsResponse {
    accounts: Vec<AccountView>,
}

#[derive(Deserialize)]
struct CreateAccountRequest {
    username: String,
    password: String,
    #[serde(default = "user_role")]
    server_role: String,
}

fn user_role() -> String {
    ServerRole::User.as_str().into()
}

#[derive(Deserialize)]
struct UpdateAccountRequest {
    status: Option<String>,
    server_role: Option<String>,
}

#[derive(Deserialize)]
struct ResetPasswordRequest {
    password: String,
}

fn parse_server_role(value: &str) -> Result<ServerRole, AuthError> {
    ServerRole::parse(value).ok_or(AuthError::InvalidInput("invalid server role"))
}

async fn list_accounts(
    State(state): State<AppState>,
    AdminSession(actor): AdminSession,
) -> ApiResult {
    let accounts = state.identity.list_accounts(&actor).await?;
    Ok(Json(AccountsResponse { accounts }).into_response())
}

async fn create_account(
    State(state): State<AppState>,
    AdminSession(actor): AdminSession,
    Json(request): Json<CreateAccountRequest>,
) -> ApiResult {
    let role = parse_server_role(&request.server_role)?;
    let account = state
        .identity
        .create_account(&actor, &request.username, &request.password, role)
        .await?;
    Ok((StatusCode::CREATED, Json(account)).into_response())
}

async fn update_account(
    State(state): State<AppState>,
    AdminSession(actor): AdminSession,
    Path(account_id): Path<String>,
    Json(request): Json<UpdateAccountRequest>,
) -> ApiResult {
    let status = request
        .status
        .as_deref()
        .map(|status| {
            AccountStatus::parse(status)
                .ok_or_else(|| ApiError::bad_request("invalid account status\n"))
        })
        .transpose()?;
    let server_role = request
        .server_role
        .as_deref()
        .map(parse_server_role)
        .transpose()?;
    let account = state
        .identity
        .update_account(
            &actor,
            &account_id,
            AccountPatch {
                status,
                server_role,
            },
        )
        .await?;
    Ok(Json(account).into_response())
}

async fn reset_account_password(
    State(state): State<AppState>,
    AdminSession(actor): AdminSession,
    Path(account_id): Path<String>,
    Json(request): Json<ResetPasswordRequest>,
) -> ApiResult {
    state
        .identity
        .reset_password(&actor, &account_id, &request.password)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn revoke_account_sessions(
    State(state): State<AppState>,
    AdminSession(actor): AdminSession,
    Path(account_id): Path<String>,
) -> ApiResult {
    state.identity.revoke_sessions(&actor, &account_id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
