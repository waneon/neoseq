//! Commands: planning against a read-only view, then applying the owned plan.
//!
//! `prepare` reads the document only through [`view::ReadView`] and lowers a
//! command into the IR in [`ir`]; `apply` is the only code that writes graph
//! state for a command.

mod apply;
mod batch;
mod ir;
mod lower;
mod outline;
#[cfg(test)]
mod tests;
mod view;

#[cfg(test)]
pub(crate) use apply::initialize_lifecycle;
pub(crate) use ir::*;
pub(crate) use outline::*;
pub(crate) use view::*;

use crate::{
    SemanticEvent,
    core::{CoreError, GraphCore},
    history::{HistoryEntry, HistoryPlan, local_undo},
    policy,
    project::{derived_query_source, graph_settings_snapshot},
    schema,
};
use domain::{
    BlockId, Command, CommandId, CommandResult, HistoryEffect, HistoryScope, OutlineOwner, PageId,
    TagId,
};
use std::collections::{BTreeMap, VecDeque};

impl GraphCore {
    /// Turns one user intent into the complete, immutable work description the
    /// transaction will consume. User-rejectable checks and structural reads
    /// happen here exactly once; history and mutation never re-plan against a
    /// subtly different view of the document.
    pub(crate) fn prepare(&self, command: &Command) -> Result<PreparedCommand, CoreError> {
        let pending = self.doc.get_pending_txn_len();
        let prepared = self.plan(command);
        debug_assert_eq!(
            self.doc.get_pending_txn_len(),
            pending,
            "planning wrote to the live document"
        );
        prepared
    }

    fn plan(&self, command: &Command) -> Result<PreparedCommand, CoreError> {
        match command {
            Command::Batch { commands } => {
                if commands.is_empty() || commands.len() > policy::MAX_BATCH_COMMANDS {
                    return Err(CoreError::InvalidBatch(format!(
                        "expected between 1 and {} commands",
                        policy::MAX_BATCH_COMMANDS
                    )));
                }
                let plan = self.prepare_batch(commands)?;
                let mut affected_outlines = plan.affected_outlines.clone();
                affected_outlines.sort();
                affected_outlines.dedup();
                Ok(PreparedCommand {
                    kind: PreparedCommandKind::Batch {
                        commands: commands.to_vec(),
                    },
                    history: HistoryPlan {
                        entry: HistoryEntry {
                            scope: HistoryScope::Graph,
                            affected_outlines,
                            undo_candidates: Vec::new(),
                            redo_candidates: Vec::new(),
                        },
                        redo_created_block: false,
                        redo_created_page: false,
                    },
                })
            }
            Command::Undo | Command::Redo => {
                unreachable!("history commands are handled before preparation")
            }
            _ => {
                let transition = self.view().lower(command)?;
                let history = transition.history().clone();
                Ok(PreparedCommand {
                    kind: PreparedCommandKind::Transition(Box::new(transition)),
                    history,
                })
            }
        }
    }
}

#[derive(Debug)]
pub(crate) enum PreparedCommandKind {
    Transition(Box<NormalizedTransition>),
    Batch { commands: Vec<Command> },
}

#[derive(Debug)]
pub(crate) struct PreparedBatch {
    pub(crate) affected_outlines: Vec<OutlineOwner>,
}

#[derive(Debug)]
pub(crate) struct PreparedCommand {
    pub(crate) kind: PreparedCommandKind,
    pub(crate) history: HistoryPlan,
}

impl PreparedCommand {
    pub(crate) fn semantic(&self) -> SemanticEvent {
        match &self.kind {
            PreparedCommandKind::Transition(transition) => transition.semantic(),
            PreparedCommandKind::Batch { .. } => SemanticEvent::CommandBatchApplied,
        }
    }
}

/// Mutation-local bookkeeping used while applying a prepared command.
///
/// `changed` controls internal follow-up work such as timestamps and batch
/// aggregation. It is deliberately not part of `CommandResult`: exported
/// update bytes are the sole authority at the core boundary.
#[derive(Debug, Default)]
pub(crate) struct MutationOutcome {
    pub(crate) created_page: Option<PageId>,
    pub(crate) created_block: Option<BlockId>,
    pub(crate) created_tag: Option<TagId>,
    pub(crate) changed: bool,
}

impl MutationOutcome {
    pub(crate) fn merge(&mut self, nested: Self) {
        self.created_page = self.created_page.take().or(nested.created_page);
        self.created_block = self.created_block.take().or(nested.created_block);
        self.created_tag = self.created_tag.take().or(nested.created_tag);
        self.changed |= nested.changed;
    }

    pub(crate) fn into_result(
        self,
        command_id: CommandId,
        history_effect: Option<HistoryEffect>,
    ) -> CommandResult {
        CommandResult {
            command_id,
            created_page: self.created_page,
            created_block: self.created_block,
            created_tag: self.created_tag,
            history_effect,
        }
    }
}
