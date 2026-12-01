//! The records a graph replica stores locally, and their content checksum.

use domain::GraphId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphLocator {
    pub graph_id: GraphId,
}

impl GraphLocator {
    pub fn local(graph_id: GraphId) -> Self {
        Self { graph_id }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphMetadata {
    pub locator: GraphLocator,
    pub replica_id: u64,
    pub history_epoch: u64,
    pub schema_version: u32,
    pub next_sequence: u64,
    pub compacted_through: u64,
    pub checkpoint_bytes: u64,
    /// Durable updates newer than `compacted_through`; retained fallback
    /// generations are deliberately excluded.
    pub tail_bytes: u64,
    /// Number of durable updates newer than `compacted_through`.
    pub tail_count: u64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRecord {
    pub local_sequence: u64,
    pub checksum: String,
    pub bytes: Vec<u8>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub local_sequence: u64,
    pub schema_version: u32,
    pub checksum: String,
    pub bytes: Vec<u8>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantineRecord {
    pub export_handle: String,
    pub record_kind: String,
    pub local_sequence: u64,
    pub checksum: String,
    pub reason: String,
    pub bytes: Vec<u8>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageCapabilities {
    pub durable: bool,
    pub persisted: Option<bool>,
    pub quota_bytes: Option<u64>,
    pub usage_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendReceipt {
    pub local_sequence: u64,
    pub checksum: String,
}

/// Stable, platform-neutral classification for persistence failures.
///
/// Repository implementations retain their concrete error for diagnostics, but
/// runtimes must not recover behavior by inspecting that error's display text.
/// What opening a replica found: the Base it started from, how much Tail it
/// replayed, and which records it moved aside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReport {
    pub checkpoint_sequence: u64,
    pub replayed_updates: usize,
    pub quarantined_records: Vec<String>,
}

pub fn checksum(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn valid_checksum(expected: &str, bytes: &[u8]) -> bool {
    checksum(bytes) == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistence_checksum_is_deterministic() {
        assert_eq!(checksum(b"neoseq"), checksum(b"neoseq"));
        assert!(!valid_checksum(&checksum(b"other"), b"neoseq"));
    }
}
