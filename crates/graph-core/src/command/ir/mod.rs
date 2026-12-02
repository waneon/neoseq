//! The owned command IR: typed storage-independent operations and the
//! metadata derived from them.
//!
//! [`ops`] holds the operations, [`footprint`] derives what they touch, and
//! [`history`] turns a lowering's history shape into a plan. A transition is
//! assembled here from all three.

mod footprint;
mod history;
mod ops;

pub(crate) use footprint::*;
pub(crate) use history::*;
pub(crate) use ops::*;

use crate::{SemanticEvent, history::HistoryPlan};
use domain::{PropertyOwner, QueryOwner};

/// The first normalized command representation in the core.
///
/// A transition contains only typed storage-independent operations and the
/// metadata derived from them. Once an intent reaches this form, mutation,
/// timestamps, history, and semantic events no longer interpret `Command`.
#[derive(Debug)]
pub(crate) struct NormalizedTransition {
    pub(crate) semantic: SemanticEvent,
    pub(crate) operations: Vec<PrimitiveOp>,
    pub(crate) footprint: TransitionFootprint,
    pub(crate) history: HistoryPlan,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum CreationSlot {
    Page,
    Block,
    Tag,
}

impl NormalizedTransition {
    pub(crate) fn new(
        semantic: SemanticEvent,
        operations: Vec<PrimitiveOp>,
        history: HistoryShape,
    ) -> Self {
        Self::assemble(operations, |_| (semantic, history))
    }

    /// Derives the footprint once, then the semantic event and history shape
    /// that may depend on it.
    fn assemble(
        operations: Vec<PrimitiveOp>,
        metadata: impl FnOnce(&TransitionFootprint) -> (SemanticEvent, HistoryShape),
    ) -> Self {
        let footprint = TransitionFootprint::from_operations(&operations);
        let (semantic, shape) = metadata(&footprint);
        let history = shape.materialize(&operations, &footprint);
        Self {
            semantic,
            operations,
            footprint,
            history,
        }
    }

    pub(crate) fn properties(operations: Vec<PrimitiveOp>) -> Self {
        Self::assemble(operations, |footprint| {
            debug_assert_eq!(footprint.property_owners.len(), 1);
            (
                property_semantic(footprint.property_owner()),
                HistoryShape::Property,
            )
        })
    }

    pub(crate) fn content(operations: Vec<PrimitiveOp>) -> Self {
        debug_assert!(!operations.is_empty());
        Self::new(
            SemanticEvent::BlockTextChanged,
            operations,
            HistoryShape::Content,
        )
    }

    pub(crate) fn structural(operation: PrimitiveOp) -> Self {
        Self::new(
            structural_semantic(&operation),
            vec![operation],
            HistoryShape::Structural,
        )
    }

    pub(crate) fn query(operations: Vec<PrimitiveOp>) -> Self {
        Self::assemble(operations, |footprint| {
            debug_assert_eq!(footprint.query_owners.len(), 1);
            (query_semantic(footprint.query_owner()), HistoryShape::Query)
        })
    }

    pub(crate) fn graph_settings(operations: Vec<PrimitiveOp>) -> Self {
        debug_assert!(!operations.is_empty());
        Self::new(
            SemanticEvent::GraphSettingsChanged,
            operations,
            HistoryShape::Graph,
        )
    }

    pub(crate) fn ensure(seed: EntitySeed) -> Self {
        let (semantic, history) = match &seed {
            EntitySeed::RegularPage { page_id, .. } => (
                SemanticEvent::PageEnsured,
                HistoryShape::PageCreated(page_id.clone()),
            ),
            EntitySeed::JournalPage { page_id, .. } => (
                SemanticEvent::JournalEnsured,
                HistoryShape::PageCreated(page_id.clone()),
            ),
            EntitySeed::Tag { .. } => (SemanticEvent::TagEnsured, HistoryShape::Graph),
        };
        Self::new(semantic, vec![PrimitiveOp::EnsureEntity { seed }], history)
    }

    pub(crate) fn tag_membership(operations: Vec<PrimitiveOp>) -> Self {
        let present = operations
            .iter()
            .find_map(|operation| match operation {
                PrimitiveOp::SetTagMembership { present, .. } => Some(*present),
                _ => None,
            })
            .expect("a tag membership transition has a membership operation");
        let semantic = if present {
            SemanticEvent::TagAddedAndDefaultsMaterialized
        } else {
            SemanticEvent::TagRemoved
        };
        Self::new(semantic, operations, HistoryShape::Entity)
    }

    pub(crate) fn is_content_only(&self) -> bool {
        self.operations.iter().all(|operation| {
            matches!(
                operation,
                PrimitiveOp::SpliceText { .. } | PrimitiveOp::SpliceInline { .. }
            )
        })
    }

    pub(crate) fn semantic(&self) -> SemanticEvent {
        self.semantic
    }

    pub(crate) fn history(&self) -> &HistoryPlan {
        &self.history
    }

    pub(crate) fn creation_slot(&self) -> Option<CreationSlot> {
        self.operations
            .iter()
            .find_map(|operation| match operation {
                PrimitiveOp::EnsureEntity {
                    seed: EntitySeed::RegularPage { .. } | EntitySeed::JournalPage { .. },
                } => Some(CreationSlot::Page),
                PrimitiveOp::EnsureEntity {
                    seed: EntitySeed::Tag { .. },
                } => Some(CreationSlot::Tag),
                PrimitiveOp::InsertOutline { .. } | PrimitiveOp::SplitBlock { .. } => {
                    Some(CreationSlot::Block)
                }
                _ => None,
            })
    }
}

fn property_semantic(owner: &PropertyOwner) -> SemanticEvent {
    match owner {
        PropertyOwner::Tag { .. } => SemanticEvent::TagPropertiesChanged,
        PropertyOwner::TagDefault { .. } => SemanticEvent::TagDefaultsChanged,
        PropertyOwner::Page { .. } | PropertyOwner::Block { .. } => {
            SemanticEvent::PropertiesChanged
        }
    }
}

fn query_semantic(owner: &QueryOwner) -> SemanticEvent {
    match owner {
        QueryOwner::Tag { .. } => SemanticEvent::TagPropertiesChanged,
        QueryOwner::Page { .. } | QueryOwner::Block { .. } => SemanticEvent::PropertiesChanged,
        QueryOwner::GraphDefault { .. } => SemanticEvent::GraphSettingsChanged,
    }
}

fn structural_semantic(operation: &PrimitiveOp) -> SemanticEvent {
    match operation {
        PrimitiveOp::InsertOutline { .. } => SemanticEvent::BlockInserted,
        PrimitiveOp::SplitBlock { .. } => SemanticEvent::BlockSplit,
        PrimitiveOp::MergeBlockBackward { .. } => SemanticEvent::BlockMergedBackward,
        PrimitiveOp::MoveBlocks { .. }
        | PrimitiveOp::IndentBlocks { .. }
        | PrimitiveOp::OutdentBlocks { .. } => SemanticEvent::SubtreeMoved,
        PrimitiveOp::DeleteBlocks { .. } => SemanticEvent::SubtreesDeleted,
        _ => unreachable!("only structural operations have a structural semantic"),
    }
}
