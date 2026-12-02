//! The footprint of a transition: what its operations touch, derived from the
//! operations alone. Timestamps and history both read it.

use super::super::*;
use domain::{BlockId, OutlineOwner, PropertyOwner, QueryOwner, TagId};
use std::collections::BTreeSet;

#[derive(Debug, Default)]
pub(crate) struct TransitionFootprint {
    pub(crate) entities: BTreeSet<TouchedEntity>,
    /// Blocks in first-touch order.
    pub(crate) blocks: Vec<(OutlineOwner, BlockId)>,
    pub(crate) outlines: BTreeSet<OutlineOwner>,
    pub(crate) property_owners: Vec<PropertyOwner>,
    pub(crate) query_owners: Vec<QueryOwner>,
}

impl TransitionFootprint {
    pub(crate) fn from_operations(operations: &[PrimitiveOp]) -> Self {
        let mut footprint = Self::default();
        let mut seen_blocks = BTreeSet::new();
        for operation in operations {
            footprint.include(operation, &mut seen_blocks);
        }
        footprint
    }

    /// The one owner a property transition writes.
    pub(crate) fn property_owner(&self) -> &PropertyOwner {
        self.property_owners
            .first()
            .expect("a property transition has one owner")
    }

    /// The one owner a query transition writes.
    pub(crate) fn query_owner(&self) -> &QueryOwner {
        self.query_owners
            .first()
            .expect("a query transition has one owner")
    }

    fn include(
        &mut self,
        operation: &PrimitiveOp,
        seen_blocks: &mut BTreeSet<(OutlineOwner, BlockId)>,
    ) {
        match operation {
            PrimitiveOp::EnsureEntity { seed } => {
                self.entities.insert(seed.target());
            }
            PrimitiveOp::AssignKind { id, .. } => {
                self.entities.insert(TouchedEntity::Page(id.clone()));
                self.outlines.insert(OutlineOwner::Page { id: id.clone() });
                self.outlines.insert(OutlineOwner::Tag {
                    id: TagId::new(id.as_str()).expect("valid entity ID"),
                });
            }
            PrimitiveOp::AssignName { target, .. } | PrimitiveOp::AssignDeleted { target, .. } => {
                self.entities.insert(target.into());
            }
            PrimitiveOp::RemoveTagReference { target, .. } => match target {
                TagReferenceTarget::PageRoot(page_id) => {
                    self.outlines.insert(OutlineOwner::Page {
                        id: page_id.clone(),
                    });
                }
                TagReferenceTarget::Block { owner, block_id } => {
                    self.include_block(owner, block_id, seen_blocks);
                }
            },
            PrimitiveOp::SetTagMembership { entity, .. } => {
                self.entities.insert(TouchedEntity::from_entity(entity));
            }
            PrimitiveOp::DeclareProperty { owner, .. }
            | PrimitiveOp::AssignProperty { owner, .. }
            | PrimitiveOp::ClearPropertyValues { owner, .. }
            | PrimitiveOp::RemoveProperty { owner, .. }
            | PrimitiveOp::AddPropertyValue { owner, .. }
            | PrimitiveOp::RemovePropertyValue { owner, .. } => {
                if !self.property_owners.contains(owner) {
                    self.property_owners.push(owner.clone());
                }
                self.entities
                    .insert(TouchedEntity::from_property_owner(owner));
            }
            PrimitiveOp::SpliceText { target, .. } | PrimitiveOp::SpliceInline { target, .. } => {
                self.include_block(&target.owner, &target.block_id, seen_blocks);
            }
            PrimitiveOp::InsertOutline { plan } => {
                self.outlines.insert(plan.owner.clone());
            }
            PrimitiveOp::SplitBlock { plan } => {
                // Splitting at the very start leaves the target's text as it was.
                if plan.index > 0 {
                    self.include_block(&plan.owner, &plan.target, seen_blocks);
                } else {
                    self.outlines.insert(plan.owner.clone());
                }
            }
            PrimitiveOp::MergeBlockBackward { owner, .. }
            | PrimitiveOp::DeleteBlocks { owner, .. } => {
                self.outlines.insert(owner.clone());
            }
            PrimitiveOp::MoveBlocks {
                owner, requested, ..
            } => {
                for block_id in requested {
                    self.include_block(owner, block_id, seen_blocks);
                }
                self.outlines.insert(owner.clone());
            }
            PrimitiveOp::IndentBlocks { owner, plan }
            | PrimitiveOp::OutdentBlocks { owner, plan } => {
                for step in &plan.steps {
                    self.include_block(owner, &step.block_id, seen_blocks);
                }
                self.outlines.insert(owner.clone());
            }
            PrimitiveOp::InsertDefaultQuery { .. }
            | PrimitiveOp::AssignDefaultQueryTitle { .. }
            | PrimitiveOp::AssignDefaultQueryPositions { .. }
            | PrimitiveOp::AssignDefaultQueryDeleted { .. } => {}
            PrimitiveOp::InitializeQueryDocument { owner }
            | PrimitiveOp::PutQueryView { owner, .. }
            | PrimitiveOp::RemoveQueryView { owner, .. }
            | PrimitiveOp::AssignQueryDefaultView { owner, .. } => {
                self.include_query_owner(owner);
            }
            PrimitiveOp::ReplaceQuerySource { target, .. }
            | PrimitiveOp::AssignQueryPlan { target, .. } => {
                self.include_query_owner(&target.owner);
            }
            PrimitiveOp::SpliceQuerySource { target, .. } => {
                self.include_query_owner(&target.definition.owner);
            }
        }
    }

    /// A block and the outline that holds it.
    fn include_block(
        &mut self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        seen_blocks: &mut BTreeSet<(OutlineOwner, BlockId)>,
    ) {
        let block = (owner.clone(), block_id.clone());
        if seen_blocks.insert(block.clone()) {
            self.blocks.push(block);
        }
        self.outlines.insert(owner.clone());
    }

    fn include_query_owner(&mut self, owner: &QueryOwner) {
        if !self.query_owners.contains(owner) {
            self.query_owners.push(owner.clone());
        }
        if let Some(property_owner) = property_owner_from_query_owner(owner) {
            self.entities
                .insert(TouchedEntity::from_property_owner(&property_owner));
        }
    }
}
