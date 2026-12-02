//! Conversions between database rows and domain values, and the audit trail.

use super::StoreError;
use crate::access::{GraphRole, GraphStatus};
use domain::GraphId;
use sqlx::{Postgres, Transaction};

pub(super) async fn audit(
    transaction: &mut Transaction<'_, Postgres>,
    graph_id: &GraphId,
    account_id: &str,
    action: &str,
    result: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO graph_audit_event(graph_id, account_id, action, result_code)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(graph_id.as_str())
    .bind(account_id)
    .bind(action)
    .bind(result)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

pub(super) fn role_from_database(value: &str) -> Result<GraphRole, StoreError> {
    GraphRole::parse(value).ok_or(StoreError::Corrupt("invalid membership role"))
}

pub(super) fn status_from_database(value: &str) -> Result<GraphStatus, StoreError> {
    GraphStatus::parse(value).ok_or(StoreError::Corrupt("invalid graph status"))
}

pub(super) fn as_u64(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::Corrupt("negative database integer"))
}

pub(super) fn graph_id_from_database(value: String) -> Result<GraphId, StoreError> {
    GraphId::new(value).map_err(|_| StoreError::Corrupt("invalid graph identifier"))
}

pub(super) fn as_u32(value: i32) -> Result<u32, StoreError> {
    u32::try_from(value).map_err(|_| StoreError::Corrupt("negative database integer"))
}

pub(super) fn as_i64(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::Corrupt("database integer overflow"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_database_values_are_reported() {
        assert!(matches!(
            role_from_database("writer"),
            Err(StoreError::Corrupt("invalid membership role"))
        ));
        assert!(matches!(
            status_from_database("archived"),
            Err(StoreError::Corrupt("invalid graph status"))
        ));
        assert!(matches!(
            graph_id_from_database(String::new()),
            Err(StoreError::Corrupt("invalid graph identifier"))
        ));
    }
}
