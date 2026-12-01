//! A synchronous host: storage that performs each effect in place. The
//! browser drives the same machines asynchronously from TypeScript.

use super::{Effect, Machine, OutboxRecord, Outcome, StoredState, SyncState};
use crate::{AppendReceipt, CheckpointRecord, QuarantineRecord, UpdateRecord};
use domain::{CorePortError, CorePortErrorCode};

/// Storage for one graph. Each method is one atomic transaction and reports
/// its failure already classified in CorePort terms.
pub trait RuntimeStorage {
    fn append_update(
        &mut self,
        update: &[u8],
        created_at: &str,
        outbox_base: Option<&[u8]>,
    ) -> Result<AppendReceipt, CorePortError>;
    fn stored_state(&mut self) -> Result<StoredState, CorePortError>;
    fn checkpoints_descending(&mut self) -> Result<Vec<CheckpointRecord>, CorePortError>;
    fn updates_after(&mut self, local_sequence: u64) -> Result<Vec<UpdateRecord>, CorePortError>;
    fn install_checkpoint(
        &mut self,
        checkpoint: &[u8],
        through: u64,
        created_at: &str,
    ) -> Result<(), CorePortError>;
    fn quarantine(&mut self, record: &QuarantineRecord) -> Result<(), CorePortError>;
    fn repair_corrupt_tail(
        &mut self,
        checkpoint: &[u8],
        valid_through: u64,
        records: &[QuarantineRecord],
        created_at: &str,
    ) -> Result<(), CorePortError>;

    fn outbox(&mut self, _limit: usize) -> Result<Vec<OutboxRecord>, CorePortError> {
        Err(sync_unsupported())
    }
    fn acknowledge(&mut self, _message_ids: &[String]) -> Result<(), CorePortError> {
        Err(sync_unsupported())
    }
    fn sync_state(&mut self) -> Result<SyncState, CorePortError> {
        Err(sync_unsupported())
    }
    fn replace_history(
        &mut self,
        _checkpoint: &[u8],
        _history_epoch: u64,
        _base_version_vector: &[u8],
        _created_at: &str,
    ) -> Result<u64, CorePortError> {
        Err(sync_unsupported())
    }
}

fn sync_unsupported() -> CorePortError {
    CorePortError {
        code: CorePortErrorCode::InvalidRequest,
        message: "this storage does not sync".to_owned(),
        retryable: false,
    }
}

/// Performs one effect against synchronous storage.
pub fn perform<S: RuntimeStorage + ?Sized>(storage: &mut S, effect: Effect) -> Outcome {
    let outcome = match effect {
        Effect::ReadCheckpoints => storage.checkpoints_descending().map(Outcome::Checkpoints),
        Effect::ReadTail { after } => storage.updates_after(after).map(Outcome::Tail),
        Effect::Quarantine(record) => storage.quarantine(&record).map(|()| Outcome::Done),
        Effect::RepairTail {
            checkpoint,
            valid_through,
            records,
            created_at,
        } => storage
            .repair_corrupt_tail(&checkpoint, valid_through, &records, &created_at)
            .map(|()| Outcome::Done),
        Effect::InstallCheckpoint {
            checkpoint,
            through,
            created_at,
        } => storage
            .install_checkpoint(&checkpoint, through, &created_at)
            .map(|()| Outcome::Done),
        Effect::Append {
            update,
            created_at,
            outbox_base,
        } => storage
            .append_update(&update, &created_at, outbox_base.as_deref())
            .map(Outcome::Appended),
        Effect::ReadState => storage.stored_state().map(Outcome::State),
        Effect::ReadOutbox { limit } => storage.outbox(limit).map(Outcome::Outbox),
        Effect::Acknowledge { message_ids } => {
            storage.acknowledge(&message_ids).map(|()| Outcome::Done)
        }
        Effect::ReadSyncState => storage.sync_state().map(Outcome::SyncState),
        Effect::ReplaceHistory {
            checkpoint,
            history_epoch,
            base_version_vector,
            created_at,
        } => storage
            .replace_history(
                &checkpoint,
                history_epoch,
                &base_version_vector,
                &created_at,
            )
            .map(|through| Outcome::Replaced { through }),
    };
    outcome.unwrap_or_else(Outcome::Failed)
}

/// Answers every effect a machine asks for until its operation finishes.
pub fn run<M: Machine + ?Sized, S: RuntimeStorage + ?Sized>(machine: &mut M, storage: &mut S) {
    while let Some(effect) = machine.next_effect() {
        let outcome = perform(storage, effect);
        machine.resume(outcome);
    }
}
