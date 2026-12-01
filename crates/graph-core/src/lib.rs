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
    AppendReceipt, CheckpointRecord, GraphLocator, GraphMetadata, LocalGraphRepository,
    QuarantineRecord, RecoveryError, RecoveryReport, StorageCapabilities, StorageErrorKind,
    UpdateRecord, checksum, recover_graph, valid_checksum,
};
pub use runtime::{
    Clock, EventBatch, EventSource, GraphEvent, GraphEventKind, GraphRepository, GraphRuntime,
    InMemoryClock, RuntimeError, RuntimeExecution, RuntimePersistence, apply_index_changes,
};
