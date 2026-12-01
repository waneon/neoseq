//! Applying a prepared transition to the live document. Every write the
//! core makes to graph state happens here, against admission decisions
//! planning already made.

use super::*;
use crate::{
    core::{CoreError, GraphCore},
    project::decode_query_document,
    schema::{
        entity::{self, EntityRecord},
        field::{self, key},
        keys::{builtin, inline, node, record, root, settings},
        query_doc::{self, replace_text},
        raw::child_map,
        walk::block_id,
    },
};
use domain::{
    BlockId, Cardinality, EntityId, EntityKind, OutlineOwner, PageId, PropertyDocument,
    PropertyError, PropertyField, PropertyOwner, PropertyType, PropertyValue, QUERY_PROPERTY_KEY,
    QueryOwner, TagId,
};
use loro::{LoroMap, LoroText, LoroTree, TextDelta, TreeID, TreeParentId, cursor::PosType};
use std::collections::BTreeMap;

impl GraphCore {
    /// The record a plan names. Planning already admitted it, so lookups here
    /// address a document identity of either kind.
    pub(crate) fn page_record(&self, id: &PageId) -> Result<EntityRecord, CoreError> {
        self.view()
            .require(id.as_str(), Address::PageAlias, Liveness::Any)
    }

    pub(crate) fn tag_record(&self, id: &TagId) -> Result<EntityRecord, CoreError> {
        self.view()
            .require(id.as_str(), Address::TagAlias, Liveness::Any)
    }

    pub(crate) fn apply_transition(
        &mut self,
        transition: &NormalizedTransition,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<(), CoreError> {
        outcome.changed = false;
        for operation in &transition.operations {
            match operation {
                PrimitiveOp::EnsureEntity { seed } => match seed {
                    EntitySeed::RegularPage { page_id, title } => {
                        let created = self.ensure_page(
                            page_id,
                            builtin::PAGE_KIND_REGULAR,
                            Some(title),
                            None,
                            now,
                        )?;
                        outcome.changed |= created.is_some();
                        outcome.created_page = created;
                    }
                    EntitySeed::JournalPage { page_id, date } => {
                        let created = self.ensure_page(
                            page_id,
                            builtin::PAGE_KIND_JOURNAL,
                            None,
                            Some(date.clone()),
                            now,
                        )?;
                        outcome.changed |= created.is_some();
                        outcome.created_page = created;
                    }
                    EntitySeed::Tag { tag_id, name } => {
                        let created = self.ensure_tag(tag_id, name, now)?;
                        outcome.changed |= created.is_some();
                        outcome.created_tag = created;
                    }
                },
                PrimitiveOp::AssignKind { id, kind } => {
                    let record = self.page_record(id)?;
                    if record.kind() != *kind {
                        let root = record.require_node()?;
                        root.ensure_mergeable_map(node::TAG_REFS)?;
                        record.map().ensure_mergeable_map(record::DEFAULTS)?;
                        let properties = root.ensure_mergeable_map(node::PROPERTIES)?;
                        if !field::contains(&properties, &key(builtin::PAGE_KIND)) {
                            field::set_single(
                                &properties,
                                &key(builtin::PAGE_KIND),
                                &PropertyValue::String(builtin::PAGE_KIND_REGULAR.into()),
                            )?;
                        }
                        record.set_kind(*kind)?;
                        outcome.changed = true;
                    }
                }
                PrimitiveOp::AssignName { target, name } => {
                    let record = match target {
                        LifecycleEntity::Page(id) => self.page_record(id)?,
                        LifecycleEntity::Tag(id) => self.tag_record(id)?,
                    };
                    record.set_name(name)?;
                    outcome.changed = true;
                }
                PrimitiveOp::AssignDeleted { target, deleted } => {
                    let properties = match target {
                        LifecycleEntity::Page(page_id) => self.page_properties(page_id)?,
                        LifecycleEntity::Tag(tag_id) => self.tag_bag(tag_id, node::PROPERTIES)?,
                    };
                    if *deleted {
                        field::set_single(
                            &properties,
                            &key(builtin::DELETED_AT),
                            &PropertyValue::String(now.to_owned()),
                        )?;
                    } else {
                        field::remove(&properties, &key(builtin::DELETED_AT))?;
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::RemoveTagReference { target, tag_id } => {
                    match target {
                        TagReferenceTarget::PageRoot(page_id) => {
                            self.page_root(page_id)?
                                .ensure_mergeable_map(node::TAG_REFS)?
                                .delete(tag_id.as_str())?;
                        }
                        TagReferenceTarget::Block { owner, block_id } => {
                            let outline = self.outline(owner)?;
                            outline
                                .get_meta(super::require_block_in(&outline, block_id)?)?
                                .ensure_mergeable_map(node::TAG_REFS)?
                                .delete(tag_id.as_str())?;
                        }
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::SetTagMembership {
                    entity,
                    tag_id,
                    present,
                } => {
                    let tags = self.entity_tags(entity)?;
                    if *present {
                        tags.insert(tag_id.as_str(), true)?;
                    } else {
                        tags.delete(tag_id.as_str())?;
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::DeclareProperty {
                    owner,
                    key,
                    value_type,
                    cardinality,
                } => {
                    field::ensure(
                        &self.property_owner_bag(owner)?,
                        key,
                        *value_type,
                        *cardinality,
                    )?;
                    outcome.changed = true;
                }
                PrimitiveOp::AssignProperty { owner, key, value } => {
                    field::set_single(&self.property_owner_bag(owner)?, key, value)?;
                    outcome.changed = true;
                }
                PrimitiveOp::ClearPropertyValues { owner, key } => {
                    field::clear_values(&self.property_owner_bag(owner)?, key)?;
                    outcome.changed = true;
                }
                PrimitiveOp::RemoveProperty { owner, key } => {
                    field::remove(&self.property_owner_bag(owner)?, key)?;
                    outcome.changed = true;
                }
                PrimitiveOp::AddPropertyValue { owner, key, value } => {
                    field::add_member(&self.property_owner_bag(owner)?, key, value)?;
                    outcome.changed = true;
                }
                PrimitiveOp::RemovePropertyValue { owner, key, value } => {
                    field::remove_member(&self.property_owner_bag(owner)?, key, value)?;
                    outcome.changed = true;
                }
                PrimitiveOp::SpliceText { target, insert } => {
                    let text = self.apply_text_range(target)?;
                    if !insert.is_empty() {
                        text.insert(target.index, insert)?;
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::SpliceInline { target, insert } => {
                    let text = self.apply_text_range(target)?;
                    Self::insert_inline_atoms(&text, target.index, insert)?;
                    outcome.changed = true;
                }
                PrimitiveOp::InsertOutline { plan } => {
                    self.apply_outline_insert(plan, now, outcome)?;
                    outcome.changed = true;
                }
                PrimitiveOp::SplitBlock { plan } => {
                    self.apply_split_block(plan, now, outcome)?;
                    outcome.changed = true;
                }
                PrimitiveOp::MergeBlockBackward { owner, plan } => {
                    self.apply_merge_block(owner, plan, now)?;
                    outcome.changed = true;
                }
                PrimitiveOp::MoveBlocks { owner, plan, .. } => {
                    self.move_blocks(
                        &plan.outline.roots,
                        owner,
                        plan.parent.as_ref(),
                        plan.after.as_ref(),
                    )?;
                    outcome.changed = true;
                }
                PrimitiveOp::IndentBlocks { owner, plan }
                | PrimitiveOp::OutdentBlocks { owner, plan } => {
                    self.apply_reparent_plan(owner, plan)?;
                    outcome.changed = true;
                }
                PrimitiveOp::DeleteBlocks { owner, plan } => {
                    let outline = self.outline(owner)?;
                    for block_id in &plan.roots {
                        self.touch_block(owner, block_id, now)?;
                        outline.delete(tree_id(block_id)?)?;
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::InsertDefaultQuery { seed } => {
                    query_doc::insert_default_query(
                        &self.doc,
                        &seed.default_query_id,
                        &seed.title,
                        seed.position,
                        &seed.document,
                    )?;
                    outcome.changed = true;
                }
                PrimitiveOp::AssignDefaultQueryTitle {
                    default_query_id,
                    title,
                } => {
                    query_doc::set_default_query_title(
                        &self.view().require_default_query(default_query_id)?,
                        title,
                    )?;
                    outcome.changed = true;
                }
                PrimitiveOp::AssignDefaultQueryPositions { positions } => {
                    query_doc::require_default_queries(&self.doc)?;
                    for (default_query_id, position) in positions {
                        let entry = query_doc::default_query_entry(&self.doc, default_query_id)
                            .ok_or_else(|| {
                                CoreError::InvalidHierarchy(format!(
                                    "default query does not exist: {default_query_id}"
                                ))
                            })?;
                        query_doc::set_default_query_position(&entry, *position)?;
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::AssignDefaultQueryDeleted {
                    default_query_id,
                    deleted,
                } => {
                    query_doc::set_default_query_deleted(
                        &self.view().require_default_query(default_query_id)?,
                        *deleted,
                    )?;
                    outcome.changed = true;
                }
                PrimitiveOp::InitializeQueryDocument { owner } => {
                    self.ensure_query_document_for_owner(owner)?;
                    outcome.changed = true;
                }
                PrimitiveOp::ReplaceQuerySource { target, source } => {
                    let document = self.require_query_document_for_owner(&target.owner)?;
                    let definition = query_doc::require_definition(&document, &target.view_id)?;
                    replace_text(&query_doc::source_text(&definition)?, source)?;
                    outcome.changed = true;
                }
                PrimitiveOp::SpliceQuerySource { target, insert } => {
                    let document =
                        self.require_query_document_for_owner(&target.definition.owner)?;
                    let definition =
                        query_doc::require_definition(&document, &target.definition.view_id)?;
                    let source = query_doc::source_text(&definition)?;
                    if target.delete > 0 {
                        source.delete(target.index, target.delete)?;
                    }
                    if !insert.is_empty() {
                        source.insert(target.index, insert)?;
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::AssignQueryPlan { target, plan } => {
                    let document = self.require_query_document_for_owner(&target.owner)?;
                    let definition = query_doc::require_definition(&document, &target.view_id)?;
                    query_doc::write_plan_state(&definition, plan.as_ref())?;
                    outcome.changed = true;
                }
                PrimitiveOp::PutQueryView { owner, write } => {
                    let document = self.require_query_document_for_owner(owner)?;
                    query_doc::put_view(&document, &write.presentation, write.definition.as_ref())?;
                    outcome.changed = true;
                }
                PrimitiveOp::RemoveQueryView {
                    owner,
                    view_id,
                    next_default,
                } => {
                    let document = self.require_query_document_for_owner(owner)?;
                    query_doc::remove_view(&document, view_id)?;
                    if let Some(next_default) = next_default {
                        query_doc::set_default_view(&document, next_default)?;
                    }
                    outcome.changed = true;
                }
                PrimitiveOp::AssignQueryDefaultView { owner, view_id } => {
                    query_doc::set_default_view(
                        &self.require_query_document_for_owner(owner)?,
                        view_id,
                    )?;
                    outcome.changed = true;
                }
            }
        }
        if outcome.changed {
            self.touch_transition(&transition.footprint, now)?;
        }
        Ok(())
    }

    pub(crate) fn apply_reparent_plan(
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

    pub(crate) fn apply_outline_insert(
        &self,
        plan: &OutlineInsertPlan,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<(), CoreError> {
        for seed in &plan.dependencies {
            match seed {
                EntitySeed::RegularPage { page_id, title } => {
                    self.ensure_page(page_id, builtin::PAGE_KIND_REGULAR, Some(title), None, now)?;
                }
                EntitySeed::JournalPage { page_id, date } => {
                    self.ensure_page(
                        page_id,
                        builtin::PAGE_KIND_JOURNAL,
                        None,
                        Some(date.clone()),
                        now,
                    )?;
                }
                EntitySeed::Tag { tag_id, name } => {
                    self.ensure_tag(tag_id, name, now)?;
                }
            }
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
                    Self::insert_inline_atoms(
                        &meta.ensure_mergeable_text(node::CONTENT)?,
                        0,
                        atoms,
                    )?;
                }
                let bag = meta.ensure_mergeable_map(node::PROPERTIES)?;
                for field in &item.properties {
                    Self::write_planned_property(&bag, field)?;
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

    pub(crate) fn apply_split_block(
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

    pub(crate) fn apply_merge_block(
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

    pub(crate) fn insert_inline_atoms(
        text: &LoroText,
        index: usize,
        atoms: &[InlineAtom],
    ) -> Result<(), CoreError> {
        let mut position = index;
        for atom in atoms {
            match atom {
                InlineAtom::Text(value) => {
                    if !value.is_empty() {
                        text.insert(position, value)?;
                        position += value.chars().count();
                    }
                }
                InlineAtom::PageReference(page_id) => {
                    text.insert(position, &inline::PAGE_REFERENCE_ATOM.to_string())?;
                    text.mark(
                        position..position + 1,
                        inline::PAGE_REFERENCE_MARK,
                        page_id.as_str(),
                    )?;
                    position += 1;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn write_planned_property(
        bag: &loro::LoroMap,
        field: &PropertyField,
    ) -> Result<(), CoreError> {
        field::ensure(bag, &field.key, field.value_type, field.cardinality)?;
        for value in &field.values {
            match value {
                PropertyValue::Document(document) => {
                    write_query_document_snapshot(bag, document)?;
                }
                PropertyValue::UnsupportedDocument(document) => {
                    return Err(PropertyError::UnsupportedDocument {
                        schema: document.schema.clone(),
                        version: document.version,
                    }
                    .into());
                }
                _ => match field.cardinality {
                    Cardinality::Single => field::set_single(bag, &field.key, value)?,
                    Cardinality::Set => field::add_member(bag, &field.key, value)?,
                },
            }
        }
        Ok(())
    }

    pub(crate) fn apply_text_range(&self, target: &TextTarget) -> Result<LoroText, CoreError> {
        let text = self.block_text(&target.owner, &target.block_id)?;
        if target.delete > 0 {
            text.delete(target.index, target.delete)?;
        }
        Ok(text)
    }

    pub(crate) fn touch_transition(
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
}

impl GraphCore {
    pub(crate) fn insert_outline_items<T>(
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

    pub(crate) fn touch_page(&self, page_id: &PageId, now: &str) -> Result<(), CoreError> {
        field::set_single(
            &self.page_properties(page_id)?,
            &key(builtin::UPDATED_AT),
            &PropertyValue::String(now.to_owned()),
        )
    }

    pub(crate) fn touch_block(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        now: &str,
    ) -> Result<(), CoreError> {
        field::set_single(
            &self.block_bag(owner, block_id)?,
            &key(builtin::UPDATED_AT),
            &PropertyValue::String(now.to_owned()),
        )
    }

    pub(crate) fn touch_tag(&self, tag_id: &TagId, now: &str) -> Result<(), CoreError> {
        field::set_single(
            &self.tag_bag(tag_id, node::PROPERTIES)?,
            &key(builtin::UPDATED_AT),
            &PropertyValue::String(now.to_owned()),
        )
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

    pub(crate) fn ensure_page(
        &self,
        page_id: &PageId,
        kind: &str,
        title: Option<&str>,
        date: Option<domain::LocalDate>,
        now: &str,
    ) -> Result<Option<PageId>, CoreError> {
        if entity::contains(&self.doc, page_id.as_str()) {
            return Ok(None);
        }
        let page = self
            .doc
            .get_map(root::ENTITIES)
            .ensure_mergeable_map(page_id.as_str())?;
        page.insert(record::KIND, record::KIND_PAGE)?;
        page.ensure_mergeable_map(record::DEFAULTS)?;
        let root = page.ensure_mergeable_map(record::ROOT)?;
        initialize_node(&root, "")?;
        let properties = root.ensure_mergeable_map(node::PROPERTIES)?;
        let outline = page.ensure_mergeable_tree(record::OUTLINE)?;
        outline.enable_fractional_index(0);
        page.insert(record::NAME, title.unwrap_or_default())?;
        field::set_single(
            &properties,
            &key(builtin::PAGE_KIND),
            &PropertyValue::String(kind.to_owned()),
        )?;
        if let Some(date) = date {
            field::set_single(
                &properties,
                &key(builtin::JOURNAL_DATE),
                &PropertyValue::Date(date),
            )?;
        }
        initialize_lifecycle(&properties, now)?;
        Ok(Some(page_id.clone()))
    }

    pub(crate) fn ensure_tag(
        &self,
        tag_id: &TagId,
        name: &str,
        now: &str,
    ) -> Result<Option<TagId>, CoreError> {
        let id = PageId::new(tag_id.as_str()).expect("valid entity ID");
        if entity::contains(&self.doc, tag_id.as_str()) {
            return Ok(None);
        }
        self.ensure_page(&id, builtin::PAGE_KIND_REGULAR, Some(name), None, now)?;
        self.page_record(&id)?.set_kind(EntityKind::Tag)?;
        Ok(Some(tag_id.clone()))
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

    pub(crate) fn outline(&self, owner: &OutlineOwner) -> Result<LoroTree, CoreError> {
        self.view().outline(owner)
    }

    pub(crate) fn page_properties(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        Ok(self
            .page_root(page_id)?
            .ensure_mergeable_map(node::PROPERTIES)?)
    }

    pub(crate) fn page_root(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        self.page_record(page_id)?.require_node()
    }

    pub(crate) fn tag_bag(&self, tag_id: &TagId, name: &str) -> Result<LoroMap, CoreError> {
        let record = self.tag_record(tag_id)?;
        let container = if name == node::PROPERTIES {
            record.require_node()?
        } else {
            record.map().clone()
        };
        Ok(container.ensure_mergeable_map(name)?)
    }

    pub(crate) fn block_bag(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroMap, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline
            .get_meta(require_block_in(&outline, block_id)?)?
            .ensure_mergeable_map(node::PROPERTIES)?)
    }

    pub(crate) fn block_text(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroText, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline
            .get_meta(require_block_in(&outline, block_id)?)?
            .ensure_mergeable_text(node::CONTENT)?)
    }

    pub(crate) fn entity_tags(&self, entity: &EntityId) -> Result<LoroMap, CoreError> {
        match entity {
            EntityId::Page { id } => {
                Ok(self.page_root(id)?.ensure_mergeable_map(node::TAG_REFS)?)
            }
            EntityId::Block { owner, id } => {
                let outline = self.outline(owner)?;
                Ok(outline
                    .get_meta(require_block_in(&outline, id)?)?
                    .ensure_mergeable_map(node::TAG_REFS)?)
            }
        }
    }

    pub(crate) fn property_owner_bag(&self, owner: &PropertyOwner) -> Result<LoroMap, CoreError> {
        match owner {
            PropertyOwner::Page { id } => self.page_properties(id),
            PropertyOwner::Block { owner, id } => self.block_bag(owner, id),
            PropertyOwner::Tag { tag_id } => self.tag_bag(tag_id, node::PROPERTIES),
            PropertyOwner::TagDefault { tag_id } => self.tag_bag(tag_id, record::DEFAULTS),
        }
    }

    pub(crate) fn require_query_document_for_owner(
        &self,
        owner: &QueryOwner,
    ) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { default_query_id } => self
                .view()
                .require_default_query(default_query_id)
                .and_then(|entry| {
                    child_map(&entry, settings::ENTRY_DOCUMENT).ok_or_else(|| {
                        CoreError::InvalidHierarchy("default query document is missing".to_owned())
                    })
                }),
            _ => {
                let property = property_owner_from_query_owner(owner)
                    .expect("non-graph query owner has a property owner");
                field::require_document(
                    &self.property_owner_bag(&property)?,
                    &key(QUERY_PROPERTY_KEY),
                )
            }
        }
    }

    pub(crate) fn ensure_query_document_for_owner(
        &self,
        owner: &QueryOwner,
    ) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { .. } => self.require_query_document_for_owner(owner),
            _ => {
                let property = property_owner_from_query_owner(owner)
                    .expect("non-graph query owner has a property owner");
                ensure_query_document(&self.property_owner_bag(&property)?)
            }
        }
    }
}

pub(crate) struct OutlineInsertion<'a, T> {
    pub(crate) owner: &'a OutlineOwner,
    pub(crate) parent: Option<&'a BlockId>,
    pub(crate) index: usize,
    pub(crate) replace: Option<&'a BlockId>,
    pub(crate) items: &'a [T],
}

pub(crate) fn initialize_node(node: &LoroMap, content: &str) -> Result<(), CoreError> {
    let text = node.ensure_mergeable_text(node::CONTENT)?;
    if text.len_unicode() == 0 && !content.is_empty() {
        text.insert(0, content)?;
    }
    let _ = node.ensure_mergeable_map(node::PROPERTIES)?;
    let _ = node.ensure_mergeable_map(node::TAG_REFS)?;
    Ok(())
}

pub(crate) fn initialize_created_node(
    node: &LoroMap,
    content: &str,
    now: &str,
) -> Result<(), CoreError> {
    initialize_node(node, content)?;
    initialize_lifecycle(&node.ensure_mergeable_map(node::PROPERTIES)?, now)
}

pub(crate) fn initialize_lifecycle(properties: &LoroMap, now: &str) -> Result<(), CoreError> {
    let value = PropertyValue::String(now.to_owned());
    field::set_single(properties, &key(builtin::CREATED_AT), &value)?;
    field::set_single(properties, &key(builtin::UPDATED_AT), &value)
}

pub(crate) fn write_query_document_snapshot(
    bag: &LoroMap,
    snapshot: &PropertyDocument,
) -> Result<(), CoreError> {
    let query_key = key(QUERY_PROPERTY_KEY);
    field::ensure(bag, &query_key, PropertyType::Document, Cardinality::Single)?;
    query_doc::write_document(&field::require_document(bag, &query_key)?, snapshot)
}

pub(crate) fn ensure_query_document(map: &LoroMap) -> Result<LoroMap, CoreError> {
    let query_key = key(QUERY_PROPERTY_KEY);
    let created = !field::contains(map, &query_key);
    field::ensure(map, &query_key, PropertyType::Document, Cardinality::Single)?;
    let document = field::require_document(map, &query_key)?;
    if created {
        query_doc::write_document(&document, &PropertyDocument::default_query(String::new()))?;
    } else {
        let decoded = decode_query_document(&document).map_err(CoreError::InvalidHierarchy)?;
        decoded.validate()?;
    }
    Ok(document)
}
