//! Outline structure commands: insert, split, merge, move, indent, delete, paste.

use super::*;
use crate::{
    core::CoreError,
    policy::{self, NameIndex},
    schema::{
        entity::{self, EntityRecord},
        keys::inline,
    },
};
use domain::{
    BlockId, BlockSnapshot, Cardinality, Command, EntityKind, GraphId, OUTLINE_FRAGMENT_KIND,
    OUTLINE_FRAGMENT_VERSION, OutlineFragment, OutlineFragmentItem, OutlineFragmentPage,
    OutlineItem, OutlineOwner, PageId, PropertyCopyPolicy, PropertyTarget, PropertyType,
    PropertyValue, QUERY_PROPERTY_KEY, SplitPlacement, TagId, property_copy_policy,
    validate_property_field, validate_property_write,
};
use loro::cursor::PosType;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

impl ReadView<'_> {
    pub(crate) fn lower_structure(
        &self,
        command: &Command,
    ) -> Result<NormalizedTransition, CoreError> {
        let transition = match command {
            Command::InsertBlock {
                owner,
                parent,
                index,
                markdown,
            } => NormalizedTransition::structural(self.lower_insert_block(
                owner,
                parent.as_ref(),
                *index,
                markdown,
            )?),
            Command::SplitBlock {
                owner,
                block_id,
                index,
                placement,
            } => NormalizedTransition::structural(
                self.lower_split_block(owner, block_id, *index, *placement)?,
            ),
            Command::MergeBlockBackward {
                owner,
                block_id,
                target,
            } => NormalizedTransition::structural(PrimitiveOp::MergeBlockBackward {
                owner: owner.clone(),
                plan: Box::new(self.plan_merge_block_backward(owner, block_id, target.as_ref())?),
            }),
            Command::MoveBlocks {
                block_ids,
                owner,
                parent,
                after,
            } => NormalizedTransition::structural(PrimitiveOp::MoveBlocks {
                owner: owner.clone(),
                requested: block_ids.clone(),
                plan: Box::new(self.plan_move_blocks(
                    owner,
                    block_ids,
                    parent.as_ref(),
                    after.as_ref(),
                )?),
            }),
            Command::IndentBlocks { owner, block_ids } => {
                NormalizedTransition::structural(PrimitiveOp::IndentBlocks {
                    owner: owner.clone(),
                    plan: Box::new(self.plan_indent_blocks(owner, block_ids)?),
                })
            }
            Command::OutdentBlocks { owner, block_ids } => {
                NormalizedTransition::structural(PrimitiveOp::OutdentBlocks {
                    owner: owner.clone(),
                    plan: Box::new(self.plan_outdent_blocks(owner, block_ids)?),
                })
            }
            Command::DeleteBlocks { owner, block_ids } => {
                NormalizedTransition::structural(PrimitiveOp::DeleteBlocks {
                    owner: owner.clone(),
                    plan: Box::new(self.plan_delete_blocks(owner, block_ids)?),
                })
            }
            Command::InsertOutline {
                owner,
                parent,
                index,
                replace,
                items,
            } => NormalizedTransition::structural(self.lower_insert_outline(
                owner,
                parent.as_ref(),
                *index,
                replace.as_ref(),
                items,
            )?),
            Command::PasteOutline {
                owner,
                parent,
                index,
                replace,
                fragment,
            } => NormalizedTransition::structural(self.lower_paste_outline(
                owner,
                parent.as_ref(),
                *index,
                replace.as_ref(),
                fragment,
            )?),
            _ => unreachable!("not a structure command"),
        };
        Ok(transition)
    }

    pub(crate) fn lower_insert_block(
        &self,
        owner: &OutlineOwner,
        parent: Option<&BlockId>,
        index: usize,
        markdown: &str,
    ) -> Result<PrimitiveOp, CoreError> {
        self.require_outline_owner(owner, Liveness::Live)?;
        policy::check_text(markdown, policy::MAX_BLOCK_TEXT_BYTES)?;
        if let Some(parent) = parent {
            self.require_block(owner, parent)?;
        }
        Ok(PrimitiveOp::InsertOutline {
            plan: Box::new(OutlineInsertPlan {
                owner: owner.clone(),
                parent: parent.cloned(),
                index,
                replace: None,
                items: vec![PlannedOutlineItem {
                    depth: 0,
                    content: PlannedBlockContent::Markdown(markdown.to_owned()),
                    properties: Vec::new(),
                    tags: Vec::new(),
                }],
                dependencies: Vec::new(),
            }),
        })
    }

    pub(crate) fn lower_insert_outline(
        &self,
        owner: &OutlineOwner,
        parent: Option<&BlockId>,
        index: usize,
        replace: Option<&BlockId>,
        items: &[OutlineItem],
    ) -> Result<PrimitiveOp, CoreError> {
        self.require_outline_owner(owner, Liveness::Live)?;
        if replace.is_none()
            && let Some(parent) = parent
        {
            self.require_block(owner, parent)?;
        }
        super::validate_outline_items(items, "insert")?;
        if let Some(block_id) = replace {
            self.require_block(owner, block_id)?;
            if !self.block_text(owner, block_id)?.to_string().is_empty() {
                return Err(CoreError::InvalidHierarchy(
                    "outline replacement block is not empty".into(),
                ));
            }
        }
        Ok(PrimitiveOp::InsertOutline {
            plan: Box::new(OutlineInsertPlan {
                owner: owner.clone(),
                parent: parent.cloned(),
                index,
                replace: replace.cloned(),
                items: items
                    .iter()
                    .map(|item| PlannedOutlineItem {
                        depth: item.depth,
                        content: PlannedBlockContent::Markdown(item.markdown.clone()),
                        properties: Vec::new(),
                        tags: Vec::new(),
                    })
                    .collect(),
                dependencies: Vec::new(),
            }),
        })
    }

    pub(crate) fn lower_paste_outline(
        &self,
        owner: &OutlineOwner,
        parent: Option<&BlockId>,
        index: usize,
        replace: Option<&BlockId>,
        fragment: &OutlineFragment,
    ) -> Result<PrimitiveOp, CoreError> {
        self.require_outline_owner(owner, Liveness::Live)?;
        if replace.is_none()
            && let Some(parent) = parent
        {
            self.require_block(owner, parent)?;
        }
        self.validate_outline_fragment(fragment)?;
        if let Some(block_id) = replace {
            self.require_block(owner, block_id)?;
            if !self.block_is_plain_empty(owner, block_id)? {
                return Err(CoreError::InvalidHierarchy(
                    "outline replacement block contains content or metadata".into(),
                ));
            }
        }

        let resolution = self.resolve_outline_fragment(fragment)?;
        let mut dependencies = Vec::with_capacity(
            resolution
                .new_pages
                .len()
                .saturating_add(resolution.new_tags.len()),
        );
        dependencies.extend(resolution.new_pages.iter().map(|(page_id, reference)| {
            reference.journal_date.as_ref().map_or_else(
                || EntitySeed::RegularPage {
                    page_id: page_id.clone(),
                    title: reference.title.clone(),
                },
                |date| EntitySeed::JournalPage {
                    page_id: page_id.clone(),
                    date: date.clone(),
                },
            )
        }));
        dependencies.extend(
            resolution
                .new_tags
                .iter()
                .map(|(tag_id, name)| EntitySeed::Tag {
                    tag_id: tag_id.clone(),
                    name: name.clone(),
                }),
        );
        let items = fragment
            .items
            .iter()
            .map(|item| self.resolve_fragment_item(item, &resolution))
            .collect::<Result<_, _>>()?;

        Ok(PrimitiveOp::InsertOutline {
            plan: Box::new(OutlineInsertPlan {
                owner: owner.clone(),
                parent: parent.cloned(),
                index,
                replace: replace.cloned(),
                items,
                dependencies,
            }),
        })
    }

    pub(crate) fn resolve_fragment_item(
        &self,
        item: &OutlineFragmentItem,
        resolution: &FragmentResolution,
    ) -> Result<PlannedOutlineItem, CoreError> {
        let content = if item.page_references.is_empty() {
            PlannedBlockContent::Markdown(item.markdown.clone())
        } else {
            let points = item.markdown.chars().collect::<Vec<_>>();
            let mut atoms = Vec::new();
            let mut cursor = 0usize;
            for reference in &item.page_references {
                let prefix = points[cursor..reference.start].iter().collect::<String>();
                if !prefix.is_empty() {
                    atoms.push(InlineAtom::Text(prefix));
                }
                let page_id = resolution
                    .pages
                    .get(&reference.page_id)
                    .cloned()
                    .ok_or_else(|| {
                        CoreError::InvalidHierarchy(format!(
                            "outline fragment page reference is missing: {}",
                            reference.page_id
                        ))
                    })?;
                atoms.push(InlineAtom::PageReference(page_id));
                cursor = reference.end;
            }
            let suffix = points[cursor..].iter().collect::<String>();
            if !suffix.is_empty() {
                atoms.push(InlineAtom::Text(suffix));
            }
            let stored_bytes = atoms
                .iter()
                .map(|atom| match atom {
                    InlineAtom::Text(value) => value.len(),
                    InlineAtom::PageReference(_) => inline::PAGE_REFERENCE_ATOM.len_utf8(),
                })
                .sum::<usize>();
            if stored_bytes > policy::MAX_BLOCK_TEXT_BYTES {
                return Err(CoreError::TextTooLong);
            }
            PlannedBlockContent::Inline(atoms)
        };
        let properties = item
            .properties
            .iter()
            .cloned()
            .map(|mut field| {
                for value in &mut field.values {
                    if let PropertyValue::Page(source) = value
                        && let Some(target) = resolution.pages.get(source)
                    {
                        *source = target.clone();
                    }
                }
                field
            })
            .collect();
        let tags = item
            .tags
            .iter()
            .map(|source_tag| {
                resolution.tags.get(source_tag).cloned().ok_or_else(|| {
                    CoreError::InvalidHierarchy(format!(
                        "outline fragment tag reference is missing: {source_tag}"
                    ))
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(PlannedOutlineItem {
            depth: item.depth,
            content,
            properties,
            tags,
        })
    }

    pub(crate) fn lower_split_block(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        index: usize,
        placement: SplitPlacement,
    ) -> Result<PrimitiveOp, CoreError> {
        self.require_outline_owner(owner, Liveness::Live)?;
        self.require_block(owner, block_id)?;
        let text = self.block_text(owner, block_id)?;
        let length = text.len_unicode();
        if index > length {
            return Err(CoreError::InvalidHierarchy(
                "block split is out of bounds".into(),
            ));
        }
        if (index == 0) != (placement == SplitPlacement::Before) {
            return Err(CoreError::InvalidHierarchy(
                "a leading split must create a block before the target".into(),
            ));
        }

        let before = self.outline_state(owner)?;
        let destination = match placement {
            SplitPlacement::FirstChild => BlockPosition {
                parent: Some(block_id.clone()),
                index: 0,
            },
            SplitPlacement::Before | SplitPlacement::After => {
                let parent = before
                    .parents
                    .get(block_id)
                    .cloned()
                    .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
                let siblings = before.children.get(&parent).ok_or_else(|| {
                    CoreError::InvalidHierarchy("block parent has no child list".into())
                })?;
                let position = siblings
                    .iter()
                    .position(|candidate| candidate == block_id)
                    .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
                BlockPosition {
                    parent,
                    index: position + usize::from(placement == SplitPlacement::After),
                }
            }
        };
        let tail = if index == 0 {
            Vec::new()
        } else {
            text.slice_delta(index, length, PosType::Unicode)?
        };
        Ok(PrimitiveOp::SplitBlock {
            plan: Box::new(SplitPlan {
                owner: owner.clone(),
                target: block_id.clone(),
                destination,
                index,
                truncate: if index > 0 { length - index } else { 0 },
                tail,
            }),
        })
    }
}

impl ReadView<'_> {
    pub(crate) fn validate_outline_fragment(
        &self,
        fragment: &OutlineFragment,
    ) -> Result<(), CoreError> {
        if fragment.kind != OUTLINE_FRAGMENT_KIND || fragment.version != OUTLINE_FRAGMENT_VERSION {
            return Err(CoreError::InvalidHierarchy(
                "unsupported outline fragment".to_owned(),
            ));
        }
        validate_outline_items(&fragment.items, "paste")?;
        if fragment.tags.len() > policy::MAX_STRUCTURAL_TARGETS
            || fragment.pages.len() > policy::MAX_STRUCTURAL_TARGETS
        {
            return Err(CoreError::InvalidHierarchy(
                "outline paste exceeds the reference limit".to_owned(),
            ));
        }
        if serde_json::to_vec(fragment)?.len() > policy::MAX_OUTLINE_FRAGMENT_BYTES {
            return Err(CoreError::InvalidHierarchy(
                "outline fragment exceeds the payload limit".to_owned(),
            ));
        }

        let mut tag_ids = BTreeSet::new();
        for tag in &fragment.tags {
            if !tag_ids.insert(tag.id.clone()) {
                return Err(CoreError::InvalidHierarchy(
                    "outline fragment contains a duplicate tag reference".to_owned(),
                ));
            }
            policy::check_text(&tag.name, policy::MAX_ENTITY_NAME_BYTES)?;
            policy::require_name(&tag.name, "tag")?;
        }
        let mut page_ids = BTreeSet::new();
        for page in &fragment.pages {
            if !page_ids.insert(page.id.clone()) {
                return Err(CoreError::InvalidHierarchy(
                    "outline fragment contains a duplicate page reference".to_owned(),
                ));
            }
            if page.journal_date.is_none() {
                policy::check_text(&page.title, policy::MAX_ENTITY_NAME_BYTES)?;
                policy::require_name(&page.title, "page")?;
            }
        }

        let same_graph = fragment.source_graph_id == *self.graph_id;
        let mut total_fields = 0usize;
        let mut referenced_tags = BTreeSet::new();
        let mut referenced_pages = BTreeSet::new();
        for item in &fragment.items {
            validate_fragment_page_references(item)?;
            for reference in &item.page_references {
                if !page_ids.contains(&reference.page_id) {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "outline fragment page reference is missing: {}",
                        reference.page_id
                    )));
                }
                referenced_pages.insert(reference.page_id.clone());
            }
            total_fields = total_fields.saturating_add(item.properties.len());
            if total_fields > policy::MAX_STRUCTURAL_TARGETS {
                return Err(CoreError::InvalidHierarchy(
                    "outline paste exceeds the property limit".to_owned(),
                ));
            }
            let mut property_keys = BTreeSet::new();
            for field in &item.properties {
                if !property_keys.insert(&field.key) {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "outline fragment contains a duplicate property: {}",
                        field.key
                    )));
                }
                if property_copy_policy(&field.key) != PropertyCopyPolicy::Portable {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "property is not portable: {}",
                        field.key
                    )));
                }
                validate_property_write(&field.key, PropertyTarget::Block)?;
                validate_property_field(field)?;
                if field.value_type == PropertyType::Document
                    && (field.key.as_str() != QUERY_PROPERTY_KEY
                        || field.cardinality != Cardinality::Single
                        || !matches!(field.values.as_slice(), [PropertyValue::Document(_)]))
                {
                    return Err(CoreError::InvalidHierarchy(
                        "outline fragment contains an unsupported document property".to_owned(),
                    ));
                }
                if let [PropertyValue::Document(document)] = field.values.as_slice() {
                    // A plan's source must derive before the document is written.
                    normalized_query_document(document)?;
                }
                for value in &field.values {
                    if let PropertyValue::Page(page_id) = value {
                        referenced_pages.insert(page_id.clone());
                        let resolves_directly =
                            same_graph && self.require_live_document(page_id).is_ok();
                        if !resolves_directly && !page_ids.contains(page_id) {
                            return Err(CoreError::InvalidHierarchy(format!(
                                "outline fragment page reference is missing: {page_id}"
                            )));
                        }
                    }
                }
            }
            let mut item_tags = BTreeSet::new();
            for tag_id in &item.tags {
                if !item_tags.insert(tag_id) || !tag_ids.contains(tag_id) {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "outline fragment tag reference is missing or duplicated: {tag_id}"
                    )));
                }
                referenced_tags.insert(tag_id.clone());
            }
        }
        if tag_ids.iter().any(|id| !referenced_tags.contains(id))
            || page_ids.iter().any(|id| !referenced_pages.contains(id))
        {
            return Err(CoreError::InvalidHierarchy(
                "outline fragment contains an unused reference descriptor".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn resolve_outline_fragment(
        &self,
        fragment: &OutlineFragment,
    ) -> Result<FragmentResolution, CoreError> {
        let same_graph = fragment.source_graph_id == *self.graph_id;
        let mut tags = BTreeMap::new();
        let mut new_tags = Vec::new();
        let mut names = NameIndex::build(self.doc);
        let mut reserved_tag_ids = entity::records(self.doc)
            .iter()
            .map(EntityRecord::tag_id)
            .collect::<BTreeSet<_>>();
        for reference in &fragment.tags {
            let target = if same_graph && self.require_live_tag(&reference.id).is_ok() {
                reference.id.clone()
            } else if let Some(existing) = names.resolve(&reference.name, Some(EntityKind::Tag)) {
                TagId::new(existing.as_str()).expect("valid entity ID")
            } else {
                let id = fresh_fragment_tag_id(
                    self.graph_id,
                    &fragment.source_graph_id,
                    &reference.id,
                    &reserved_tag_ids,
                )?;
                ensure_tag_name_available(self.doc, &id, &reference.name)?;
                reserved_tag_ids.insert(id.clone());
                names.reserve(
                    PageId::new(id.as_str()).expect("valid entity ID"),
                    EntityKind::Tag,
                    &reference.name,
                );
                new_tags.push((id.clone(), reference.name.clone()));
                id
            };
            tags.insert(reference.id.clone(), target);
        }

        let mut pages = BTreeMap::new();
        let mut new_pages = Vec::new();
        let mut reserved_page_ids = entity::records(self.doc)
            .iter()
            .map(EntityRecord::page_id)
            .collect::<BTreeSet<_>>();
        for (id, _) in &new_tags {
            reserved_page_ids.insert(PageId::new(id.as_str()).expect("valid entity ID"));
        }
        for reference in &fragment.pages {
            let target = if same_graph && self.require_live_document(&reference.id).is_ok() {
                reference.id.clone()
            } else if let Some(date) = &reference.journal_date {
                let id = self.journal_page_id(date);
                if self.require_page(&id).is_err() {
                    new_pages.push((id.clone(), reference.clone()));
                    reserved_page_ids.insert(id.clone());
                }
                id
            } else if let Some(existing) = names.resolve(&reference.title, None) {
                existing.clone()
            } else {
                let id = fresh_fragment_page_id(
                    self.graph_id,
                    &fragment.source_graph_id,
                    &reference.id,
                    &reserved_page_ids,
                )?;
                reserved_page_ids.insert(id.clone());
                names.reserve(id.clone(), EntityKind::Page, &reference.title);
                new_pages.push((id.clone(), reference.clone()));
                id
            };
            pages.insert(reference.id.clone(), target);
        }

        Ok(FragmentResolution {
            tags,
            pages,
            new_tags,
            new_pages,
        })
    }

    pub(crate) fn block_is_plain_empty(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<bool, CoreError> {
        let outline = crate::project::outline_snapshot(*self, owner)?;
        let block = find_snapshot_block(&outline.blocks, block_id)
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        Ok(block.markdown.is_empty()
            && block.tags.is_empty()
            && block.children.is_empty()
            && block
                .properties
                .iter()
                .all(|field| property_copy_policy(&field.key) != PropertyCopyPolicy::Portable))
    }
}

#[derive(Debug)]
pub(crate) struct FragmentResolution {
    pub(crate) tags: BTreeMap<TagId, TagId>,
    pub(crate) pages: BTreeMap<PageId, PageId>,
    pub(crate) new_tags: Vec<(TagId, String)>,
    pub(crate) new_pages: Vec<(PageId, OutlineFragmentPage)>,
}

pub(crate) fn validate_outline_items<T: InsertableOutlineItem>(
    items: &[T],
    operation: &str,
) -> Result<(), CoreError> {
    if items.is_empty() {
        return Err(CoreError::InvalidHierarchy(format!(
            "outline {operation} requires at least one item"
        )));
    }
    if items.len() > policy::MAX_STRUCTURAL_TARGETS {
        return Err(CoreError::InvalidHierarchy(format!(
            "outline {operation} exceeds the block target limit"
        )));
    }
    if items[0].depth() != 0 {
        return Err(CoreError::InvalidHierarchy(format!(
            "outline {operation} must start at depth zero"
        )));
    }

    let mut previous_depth = 0usize;
    let mut total_text = 0usize;
    for item in items {
        if item.depth() > previous_depth.saturating_add(1) {
            return Err(CoreError::InvalidHierarchy(format!(
                "outline {operation} skips a depth"
            )));
        }
        policy::check_text(item.markdown(), policy::MAX_BLOCK_TEXT_BYTES)?;
        total_text = total_text.saturating_add(item.markdown().len());
        if total_text > policy::MAX_BLOCK_TEXT_BYTES {
            return Err(CoreError::InvalidHierarchy(format!(
                "outline {operation} exceeds the text limit"
            )));
        }
        previous_depth = item.depth();
    }
    Ok(())
}

pub(crate) fn find_snapshot_block<'a>(
    blocks: &'a [BlockSnapshot],
    block_id: &BlockId,
) -> Option<&'a BlockSnapshot> {
    for block in blocks {
        if &block.id == block_id {
            return Some(block);
        }
        if let Some(found) = find_snapshot_block(&block.children, block_id) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn fresh_fragment_tag_id(
    target_graph: &GraphId,
    source_graph: &GraphId,
    source_id: &TagId,
    occupied: &BTreeSet<TagId>,
) -> Result<TagId, CoreError> {
    let base = fragment_entity_id("t-copy", target_graph, source_graph, source_id.as_str());
    for suffix in 0..=policy::MAX_STRUCTURAL_TARGETS {
        let value = if suffix == 0 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        let id =
            TagId::new(value).map_err(|error| CoreError::InvalidHierarchy(error.to_string()))?;
        if !occupied.contains(&id) {
            return Ok(id);
        }
    }
    Err(CoreError::InvalidHierarchy(
        "cannot allocate a copied tag id".to_owned(),
    ))
}

pub(crate) fn fresh_fragment_page_id(
    target_graph: &GraphId,
    source_graph: &GraphId,
    source_id: &PageId,
    occupied: &BTreeSet<PageId>,
) -> Result<PageId, CoreError> {
    let base = fragment_entity_id("p-copy", target_graph, source_graph, source_id.as_str());
    for suffix in 0..=policy::MAX_STRUCTURAL_TARGETS {
        let value = if suffix == 0 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        let id =
            PageId::new(value).map_err(|error| CoreError::InvalidHierarchy(error.to_string()))?;
        if !occupied.contains(&id) {
            return Ok(id);
        }
    }
    Err(CoreError::InvalidHierarchy(
        "cannot allocate a copied page id".to_owned(),
    ))
}

pub(crate) fn fragment_entity_id(
    prefix: &str,
    target_graph: &GraphId,
    source_graph: &GraphId,
    source_id: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(b"neoseq-outline-fragment-v1\0");
    digest.update(target_graph.as_str().as_bytes());
    digest.update(b"\0");
    digest.update(source_graph.as_str().as_bytes());
    digest.update(b"\0");
    digest.update(source_id.as_bytes());
    format!("{prefix}-{}", hex::encode(&digest.finalize()[..12]))
}

pub(crate) fn validate_fragment_page_references(
    item: &OutlineFragmentItem,
) -> Result<(), CoreError> {
    let length = item.markdown.chars().count();
    let mut previous_end = 0usize;
    let mut collapsed = 0usize;
    for reference in &item.page_references {
        if reference.start < previous_end
            || reference.start >= reference.end
            || reference.end > length
            || reference.index != reference.start.saturating_sub(collapsed)
        {
            return Err(CoreError::InvalidHierarchy(
                "outline fragment contains an invalid inline page reference".to_owned(),
            ));
        }
        collapsed += reference.end - reference.start - 1;
        previous_end = reference.end;
    }
    Ok(())
}
