//! The vocabulary between the runtime and its host. The runtime decides and
//! asks for storage work as an [`Effect`]; the host performs it and answers
//! with an [`Outcome`]. When the runtime has nothing more to ask, the
//! operation's [`Completion`] is ready.

use crate::{AppendReceipt, CheckpointRecord, QuarantineRecord, RecoveryReport, UpdateRecord};
use domain::{CorePortError, GraphChanges, SaveStatusDto};

/// Storage work for the host. Each effect is one atomic storage transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Every retained Base, newest first. Answered with `Checkpoints`.
    ReadCheckpoints,
    /// The stored updates after a Base, in local order. Answered with `Tail`.
    ReadTail { after: u64 },
    /// Moves one record aside for export. Answered with `Done`.
    Quarantine(QuarantineRecord),
    /// Publishes the last valid state as a Base through `valid_through` and
    /// moves the corrupt Tail suffix into quarantine. Answered with `Done`.
    RepairTail {
        checkpoint: Vec<u8>,
        valid_through: u64,
        records: Vec<QuarantineRecord>,
        created_at: String,
    },
    /// Installs a Base covering the Tail through `through`, keeps one fallback
    /// Base, and reclaims the Tail no retained Base needs. Answered with `Done`.
    InstallCheckpoint {
        checkpoint: Vec<u8>,
        through: u64,
        created_at: String,
    },
    /// Appends exact update bytes once; appending the same bytes again returns
    /// the earlier receipt. With `outbox_base`, the update also enters the sync
    /// outbox with that base version vector. Answered with `Appended`.
    Append {
        update: Vec<u8>,
        created_at: String,
        outbox_base: Option<Vec<u8>>,
    },
    /// The stored counters. Answered with `State`.
    ReadState,
    /// The oldest pending outbox entries, in local order. Answered with `Outbox`.
    ReadOutbox { limit: usize },
    /// Retires outbox entries the server acknowledged. Answered with `Done`.
    Acknowledge { message_ids: Vec<String> },
    /// Whether the replica already has a server Base, and its pending outbox
    /// size. Answered with `SyncState`.
    ReadSyncState,
    /// Adopts a server checkpoint as the new Base under a history epoch.
    /// Answered with `Replaced`.
    ReplaceHistory {
        checkpoint: Vec<u8>,
        history_epoch: u64,
        base_version_vector: Vec<u8>,
        created_at: String,
    },
}

/// What the host found or did. `Failed` answers any effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The storage failure, classified by the host in CorePort terms.
    Failed(CorePortError),
    Checkpoints(Vec<CheckpointRecord>),
    Tail(Vec<UpdateRecord>),
    Appended(AppendReceipt),
    State(StoredState),
    Outbox(Vec<OutboxRecord>),
    SyncState(SyncState),
    Replaced {
        through: u64,
    },
}

/// The stored counters compaction is decided from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredState {
    /// The sequence the current Base covers.
    pub compacted_through: u64,
    /// Updates newer than the current Base; a fallback generation is excluded.
    pub tail_count: u64,
    pub tail_bytes: u64,
    pub history_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncState {
    pub server_base: bool,
    pub pending: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxRecord {
    /// Content identity of `bytes`.
    pub message_id: String,
    pub base_version_vector: Vec<u8>,
    pub bytes: Vec<u8>,
}

/// One Update frame for the sync transport: one outbox entry, or several
/// merged into one update under its own content identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundUpdate {
    pub message_id: String,
    pub base_version_vector: Vec<u8>,
    pub bytes: Vec<u8>,
    pub history_epoch: u64,
}

/// The result of a finished runtime operation.
#[derive(Debug, Clone, PartialEq)]
pub enum Completion {
    Opened(RecoveryReport),
    /// A command or retry, with its durability outcome.
    Saved(SaveStatusDto),
    Imported {
        receipt: AppendReceipt,
        changes: GraphChanges,
    },
    Closed,
    Frame(Option<OutboundUpdate>),
    Acknowledged,
    Replaced,
}
