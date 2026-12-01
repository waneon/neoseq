//! Command batches: a rehearsal on a fork, then live application in order.

use super::*;

impl GraphCore {
    pub(crate) fn prepare_batch(&self, commands: &[Command]) -> Result<PreparedBatch, CoreError> {
        // Later steps may intentionally target an entity created by an earlier
        // one. Prepare and apply them against a disposable fork in order. Plans
        // may contain fork-local generated TreeIDs, so only portable history
        // scope leaves this validation boundary.
        let mut staged = self.validation_fork()?;
        let mut affected_outlines = Vec::new();
        let mut created_pages = 0;
        let mut created_tags = 0;
        let mut created_blocks = 0;
        for command in commands {
            if matches!(
                command,
                Command::Batch { .. } | Command::Undo | Command::Redo
            ) {
                return Err(CoreError::InvalidBatch(
                    "nested batches and history commands are not allowed".into(),
                ));
            }
            let prepared = staged.prepare(command)?;
            if let PreparedCommandKind::Transition(transition) = &prepared.kind {
                match transition.creation_slot() {
                    Some(CreationSlot::Page) => created_pages += 1,
                    Some(CreationSlot::Block) => created_blocks += 1,
                    Some(CreationSlot::Tag) => created_tags += 1,
                    None => {}
                }
            }
            if created_pages > 1 || created_tags > 1 || created_blocks > 1 {
                return Err(CoreError::InvalidBatch(
                    "at most one page, block, and tag creation may report a result".into(),
                ));
            }
            let mut outcome = MutationOutcome::default();
            affected_outlines.extend(prepared.history.entry.affected_outlines.iter().cloned());
            staged.apply(&prepared, "1970-01-01T00:00:00Z", &mut outcome)?;
            staged.doc.commit();
        }
        Ok(PreparedBatch { affected_outlines })
    }

    pub(crate) fn validation_fork(&self) -> Result<Self, CoreError> {
        let doc = schema::doc::fork(&self.doc)?;
        let undo = local_undo(&doc);
        Ok(Self {
            graph_id: self.graph_id.clone(),
            doc,
            undo,
            command_results: BTreeMap::new(),
            command_order: VecDeque::new(),
            undo_history: Vec::new(),
            redo_history: Vec::new(),
        })
    }

    pub(crate) fn apply(
        &mut self,
        prepared: &PreparedCommand,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<(), CoreError> {
        match &prepared.kind {
            PreparedCommandKind::Transition(transition) => {
                self.apply_transition(transition, now, outcome)
            }
            PreparedCommandKind::Batch { commands, .. } => {
                outcome.changed = false;
                for command in commands {
                    // Preflight proved the complete sequence valid, but opaque
                    // TreeIDs created on its fork cannot safely cross into the
                    // live document. Resolve each live plan against the state
                    // produced by the preceding live step.
                    let prepared = self.prepare(command)?;
                    let mut nested = MutationOutcome::default();
                    self.apply(&prepared, now, &mut nested)?;
                    outcome.merge(nested);
                }
                Ok(())
            }
        }
    }
}
