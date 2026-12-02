//! Graph memberships and the administration checks that guard them.

use super::{
    MembershipListing, MembershipStore, PgStore, StoreError,
    rows::{as_i64, as_u32, as_u64, audit, role_from_database, status_from_database},
};
use crate::access::{GraphAction, GraphRole, Membership, MembershipChange};
use async_trait::async_trait;
use domain::GraphId;
use sqlx::{Postgres, Row, Transaction};

#[async_trait]
impl MembershipStore for PgStore {
    async fn authorize(
        &self,
        graph_id: &GraphId,
        account_id: &str,
    ) -> Result<Membership, StoreError> {
        let row = sqlx::query(
            "SELECT m.role, m.version, g.status, g.schema_version
             FROM graph_membership m
             JOIN graph g ON g.graph_id = m.graph_id
             WHERE m.graph_id = $1 AND m.account_id = $2 AND m.revoked_at IS NULL",
        )
        .bind(graph_id.as_str())
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::AccessDenied)?;
        Ok(Membership {
            role: role_from_database(row.try_get("role")?)?,
            status: status_from_database(row.try_get("status")?)?,
            version: as_u64(row.try_get("version")?)?,
            schema_version: as_u32(row.try_get("schema_version")?)?,
        })
    }

    async fn list_memberships(
        &self,
        graph_id: &GraphId,
    ) -> Result<Vec<MembershipListing>, StoreError> {
        let rows = sqlx::query(
            "SELECT account_id, role, version
             FROM graph_membership
             WHERE graph_id = $1 AND revoked_at IS NULL
             ORDER BY account_id",
        )
        .bind(graph_id.as_str())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(MembershipListing {
                    account_id: row.try_get("account_id")?,
                    role: role_from_database(row.try_get("role")?)?,
                    version: as_u64(row.try_get("version")?)?,
                })
            })
            .collect()
    }

    async fn grant_membership(
        &self,
        graph_id: &GraphId,
        actor_account_id: &str,
        account_id: &str,
        role: GraphRole,
    ) -> Result<u64, StoreError> {
        let change = MembershipChange::Grant(role);
        change.check(None)?;
        let mut transaction = self.pool.begin().await?;
        lock_and_authorize_administrator(&mut transaction, graph_id, actor_account_id).await?;
        change.check(active_membership_role(&mut transaction, graph_id, account_id).await?)?;
        let version = bump_membership_version(&mut transaction, graph_id).await?;
        sqlx::query(
            "INSERT INTO graph_membership(graph_id, account_id, role, version, revoked_at)
             VALUES ($1, $2, $3, $4, NULL)
             ON CONFLICT(graph_id, account_id) DO UPDATE
             SET role = EXCLUDED.role, version = EXCLUDED.version, revoked_at = NULL",
        )
        .bind(graph_id.as_str())
        .bind(account_id)
        .bind(role.as_str())
        .bind(as_i64(version)?)
        .execute(&mut *transaction)
        .await?;
        audit(
            &mut transaction,
            graph_id,
            actor_account_id,
            "membership.grant",
            "ok",
        )
        .await?;
        transaction.commit().await?;
        Ok(version)
    }

    async fn revoke_membership(
        &self,
        graph_id: &GraphId,
        actor_account_id: &str,
        account_id: &str,
    ) -> Result<u64, StoreError> {
        let mut transaction = self.pool.begin().await?;
        lock_and_authorize_administrator(&mut transaction, graph_id, actor_account_id).await?;
        MembershipChange::Revoke
            .check(active_membership_role(&mut transaction, graph_id, account_id).await?)?;
        let version = bump_membership_version(&mut transaction, graph_id).await?;
        let affected = sqlx::query(
            "UPDATE graph_membership
             SET revoked_at = NOW(), version = $3
             WHERE graph_id = $1 AND account_id = $2 AND revoked_at IS NULL",
        )
        .bind(graph_id.as_str())
        .bind(account_id)
        .bind(as_i64(version)?)
        .execute(&mut *transaction)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(StoreError::AccessDenied);
        }
        audit(
            &mut transaction,
            graph_id,
            actor_account_id,
            "membership.revoke",
            "ok",
        )
        .await?;
        transaction.commit().await?;
        Ok(version)
    }
}

/// Locks the graph row and checks the actor may administer it, so the check
/// and the change that follows share one transaction.
pub(super) async fn lock_and_authorize_administrator(
    transaction: &mut Transaction<'_, Postgres>,
    graph_id: &GraphId,
    actor_account_id: &str,
) -> Result<(), StoreError> {
    let status =
        sqlx::query_scalar::<_, String>("SELECT status FROM graph WHERE graph_id = $1 FOR UPDATE")
            .bind(graph_id.as_str())
            .fetch_optional(&mut **transaction)
            .await?
            .ok_or(StoreError::AccessDenied)?;
    match active_membership_role(transaction, graph_id, actor_account_id).await? {
        Some(role) => GraphAction::Administer.check(role, status_from_database(&status)?),
        None => Err(StoreError::AccessDenied),
    }
}

async fn active_membership_role(
    transaction: &mut Transaction<'_, Postgres>,
    graph_id: &GraphId,
    account_id: &str,
) -> Result<Option<GraphRole>, StoreError> {
    sqlx::query_scalar::<_, String>(
        "SELECT role FROM graph_membership
         WHERE graph_id = $1 AND account_id = $2 AND revoked_at IS NULL",
    )
    .bind(graph_id.as_str())
    .bind(account_id)
    .fetch_optional(&mut **transaction)
    .await?
    .map(|role| role_from_database(&role))
    .transpose()
}

async fn bump_membership_version(
    transaction: &mut Transaction<'_, Postgres>,
    graph_id: &GraphId,
) -> Result<u64, StoreError> {
    let version: i64 = sqlx::query_scalar(
        "UPDATE graph SET membership_version = membership_version + 1
         WHERE graph_id = $1 RETURNING membership_version",
    )
    .bind(graph_id.as_str())
    .fetch_optional(&mut **transaction)
    .await?
    .ok_or(StoreError::AccessDenied)?;
    as_u64(version)
}
