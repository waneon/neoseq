//! In-memory storage with the repository semantics both real hosts share:
//! deduplicated appends, two retained Bases, Tail reclamation behind the
//! fallback Base, outbox pinning, and corrupt-Tail repair.

use crate::runtime::{OutboxRecord, RuntimeStorage, StoredState, SyncState};
use crate::{
    AppendReceipt, CheckpointRecord, QuarantineRecord, SCHEMA_VERSION, UpdateRecord, checksum,
};
use domain::{CorePortError, CorePortErrorCode};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) struct Store {
    pub(super) schema_version: u32,
    pub(super) next_sequence: u64,
    pub(super) compacted_through: u64,
    pub(super) history_epoch: u64,
    pub(super) server_base: bool,
    pub(super) checkpoints: Vec<CheckpointRecord>,
    pub(super) updates: Vec<UpdateRecord>,
    pub(super) outbox: Vec<(String, u64, Vec<u8>)>,
    pub(super) quarantined: Vec<QuarantineRecord>,
    pub(super) tail_reads: usize,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            next_sequence: 1,
            compacted_through: 0,
            history_epoch: 0,
            server_base: false,
            checkpoints: Vec::new(),
            updates: Vec::new(),
            outbox: Vec::new(),
            quarantined: Vec::new(),
            tail_reads: 0,
        }
    }
}

impl Store {
    fn retain_two_bases(&mut self) {
        self.checkpoints.sort_by_key(|record| record.local_sequence);
        let excess = self.checkpoints.len().saturating_sub(2);
        self.checkpoints.drain(..excess);
    }

    fn upsert_checkpoint(&mut self, bytes: &[u8], through: u64, created_at: &str) {
        self.checkpoints
            .retain(|record| record.local_sequence != through);
        self.checkpoints.push(CheckpointRecord {
            local_sequence: through,
            schema_version: SCHEMA_VERSION,
            checksum: checksum(bytes),
            bytes: bytes.to_vec(),
            created_at: created_at.to_owned(),
        });
        self.retain_two_bases();
    }
}

#[derive(Clone)]
pub(super) struct MemoryStorage {
    pub(super) store: Rc<RefCell<Store>>,
    faults: Rc<RefCell<Vec<(&'static str, CorePortError)>>>,
}

pub(super) fn storage_error(code: CorePortErrorCode, retryable: bool) -> CorePortError {
    CorePortError {
        code,
        message: format!("injected {code:?}"),
        retryable,
    }
}

impl MemoryStorage {
    pub(super) fn new() -> Self {
        Self {
            store: Rc::default(),
            faults: Rc::default(),
        }
    }

    /// Fails the next call of one storage operation.
    pub(super) fn fail_next(&self, operation: &'static str, error: CorePortError) {
        self.faults.borrow_mut().push((operation, error));
    }

    fn fault(&self, operation: &'static str) -> Result<(), CorePortError> {
        let mut faults = self.faults.borrow_mut();
        match faults.iter().position(|(name, _)| *name == operation) {
            Some(index) => Err(faults.remove(index).1),
            None => Ok(()),
        }
    }
}

impl RuntimeStorage for MemoryStorage {
    fn append_update(
        &mut self,
        update: &[u8],
        created_at: &str,
        outbox_base: Option<&[u8]>,
    ) -> Result<AppendReceipt, CorePortError> {
        self.fault("append")?;
        let digest = checksum(update);
        let mut store = self.store.borrow_mut();
        if let Some(existing) = store
            .updates
            .iter()
            .find(|record| record.checksum == digest)
        {
            return Ok(AppendReceipt {
                local_sequence: existing.local_sequence,
                checksum: digest,
            });
        }
        let local_sequence = store.next_sequence;
        store.next_sequence += 1;
        store.updates.push(UpdateRecord {
            local_sequence,
            checksum: digest.clone(),
            bytes: update.to_vec(),
            created_at: created_at.to_owned(),
        });
        if let Some(base) = outbox_base {
            store
                .outbox
                .push((digest.clone(), local_sequence, base.to_vec()));
        }
        Ok(AppendReceipt {
            local_sequence,
            checksum: digest,
        })
    }

    fn stored_state(&mut self) -> Result<StoredState, CorePortError> {
        self.fault("state")?;
        let store = self.store.borrow();
        let tail = store
            .updates
            .iter()
            .filter(|record| record.local_sequence > store.compacted_through);
        Ok(StoredState {
            compacted_through: store.compacted_through,
            tail_count: tail.clone().count() as u64,
            tail_bytes: tail.map(|record| record.bytes.len() as u64).sum(),
            history_epoch: store.history_epoch,
        })
    }

    fn checkpoints_descending(&mut self) -> Result<Vec<CheckpointRecord>, CorePortError> {
        let mut checkpoints = self.store.borrow().checkpoints.clone();
        checkpoints.reverse();
        Ok(checkpoints)
    }

    fn updates_after(&mut self, local_sequence: u64) -> Result<Vec<UpdateRecord>, CorePortError> {
        let mut store = self.store.borrow_mut();
        let tail: Vec<_> = store
            .updates
            .iter()
            .filter(|record| record.local_sequence > local_sequence)
            .cloned()
            .collect();
        store.tail_reads += tail.len();
        Ok(tail)
    }

    fn install_checkpoint(
        &mut self,
        checkpoint: &[u8],
        through: u64,
        created_at: &str,
    ) -> Result<(), CorePortError> {
        self.fault("checkpoint")?;
        let mut store = self.store.borrow_mut();
        if through < store.compacted_through || through >= store.next_sequence {
            return Err(storage_error(CorePortErrorCode::StorageCorrupt, false));
        }
        store.upsert_checkpoint(checkpoint, through, created_at);
        let fallback = store.checkpoints[0].local_sequence;
        let pinned: Vec<u64> = store.outbox.iter().map(|entry| entry.1).collect();
        store.updates.retain(|record| {
            record.local_sequence > fallback || pinned.contains(&record.local_sequence)
        });
        store.compacted_through = store.compacted_through.max(through);
        store.schema_version = SCHEMA_VERSION;
        Ok(())
    }

    fn quarantine(&mut self, record: &QuarantineRecord) -> Result<(), CorePortError> {
        let mut store = self.store.borrow_mut();
        store
            .quarantined
            .retain(|existing| existing.export_handle != record.export_handle);
        store.quarantined.push(record.clone());
        Ok(())
    }

    fn repair_corrupt_tail(
        &mut self,
        checkpoint: &[u8],
        valid_through: u64,
        records: &[QuarantineRecord],
        created_at: &str,
    ) -> Result<(), CorePortError> {
        for record in records {
            self.quarantine(record)?;
        }
        let mut store = self.store.borrow_mut();
        store.upsert_checkpoint(checkpoint, valid_through, created_at);
        store
            .updates
            .retain(|record| record.local_sequence <= valid_through);
        store.compacted_through = valid_through;
        store.schema_version = SCHEMA_VERSION;
        Ok(())
    }

    fn outbox(&mut self, limit: usize) -> Result<Vec<OutboxRecord>, CorePortError> {
        let store = self.store.borrow();
        Ok(store
            .outbox
            .iter()
            .take(limit)
            .map(|(message_id, sequence, base)| OutboxRecord {
                message_id: message_id.clone(),
                base_version_vector: base.clone(),
                bytes: store
                    .updates
                    .iter()
                    .find(|record| record.local_sequence == *sequence)
                    .expect("outbox entries pin their update")
                    .bytes
                    .clone(),
            })
            .collect())
    }

    fn acknowledge(&mut self, message_ids: &[String]) -> Result<(), CorePortError> {
        self.store
            .borrow_mut()
            .outbox
            .retain(|entry| !message_ids.contains(&entry.0));
        Ok(())
    }

    fn sync_state(&mut self) -> Result<SyncState, CorePortError> {
        let store = self.store.borrow();
        Ok(SyncState {
            server_base: store.server_base,
            pending: store.outbox.len() as u64,
        })
    }

    fn replace_history(
        &mut self,
        checkpoint: &[u8],
        history_epoch: u64,
        _base_version_vector: &[u8],
        created_at: &str,
    ) -> Result<u64, CorePortError> {
        let mut store = self.store.borrow_mut();
        let through = store.next_sequence - 1;
        store.checkpoints.clear();
        store.updates.clear();
        store.outbox.clear();
        store.upsert_checkpoint(checkpoint, through, created_at);
        store.compacted_through = through;
        store.history_epoch = history_epoch;
        store.server_base = true;
        Ok(through)
    }
}
