//! Accounts, sessions, and the server-wide roles that govern them.
//!
//! Session and account-administration policy is decided by the types here.
//! [`PgIdentity`] enforces it against durable state; the HTTP layer declares
//! it through its session extractors.

mod credentials;
mod postgres;

use async_trait::async_trait;
use serde::Serialize;
use thiserror::Error;

pub use postgres::PgIdentity;

const CLIENT_SESSION_SECONDS: i64 = 12 * 60 * 60;
const PERSISTENT_CLIENT_SESSION_SECONDS: i64 = 30 * 24 * 60 * 60;
const ADMIN_SESSION_SECONDS: i64 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPurpose {
    Client,
    Admin,
}

impl SessionPurpose {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Admin => "admin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "client" => Some(Self::Client),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }

    pub(crate) fn from_database(value: &str) -> Result<Self, AuthError> {
        Self::parse(value).ok_or(AuthError::Unavailable)
    }

    /// Admin sessions are issued only to administrators; any account may hold
    /// a client session.
    pub const fn is_available_to(self, role: ServerRole) -> bool {
        match self {
            Self::Client => true,
            Self::Admin => matches!(role, ServerRole::Admin),
        }
    }

    /// Fixed session lifetime in seconds. Only client sessions honor a
    /// persistence request.
    pub const fn lifetime_seconds(self, persistent: bool) -> i64 {
        match (self, persistent) {
            (Self::Client, true) => PERSISTENT_CLIENT_SESSION_SECONDS,
            (Self::Client, false) => CLIENT_SESSION_SECONDS,
            (Self::Admin, _) => ADMIN_SESSION_SECONDS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    /// Stable account identity used by memberships and audit records.
    pub id: String,
    pub username: String,
    pub server_role: ServerRole,
    pub purpose: SessionPurpose,
}

impl Principal {
    pub const fn is_admin(&self) -> bool {
        matches!(self.server_role, ServerRole::Admin)
    }

    /// Account administration requires an administrator holding an admin
    /// session. The identity store rechecks the account's current role inside
    /// each administrative transaction.
    pub const fn may_administer_accounts(&self) -> bool {
        self.is_admin() && matches!(self.purpose, SessionPurpose::Admin)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    Active,
    Disabled,
}

impl AccountStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }

    pub(crate) fn from_database(value: &str) -> Result<Self, AuthError> {
        Self::parse(value).ok_or(AuthError::Unavailable)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerRole {
    User,
    Admin,
}

impl ServerRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Admin => "admin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }

    pub(crate) fn from_database(value: &str) -> Result<Self, AuthError> {
        Self::parse(value).ok_or(AuthError::Unavailable)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountView {
    pub account_id: String,
    pub username: String,
    pub status: AccountStatus,
    pub server_role: ServerRole,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginSession {
    pub access_token: String,
    pub account: AccountView,
    pub purpose: SessionPurpose,
    /// Unix timestamp in seconds. This is an absolute lifetime, not a sliding
    /// promise that could keep a stolen credential alive indefinitely.
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AccountPatch {
    pub status: Option<AccountStatus>,
    pub server_role: Option<ServerRole>,
}

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("authentication credentials are invalid")]
    Invalid,
    #[error("the account operation is forbidden")]
    Forbidden,
    #[error("the account already exists")]
    Conflict,
    #[error("account input is invalid: {0}")]
    InvalidInput(&'static str),
    #[error("the last active administrator cannot be disabled or demoted")]
    LastAdmin,
    #[error("the identity store is unavailable")]
    Unavailable,
}

impl From<sqlx::Error> for AuthError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

/// Sessions: issuing, verifying, and ending them, and the signed-in
/// account's own password.
#[async_trait]
pub trait SessionAuthority: Send + Sync + 'static {
    /// Resolves a bounded, revocable transport credential into a stable account.
    /// Verification remains asynchronous so revocation and account status are
    /// authoritative for long-lived WebSocket sessions.
    async fn verify(&self, token: &str) -> Result<Principal, AuthError>;
    async fn login(
        &self,
        username: &str,
        password: &str,
        purpose: SessionPurpose,
        persistent: bool,
    ) -> Result<LoginSession, AuthError>;
    async fn logout(&self, token: &str) -> Result<(), AuthError>;
    async fn change_password(
        &self,
        principal: &Principal,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), AuthError>;
}

/// Accounts: administration by an administrator, and username lookups for
/// graph membership.
#[async_trait]
pub trait AccountDirectory: Send + Sync + 'static {
    async fn list_accounts(&self, actor: &Principal) -> Result<Vec<AccountView>, AuthError>;
    async fn create_account(
        &self,
        actor: &Principal,
        username: &str,
        password: &str,
        role: ServerRole,
    ) -> Result<AccountView, AuthError>;
    async fn update_account(
        &self,
        actor: &Principal,
        account_id: &str,
        patch: AccountPatch,
    ) -> Result<AccountView, AuthError>;
    async fn reset_password(
        &self,
        actor: &Principal,
        account_id: &str,
        password: &str,
    ) -> Result<(), AuthError>;
    async fn revoke_sessions(&self, actor: &Principal, account_id: &str) -> Result<(), AuthError>;
    async fn resolve_username(&self, username: &str) -> Result<String, AuthError>;
    async fn username_for(&self, account_id: &str) -> Result<Option<String>, AuthError>;
}

/// The whole identity service, as the API uses it.
pub trait IdentityService: SessionAuthority + AccountDirectory {}

impl<T: SessionAuthority + AccountDirectory> IdentityService for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_enums_share_database_and_json_names() {
        assert_eq!(
            SessionPurpose::parse("client"),
            Some(SessionPurpose::Client)
        );
        assert_eq!(
            AccountStatus::parse("disabled"),
            Some(AccountStatus::Disabled)
        );
        assert_eq!(ServerRole::parse("admin"), Some(ServerRole::Admin));
        assert_eq!(
            serde_json::to_string(&SessionPurpose::Admin).unwrap(),
            "\"admin\""
        );
        assert_eq!(
            serde_json::to_string(&AccountStatus::Active).unwrap(),
            "\"active\""
        );
        assert_eq!(
            serde_json::to_string(&ServerRole::User).unwrap(),
            "\"user\""
        );
        assert!(matches!(
            ServerRole::from_database("superuser"),
            Err(AuthError::Unavailable)
        ));

        let principal = Principal {
            id: "account".into(),
            username: "admin".into(),
            server_role: ServerRole::Admin,
            purpose: SessionPurpose::Admin,
        };
        assert!(principal.is_admin());
        assert!(principal.may_administer_accounts());
        let client = Principal {
            purpose: SessionPurpose::Client,
            ..principal
        };
        assert!(!client.may_administer_accounts());
    }

    #[test]
    fn admin_sessions_are_short_and_reserved_for_administrators() {
        assert!(SessionPurpose::Admin.is_available_to(ServerRole::Admin));
        assert!(!SessionPurpose::Admin.is_available_to(ServerRole::User));
        assert!(SessionPurpose::Client.is_available_to(ServerRole::User));
        assert_eq!(SessionPurpose::Admin.lifetime_seconds(true), 60 * 60);
        assert_eq!(SessionPurpose::Client.lifetime_seconds(false), 12 * 60 * 60);
        assert_eq!(
            SessionPurpose::Client.lifetime_seconds(true),
            30 * 24 * 60 * 60
        );
    }
}
