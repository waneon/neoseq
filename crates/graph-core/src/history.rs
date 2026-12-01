//! Local history: what one command did, for undo and redo to take back and to
//! reveal afterwards.

use crate::{
    command::MutationOutcome,
    core::{CoreError, GraphCore},
    schema,
};
use domain::{BlockId, EntityId, HistoryEffect, HistoryScope, OutlineOwner, SemanticEvent};
use loro::{LoroDoc, UndoManager};

/// What a history command found to do.
pub(crate) enum HistoryStep {
    /// The history was empty; nothing changed.
    Nothing,
    Applied(HistoryEffect),
}

impl HistoryDirection {
    pub(crate) fn semantic(self) -> SemanticEvent {
        match self {
            Self::Undo => SemanticEvent::LocalUndo,
            Self::Redo => SemanticEvent::LocalRedo,
        }
    }
}

impl GraphCore {
    /// Takes back (undo) or reapplies (redo) the newest local entry. The Loro
    /// undo stack and this core's entries must agree; when they do not, the
    /// local history starts over rather than revealing the wrong change.
    pub(crate) fn undo_or_redo(
        &mut self,
        direction: HistoryDirection,
    ) -> Result<HistoryStep, CoreError> {
        let (has_entry, can_step) = match direction {
            HistoryDirection::Undo => (!self.undo_history.is_empty(), self.undo.can_undo()),
            HistoryDirection::Redo => (!self.redo_history.is_empty(), self.undo.can_redo()),
        };
        if !has_entry {
            if can_step {
                self.reset_local_history();
                return Err(CoreError::HistoryMetadataMismatch);
            }
            self.doc.commit();
            return Ok(HistoryStep::Nothing);
        }
        if !can_step {
            self.reset_local_history();
            return Err(CoreError::HistoryMetadataMismatch);
        }
        let backup = schema::doc::fork(&self.doc)?;
        let stepped = match direction {
            HistoryDirection::Undo => self.undo.undo(),
            HistoryDirection::Redo => self.undo.redo(),
        };
        let changed = match stepped {
            Ok(changed) => changed,
            Err(error) => {
                self.restore_history_backup(backup);
                return Err(error.into());
            }
        };
        if !changed {
            self.restore_history_backup(backup);
            return Err(CoreError::HistoryMetadataMismatch);
        }
        // Undo replays old values without planning, so the name policy is
        // checked on the result.
        if let Err(error) = crate::policy::check_live_names(&self.doc) {
            self.restore_history_backup(backup);
            return Err(error);
        }
        let entry = match direction {
            HistoryDirection::Undo => self.undo_history.pop(),
            HistoryDirection::Redo => self.redo_history.pop(),
        }
        .expect("history metadata was checked before the step");
        let effect = self.history_effect(&entry, direction);
        match direction {
            HistoryDirection::Undo => self.redo_history.push(entry),
            HistoryDirection::Redo => self.undo_history.push(entry),
        }
        self.doc.commit();
        Ok(HistoryStep::Applied(effect))
    }

    /// Starts a new session-local undo boundary at the document's current
    /// frontier. Persistence recovery must call this only after the complete
    /// Base+Tail has been replayed: imported operations from this replica are
    /// durable graph state, not commands from the newly opened session.
    pub fn reset_local_history(&mut self) {
        self.undo = local_undo(&self.doc);
        self.undo_history.clear();
        self.redo_history.clear();
    }

    /// Restores the exact pre-command document after a history operation was
    /// rejected. Loro has no transactional undo preview; replacing the fork
    /// prevents compensating undo/redo operations from leaking into the local
    /// causal frontier. The rare rejection deliberately starts a fresh history
    /// boundary because Loro's old stacks are bound to the discarded document.
    pub(crate) fn restore_history_backup(&mut self, backup: LoroDoc) {
        self.doc = backup;
        self.reset_local_history();
    }

    pub(crate) fn history_effect(
        &self,
        entry: &HistoryEntry,
        direction: HistoryDirection,
    ) -> HistoryEffect {
        let candidates = match direction {
            HistoryDirection::Undo => &entry.undo_candidates,
            HistoryDirection::Redo => &entry.redo_candidates,
        };
        HistoryEffect {
            scope: entry.scope,
            affected_outlines: entry.affected_outlines.clone(),
            reveal: candidates
                .iter()
                .find_map(|target| self.resolve_history_target(target)),
        }
    }

    pub(crate) fn resolve_history_target(&self, target: &HistoryTarget) -> Option<EntityId> {
        match target {
            HistoryTarget::Entity(entity) => {
                self.view().entity_is_live(entity).then(|| entity.clone())
            }
            HistoryTarget::BlockPosition {
                owner,
                parent,
                index,
            } => {
                let state = self.view().outline_state(owner).ok()?;
                let id = state.children.get(parent)?.get(*index)?.clone();
                Some(EntityId::Block {
                    owner: owner.clone(),
                    id,
                })
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct HistoryEntry {
    pub(crate) scope: HistoryScope,
    pub(crate) affected_outlines: Vec<OutlineOwner>,
    pub(crate) undo_candidates: Vec<HistoryTarget>,
    pub(crate) redo_candidates: Vec<HistoryTarget>,
}

#[derive(Debug, Clone)]
pub(crate) enum HistoryTarget {
    Entity(EntityId),
    BlockPosition {
        owner: OutlineOwner,
        parent: Option<BlockId>,
        index: usize,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct HistoryPlan {
    pub(crate) entry: HistoryEntry,
    pub(crate) redo_created_block: bool,
    pub(crate) redo_created_page: bool,
}

impl HistoryPlan {
    pub(crate) fn finish(mut self, outcome: &MutationOutcome, core: &GraphCore) -> HistoryEntry {
        if self.redo_created_block
            && let Some(block_id) = &outcome.created_block
            && let Some(owner) = self.entry.affected_outlines.first()
        {
            let target = core
                .view()
                .outline_state(owner)
                .ok()
                .and_then(|state| {
                    let parent = state.parents.get(block_id)?.clone();
                    let index = state
                        .children
                        .get(&parent)?
                        .iter()
                        .position(|item| item == block_id)?;
                    Some(HistoryTarget::BlockPosition {
                        owner: owner.clone(),
                        parent,
                        index,
                    })
                })
                .unwrap_or_else(|| {
                    HistoryTarget::Entity(EntityId::Block {
                        owner: owner.clone(),
                        id: block_id.clone(),
                    })
                });
            self.entry.redo_candidates.insert(0, target);
        }
        if self.redo_created_page
            && let Some(page_id) = &outcome.created_page
        {
            self.entry.redo_candidates.insert(
                0,
                HistoryTarget::Entity(EntityId::Page {
                    id: page_id.clone(),
                }),
            );
        }
        self.entry
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum HistoryDirection {
    Undo,
    Redo,
}

/// Commit origin of changes a view makes on the reader's behalf.
pub(crate) const VIEW_ORIGIN: &str = "view:ensure";

pub(crate) fn local_undo(doc: &LoroDoc) -> UndoManager {
    let mut undo = UndoManager::new(doc);
    undo.add_exclude_origin_prefix(VIEW_ORIGIN);
    undo
}
