//! Lowering: one domain intent becomes one owned transition, planned against
//! a read-only view. Batch and local history are orchestration, so they never
//! enter here.

mod content;
mod entity;
mod property;
mod query;
mod structure;

pub(crate) use entity::*;
pub(crate) use query::*;
pub(crate) use structure::*;

use super::*;
use domain::Command;

impl ReadView<'_> {
    /// Lowers every domain intent exactly once into an immutable owned plan.
    pub(crate) fn lower(&self, command: &Command) -> Result<NormalizedTransition, CoreError> {
        match command {
            Command::SetEntityKind { .. }
            | Command::EnsurePage { .. }
            | Command::EnsureJournal { .. }
            | Command::RenamePage { .. }
            | Command::DeletePage { .. }
            | Command::RestorePage { .. }
            | Command::EnsureTag { .. }
            | Command::RenameTag { .. }
            | Command::DeleteTag { .. }
            | Command::RestoreTag { .. } => self.lower_entity(command),
            Command::InsertBlock { .. }
            | Command::SplitBlock { .. }
            | Command::MergeBlockBackward { .. }
            | Command::MoveBlocks { .. }
            | Command::IndentBlocks { .. }
            | Command::OutdentBlocks { .. }
            | Command::DeleteBlocks { .. }
            | Command::InsertOutline { .. }
            | Command::PasteOutline { .. } => self.lower_structure(command),
            Command::EditMarkdown { .. }
            | Command::SpliceMarkdown { .. }
            | Command::SpliceMarkdowns { .. }
            | Command::SpliceBlockContent { .. }
            | Command::SpliceBlockContents { .. } => self.lower_content(command),
            Command::AddTag { .. }
            | Command::RemoveTag { .. }
            | Command::EnsureProperty { .. }
            | Command::SetProperty { .. }
            | Command::SetProperties { .. }
            | Command::ClearPropertyValues { .. }
            | Command::RemoveProperty { .. }
            | Command::AddRepeatedProperty { .. }
            | Command::RemoveRepeatedProperty { .. } => self.lower_property(command),
            Command::CreateDefaultQuery { .. }
            | Command::RenameDefaultQuery { .. }
            | Command::MoveDefaultQuery { .. }
            | Command::DeleteDefaultQuery { .. }
            | Command::SetQuerySource { .. }
            | Command::SpliceQuerySource { .. }
            | Command::SetQueryPlan { .. }
            | Command::PutQueryView { .. }
            | Command::RemoveQueryView { .. }
            | Command::SetQueryDefaultView { .. } => self.lower_query(command),
            Command::Batch { .. } | Command::Undo | Command::Redo => {
                unreachable!("orchestration commands do not have domain transitions")
            }
        }
    }
}
