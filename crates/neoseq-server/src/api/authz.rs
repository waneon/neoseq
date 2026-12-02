//! Who may call each route.
//!
//! A handler states its requirement by taking one of these extractors, so the
//! decision is made here rather than in the handler body:
//!
//! - [`AnySession`]: any valid session (account self-service);
//! - [`ClientSession`]: a client session (graph API and live sync);
//! - [`AdminSession`]: an administrator's admin session (account management);
//! - [`GraphAccess`]: a client session whose membership in the `{graph_id}`
//!   path segment permits a [`GraphAction`].
//!
//! Authentication runs before the request body is read. Storage rechecks
//! graph and account authority inside the transaction that acts on it, using
//! the same policy.

use super::{
    AppState,
    error::{ApiError, ApiResult},
};
use crate::{
    access::GraphAction,
    identity::{Principal, SessionPurpose},
};
use axum::{
    extract::{FromRequestParts, RawPathParams},
    http::{HeaderMap, StatusCode, header, request::Parts},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use domain::GraphId;
use std::marker::PhantomData;

/// Browsers cannot set `Authorization` on a WebSocket, so the credential
/// travels as a base64url subprotocol entry instead.
const WEBSOCKET_CREDENTIAL_PREFIX: &str = "neoseq.auth.";

pub(super) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|token| !token.is_empty())
}

/// The credential of a WebSocket upgrade: a bearer header from non-browser
/// clients, otherwise the subprotocol entry. Never a URL parameter.
pub(super) fn websocket_token(headers: &HeaderMap) -> Option<String> {
    if let Some(token) = bearer_token(headers) {
        return Some(token.to_owned());
    }
    let encoded = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)?
        .to_str()
        .ok()?
        .split(',')
        .map(str::trim)
        .find_map(|protocol| protocol.strip_prefix(WEBSOCKET_CREDENTIAL_PREFIX))
        .filter(|token| !token.is_empty())?;
    String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).ok()?).ok()
}

/// Resolves a credential into a principal. An unknown, expired, or revoked
/// credential is 401; a valid session of the wrong purpose is 403.
pub(super) async fn authenticate(
    state: &AppState,
    token: &str,
    purpose: Option<SessionPurpose>,
) -> ApiResult<Principal> {
    let principal = state
        .identity
        .verify(token)
        .await
        .map_err(|_| ApiError::status(StatusCode::UNAUTHORIZED))?;
    if purpose.is_some_and(|purpose| purpose != principal.purpose) {
        return Err(ApiError::status(StatusCode::FORBIDDEN));
    }
    Ok(principal)
}

/// The raw bearer credential, for logout, which revokes whatever it names.
pub(super) struct BearerToken(pub String);

impl FromRequestParts<AppState> for BearerToken {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &AppState) -> ApiResult<Self> {
        bearer_token(&parts.headers)
            .map(|token| Self(token.to_owned()))
            .ok_or_else(|| ApiError::status(StatusCode::UNAUTHORIZED))
    }
}

async fn session(
    parts: &Parts,
    state: &AppState,
    purpose: Option<SessionPurpose>,
) -> ApiResult<Principal> {
    let token =
        bearer_token(&parts.headers).ok_or_else(|| ApiError::status(StatusCode::UNAUTHORIZED))?;
    authenticate(state, token, purpose).await
}

pub(super) struct AnySession(pub Principal);

impl FromRequestParts<AppState> for AnySession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        session(parts, state, None).await.map(Self)
    }
}

pub(super) struct ClientSession(pub Principal);

impl FromRequestParts<AppState> for ClientSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        session(parts, state, Some(SessionPurpose::Client))
            .await
            .map(Self)
    }
}

pub(super) struct AdminSession(pub Principal);

impl FromRequestParts<AppState> for AdminSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let principal = session(parts, state, Some(SessionPurpose::Admin)).await?;
        if principal.may_administer_accounts() {
            Ok(Self(principal))
        } else {
            Err(ApiError::status(StatusCode::FORBIDDEN))
        }
    }
}

/// A graph action named at the type level, so a handler's signature states it.
pub(super) trait Requirement: Send + Sync + 'static {
    const ACTION: GraphAction;
}

pub(super) struct Read;

impl Requirement for Read {
    const ACTION: GraphAction = GraphAction::Read;
}

pub(super) struct Administer;

impl Requirement for Administer {
    const ACTION: GraphAction = GraphAction::Administer;
}

/// A client session whose membership in the `{graph_id}` path segment permits
/// `R`. Malformed, missing, and forbidden graphs share one 403 response so the
/// API never reveals whether a graph exists to someone outside it.
pub(super) struct GraphAccess<R> {
    pub principal: Principal,
    pub graph_id: GraphId,
    requirement: PhantomData<R>,
}

impl<R: Requirement> FromRequestParts<AppState> for GraphAccess<R> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let ClientSession(principal) = ClientSession::from_request_parts(parts, state).await?;
        let params = RawPathParams::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::status(StatusCode::FORBIDDEN))?;
        let graph_id = params
            .iter()
            .find_map(|(name, value)| (name == "graph_id").then_some(value))
            .and_then(|value| GraphId::new(value).ok())
            .ok_or_else(|| ApiError::status(StatusCode::FORBIDDEN))?;
        state
            .store
            .authorize(&graph_id, &principal.id)
            .await?
            .permits(R::ACTION)?;
        Ok(Self {
            principal,
            graph_id,
            requirement: PhantomData,
        })
    }
}
