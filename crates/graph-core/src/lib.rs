//! Loro-backed graph core and runtime contracts.

mod archive;
mod changes;
mod command;
#[cfg(test)]
mod convergence_tests;
mod core;
mod history;
#[cfg(test)]
mod merge_law_tests;
mod persistence;
mod policy;
mod project;
mod runtime;
mod schema;
mod server_graph;
mod validate;

pub use changes::GraphChangeSet;
pub use core::{CoreError, CoreExecution, GraphCore, SCHEMA_VERSION, empty_version_vector};

/// Server-only remote-update admission and disposable baseline adoption.
///
/// Client runtimes should use [`GraphCore::import_remote`] so their local undo
/// history remains attached to the live document.
pub mod server {
    pub use crate::server_graph::ServerGraph;
}
pub use domain::SemanticEvent;
pub use persistence::{
    AppendReceipt, CheckpointRecord, GraphLocator, GraphMetadata, QuarantineRecord, RecoveryReport,
    StorageCapabilities, UpdateRecord, checksum, valid_checksum,
};
pub use runtime::{
    COMPACT_TAIL_BYTES, COMPACT_TAIL_UPDATES, Completion, DEFAULT_EVENT_CAPACITY, Effect, Executed,
    FRAME_UPDATE_BYTES, FRAME_UPDATES, GraphRuntime, Machine, OutboundUpdate, OutboxRecord,
    Outcome, Recovery, RuntimeError, RuntimeStorage, StoredReplica, StoredState, SyncState,
    apply_index_changes, checkpoint_through, perform, query_code, run,
};
