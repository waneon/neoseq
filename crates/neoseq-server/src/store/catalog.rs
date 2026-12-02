//! Graph metadata: creation, deletion, and listing.

use super::{
    CreateGraphOutcome, GraphCatalog, GraphListing, NewGraph, PgStore, StoreError,
    memberships::lock_and_authorize_administrator,
    rows::{
        as_i64, as_u64, audit, graph_id_from_database, role_from_database, status_from_database,
    },
};
use async_trait::async_trait;
use domain::GraphId;
use graph_core::checksum;
use sqlx::Row;

#[async_trait]
impl GraphCatalog for PgStore {
    async fn create_graph(&self, graph: NewGraph<'_>) -> Result<CreateGraphOutcome, StoreError> {
        let mut transaction = self.pool.begin().await?;
        let inserted = sqlx::query(
            "INSERT INTO graph(
                graph_id, display_name, schema_version, byte_quota, used_bytes
             ) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT(graph_id) DO NOTHING",
        )
        .bind(graph.graph_id.as_str())
        .bind(graph.display_name)
        .bind(
            i32::try_from(graph.schema_version)
                .map_err(|_| StoreError::Corrupt("schema overflow"))?,
        )
        .bind(as_i64(graph.byte_quota)?)
        .bind(as_i64(graph.snapshot.len() as u64)?)
        .execute(&mut *transaction)
        .await?
        .rows_affected()
            == 1;
        if !inserted {
            let existing = sqlx::query(
                "SELECT g.display_name, g.schema_version, c.checksum, m.account_id
                 FROM graph g
                 JOIN graph_checkpoint c ON c.checkpoint_id = g.checkpoint_id
                 JOIN graph_membership m ON m.graph_id = g.graph_id
                 WHERE g.graph_id = $1 AND m.role = 'owner' AND m.revoked_at IS NULL",
            )
            .bind(graph.graph_id.as_str())
            .fetch_optional(&mut *transaction)
            .await?;
            let digest = checksum(graph.snapshot);
            let matches = existing.is_some_and(|row| {
                row.try_get::<String, _>("display_name").ok().as_deref() == Some(graph.display_name)
                    && row.try_get::<i32, _>("schema_version").ok()
                        == i32::try_from(graph.schema_version).ok()
                    && row.try_get::<String, _>("checksum").ok().as_deref() == Some(digest.as_str())
                    && row.try_get::<String, _>("account_id").ok().as_deref()
                        == Some(graph.owner_account_id)
            });
            transaction.commit().await?;
            return if matches {
                Ok(CreateGraphOutcome::Existing)
            } else {
                Err(StoreError::GraphAlreadyExists)
            };
        }
        sqlx::query(
            "INSERT INTO graph_membership(graph_id, account_id, role, version)
             VALUES ($1, $2, 'owner', 1)",
        )
        .bind(graph.graph_id.as_str())
        .bind(graph.owner_account_id)
        .execute(&mut *transaction)
        .await?;
        let checkpoint_id: i64 = sqlx::query_scalar(
            "INSERT INTO graph_checkpoint(
                graph_id, included_cursor, snapshot, version_vector, checksum, size_bytes
             ) VALUES ($1, 0, $2, $3, $4, $5)
             RETURNING checkpoint_id",
        )
        .bind(graph.graph_id.as_str())
        .bind(graph.snapshot)
        .bind(graph.version_vector)
        .bind(checksum(graph.snapshot))
        .bind(as_i64(graph.snapshot.len() as u64)?)
        .fetch_one(&mut *transaction)
        .await?;
        sqlx::query("UPDATE graph SET checkpoint_id = $2 WHERE graph_id = $1")
            .bind(graph.graph_id.as_str())
            .bind(checkpoint_id)
            .execute(&mut *transaction)
            .await?;
        audit(
            &mut transaction,
            graph.graph_id,
            graph.owner_account_id,
            "graph.create",
            "ok",
        )
        .await?;
        transaction.commit().await?;
        Ok(CreateGraphOutcome::Created)
    }

    async fn delete_graph(
        &self,
        graph_id: &GraphId,
        actor_account_id: &str,
    ) -> Result<(), StoreError> {
        let mut transaction = self.pool.begin().await?;
        lock_and_authorize_administrator(&mut transaction, graph_id, actor_account_id).await?;
        audit(
            &mut transaction,
            graph_id,
            actor_account_id,
            "graph.delete",
            "ok",
        )
        .await?;
        sqlx::query("DELETE FROM graph WHERE graph_id = $1")
            .bind(graph_id.as_str())
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn list_graphs(&self, account_id: &str) -> Result<Vec<GraphListing>, StoreError> {
        let rows = sqlx::query(
            "SELECT g.graph_id, g.display_name,
                    g.created_at::TEXT AS created_at,
                    g.updated_at::TEXT AS updated_at,
                    m.role, g.status, g.membership_version
             FROM graph g
             JOIN graph_membership m ON m.graph_id = g.graph_id
             WHERE m.account_id = $1 AND m.revoked_at IS NULL
             ORDER BY g.created_at, g.graph_id",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(GraphListing {
                    graph_id: graph_id_from_database(row.try_get("graph_id")?)?,
                    display_name: row.try_get("display_name")?,
                    created_at: row.try_get("created_at")?,
                    updated_at: row.try_get("updated_at")?,
                    role: role_from_database(row.try_get("role")?)?,
                    status: status_from_database(row.try_get("status")?)?,
                    membership_version: as_u64(row.try_get("membership_version")?)?,
                })
            })
            .collect()
    }
}
