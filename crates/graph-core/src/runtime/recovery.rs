//! Opening a replica: select a Base, replay its Tail, and quarantine whatever
//! cannot be trusted, so the runtime starts from the exact durable frontier.

use super::{Effect, GraphRuntime, Machine, Outcome, RuntimeError};
use crate::{
    CheckpointRecord, GraphCore, QuarantineRecord, RecoveryReport, SCHEMA_VERSION, UpdateRecord,
    valid_checksum,
};
use domain::GraphId;
use std::collections::VecDeque;

/// The stored metadata recovery starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredReplica {
    pub replica_id: u64,
    pub schema_version: u32,
}

/// Recovery as a state machine. The host answers each effect; when no effect
/// remains, [`Recovery::finish`] yields the runtime.
pub struct Recovery {
    graph_id: GraphId,
    stored: StoredReplica,
    now: String,
    phase: Phase,
    effect: Option<Effect>,
    result: Option<Result<Recovered, RuntimeError>>,
}

struct Recovered {
    core: GraphCore,
    applied_through: u64,
    report: RecoveryReport,
}

enum Phase {
    Idle,
    /// Waiting for the retained Bases.
    Checkpoints,
    /// Waiting for the Tail of the newest Base, to try the intact case.
    NewestTail {
        checkpoints: Vec<CheckpointRecord>,
    },
    /// Selecting a Base record by record; waiting for a quarantine to land.
    Selecting(Selection),
    /// Waiting for the Tail of the selected Base.
    Tail(Selected),
    /// Waiting for the repaired or first Base to be stored.
    Storing(Recovered),
}

struct Selection {
    remaining: VecDeque<CheckpointRecord>,
    had_checkpoints: bool,
    quarantined: Vec<String>,
    /// The Tail already read for the newest Base.
    newest_tail: Option<(u64, Vec<UpdateRecord>)>,
}

struct Selected {
    core: GraphCore,
    sequence: u64,
    had_checkpoints: bool,
    quarantined: Vec<String>,
}

impl Recovery {
    pub fn start(
        graph_id: GraphId,
        stored: StoredReplica,
        now: impl Into<String>,
    ) -> Result<Self, RuntimeError> {
        if !domain::supports_document_schema(stored.schema_version) {
            return Err(RuntimeError::Recovery(crate::CoreError::UnsupportedSchema(
                i64::from(stored.schema_version),
            )));
        }
        Ok(Self {
            graph_id,
            stored,
            now: now.into(),
            phase: Phase::Checkpoints,
            effect: Some(Effect::ReadCheckpoints),
            result: None,
        })
    }

    /// The report of a recovery that succeeded.
    pub fn report(&self) -> Option<&RecoveryReport> {
        match &self.result {
            Some(Ok(recovered)) => Some(&recovered.report),
            _ => None,
        }
    }

    /// The opened runtime, once every effect has been answered.
    pub fn finish(
        self,
        event_capacity: usize,
    ) -> Result<(GraphRuntime, RecoveryReport), RuntimeError> {
        let recovered = self
            .result
            .ok_or(RuntimeError::Protocol("recovery has not finished"))??;
        let runtime = GraphRuntime::new(
            recovered.core,
            self.stored.replica_id,
            recovered.applied_through,
            event_capacity,
        )?;
        Ok((runtime, recovered.report))
    }

    fn fail(&mut self, error: RuntimeError) {
        self.phase = Phase::Idle;
        self.result = Some(Err(error));
    }

    fn quarantine_record(
        &self,
        kind: &str,
        local_sequence: u64,
        checksum: String,
        reason: String,
        bytes: Vec<u8>,
    ) -> QuarantineRecord {
        QuarantineRecord {
            export_handle: format!("{kind}-{local_sequence}"),
            record_kind: kind.to_owned(),
            local_sequence,
            checksum,
            reason,
            bytes,
            created_at: self.now.clone(),
        }
    }

    fn base_core(&self, bytes: &[u8]) -> Result<GraphCore, crate::CoreError> {
        GraphCore::from_recovery_snapshot(self.graph_id.clone(), self.stored.replica_id, bytes)
    }

    /// The common case: the newest Base and its whole Tail are intact, so the
    /// document is validated once, after the Tail is applied.
    fn intact(&self, checkpoint: &CheckpointRecord, tail: &[UpdateRecord]) -> Option<Recovered> {
        if !tail
            .iter()
            .all(|update| valid_checksum(&update.checksum, &update.bytes))
        {
            return None;
        }
        let mut core = GraphCore::from_unvalidated_snapshot(
            self.graph_id.clone(),
            self.stored.replica_id,
            &checkpoint.bytes,
        )
        .ok()?;
        for update in tail {
            core.stage_recovery_update(&update.bytes).ok()?;
        }
        core.finish_recovery().ok()?;
        Some(Recovered {
            core,
            applied_through: tail
                .last()
                .map_or(checkpoint.local_sequence, |update| update.local_sequence),
            report: RecoveryReport {
                checkpoint_sequence: checkpoint.local_sequence,
                replayed_updates: tail.len(),
                quarantined_records: Vec::new(),
            },
        })
    }

    fn newest_is_readable(checkpoint: &CheckpointRecord) -> bool {
        domain::supports_document_schema(checkpoint.schema_version)
            && valid_checksum(&checkpoint.checksum, &checkpoint.bytes)
    }

    /// Takes Bases newest first until one is valid, quarantining each one that
    /// is not. Each quarantine is one effect; its `Done` resumes the selection.
    fn select(&mut self, mut selection: Selection) {
        if let Some(checkpoint) = selection.remaining.pop_front() {
            let reason = if !domain::supports_document_schema(checkpoint.schema_version) {
                format!(
                    "unsupported-checkpoint-schema:{}",
                    checkpoint.schema_version
                )
            } else if !valid_checksum(&checkpoint.checksum, &checkpoint.bytes) {
                "checkpoint-checksum-mismatch".to_owned()
            } else {
                match self.base_core(&checkpoint.bytes) {
                    Ok(core) => {
                        let selected = Selected {
                            core,
                            sequence: checkpoint.local_sequence,
                            had_checkpoints: true,
                            quarantined: selection.quarantined,
                        };
                        return self.read_tail(selected, selection.newest_tail);
                    }
                    Err(error) => format!("invalid-checkpoint:{error}"),
                }
            };
            let record = self.quarantine_record(
                "checkpoint",
                checkpoint.local_sequence,
                checkpoint.checksum,
                reason,
                checkpoint.bytes,
            );
            selection.quarantined.push(record.export_handle.clone());
            self.effect = Some(Effect::Quarantine(record));
            self.phase = Phase::Selecting(selection);
            return;
        }
        if selection.had_checkpoints {
            return self.fail(RuntimeError::NoValidCheckpoint);
        }
        match GraphCore::new(self.graph_id.clone(), self.stored.replica_id, &self.now) {
            Ok(core) => self.read_tail(
                Selected {
                    core,
                    sequence: 0,
                    had_checkpoints: false,
                    quarantined: selection.quarantined,
                },
                selection.newest_tail,
            ),
            Err(error) => self.fail(RuntimeError::Recovery(error)),
        }
    }

    fn read_tail(&mut self, selected: Selected, known: Option<(u64, Vec<UpdateRecord>)>) {
        match known {
            Some((after, tail)) if after == selected.sequence => self.replay(selected, tail),
            _ => {
                self.effect = Some(Effect::ReadTail {
                    after: selected.sequence,
                });
                self.phase = Phase::Tail(selected);
            }
        }
    }

    /// Replays the Tail record by record. The first record that fails its
    /// checksum or validation, and everything after it, is quarantined.
    fn replay(&mut self, selected: Selected, tail: Vec<UpdateRecord>) {
        let Selected {
            mut core,
            sequence,
            had_checkpoints,
            mut quarantined,
        } = selected;
        let mut replayed = 0;
        let mut valid_through = sequence;
        let mut corrupt = Vec::new();
        for update in tail {
            let reason = if !corrupt.is_empty() {
                Some("after-corrupt-tail".to_owned())
            } else if !valid_checksum(&update.checksum, &update.bytes) {
                Some("update-checksum-mismatch".to_owned())
            } else if let Err(error) = core.import_recovery_update(&update.bytes) {
                Some(format!("invalid-update:{error}"))
            } else {
                replayed += 1;
                valid_through = update.local_sequence;
                None
            };
            if let Some(reason) = reason {
                let record = self.quarantine_record(
                    "update",
                    update.local_sequence,
                    update.checksum,
                    reason,
                    update.bytes,
                );
                quarantined.push(record.export_handle.clone());
                corrupt.push(record);
            }
        }
        if let Err(error) = core.finish_recovery() {
            return self.fail(RuntimeError::Recovery(error));
        }
        let recovered = Recovered {
            core,
            applied_through: valid_through,
            report: RecoveryReport {
                checkpoint_sequence: sequence,
                replayed_updates: replayed,
                quarantined_records: quarantined,
            },
        };
        if corrupt.is_empty() {
            self.store(recovered, !had_checkpoints);
            return;
        }
        match recovered.core.export_gc_checkpoint() {
            Ok(checkpoint) => {
                self.effect = Some(Effect::RepairTail {
                    checkpoint,
                    valid_through,
                    records: corrupt,
                    created_at: self.now.clone(),
                });
                self.phase = Phase::Storing(recovered);
            }
            Err(error) => self.fail(RuntimeError::Recovery(error)),
        }
    }

    /// A replica without a Base, or with one stored under an older document
    /// schema, gets a current Base covering what recovery applied.
    fn store(&mut self, recovered: Recovered, missing_base: bool) {
        if !missing_base && self.stored.schema_version >= SCHEMA_VERSION {
            return self.complete(recovered);
        }
        match recovered.core.export_snapshot() {
            Ok(checkpoint) => {
                self.effect = Some(Effect::InstallCheckpoint {
                    checkpoint,
                    through: recovered.applied_through,
                    created_at: self.now.clone(),
                });
                self.phase = Phase::Storing(recovered);
            }
            Err(error) => self.fail(RuntimeError::Recovery(error)),
        }
    }

    fn complete(&mut self, mut recovered: Recovered) {
        // Replayed Tail operations may carry this replica's peer, but they are
        // durable graph state, not this session's commands. Undo starts at the
        // recovered frontier.
        recovered.core.reset_local_history();
        self.phase = Phase::Idle;
        self.result = Some(Ok(recovered));
    }
}

impl Machine for Recovery {
    fn next_effect(&mut self) -> Option<Effect> {
        self.effect.take()
    }

    fn resume(&mut self, outcome: Outcome) {
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        match (phase, outcome) {
            (_, Outcome::Failed(error)) => self.fail(RuntimeError::Storage(error)),
            (Phase::Checkpoints, Outcome::Checkpoints(checkpoints)) => match checkpoints.first() {
                Some(newest) if Self::newest_is_readable(newest) => {
                    self.effect = Some(Effect::ReadTail {
                        after: newest.local_sequence,
                    });
                    self.phase = Phase::NewestTail { checkpoints };
                }
                _ => self.select(Selection {
                    had_checkpoints: !checkpoints.is_empty(),
                    remaining: checkpoints.into(),
                    quarantined: Vec::new(),
                    newest_tail: None,
                }),
            },
            (Phase::NewestTail { checkpoints }, Outcome::Tail(tail)) => {
                if let Some(recovered) = self.intact(&checkpoints[0], &tail) {
                    return self.store(recovered, false);
                }
                let after = checkpoints[0].local_sequence;
                self.select(Selection {
                    had_checkpoints: true,
                    remaining: checkpoints.into(),
                    quarantined: Vec::new(),
                    newest_tail: Some((after, tail)),
                });
            }
            (Phase::Selecting(selection), Outcome::Done) => self.select(selection),
            (Phase::Tail(selected), Outcome::Tail(tail)) => self.replay(selected, tail),
            (Phase::Storing(recovered), Outcome::Done) => self.complete(recovered),
            _ => self.fail(RuntimeError::Protocol("unexpected recovery outcome")),
        }
    }
}
