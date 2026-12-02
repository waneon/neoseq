//! Entities: creating pages and tags, and their kind, name, and deletion.

use super::*;
use crate::schema::{
    entity,
    keys::{record, root},
};
use domain::{EntityKind, LocalDate};

impl GraphCore {
    pub(super) fn apply_entity(
        &self,
        operation: &PrimitiveOp,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<bool, CoreError> {
        match operation {
            PrimitiveOp::EnsureEntity { seed } => self.ensure_seed(seed, now, outcome),
            PrimitiveOp::AssignKind { id, kind } => {
                let record = self.page_record(id)?;
                if record.kind() == *kind {
                    return Ok(false);
                }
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
                Ok(true)
            }
            PrimitiveOp::AssignName { target, name } => {
                let record = match target {
                    LifecycleEntity::Page(id) => self.page_record(id)?,
                    LifecycleEntity::Tag(id) => self.tag_record(id)?,
                };
                record.set_name(name)?;
                Ok(true)
            }
            PrimitiveOp::AssignDeleted { target, deleted } => {
                let properties = match target {
                    LifecycleEntity::Page(page_id) => self.page_properties(page_id)?,
                    LifecycleEntity::Tag(tag_id) => self.tag_bag(tag_id, node::PROPERTIES)?,
                };
                if *deleted {
                    field::set_single(&properties, &key(builtin::DELETED_AT), &timestamp(now))?;
                } else {
                    field::remove(&properties, &key(builtin::DELETED_AT))?;
                }
                Ok(true)
            }
            _ => unreachable!("not an entity operation"),
        }
    }

    /// Creates the seeded entity unless it exists, and records what was
    /// created in `outcome`.
    pub(super) fn ensure_seed(
        &self,
        seed: &EntitySeed,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<bool, CoreError> {
        match seed {
            EntitySeed::RegularPage { page_id, title } => {
                outcome.created_page =
                    self.ensure_page(page_id, builtin::PAGE_KIND_REGULAR, Some(title), None, now)?;
                Ok(outcome.created_page.is_some())
            }
            EntitySeed::JournalPage { page_id, date } => {
                outcome.created_page = self.ensure_page(
                    page_id,
                    builtin::PAGE_KIND_JOURNAL,
                    None,
                    Some(date.clone()),
                    now,
                )?;
                Ok(outcome.created_page.is_some())
            }
            EntitySeed::Tag { tag_id, name } => {
                outcome.created_tag = self.ensure_tag(tag_id, name, now)?;
                Ok(outcome.created_tag.is_some())
            }
        }
    }

    pub(crate) fn ensure_page(
        &self,
        page_id: &PageId,
        kind: &str,
        title: Option<&str>,
        date: Option<LocalDate>,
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
}

/// Gives a node its content text and empty property and tag maps.
fn initialize_node(node: &LoroMap, content: &str) -> Result<(), CoreError> {
    let text = node.ensure_mergeable_text(node::CONTENT)?;
    if text.len_unicode() == 0 && !content.is_empty() {
        text.insert(0, content)?;
    }
    let _ = node.ensure_mergeable_map(node::PROPERTIES)?;
    let _ = node.ensure_mergeable_map(node::TAG_REFS)?;
    Ok(())
}

/// Initializes a node created now, with its lifecycle timestamps.
pub(super) fn initialize_created_node(
    node: &LoroMap,
    content: &str,
    now: &str,
) -> Result<(), CoreError> {
    initialize_node(node, content)?;
    initialize_lifecycle(&node.ensure_mergeable_map(node::PROPERTIES)?, now)
}

pub(crate) fn initialize_lifecycle(properties: &LoroMap, now: &str) -> Result<(), CoreError> {
    let value = timestamp(now);
    field::set_single(properties, &key(builtin::CREATED_AT), &value)?;
    field::set_single(properties, &key(builtin::UPDATED_AT), &value)
}
