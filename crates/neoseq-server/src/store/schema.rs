//! Forward-only schema migrations applied before the store is used.

use super::StoreError;
use sqlx::PgPool;

const DATABASE_MIGRATIONS: &[&str] = &[
    include_str!("../../migrations/0001_initial.sql"),
    include_str!("../../migrations/0002_graph_catalog.sql"),
    include_str!("../../migrations/0003_graph_quota.sql"),
    include_str!("../../migrations/0004_update_content_identity.sql"),
];
pub const DATABASE_SCHEMA_VERSION: i32 = DATABASE_MIGRATIONS.len() as i32;

pub(super) async fn initialize(pool: &PgPool) -> Result<(), StoreError> {
    let mut transaction = pool.begin().await?;
    // Serializes initialization and forward migrations across stateless instances.
    sqlx::query("SELECT pg_advisory_xact_lock(715887124)")
        .execute(&mut *transaction)
        .await?;
    let table: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.neoseq_schema_version')::text")
            .fetch_one(&mut *transaction)
            .await?;
    let found = if table.is_some() {
        sqlx::query_scalar("SELECT version FROM neoseq_schema_version WHERE singleton = TRUE")
            .fetch_one(&mut *transaction)
            .await?
    } else {
        sqlx::query(
            "CREATE TABLE neoseq_schema_version (
                singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
                version INTEGER NOT NULL CHECK (version >= 0)
             )",
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query("INSERT INTO neoseq_schema_version(singleton, version) VALUES (TRUE, 0)")
            .execute(&mut *transaction)
            .await?;
        0
    };
    if !(0..=DATABASE_SCHEMA_VERSION).contains(&found) {
        return Err(StoreError::SchemaMismatch {
            found,
            required: DATABASE_SCHEMA_VERSION,
        });
    }
    for (index, migration) in DATABASE_MIGRATIONS.iter().enumerate().skip(found as usize) {
        sqlx::raw_sql(migration).execute(&mut *transaction).await?;
        sqlx::query("UPDATE neoseq_schema_version SET version = $1 WHERE singleton = TRUE")
            .bind((index + 1) as i32)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    Ok(())
}
