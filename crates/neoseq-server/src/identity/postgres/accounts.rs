//! Account administration and username lookups.

use super::{
    PgIdentity, account_in_transaction, account_view, audit_in_transaction, lock_account_mutations,
    require_admin, revoke_account_sessions,
};
use crate::identity::{
    AccountDirectory, AccountPatch, AccountStatus, AccountView, AuthError, Principal, ServerRole,
    credentials::{hash_password, normalize_username, random_value, validate_password},
};
use async_trait::async_trait;
use sqlx::Row;

impl PgIdentity {
    async fn insert_account(
        &self,
        actor: &Principal,
        username: &str,
        password: &str,
        role: ServerRole,
    ) -> Result<AccountView, AuthError> {
        let username = normalize_username(username)?;
        validate_password(password)?;
        let password_hash = hash_password(password).await?;
        let account_id = random_value("acct_", 18)?;
        // Argon2 is deliberately completed before acquiring a connection and
        // the account-mutation lock. Authorization is still rechecked inside
        // the transaction before any state changes.
        let mut transaction = self.pool.begin().await?;
        lock_account_mutations(&mut transaction).await?;
        require_admin(&mut transaction, actor).await?;
        let result = sqlx::query(
            "INSERT INTO account(account_id, username, password_hash, server_role)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(&account_id)
        .bind(&username)
        .bind(password_hash)
        .bind(role.as_str())
        .execute(&mut *transaction)
        .await;
        if let Err(error) = result {
            if error
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref()
                == Some("23505")
            {
                return Err(AuthError::Conflict);
            }
            return Err(AuthError::Unavailable);
        }
        audit_in_transaction(
            &mut transaction,
            Some(&actor.id),
            Some(&account_id),
            "account.create",
        )
        .await?;
        let account = account_in_transaction(&mut transaction, &account_id).await?;
        transaction.commit().await?;
        Ok(account)
    }
}

#[async_trait]
impl AccountDirectory for PgIdentity {
    async fn list_accounts(&self, actor: &Principal) -> Result<Vec<AccountView>, AuthError> {
        let mut transaction = self.pool.begin().await?;
        require_admin(&mut transaction, actor).await?;
        let rows = sqlx::query(
            "SELECT account_id, username, status, server_role, created_at::TEXT AS created_at
             FROM account ORDER BY username, account_id",
        )
        .fetch_all(&mut *transaction)
        .await?;
        let accounts = rows.iter().map(account_view).collect::<Result<_, _>>()?;
        transaction.commit().await?;
        Ok(accounts)
    }

    async fn create_account(
        &self,
        actor: &Principal,
        username: &str,
        password: &str,
        role: ServerRole,
    ) -> Result<AccountView, AuthError> {
        self.insert_account(actor, username, password, role).await
    }

    async fn update_account(
        &self,
        actor: &Principal,
        account_id: &str,
        patch: AccountPatch,
    ) -> Result<AccountView, AuthError> {
        let mut transaction = self.pool.begin().await?;
        lock_account_mutations(&mut transaction).await?;
        require_admin(&mut transaction, actor).await?;
        if patch.status.is_none() && patch.server_role.is_none() {
            return Err(AuthError::InvalidInput("no account fields were supplied"));
        }
        // Global account authority changes are rare and serialized so two
        // administrators cannot concurrently demote the final active pair.
        let current =
            sqlx::query("SELECT status, server_role FROM account WHERE account_id = $1 FOR UPDATE")
                .bind(account_id)
                .fetch_optional(&mut *transaction)
                .await?
                .ok_or(AuthError::InvalidInput("unknown account"))?;
        let current_status = AccountStatus::from_database(current.try_get("status")?)?;
        let current_role = ServerRole::from_database(current.try_get("server_role")?)?;
        let next_status = patch.status.unwrap_or(current_status);
        let next_role = patch.server_role.unwrap_or(current_role);
        if current_status == AccountStatus::Active
            && current_role == ServerRole::Admin
            && (next_status != AccountStatus::Active || next_role != ServerRole::Admin)
        {
            let other_admins: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM account
                 WHERE account_id <> $1 AND status = 'active' AND server_role = 'admin'",
            )
            .bind(account_id)
            .fetch_one(&mut *transaction)
            .await?;
            if other_admins == 0 {
                return Err(AuthError::LastAdmin);
            }
        }
        sqlx::query(
            "UPDATE account SET status = $2, server_role = $3, updated_at = NOW()
             WHERE account_id = $1",
        )
        .bind(account_id)
        .bind(next_status.as_str())
        .bind(next_role.as_str())
        .execute(&mut *transaction)
        .await?;
        revoke_account_sessions(&mut transaction, account_id).await?;
        audit_in_transaction(
            &mut transaction,
            Some(&actor.id),
            Some(account_id),
            "account.update",
        )
        .await?;
        let account = account_in_transaction(&mut transaction, account_id).await?;
        transaction.commit().await?;
        Ok(account)
    }

    async fn reset_password(
        &self,
        actor: &Principal,
        account_id: &str,
        password: &str,
    ) -> Result<(), AuthError> {
        validate_password(password)?;
        let password_hash = hash_password(password).await?;
        let mut transaction = self.pool.begin().await?;
        lock_account_mutations(&mut transaction).await?;
        require_admin(&mut transaction, actor).await?;
        let updated = sqlx::query(
            "UPDATE account SET password_hash = $2,
                                failed_login_attempts = 0,
                                login_blocked_until = NULL,
                                updated_at = NOW()
             WHERE account_id = $1",
        )
        .bind(account_id)
        .bind(password_hash)
        .execute(&mut *transaction)
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(AuthError::InvalidInput("unknown account"));
        }
        revoke_account_sessions(&mut transaction, account_id).await?;
        audit_in_transaction(
            &mut transaction,
            Some(&actor.id),
            Some(account_id),
            "account.password.reset",
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn revoke_sessions(&self, actor: &Principal, account_id: &str) -> Result<(), AuthError> {
        let mut transaction = self.pool.begin().await?;
        lock_account_mutations(&mut transaction).await?;
        require_admin(&mut transaction, actor).await?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM account WHERE account_id = $1)")
                .bind(account_id)
                .fetch_one(&mut *transaction)
                .await?;
        if !exists {
            return Err(AuthError::InvalidInput("unknown account"));
        }
        revoke_account_sessions(&mut transaction, account_id).await?;
        audit_in_transaction(
            &mut transaction,
            Some(&actor.id),
            Some(account_id),
            "account.sessions.revoke",
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn resolve_username(&self, username: &str) -> Result<String, AuthError> {
        let username = normalize_username(username)?;
        let account = sqlx::query_scalar(
            "SELECT account_id FROM account WHERE username = $1 AND status = 'active'",
        )
        .bind(&username)
        .fetch_optional(&self.pool)
        .await?;
        match account {
            Some(account_id) => Ok(account_id),
            None => Err(AuthError::InvalidInput("unknown or disabled account")),
        }
    }

    async fn username_for(&self, account_id: &str) -> Result<Option<String>, AuthError> {
        Ok(
            sqlx::query_scalar("SELECT username FROM account WHERE account_id = $1")
                .bind(account_id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }
}
