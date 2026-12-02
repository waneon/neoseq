//! PostgreSQL-backed accounts and opaque sessions.

mod accounts;
mod sessions;

use super::{
    AccountStatus, AccountView, AuthError, Principal, ServerRole,
    credentials::{
        hash_password, hash_password_blocking, normalize_username, random_value, validate_password,
    },
};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::sync::Arc;

const ACCOUNT_MUTATION_LOCK_ID: i64 = 715_887_125;
const INSERT_ACCOUNT_AUDIT: &str = "INSERT INTO account_audit_event(
        actor_account_id, subject_account_id, action, result_code
     ) VALUES ($1, $2, $3, 'ok')";

/// PostgreSQL-backed account and opaque-session authority.
#[derive(Clone)]
pub struct PgIdentity {
    pool: PgPool,
    dummy_password_hash: Arc<str>,
}

impl PgIdentity {
    pub fn new(pool: PgPool) -> Result<Self, AuthError> {
        Ok(Self {
            pool,
            dummy_password_hash: Arc::from(hash_password_blocking(
                "this password deliberately never authenticates",
            )?),
        })
    }

    /// Creates the first active administrator, or leaves an initialized identity
    /// store untouched. The check inside the advisory lock remains authoritative;
    /// the early check avoids validating and hashing a retained bootstrap secret on
    /// every normal server restart.
    pub async fn bootstrap_admin_if_absent(
        &self,
        username: &str,
        password: &str,
    ) -> Result<Option<AccountView>, AuthError> {
        if self.has_active_admin().await? {
            return Ok(None);
        }

        let username = normalize_username(username)?;
        validate_password(password)?;
        let password_hash = hash_password(password).await?;
        let account_id = random_value("acct_", 18)?;
        let mut transaction = self.pool.begin().await?;
        lock_account_mutations(&mut transaction).await?;
        let existing: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM account WHERE status = 'active' AND server_role = 'admin'",
        )
        .fetch_one(&mut *transaction)
        .await?;
        if existing != 0 {
            return Ok(None);
        }
        sqlx::query(
            "INSERT INTO account(account_id, username, password_hash, server_role)
             VALUES ($1, $2, $3, 'admin')",
        )
        .bind(&account_id)
        .bind(username)
        .bind(password_hash)
        .execute(&mut *transaction)
        .await?;
        audit_in_transaction(
            &mut transaction,
            None,
            Some(&account_id),
            "account.bootstrap",
        )
        .await?;
        let account = account_in_transaction(&mut transaction, &account_id).await?;
        transaction.commit().await?;
        Ok(Some(account))
    }

    /// Reports whether routine account administration is already bootstrapped.
    pub async fn has_active_admin(&self) -> Result<bool, AuthError> {
        sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM account WHERE status = 'active' AND server_role = 'admin'
             )",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Into::into)
    }

    pub(super) async fn audit(
        &self,
        actor: Option<&str>,
        subject: Option<&str>,
        action: &str,
    ) -> Result<(), AuthError> {
        sqlx::query(INSERT_ACCOUNT_AUDIT)
            .bind(actor)
            .bind(subject)
            .bind(action)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

pub(super) async fn lock_account_mutations(
    transaction: &mut Transaction<'_, Postgres>,
) -> Result<(), AuthError> {
    // Account administration is rare. Serializing it keeps an actor's
    // transaction-local authorization stable against concurrent demotion and
    // shares the same last-admin boundary as bootstrap and role changes.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(ACCOUNT_MUTATION_LOCK_ID)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub(super) async fn require_admin(
    transaction: &mut Transaction<'_, Postgres>,
    actor: &Principal,
) -> Result<(), AuthError> {
    if !actor.may_administer_accounts() {
        return Err(AuthError::Forbidden);
    }
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM account
            WHERE account_id = $1 AND status = 'active' AND server_role = 'admin'
         )",
    )
    .bind(&actor.id)
    .fetch_one(&mut **transaction)
    .await?;
    if allowed {
        Ok(())
    } else {
        Err(AuthError::Forbidden)
    }
}

pub(super) async fn account_in_transaction(
    transaction: &mut Transaction<'_, Postgres>,
    account_id: &str,
) -> Result<AccountView, AuthError> {
    let row = sqlx::query(
        "SELECT account_id, username, status, server_role, created_at::TEXT AS created_at
         FROM account WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_optional(&mut **transaction)
    .await?
    .ok_or(AuthError::InvalidInput("unknown account"))?;
    account_view(&row)
}

pub(super) async fn revoke_account_sessions(
    transaction: &mut Transaction<'_, Postgres>,
    account_id: &str,
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE account_session SET revoked_at = NOW()
         WHERE account_id = $1 AND revoked_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

pub(super) async fn audit_in_transaction(
    transaction: &mut Transaction<'_, Postgres>,
    actor: Option<&str>,
    subject: Option<&str>,
    action: &str,
) -> Result<(), AuthError> {
    sqlx::query(INSERT_ACCOUNT_AUDIT)
        .bind(actor)
        .bind(subject)
        .bind(action)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub(super) fn account_view(row: &sqlx::postgres::PgRow) -> Result<AccountView, AuthError> {
    Ok(AccountView {
        account_id: row.try_get("account_id")?,
        username: row.try_get("username")?,
        status: AccountStatus::from_database(row.try_get("status")?)?,
        server_role: ServerRole::from_database(row.try_get("server_role")?)?,
        created_at: row.try_get("created_at")?,
    })
}
