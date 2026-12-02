//! Outline structure: inserting, splitting, merging, moving, reparenting,
//! and deleting blocks.

use super::{
    content::insert_inline_atoms, entity::initialize_created_node,
    property::write_planned_property, *,
};
use crate::schema::{query_doc::replace_text, walk::block_id};
use loro::{TextDelta, TreeID, TreeParentId, cursor::PosType};
use std::collections::BTreeMap;

impl GraphCore {
    pub(super) fn apply_structure(
        &self,
        operation: &PrimitiveOp,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<bool, CoreError> {
        match operation {
            PrimitiveOp::InsertOutline { plan } => self.apply_outline_insert(plan, now, outcome)?,
            PrimitiveOp::SplitBlock { plan } => self.apply_split_block(plan, now, outcome)?,
            PrimitiveOp::MergeBlockBackward { owner, plan } => {
                self.apply_merge_block(owner, plan, now)?;
            }
            PrimitiveOp::MoveBlocks { owner, plan, .. } => {
                self.move_blocks(
                    &plan.outline.roots,
                    owner,
                    plan.parent.as_ref(),
                    plan.after.as_ref(),
                )?;
            }
            PrimitiveOp::IndentBlocks { owner, plan }
            | PrimitiveOp::OutdentBlocks { owner, plan } => {
                self.apply_reparent_plan(owner, plan)?;
            }
            PrimitiveOp::DeleteBlocks { owner, plan } => {
                let outline = self.outline(owner)?;
                for block_id in &plan.roots {
                    self.touch_block(owner, block_id, now)?;
                    outline.delete(tree_id(block_id)?)?;
                }
            }
            _ => unreachable!("not a structure operation"),
        }
        Ok(true)
    }

    fn apply_reparent_plan(
        &self,
        owner: &OutlineOwner,
        plan: &ReparentPlan,
    ) -> Result<(), CoreError> {
        let outline = self.outline(owner)?;
        for step in &plan.steps {
            let block = tree_id(&step.block_id)?;
            match &step.destination {
                ReparentDestination::FirstChild { parent } => {
                    outline.mov_to(block, tree_id(parent)?, 0)?;
                }
                ReparentDestination::After { anchor } => {
                    outline.mov_after(block, tree_id(anchor)?)?;
                }
            }
        }
        Ok(())
    }

    fn apply_outline_insert(
        &self,
        plan: &OutlineInsertPlan,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<(), CoreError> {
        for seed in &plan.dependencies {
            // A page or tag the inserted content references is not what the
            // command created, so it stays out of the outcome.
            self.ensure_seed(seed, now, &mut MutationOutcome::default())?;
        }
        outcome.created_block = self.insert_outline_items(
            OutlineInsertion {
                owner: &plan.owner,
                parent: plan.parent.as_ref(),
                index: plan.index,
                replace: plan.replace.as_ref(),
                items: &plan.items,
            },
            now,
            |meta, item| {
                if let PlannedBlockContent::Inline(atoms) = &item.content {
                    insert_inline_atoms(&meta.ensure_mergeable_text(node::CONTENT)?, 0, atoms)?;
                }
                let bag = meta.ensure_mergeable_map(node::PROPERTIES)?;
                for field in &item.properties {
                    write_planned_property(&bag, field)?;
                }
                let tag_refs = meta.ensure_mergeable_map(node::TAG_REFS)?;
                for tag_id in &item.tags {
                    tag_refs.insert(tag_id.as_str(), true)?;
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    fn apply_split_block(
        &self,
        plan: &SplitPlan,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<(), CoreError> {
        let outline = self.outline(&plan.owner)?;
        let parent = plan.destination.parent.as_ref().map(tree_id).transpose()?;
        let node = outline.create_at(parent, plan.destination.index)?;
        let meta = outline.get_meta(node)?;
        initialize_created_node(&meta, "", now)?;
        if !plan.tail.is_empty() {
            meta.ensure_mergeable_text(node::CONTENT)?
                .apply_delta(&plan.tail)?;
        }
        if plan.truncate > 0 {
            self.block_text(&plan.owner, &plan.target)?
                .delete(plan.index, plan.truncate)?;
        }
        let created = block_id(node);
        self.touch_block(&plan.owner, &created, now)?;
        outcome.created_block = Some(created);
        Ok(())
    }

    fn apply_merge_block(
        &self,
        owner: &OutlineOwner,
        plan: &MergePlan,
        now: &str,
    ) -> Result<(), CoreError> {
        let target = self.block_text(owner, &plan.target)?;
        let source = self.block_text(owner, &plan.source)?;
        let target_length = target.len_unicode();
        let mut tail = source.slice_delta(0, source.len_unicode(), PosType::Unicode)?;
        if !tail.is_empty() && target_length > 0 {
            tail.insert(
                0,
                TextDelta::Retain {
                    retain: target_length,
                    attributes: None,
                },
            );
        }
        if !tail.is_empty() {
            target.apply_delta(&tail)?;
        }
        let outline = self.outline(owner)?;
        let source_node = require_block_in(&outline, &plan.source)?;
        let target_node = require_block_in(&outline, &plan.target)?;
        for child in outline.children(source_node).unwrap_or_default() {
            outline.mov(child, target_node)?;
        }
        self.touch_block(owner, &plan.target, now)?;
        self.touch_block(owner, &plan.source, now)?;
        outline.delete(source_node)?;
        Ok(())
    }

    fn insert_outline_items<T>(
        &self,
        insertion: OutlineInsertion<'_, T>,
        now: &str,
        mut decorate: impl FnMut(&LoroMap, &T) -> Result<(), CoreError>,
    ) -> Result<Option<BlockId>, CoreError>
    where
        T: InsertableOutlineItem,
    {
        let OutlineInsertion {
            owner,
            parent,
            index,
            replace,
            items,
        } = insertion;
        let outline = self.outline(owner)?;
        let mut base_parent = parent.map(tree_id).transpose()?;
        let mut base_index = index;
        let mut root_offset = 0;

        if let Some(replace_id) = replace {
            let target = require_block_in(&outline, replace_id)?;
            let actual_parent = outline
                .parent(target)
                .ok_or_else(|| CoreError::BlockNotFound(replace_id.clone()))?;
            let siblings = outline.children(actual_parent).unwrap_or_default();
            base_index = siblings
                .iter()
                .position(|candidate| *candidate == target)
                .ok_or_else(|| CoreError::BlockNotFound(replace_id.clone()))?;
            base_parent = match actual_parent {
                TreeParentId::Node(parent) => Some(parent),
                TreeParentId::Root => None,
                TreeParentId::Deleted | TreeParentId::Unexist => {
                    return Err(CoreError::BlockNotFound(replace_id.clone()));
                }
            };
            root_offset = 1;
        }

        let mut levels = Vec::<TreeID>::new();
        let mut inserted_children = BTreeMap::<TreeID, usize>::new();
        let mut last_created = None;

        for (position, item) in items.iter().enumerate() {
            let node = if position == 0
                && let Some(replace_id) = replace
            {
                let target = require_block_in(&outline, replace_id)?;
                replace_text(&self.block_text(owner, replace_id)?, item.markdown())?;
                target
            } else if item.depth() == 0 {
                let available = base_parent.map_or_else(
                    || outline.roots().len(),
                    |parent| outline.children(parent).map_or(0, |rows| rows.len()),
                );
                let target =
                    outline.create_at(base_parent, (base_index + root_offset).min(available))?;
                initialize_created_node(&outline.get_meta(target)?, item.markdown(), now)?;
                root_offset += 1;
                target
            } else {
                let parent_node = *levels.get(item.depth() - 1).ok_or_else(|| {
                    CoreError::InvalidHierarchy("outline insert skips a depth".into())
                })?;
                let child_index = inserted_children.entry(parent_node).or_default();
                let target = outline.create_at(Some(parent_node), *child_index)?;
                *child_index += 1;
                initialize_created_node(&outline.get_meta(target)?, item.markdown(), now)?;
                target
            };

            let meta = outline.get_meta(node)?;
            decorate(&meta, item)?;
            if levels.len() <= item.depth() {
                levels.push(node);
            } else {
                levels[item.depth()] = node;
                levels.truncate(item.depth() + 1);
            }
            let created_id = block_id(node);
            self.touch_block(owner, &created_id, now)?;
            last_created = Some(created_id);
        }

        Ok(last_created)
    }

    pub(crate) fn move_blocks(
        &self,
        block_ids: &[BlockId],
        owner: &OutlineOwner,
        parent: Option<&BlockId>,
        after: Option<&BlockId>,
    ) -> Result<(), CoreError> {
        let outline = self.outline(owner)?;
        let parent_tree = parent.map(tree_id).transpose()?;
        let mut anchor = after.map(tree_id).transpose()?;

        for block_id in block_ids {
            let block = tree_id(block_id)?;
            if let Some(previous) = anchor {
                outline.mov_after(block, previous)?;
            } else {
                outline.mov_to(block, parent_tree, 0)?;
            }
            anchor = Some(block);
        }
        Ok(())
    }
}

struct OutlineInsertion<'a, T> {
    owner: &'a OutlineOwner,
    parent: Option<&'a BlockId>,
    index: usize,
    replace: Option<&'a BlockId>,
    items: &'a [T],
}
