//! The graph runtime: the single owner of how one open replica keeps its
//! document, its storage and its subscribers in step.
//!
//! The runtime performs no I/O. An operation either finishes at once or asks
//! its host for storage work as an [`Effect`]; the host performs it and
//! answers with an [`Outcome`] through [`Machine::resume`]. When no effect
//! remains, [`GraphRuntime::finish`] returns the operation's [`Completion`].
//! The SQLite adapter and the browser's IndexedDB Worker are both such hosts.

mod effects;
mod error;
mod events;
mod maintenance;
mod outbox;
mod recovery;
mod storage;
#[cfg(test)]
mod tests;

pub use effects::{
    Completion, Effect, OutboundUpdate, OutboxRecord, Outcome, StoredState, SyncState,
};
pub use error::{RuntimeError, query_code};
pub use maintenance::{COMPACT_TAIL_BYTES, COMPACT_TAIL_UPDATES, checkpoint_through};
pub use outbox::{FRAME_UPDATE_BYTES, FRAME_UPDATES};
pub use recovery::{Recovery, StoredReplica};
pub use storage::{RuntimeStorage, perform, run};

use crate::{AppendReceipt, GraphChangeSet, GraphCore, SemanticEvent};
use domain::{
    CommandEnvelope, CommandResult, EventSource, GraphChanges, GraphEventKind, GraphSnapshot,
    GraphSummary, OutlineOwner, OutlineSnapshot, SaveStatusDto, SubscribeResponse,
};
use events::EventRing;
use outbox::FrameInFlight;
use query::{AuthoredQueryRequest, GraphIndex, QueryRequest, QueryResult};

/// Events a browser session can fall behind by before it must resynchronize.
pub const DEFAULT_EVENT_CAPACITY: usize = 64;

/// A step-by-step operation driven by its host.
pub trait Machine {
    /// The next storage work, or `None` when the operation has finished.
    fn next_effect(&mut self) -> Option<Effect>;
    /// Answers the effect last returned by `next_effect`.
    fn resume(&mut self, outcome: Outcome);
}

/// The immediate result of a command. Its durability arrives as the
/// operation's [`Completion::Saved`].
#[derive(Debug, Clone, PartialEq)]
pub struct Executed {
    pub result: CommandResult,
    pub changes: GraphChanges,
}

pub struct GraphRuntime {
    core: GraphCore,
    replica_id: u64,
    /// A query index is disposable: presence means it represents `core`'s
    /// current frontier, while absence means it is built on the next query.
    index: Option<GraphIndex>,
    events: EventRing,
    /// An update the core has applied but storage has not acknowledged.
    pending: Option<PendingWrite>,
    /// The last stored update this document contains. A Base covers no more,
    /// however far other writers have advanced the log.
    applied_through: u64,
    /// Whether local updates also enter the sync outbox.
    sync: bool,
    frame: Option<FrameInFlight>,
    task: Task,
    effect: Option<Effect>,
    completion: Option<Result<Completion, RuntimeError>>,
    #[cfg(test)]
    fail_next_index_update: bool,
}

struct PendingWrite {
    update: Vec<u8>,
    created_at: String,
    /// The version vector the update was made against, for the outbox.
    base_version_vector: Vec<u8>,
    semantic: SemanticEvent,
    command_id: String,
}

enum Task {
    Idle,
    /// Waiting for the pending update to be appended.
    Save {
        retry: bool,
    },
    /// Waiting for a validated remote update to be appended before it applies.
    Import {
        update: Vec<u8>,
        now: String,
    },
    /// Waiting for the stored counters, then for a checkpoint to be installed.
    Maintain(Maintenance),
    FrameEntries,
    FrameEpoch(Vec<OutboxRecord>),
    Acknowledge {
        message_id: String,
    },
    ReplaceCheck(Replacement),
    ReplaceStore(Box<GraphCore>),
}

struct Maintenance {
    force: bool,
    /// Whether a maintenance failure fails the operation. After a save it
    /// must not: the update is already durable.
    strict: bool,
    now: String,
    installing: bool,
    result: Completion,
}

struct Replacement {
    checkpoint: Vec<u8>,
    history_epoch: u64,
    server_version_vector: Vec<u8>,
    now: String,
}

impl GraphRuntime {
    pub(crate) fn new(
        core: GraphCore,
        replica_id: u64,
        applied_through: u64,
        event_capacity: usize,
    ) -> Result<Self, RuntimeError> {
        if event_capacity == 0 {
            return Err(RuntimeError::ZeroEventCapacity);
        }
        Ok(Self {
            core,
            replica_id,
            index: None,
            events: EventRing::new(event_capacity),
            pending: None,
            applied_through,
            sync: false,
            frame: None,
            task: Task::Idle,
            effect: None,
            completion: None,
            #[cfg(test)]
            fail_next_index_update: false,
        })
    }

    /// The result of the operation once `next_effect` returns `None`.
    pub fn finish(&mut self) -> Result<Completion, RuntimeError> {
        self.completion
            .take()
            .unwrap_or(Err(RuntimeError::Protocol("no operation has finished")))
    }

    /// Applies a command, then asks for its update to be appended. A command
    /// that changed nothing finishes at once as unchanged.
    pub fn execute(
        &mut self,
        command: CommandEnvelope,
        now: &str,
    ) -> Result<Executed, RuntimeError> {
        self.begin()?;
        self.require_clean("retry the pending update before another mutation")?;
        let base_version_vector = self.core.version_vector();
        let command_id = command.command_id.to_string();
        let execution = self.core.execute(command, now)?;
        // Publication failure falls back to authoritative reads; exact update
        // bytes must always continue to the persistence boundary.
        let changes = self.core.publication(&execution);
        if execution.update.is_empty() {
            self.advance_index(&execution.changes);
            self.complete(Ok(Completion::Saved(SaveStatusDto::Unchanged)));
        } else {
            // `core.execute` has already changed authoritative memory. Retain
            // its exact bytes before touching any disposable derived state.
            self.pending = Some(PendingWrite {
                update: execution.update,
                created_at: now.to_owned(),
                base_version_vector,
                semantic: execution.semantic,
                command_id,
            });
            self.advance_index(&execution.changes);
            self.save(false);
        }
        Ok(Executed {
            result: execution.result,
            changes,
        })
    }

    /// Asks again for the pending update to be appended. Without one, the
    /// operation finishes at once as unchanged.
    pub fn retry_pending(&mut self) -> Result<(), RuntimeError> {
        self.begin()?;
        if self.pending.is_some() {
            self.save(true);
        } else {
            self.complete(Ok(Completion::Saved(SaveStatusDto::Unchanged)));
        }
        Ok(())
    }

    /// Imports a server update: validate, store, then apply. Storage never
    /// falls behind the document, and a rejected or unstored update leaves
    /// the document unchanged.
    pub fn import_remote(&mut self, update: Vec<u8>, now: &str) -> Result<(), RuntimeError> {
        self.begin()?;
        self.require_clean("save the local update before importing remote state")?;
        self.core.validate_remote(&update)?;
        self.effect = Some(Effect::Append {
            update: update.clone(),
            created_at: now.to_owned(),
            outbox_base: None,
        });
        self.task = Task::Import {
            update,
            now: now.to_owned(),
        };
        Ok(())
    }

    /// Checkpoints what the document has applied, then lets the host release
    /// it. Refused while an update is pending.
    pub fn close(&mut self, now: &str) -> Result<(), RuntimeError> {
        self.begin()?;
        self.require_clean("close rejected while an update is not durable")?;
        self.maintain(true, true, now.to_owned(), Completion::Closed);
        Ok(())
    }

    /// From now on each local update also enters the outbox, and Bases keep
    /// the history a server merge may need.
    pub fn configure_sync(&mut self) {
        self.sync = true;
    }

    /// Builds the next Update frame from the oldest outbox entries.
    pub fn next_frame(&mut self) -> Result<(), RuntimeError> {
        self.begin()?;
        self.effect = Some(Effect::ReadOutbox {
            limit: FRAME_UPDATES,
        });
        self.task = Task::FrameEntries;
        Ok(())
    }

    /// Retires what an acknowledged frame carried: every entry of the frame
    /// in flight, or the one entry the identity names.
    pub fn acknowledge(&mut self, message_id: &str) -> Result<(), RuntimeError> {
        self.begin()?;
        let message_ids = match &self.frame {
            Some(frame) if frame.message_id == message_id => frame.covers.clone(),
            _ => vec![message_id.to_owned()],
        };
        self.effect = Some(Effect::Acknowledge { message_ids });
        self.task = Task::Acknowledge {
            message_id: message_id.to_owned(),
        };
        Ok(())
    }

    /// Bootstrap only: adopts a server checkpoint as this replica's Base. A
    /// replica that already has a server Base or unsent updates owns offline
    /// work, undo and drafts that cannot cross the replacement, so it is kept
    /// and the caller must resynchronize instead.
    pub fn replace_history(
        &mut self,
        checkpoint: Vec<u8>,
        history_epoch: u64,
        server_version_vector: Vec<u8>,
        now: &str,
    ) -> Result<(), RuntimeError> {
        self.begin()?;
        self.require_clean("save the local update before replacing history")?;
        self.effect = Some(Effect::ReadSyncState);
        self.task = Task::ReplaceCheck(Replacement {
            checkpoint,
            history_epoch,
            server_version_vector,
            now: now.to_owned(),
        });
        Ok(())
    }

    pub fn read(&self) -> Result<GraphSnapshot, RuntimeError> {
        Ok(self.core.snapshot()?)
    }

    pub fn read_summary(&self) -> Result<GraphSummary, RuntimeError> {
        Ok(self.core.summary()?)
    }

    pub fn read_outline(&self, owner: &OutlineOwner) -> Result<OutlineSnapshot, RuntimeError> {
        Ok(self.core.outline_snapshot(owner)?)
    }

    pub fn query(&mut self, request: QueryRequest) -> Result<QueryResult, RuntimeError> {
        self.require_clean("retry the pending update before querying")?;
        Ok(self.index()?.execute(request)?)
    }

    pub fn query_authored(
        &mut self,
        request: AuthoredQueryRequest,
    ) -> Result<QueryResult, RuntimeError> {
        self.require_clean("retry the pending update before querying")?;
        Ok(self.index()?.execute_authored(request)?)
    }

    pub fn query_index_ready(&self) -> bool {
        self.index.is_some()
    }

    pub fn subscribe(&self, after_cursor: u64) -> SubscribeResponse {
        self.events.after(after_cursor)
    }

    pub fn core(&self) -> &GraphCore {
        &self.core
    }

    pub fn replica_id(&self) -> u64 {
        self.replica_id
    }

    pub fn is_dirty_unsaved(&self) -> bool {
        self.pending.is_some()
    }

    /// Refuses work that must not run while an applied update is not durable.
    pub fn require_clean(&self, message: &'static str) -> Result<(), RuntimeError> {
        if self.pending.is_some() {
            Err(RuntimeError::Dirty(message))
        } else {
            Ok(())
        }
    }

    fn begin(&mut self) -> Result<(), RuntimeError> {
        if !matches!(self.task, Task::Idle) || self.effect.is_some() {
            return Err(RuntimeError::Protocol(
                "an operation started before the last one finished",
            ));
        }
        self.completion = None;
        Ok(())
    }

    fn complete(&mut self, result: Result<Completion, RuntimeError>) {
        self.task = Task::Idle;
        self.effect = None;
        self.completion = Some(result);
    }

    fn save(&mut self, retry: bool) {
        let pending = self.pending.as_ref().expect("a pending update to save");
        self.effect = Some(Effect::Append {
            update: pending.update.clone(),
            created_at: pending.created_at.clone(),
            outbox_base: self.sync.then(|| pending.base_version_vector.clone()),
        });
        self.task = Task::Save { retry };
    }

    fn saved(&mut self, receipt: AppendReceipt) {
        let pending = self.pending.take().expect("a pending update was saved");
        self.events.push(
            EventSource::Local,
            GraphEventKind::Semantic {
                name: pending.semantic,
                command_id: pending.command_id,
            },
        );
        self.stored(EventSource::Local, &receipt);
        let status = SaveStatusDto::SavedLocally {
            local_sequence: receipt.local_sequence,
            checksum: receipt.checksum,
        };
        self.maintain(false, false, pending.created_at, Completion::Saved(status));
    }

    fn stored(&mut self, source: EventSource, receipt: &AppendReceipt) {
        self.applied_through = self.applied_through.max(receipt.local_sequence);
        self.events.push(
            source,
            GraphEventKind::SavedLocally {
                local_sequence: receipt.local_sequence,
                checksum: receipt.checksum.clone(),
            },
        );
    }

    fn imported(&mut self, update: &[u8], receipt: AppendReceipt, now: String) {
        match self.core.import_remote_with_publication(update) {
            Ok((changes, publication)) => {
                self.advance_index(&changes);
                self.events
                    .push(EventSource::Remote, GraphEventKind::RemoteImported);
                self.stored(EventSource::Remote, &receipt);
                self.maintain(
                    false,
                    false,
                    now,
                    Completion::Imported {
                        receipt,
                        changes: publication,
                    },
                );
            }
            // Validation accepted these bytes against this same document, so
            // this is unreachable in practice. The stored update is replayed,
            // or quarantined, by the next recovery.
            Err(error) => {
                self.index = None;
                self.complete(Err(error.into()));
            }
        }
    }

    fn maintain(&mut self, force: bool, strict: bool, now: String, result: Completion) {
        self.effect = Some(Effect::ReadState);
        self.task = Task::Maintain(Maintenance {
            force,
            strict,
            now,
            installing: false,
            result,
        });
    }

    fn maintained(&mut self, maintenance: Maintenance, outcome: Outcome) {
        let state = match outcome {
            Outcome::State(state) if !maintenance.installing => state,
            Outcome::Done if maintenance.installing => {
                return self.complete(Ok(maintenance.result));
            }
            Outcome::Failed(error) => {
                return self.maintenance_failed(maintenance, RuntimeError::Storage(error));
            }
            _ => return self.protocol_error(),
        };
        let Some(through) = checkpoint_through(&state, self.applied_through, maintenance.force)
        else {
            return self.complete(Ok(maintenance.result));
        };
        match self.checkpoint() {
            Ok(checkpoint) => {
                self.effect = Some(Effect::InstallCheckpoint {
                    checkpoint,
                    through,
                    created_at: maintenance.now.clone(),
                });
                self.task = Task::Maintain(Maintenance {
                    installing: true,
                    ..maintenance
                });
            }
            Err(error) => self.maintenance_failed(maintenance, error),
        }
    }

    fn maintenance_failed(&mut self, maintenance: Maintenance, error: RuntimeError) {
        // The Base+Tail already on disk stays recoverable; a later threshold or
        // clean close retries.
        if maintenance.strict {
            self.complete(Err(error));
        } else {
            self.complete(Ok(maintenance.result));
        }
    }

    /// The bytes of a new Base, validated before storage swaps to it, so
    /// recovery never discovers a malformed maintenance checkpoint. A synced
    /// replica keeps its history for server merges.
    fn checkpoint(&self) -> Result<Vec<u8>, RuntimeError> {
        let checkpoint = if self.sync {
            self.core.export_snapshot()?
        } else {
            self.core.export_gc_checkpoint()?
        };
        GraphCore::from_snapshot(self.core.graph_id().clone(), self.replica_id, &checkpoint)?;
        Ok(checkpoint)
    }

    fn protocol_error(&mut self) {
        self.complete(Err(RuntimeError::Protocol(
            "an outcome does not answer the effect asked for",
        )));
    }

    /// Advances the derived index only when one is currently materialized.
    /// Taking it before work makes every error atomic from readers' point of
    /// view: a partially advanced index is never published.
    fn advance_index(&mut self, changes: &GraphChangeSet) {
        let Some(mut index) = self.index.take() else {
            return;
        };
        #[cfg(test)]
        if std::mem::take(&mut self.fail_next_index_update) {
            return;
        }
        if apply_index_changes(&self.core, &mut index, changes).is_ok() {
            self.index = Some(index);
        }
    }

    fn index(&mut self) -> Result<&GraphIndex, RuntimeError> {
        if self.index.is_none() {
            self.index = Some(GraphIndex::from_units(
                self.core.graph_id().clone(),
                self.core.frontier(),
                self.core.index_units()?,
            )?);
        }
        Ok(self
            .index
            .as_ref()
            .expect("query index initialized immediately above"))
    }
}

impl Machine for GraphRuntime {
    fn next_effect(&mut self) -> Option<Effect> {
        self.effect.take()
    }

    fn resume(&mut self, outcome: Outcome) {
        let task = std::mem::replace(&mut self.task, Task::Idle);
        match (task, outcome) {
            (Task::Save { .. }, Outcome::Appended(receipt)) => self.saved(receipt),
            (Task::Save { retry: false }, Outcome::Failed(error)) => {
                self.complete(Ok(Completion::Saved(SaveStatusDto::Unsaved {
                    error: error::unsaved(error),
                })));
            }
            (Task::Save { retry: true }, Outcome::Failed(error)) => {
                self.complete(Err(RuntimeError::Unsaved(error::unsaved(error))));
            }
            (Task::Import { update, now }, Outcome::Appended(receipt)) => {
                self.imported(&update, receipt, now);
            }
            (Task::Maintain(maintenance), outcome) => self.maintained(maintenance, outcome),
            (Task::FrameEntries, Outcome::Outbox(records)) => {
                if records.is_empty() {
                    self.complete(Ok(Completion::Frame(None)));
                } else {
                    self.effect = Some(Effect::ReadState);
                    self.task = Task::FrameEpoch(records);
                }
            }
            (Task::FrameEpoch(records), Outcome::State(state)) => {
                match outbox::frame(&self.core, records, state.history_epoch) {
                    Ok(Some((update, in_flight))) => {
                        self.frame = Some(in_flight);
                        self.complete(Ok(Completion::Frame(Some(update))));
                    }
                    Ok(None) => self.complete(Ok(Completion::Frame(None))),
                    Err(error) => self.complete(Err(error.into())),
                }
            }
            (Task::Acknowledge { message_id }, Outcome::Done) => {
                if self
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.message_id == message_id)
                {
                    self.frame = None;
                }
                self.complete(Ok(Completion::Acknowledged));
            }
            (Task::ReplaceCheck(replacement), Outcome::SyncState(state)) => {
                if state.server_base || state.pending > 0 {
                    return self.complete(Err(RuntimeError::ResyncRequired));
                }
                let candidate = GraphCore::from_snapshot(
                    self.core.graph_id().clone(),
                    self.replica_id,
                    &replacement.checkpoint,
                );
                match candidate {
                    Ok(mut candidate) => {
                        candidate.reset_local_history();
                        self.effect = Some(Effect::ReplaceHistory {
                            checkpoint: replacement.checkpoint,
                            history_epoch: replacement.history_epoch,
                            base_version_vector: replacement.server_version_vector,
                            created_at: replacement.now,
                        });
                        self.task = Task::ReplaceStore(Box::new(candidate));
                    }
                    Err(error) => self.complete(Err(error.into())),
                }
            }
            (Task::ReplaceStore(candidate), Outcome::Replaced { through }) => {
                self.core = *candidate;
                self.index = None;
                self.applied_through = through;
                self.events
                    .push(EventSource::Remote, GraphEventKind::RemoteImported);
                self.complete(Ok(Completion::Replaced));
            }
            (Task::Idle, _) => self.protocol_error(),
            (_, Outcome::Failed(error)) => self.complete(Err(RuntimeError::Storage(error))),
            _ => self.protocol_error(),
        }
    }
}

/// Advances a disposable query index to the core's current committed revision,
/// rebuilding it when a delta does not apply.
pub fn apply_index_changes(
    core: &GraphCore,
    index: &mut GraphIndex,
    changes: &GraphChangeSet,
) -> Result<(), RuntimeError> {
    let applied = match core.index_delta(changes)? {
        Some(delta) => index.apply_delta(delta).is_ok(),
        None => false,
    };
    if !applied {
        index.rebuild_from_units(
            core.graph_id().clone(),
            core.frontier(),
            core.index_units()?,
        )?;
    }
    Ok(())
}
