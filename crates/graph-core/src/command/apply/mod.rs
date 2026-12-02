//! Applying a prepared transition to the live document. Every write the
//! core makes to graph state happens here, against admission decisions
//! planning already made.
//!
//! One dispatch routes each primitive operation to its family; each family
//! reports whether it changed the document. Once every operation has
//! applied, the transition's footprint is stamped with the time.

mod content;
mod entity;
mod property;
mod query;
mod storage;
mod structure;
mod tag;

#[cfg(test)]
pub(crate) use entity::initialize_lifecycle;

use super::*;
use crate::{
    core::{CoreError, GraphCore},
    schema::{
        field::{self, key},
        keys::{builtin, node},
    },
};
use domain::{BlockId, OutlineOwner, PageId, PropertyValue, TagId};
use loro::LoroMap;

impl GraphCore {
    pub(crate) fn apply_transition(
        &mut self,
        transition: &NormalizedTransition,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<(), CoreError> {
        outcome.changed = false;
        for operation in &transition.operations {
            let changed = self.apply_operation(operation, now, outcome)?;
            outcome.changed |= changed;
        }
        if outcome.changed {
            self.touch_transition(&transition.footprint, now)?;
        }
        Ok(())
    }

    /// Applies one operation and reports whether it changed the document.
    fn apply_operation(
        &self,
        operation: &PrimitiveOp,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<bool, CoreError> {
        match operation {
            PrimitiveOp::EnsureEntity { .. }
            | PrimitiveOp::AssignKind { .. }
            | PrimitiveOp::AssignName { .. }
            | PrimitiveOp::AssignDeleted { .. } => self.apply_entity(operation, now, outcome),
            PrimitiveOp::RemoveTagReference { .. } | PrimitiveOp::SetTagMembership { .. } => {
                self.apply_tag(operation)
            }
            PrimitiveOp::DeclareProperty { .. }
            | PrimitiveOp::AssignProperty { .. }
            | PrimitiveOp::ClearPropertyValues { .. }
            | PrimitiveOp::RemoveProperty { .. }
            | PrimitiveOp::AddPropertyValue { .. }
            | PrimitiveOp::RemovePropertyValue { .. } => self.apply_property(operation),
            PrimitiveOp::SpliceText { .. } | PrimitiveOp::SpliceInline { .. } => {
                self.apply_content(operation)
            }
            PrimitiveOp::InsertOutline { .. }
            | PrimitiveOp::SplitBlock { .. }
            | PrimitiveOp::MergeBlockBackward { .. }
            | PrimitiveOp::MoveBlocks { .. }
            | PrimitiveOp::IndentBlocks { .. }
            | PrimitiveOp::OutdentBlocks { .. }
            | PrimitiveOp::DeleteBlocks { .. } => self.apply_structure(operation, now, outcome),
            PrimitiveOp::InsertDefaultQuery { .. }
            | PrimitiveOp::AssignDefaultQueryTitle { .. }
            | PrimitiveOp::AssignDefaultQueryPositions { .. }
            | PrimitiveOp::AssignDefaultQueryDeleted { .. }
            | PrimitiveOp::InitializeQueryDocument { .. }
            | PrimitiveOp::ReplaceQuerySource { .. }
            | PrimitiveOp::SpliceQuerySource { .. }
            | PrimitiveOp::AssignQueryPlan { .. }
            | PrimitiveOp::PutQueryView { .. }
            | PrimitiveOp::RemoveQueryView { .. }
            | PrimitiveOp::AssignQueryDefaultView { .. } => self.apply_query(operation),
        }
    }

    fn touch_transition(
        &self,
        footprint: &TransitionFootprint,
        now: &str,
    ) -> Result<(), CoreError> {
        for (owner, block_id) in &footprint.blocks {
            self.touch_block(owner, block_id, now)?;
        }
        for owner in &footprint.outlines {
            self.touch_outline_owner(owner, now)?;
        }
        for entity in &footprint.entities {
            match entity {
                TouchedEntity::Page(page_id) => self.touch_page(page_id, now)?,
                TouchedEntity::Block { owner, block_id } => {
                    self.touch_block(owner, block_id, now)?;
                    self.touch_outline_owner(owner, now)?;
                }
                TouchedEntity::Tag(tag_id) => self.touch_tag(tag_id, now)?,
            }
        }
        Ok(())
    }

    pub(crate) fn touch_page(&self, page_id: &PageId, now: &str) -> Result<(), CoreError> {
        stamp_updated(&self.page_properties(page_id)?, now)
    }

    pub(crate) fn touch_block(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        now: &str,
    ) -> Result<(), CoreError> {
        stamp_updated(&self.block_bag(owner, block_id)?, now)
    }

    pub(crate) fn touch_tag(&self, tag_id: &TagId, now: &str) -> Result<(), CoreError> {
        stamp_updated(&self.tag_bag(tag_id, node::PROPERTIES)?, now)
    }

    pub(crate) fn touch_outline_owner(
        &self,
        owner: &OutlineOwner,
        now: &str,
    ) -> Result<(), CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.touch_page(id, now),
            OutlineOwner::Tag { id } => self.touch_tag(id, now),
        }
    }
}

/// A lifecycle timestamp's value.
fn timestamp(now: &str) -> PropertyValue {
    PropertyValue::String(now.to_owned())
}

fn stamp_updated(properties: &LoroMap, now: &str) -> Result<(), CoreError> {
    field::set_single(properties, &key(builtin::UPDATED_AT), &timestamp(now))
}
