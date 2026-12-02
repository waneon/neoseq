//! The durable checkpoint and update tail of each graph.

use super::{
    CommitOutcome, GraphLoad, PgStore, StoreError, StoredCheckpoint, StoredUpdate, UpdateLog,
    rows::{as_i64, as_u32, as_u64, audit, role_from_database, status_from_database},
};
use crate::access::GraphAction;
use async_trait::async_trait;
use domain::GraphId;
use graph_core::checksum;
use sqlx::Row;
use sync_protocol::ContentId;

const MAX_RETAINED_RECEIPTS: usize = 4_096;

#[async_trait]
impl UpdateLog for PgStore {
    async fn load_graph(&self, graph_id: &GraphId) -> Result<GraphLoad, StoreError> {
        let row = sqlx::query(
            "SELECT g.schema_version, g.history_epoch, c.history_epoch AS checkpoint_epoch,
                    c.included_cursor, c.snapshot, c.checksum
             FROM graph g
             JOIN graph_checkpoint c ON c.checkpoint_id = g.checkpoint_id
             WHERE g.graph_id = $1",
        )
        .bind(graph_id.as_str())
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::AccessDenied)?;
        let snapshot: Vec<u8> = row.try_get("snapshot")?;
        let snapshot_checksum: String = row.try_get("checksum")?;
        if checksum(&snapshot) != snapshot_checksum {
            return Err(StoreError::Corrupt("checkpoint checksum mismatch"));
        }
        let included_cursor = as_u64(row.try_get("included_cursor")?)?;
        let history_epoch = as_u64(row.try_get("history_epoch")?)?;
        if as_u64(row.try_get("checkpoint_epoch")?)? != history_epoch {
            return Err(StoreError::Corrupt("checkpoint history epoch mismatch"));
        }
        let update_rows = sqlx::query(
            "SELECT cursor, message_id, payload
             FROM graph_update
             WHERE graph_id = $1 AND cursor > $2 ORDER BY cursor",
        )
        .bind(graph_id.as_str())
        .bind(as_i64(included_cursor)?)
        .fetch_all(&self.pool)
        .await?;
        let mut updates = Vec::with_capacity(update_rows.len());
        for update in update_rows {
            let bytes: Vec<u8> = update.try_get("payload")?;
            let content_id = ContentId::new(update.try_get::<String, _>("message_id")?)
                .map_err(|_| StoreError::Corrupt("invalid update content identity"))?;
            if !content_id.matches(&bytes) {
                return Err(StoreError::Corrupt("update content identity mismatch"));
            }
            updates.push(StoredUpdate {
                cursor: as_u64(update.try_get("cursor")?)?,
                bytes,
            });
        }
        Ok(GraphLoad {
            schema_version: as_u32(row.try_get("schema_version")?)?,
            history_epoch,
            checkpoint: StoredCheckpoint {
                included_cursor,
                snapshot,
            },
            updates,
        })
    }

    async fn commit_update(
        &self,
        graph_id: &GraphId,
        account_id: &str,
        content_id: &ContentId,
        bytes: &[u8],
    ) -> Result<CommitOutcome, StoreError> {
        if !content_id.matches(bytes) {
            return Err(StoreError::InvalidUpdateIdentity);
        }
        let mut transaction = self.pool.begin().await?;
        // Authorization and graph quota are checked under the same graph lock as
        // the durable insert, closing the revoke/check-of-use race.
        let row = sqlx::query(
            "SELECT m.role, g.status, g.byte_quota, g.used_bytes
             FROM graph g
             JOIN graph_membership m ON m.graph_id = g.graph_id
             WHERE g.graph_id = $1 AND m.account_id = $2 AND m.revoked_at IS NULL
             FOR UPDATE OF g",
        )
        .bind(graph_id.as_str())
        .bind(account_id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or(StoreError::AccessDenied)?;
        GraphAction::Write.check(
            role_from_database(row.try_get("role")?)?,
            status_from_database(row.try_get("status")?)?,
        )?;
        let prior_cursor: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(cursor) FROM (
                 SELECT cursor FROM graph_update
                 WHERE graph_id = $1 AND message_id = $2
                 UNION ALL
                 SELECT cursor FROM graph_update_receipt
                 WHERE graph_id = $1 AND message_id = $2
             ) AS durable_identity",
        )
        .bind(graph_id.as_str())
        .bind(content_id.as_str())
        .fetch_one(&mut *transaction)
        .await?;
        if let Some(cursor) = prior_cursor {
            transaction.commit().await?;
            return Ok(CommitOutcome::Duplicate {
                cursor: as_u64(cursor)?,
            });
        }
        let quota = as_u64(row.try_get("byte_quota")?)?;
        let used = as_u64(row.try_get("used_bytes")?)?;
        let next_used = used
            .checked_add(bytes.len() as u64)
            .ok_or(StoreError::QuotaExceeded)?;
        if next_used > quota {
            return Err(StoreError::QuotaExceeded);
        }
        let cursor: i64 = sqlx::query_scalar(
            "INSERT INTO graph_update(
                graph_id, message_id, account_id, payload, size_bytes
             ) VALUES ($1, $2, $3, $4, $5)
             RETURNING cursor",
        )
        .bind(graph_id.as_str())
        .bind(content_id.as_str())
        .bind(account_id)
        .bind(bytes)
        .bind(as_i64(bytes.len() as u64)?)
        .fetch_one(&mut *transaction)
        .await?;
        sqlx::query(
            "UPDATE graph SET used_bytes = $2, updated_at = NOW()
             WHERE graph_id = $1",
        )
        .bind(graph_id.as_str())
        .bind(as_i64(next_used)?)
        .execute(&mut *transaction)
        .await?;
        audit(
            &mut transaction,
            graph_id,
            account_id,
            "update.commit",
            "ok",
        )
        .await?;
        transaction.commit().await?;
        Ok(CommitOutcome::Inserted {
            cursor: as_u64(cursor)?,
        })
    }

    async fn compact_checkpoint(
        &self,
        graph_id: &GraphId,
        expected_epoch: u64,
        included_cursor: u64,
        schema_version: u32,
        snapshot: &[u8],
        version_vector: &[u8],
    ) -> Result<(), StoreError> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT history_epoch, byte_quota, checkpoint_id FROM graph
             WHERE graph_id = $1 FOR UPDATE",
        )
        .bind(graph_id.as_str())
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or(StoreError::AccessDenied)?;
        if as_u64(row.try_get("history_epoch")?)? != expected_epoch {
            return Err(StoreError::StaleHistory);
        }
        let prior_checkpoint_id: i64 = row.try_get("checkpoint_id")?;
        let prior = sqlx::query(
            "SELECT included_cursor, size_bytes FROM graph_checkpoint
             WHERE graph_id = $1 AND checkpoint_id = $2",
        )
        .bind(graph_id.as_str())
        .bind(prior_checkpoint_id)
        .fetch_one(&mut *transaction)
        .await?;
        let prior_cursor = as_u64(prior.try_get("included_cursor")?)?;
        if included_cursor < prior_cursor {
            return Err(StoreError::StaleHistory);
        }
        let prior_checkpoint_bytes = as_u64(prior.try_get("size_bytes")?)?;
        let tail_bytes: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(size_bytes), 0)::BIGINT FROM graph_update
             WHERE graph_id = $1 AND cursor > $2",
        )
        .bind(graph_id.as_str())
        .bind(as_i64(prior_cursor)?)
        .fetch_one(&mut *transaction)
        .await?;
        let used_bytes = (snapshot.len() as u64)
            .checked_add(prior_checkpoint_bytes)
            .ok_or(StoreError::QuotaExceeded)?
            .checked_add(as_u64(tail_bytes)?)
            .ok_or(StoreError::QuotaExceeded)?;
        if used_bytes > as_u64(row.try_get("byte_quota")?)? {
            return Err(StoreError::QuotaExceeded);
        }
        let checkpoint_id: i64 = sqlx::query_scalar(
            "INSERT INTO graph_checkpoint(
                graph_id, history_epoch, included_cursor, snapshot,
                version_vector, checksum, size_bytes
             ) VALUES ($1, $2, $3, $4, $5, $6, $7)
             RETURNING checkpoint_id",
        )
        .bind(graph_id.as_str())
        .bind(as_i64(expected_epoch)?)
        .bind(as_i64(included_cursor)?)
        .bind(snapshot)
        .bind(version_vector)
        .bind(checksum(snapshot))
        .bind(as_i64(snapshot.len() as u64)?)
        .fetch_one(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO graph_update_receipt(
                graph_id, message_id, cursor, received_at
             ) SELECT graph_id, message_id, cursor, received_at
               FROM graph_update WHERE graph_id = $1 AND cursor <= $2
             ON CONFLICT(graph_id, message_id) DO NOTHING",
        )
        .bind(graph_id.as_str())
        .bind(as_i64(included_cursor)?)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "DELETE FROM graph_update_receipt
             WHERE graph_id = $1 AND message_id NOT IN (
                 SELECT message_id FROM graph_update_receipt
                 WHERE graph_id = $1 ORDER BY cursor DESC LIMIT $2
             )",
        )
        .bind(graph_id.as_str())
        .bind(as_i64(MAX_RETAINED_RECEIPTS as u64)?)
        .execute(&mut *transaction)
        .await?;
        sqlx::query("DELETE FROM graph_update WHERE graph_id = $1 AND cursor <= $2")
            .bind(graph_id.as_str())
            .bind(as_i64(prior_cursor)?)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "UPDATE graph SET checkpoint_id = $2, history_epoch = $3,
                              schema_version = $4, used_bytes = $5,
                              updated_at = NOW()
             WHERE graph_id = $1",
        )
        .bind(graph_id.as_str())
        .bind(checkpoint_id)
        .bind(as_i64(expected_epoch)?)
        .bind(i32::try_from(schema_version).map_err(|_| StoreError::Corrupt("schema overflow"))?)
        .bind(as_i64(used_bytes)?)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "DELETE FROM graph_checkpoint
             WHERE graph_id = $1 AND checkpoint_id NOT IN ($2, $3)",
        )
        .bind(graph_id.as_str())
        .bind(checkpoint_id)
        .bind(prior_checkpoint_id)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}
