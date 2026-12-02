//! Durable graph state in PostgreSQL, split by aggregate.
//!
//! Each aggregate has its own narrow trait so a consumer depends only on what
//! it uses: rooms see memberships and the update log, the HTTP API also sees
//! the graph catalog. Authorization rules come from [`crate::access`]; this
//! module only enforces them inside the transaction that acts on them.

mod catalog;
mod memberships;
mod rows;
mod schema;
mod update_log;

use crate::access::{GraphRole, GraphStatus, Membership};
use async_trait::async_trait;
use domain::GraphId;
use sqlx::{PgPool, postgres::PgPoolOptions};
use sync_protocol::ContentId;
use thiserror::Error;

pub use schema::DATABASE_SCHEMA_VERSION;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphListing {
    pub graph_id: GraphId,
    pub display_name: String,
    pub created_at: String,
    pub updated_at: String,
    pub role: GraphRole,
    pub status: GraphStatus,
    pub membership_version: u64,
}

pub struct NewGraph<'a> {
    pub graph_id: &'a GraphId,
    pub display_name: &'a str,
    pub owner_account_id: &'a str,
    pub schema_version: u32,
    pub byte_quota: u64,
    pub snapshot: &'a [u8],
    pub version_vector: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateGraphOutcome {
    Created,
    Existing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipListing {
    pub account_id: String,
    pub role: GraphRole,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredUpdate {
    pub cursor: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckpoint {
    pub included_cursor: u64,
    pub snapshot: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphLoad {
    pub schema_version: u32,
    pub history_epoch: u64,
    pub checkpoint: StoredCheckpoint,
    pub updates: Vec<StoredUpdate>,
}

impl GraphLoad {
    pub fn latest_cursor(&self) -> u64 {
        self.updates
            .last()
            .map_or(self.checkpoint.included_cursor, |update| update.cursor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitOutcome {
    Inserted { cursor: u64 },
    Duplicate { cursor: u64 },
}

impl CommitOutcome {
    pub fn cursor(self) -> u64 {
        match self {
            Self::Inserted { cursor } | Self::Duplicate { cursor } => cursor,
        }
    }
}

#[derive(Debug, Error)]
pub enum StoreError {
    /// Used for missing graphs as well as missing/revoked memberships so callers
    /// cannot use error shape to discover graph existence.
    #[error("graph access denied")]
    AccessDenied,
    #[error("membership is read-only")]
    ReadOnly,
    #[error("owner membership is established only when a graph is created")]
    InvalidMembershipRole,
    #[error("graph byte quota exceeded")]
    QuotaExceeded,
    #[error("update content id does not match its bytes")]
    InvalidUpdateIdentity,
    #[error("graph identifier is already in use")]
    GraphAlreadyExists,
    #[error("history epoch changed while checkpoint was being installed")]
    StaleHistory,
    #[error("database schema {found} does not match required schema {required}")]
    SchemaMismatch { found: i32, required: i32 },
    #[error("durable graph data is corrupt: {0}")]
    Corrupt(&'static str),
    #[error("storage is unavailable: {0}")]
    Unavailable(&'static str),
    #[error("database operation failed: {0}")]
    Database(String),
}

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error.to_string())
    }
}

/// Graph metadata: creation, deletion, and the graphs an account can see.
#[async_trait]
pub trait GraphCatalog: Send + Sync + 'static {
    async fn create_graph(&self, graph: NewGraph<'_>) -> Result<CreateGraphOutcome, StoreError>;

    /// Deletes graph data and memberships after atomically verifying owner authority.
    async fn delete_graph(
        &self,
        graph_id: &GraphId,
        actor_account_id: &str,
    ) -> Result<(), StoreError>;

    async fn list_graphs(&self, account_id: &str) -> Result<Vec<GraphListing>, StoreError>;
}

/// Who belongs to a graph and with which role.
#[async_trait]
pub trait MembershipStore: Send + Sync + 'static {
    /// Returns the account's active membership. A missing graph and a missing
    /// membership are the same [`StoreError::AccessDenied`].
    async fn authorize(
        &self,
        graph_id: &GraphId,
        account_id: &str,
    ) -> Result<Membership, StoreError>;

    async fn list_memberships(
        &self,
        graph_id: &GraphId,
    ) -> Result<Vec<MembershipListing>, StoreError>;

    /// Verifies that `actor_account_id` may administer the graph in the same
    /// transaction that changes membership state.
    async fn grant_membership(
        &self,
        graph_id: &GraphId,
        actor_account_id: &str,
        account_id: &str,
        role: GraphRole,
    ) -> Result<u64, StoreError>;

    /// Verifies administration authority atomically and never revokes an owner.
    async fn revoke_membership(
        &self,
        graph_id: &GraphId,
        actor_account_id: &str,
        account_id: &str,
    ) -> Result<u64, StoreError>;
}

/// The durable checkpoint and update tail a room is rebuilt from.
#[async_trait]
pub trait UpdateLog: Send + Sync + 'static {
    async fn load_graph(&self, graph_id: &GraphId) -> Result<GraphLoad, StoreError>;

    /// Commits one content-addressed update after rechecking write permission
    /// under the graph lock. Typed spelling is necessary but implementations
    /// must also verify the identity against `bytes`.
    async fn commit_update(
        &self,
        graph_id: &GraphId,
        account_id: &str,
        content_id: &ContentId,
        bytes: &[u8],
    ) -> Result<CommitOutcome, StoreError>;

    /// Installs a checkpoint containing all retained causal history without changing its epoch.
    async fn compact_checkpoint(
        &self,
        graph_id: &GraphId,
        expected_epoch: u64,
        included_cursor: u64,
        schema_version: u32,
        snapshot: &[u8],
        version_vector: &[u8],
    ) -> Result<(), StoreError>;
}

/// What a live room needs: membership checks and the update log.
pub trait RoomStore: MembershipStore + UpdateLog {}

impl<T: MembershipStore + UpdateLog> RoomStore for T {}

/// The whole store, as the HTTP API and the readiness probe use it.
#[async_trait]
pub trait Store: RoomStore + GraphCatalog {
    async fn ready(&self) -> Result<(), StoreError>;
}

#[derive(Clone)]
pub struct PgStore {
    pool: PgPool,
}

impl PgStore {
    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, StoreError> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .connect(database_url)
            .await?;
        Self::from_pool(pool).await
    }

    pub async fn from_pool(pool: PgPool) -> Result<Self, StoreError> {
        schema::initialize(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}

#[async_trait]
impl Store for PgStore {
    async fn ready(&self) -> Result<(), StoreError> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }
}
