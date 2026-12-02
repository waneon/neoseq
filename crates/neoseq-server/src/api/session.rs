//! Login, logout, and the signed-in account's own settings.

use super::{
    AppState,
    authz::{AnySession, BearerToken},
    error::{ApiError, ApiResult},
};
use crate::identity::{AccountView, AuthError, ServerRole, SessionPurpose};
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/auth/me", get(current_account))
        .route("/v1/auth/password", put(change_password))
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
    #[serde(default = "client_purpose")]
    purpose: String,
    #[serde(default)]
    persistent: bool,
}

fn client_purpose() -> String {
    SessionPurpose::Client.as_str().into()
}

#[derive(Serialize)]
struct LoginResponse {
    access_token: String,
    expires_at: i64,
    account: AccountView,
}

#[derive(Serialize)]
struct CurrentAccountResponse {
    account_id: String,
    username: String,
    server_role: ServerRole,
    purpose: SessionPurpose,
}

#[derive(Deserialize)]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

async fn login(State(state): State<AppState>, Json(request): Json<LoginRequest>) -> ApiResult {
    let purpose = SessionPurpose::parse(&request.purpose)
        .ok_or_else(|| ApiError::bad_request("invalid session purpose\n"))?;
    let session = state
        .identity
        .login(
            &request.username,
            &request.password,
            purpose,
            request.persistent,
        )
        .await
        .map_err(|error| match error {
            AuthError::Invalid | AuthError::Forbidden => {
                ApiError::message(StatusCode::UNAUTHORIZED, "invalid username or password\n")
            }
            error => error.into(),
        })?;
    Ok(Json(LoginResponse {
        access_token: session.access_token,
        expires_at: session.expires_at,
        account: session.account,
    })
    .into_response())
}

async fn logout(State(state): State<AppState>, BearerToken(token): BearerToken) -> ApiResult {
    state.identity.logout(&token).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn current_account(AnySession(principal): AnySession) -> ApiResult {
    Ok(Json(CurrentAccountResponse {
        account_id: principal.id,
        username: principal.username,
        server_role: principal.server_role,
        purpose: principal.purpose,
    })
    .into_response())
}

async fn change_password(
    State(state): State<AppState>,
    AnySession(principal): AnySession,
    Json(request): Json<ChangePasswordRequest>,
) -> ApiResult {
    state
        .identity
        .change_password(&principal, &request.current_password, &request.new_password)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
