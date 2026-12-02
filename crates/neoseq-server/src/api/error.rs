//! The HTTP error vocabulary.
//!
//! Domain services remain transport-agnostic; this boundary owns the stable
//! status and response-body contract exposed by the API. Every domain error is
//! mapped explicitly so a new variant cannot fall into a default by accident.

use crate::{identity::AuthError, store::StoreError};
use axum::{
    body::Body,
    http::{Response, StatusCode},
    response::IntoResponse,
};

pub(super) type ApiResult<T = Response<Body>> = Result<T, ApiError>;

pub(super) enum ApiError {
    Status(StatusCode),
    Message(StatusCode, &'static str),
    Auth(AuthError),
    Store(StoreError),
}

impl ApiError {
    pub(super) const fn status(status: StatusCode) -> Self {
        Self::Status(status)
    }

    pub(super) const fn message(status: StatusCode, message: &'static str) -> Self {
        Self::Message(status, message)
    }

    pub(super) const fn bad_request(message: &'static str) -> Self {
        Self::Message(StatusCode::BAD_REQUEST, message)
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        Self::Auth(error)
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response<Body> {
        match self {
            Self::Status(status) => status.into_response(),
            Self::Message(status, message) => (status, message).into_response(),
            Self::Auth(error) => auth_response(error),
            Self::Store(error) => store_response(error),
        }
    }
}

fn auth_response(error: AuthError) -> Response<Body> {
    match error {
        AuthError::Invalid => StatusCode::UNAUTHORIZED.into_response(),
        AuthError::Forbidden => StatusCode::FORBIDDEN.into_response(),
        AuthError::Conflict => (StatusCode::CONFLICT, "account already exists\n").into_response(),
        AuthError::InvalidInput(message) => (StatusCode::BAD_REQUEST, message).into_response(),
        AuthError::LastAdmin => (
            StatusCode::CONFLICT,
            "the last active administrator cannot be changed\n",
        )
            .into_response(),
        AuthError::Unavailable => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn store_response(error: StoreError) -> Response<Body> {
    match error {
        StoreError::AccessDenied | StoreError::ReadOnly => StatusCode::FORBIDDEN.into_response(),
        StoreError::QuotaExceeded => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        StoreError::GraphAlreadyExists => {
            (StatusCode::CONFLICT, "graph already exists\n").into_response()
        }
        // Handlers that can provoke these map them with their own context;
        // reaching here means storage is in a state the request cannot fix.
        StoreError::InvalidMembershipRole
        | StoreError::InvalidUpdateIdentity
        | StoreError::StaleHistory
        | StoreError::SchemaMismatch { .. }
        | StoreError::Corrupt(_)
        | StoreError::Unavailable(_)
        | StoreError::Database(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
