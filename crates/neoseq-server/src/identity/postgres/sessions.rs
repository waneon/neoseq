//! Login, verification, logout, and self-service password changes.

use super::{PgIdentity, audit_in_transaction, revoke_account_sessions};
use crate::identity::{
    AccountStatus, AccountView, AuthError, LoginSession, Principal, ServerRole, SessionAuthority,
    SessionPurpose,
    credentials::{
        hash_password, normalize_username, random_value, token_digest, validate_password,
        verify_password,
    },
};
use async_trait::async_trait;
use sqlx::Row;

#[async_trait]
impl SessionAuthority for PgIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, AuthError> {
        let digest = token_digest(token);
        let row = sqlx::query(
            "SELECT a.account_id, a.username, a.server_role, s.purpose
             FROM account_session s
             JOIN account a ON a.account_id = s.account_id
             WHERE s.session_id_hash = $1
               AND s.revoked_at IS NULL
               AND s.expires_at > NOW()
               AND a.status = 'active'",
        )
        .bind(digest)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(AuthError::Invalid)?;
        Ok(Principal {
            id: row.try_get("account_id")?,
            username: row.try_get("username")?,
            server_role: ServerRole::from_database(row.try_get("server_role")?)?,
            purpose: SessionPurpose::from_database(row.try_get("purpose")?)?,
        })
    }

    async fn login(
        &self,
        username: &str,
        password: &str,
        purpose: SessionPurpose,
        persistent: bool,
    ) -> Result<LoginSession, AuthError> {
        let username = normalize_username(username)?;
        let row = sqlx::query(
            "SELECT account_id, username, password_hash, status, server_role,
                    COALESCE(login_blocked_until > NOW(), FALSE) AS blocked,
                    created_at::TEXT AS created_at
             FROM account WHERE username = $1",
        )
        .bind(&username)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            // An unknown username costs exactly one verification, so the
            // response time does not say whether the account exists.
            verify_password(password.to_owned(), self.dummy_password_hash.to_string()).await?;
            return Err(AuthError::Invalid);
        };
        let account_id: String = row.try_get("account_id")?;
        let blocked: bool = row.try_get("blocked")?;
        let status = AccountStatus::from_database(row.try_get("status")?)?;
        let role = ServerRole::from_database(row.try_get("server_role")?)?;
        // A locked or disabled account is refused before the hash is checked:
        // the lockout exists to stop paying for guesses against it.
        if blocked || status != AccountStatus::Active {
            return Err(AuthError::Invalid);
        }
        let password_hash: String = row.try_get("password_hash")?;
        let password_valid = verify_password(password.to_owned(), password_hash).await?;
        if !password_valid {
            sqlx::query(
                "UPDATE account SET
                    failed_login_attempts = CASE
                        WHEN login_blocked_until IS NOT NULL AND login_blocked_until <= NOW()
                            THEN 1
                        ELSE failed_login_attempts + 1
                    END,
                    login_blocked_until = CASE
                        WHEN (CASE
                            WHEN login_blocked_until IS NOT NULL AND login_blocked_until <= NOW()
                                THEN 1
                            ELSE failed_login_attempts + 1
                        END) >= 5 THEN NOW() + INTERVAL '30 seconds'
                        ELSE NULL
                    END,
                    updated_at = NOW()
                 WHERE account_id = $1",
            )
            .bind(&account_id)
            .execute(&self.pool)
            .await?;
            return Err(AuthError::Invalid);
        }
        if !purpose.is_available_to(role) {
            return Err(AuthError::Invalid);
        }
        sqlx::query(
            "UPDATE account SET failed_login_attempts = 0,
                                login_blocked_until = NULL,
                                updated_at = NOW()
             WHERE account_id = $1",
        )
        .bind(&account_id)
        .execute(&self.pool)
        .await?;
        let token = random_value("ns_", 32)?;
        let ttl = purpose.lifetime_seconds(persistent);
        let expires_at: i64 = sqlx::query_scalar(
            "INSERT INTO account_session(session_id_hash, account_id, purpose, expires_at)
             VALUES ($1, $2, $3, NOW() + make_interval(secs => $4::DOUBLE PRECISION))
             RETURNING EXTRACT(EPOCH FROM expires_at)::BIGINT",
        )
        .bind(token_digest(&token))
        .bind(&account_id)
        .bind(purpose.as_str())
        .bind(ttl as f64)
        .fetch_one(&self.pool)
        .await?;
        self.audit(Some(&account_id), Some(&account_id), "session.login")
            .await?;
        Ok(LoginSession {
            access_token: token,
            account: AccountView {
                account_id,
                username: row.try_get("username")?,
                status,
                server_role: role,
                created_at: row.try_get("created_at")?,
            },
            purpose,
            expires_at,
        })
    }

    async fn logout(&self, token: &str) -> Result<(), AuthError> {
        sqlx::query(
            "UPDATE account_session SET revoked_at = NOW()
             WHERE session_id_hash = $1 AND revoked_at IS NULL",
        )
        .bind(token_digest(token))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn change_password(
        &self,
        principal: &Principal,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), AuthError> {
        validate_password(new_password)?;
        let password_hash: String = sqlx::query_scalar(
            "SELECT password_hash FROM account
             WHERE account_id = $1 AND status = 'active'",
        )
        .bind(&principal.id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(AuthError::Invalid)?;
        if !verify_password(current_password.to_owned(), password_hash.clone()).await? {
            return Err(AuthError::Invalid);
        }
        let next_hash = hash_password(new_password).await?;
        let mut transaction = self.pool.begin().await?;
        // Password verification is deliberately outside the transaction. The
        // old hash and active status make this update the authoritative
        // transaction-local recheck, so a concurrent reset cannot be lost.
        let updated = sqlx::query(
            "UPDATE account SET password_hash = $2, updated_at = NOW()
             WHERE account_id = $1 AND status = 'active' AND password_hash = $3",
        )
        .bind(&principal.id)
        .bind(next_hash)
        .bind(password_hash)
        .execute(&mut *transaction)
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(AuthError::Invalid);
        }
        revoke_account_sessions(&mut transaction, &principal.id).await?;
        audit_in_transaction(
            &mut transaction,
            Some(&principal.id),
            Some(&principal.id),
            "account.password.change",
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}
