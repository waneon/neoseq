//! Page and tag lifecycle commands: kinds, names, deletion.

use super::*;
use crate::{
    SemanticEvent,
    core::CoreError,
    policy::{self, NameIndex},
    schema::entity,
};
use domain::{Command, PageId, TagId};
use loro::LoroDoc;

impl ReadView<'_> {
    pub(crate) fn lower_entity(
        &self,
        command: &Command,
    ) -> Result<NormalizedTransition, CoreError> {
        let transition = match command {
            Command::SetEntityKind { id, kind } => {
                let record = self.require_live_document(id)?;
                if record
                    .properties()
                    .is_some_and(|properties| policy::has_journal_kind(&properties))
                {
                    return Err(CoreError::InvalidHierarchy(
                        "journals cannot change document kind".into(),
                    ));
                }
                let name = record
                    .name()
                    .ok_or_else(|| CoreError::PageNotFound(id.clone()))?;
                ensure_page_name_available(self.doc, id, &name)?;
                NormalizedTransition::new(
                    SemanticEvent::EntityKindChanged,
                    vec![PrimitiveOp::AssignKind {
                        id: id.clone(),
                        kind: *kind,
                    }],
                    HistoryShape::Graph,
                )
            }
            Command::EnsurePage { page_id, title } => {
                policy::check_new_name(title, "page")?;
                if !entity::contains(self.doc, page_id.as_str()) {
                    ensure_page_name_available(self.doc, page_id, title)?;
                }
                NormalizedTransition::ensure(EntitySeed::RegularPage {
                    page_id: page_id.clone(),
                    title: title.clone(),
                })
            }
            Command::EnsureJournal { date } => {
                NormalizedTransition::ensure(EntitySeed::JournalPage {
                    page_id: self.journal_page_id(date),
                    date: date.clone(),
                })
            }
            Command::RenamePage { page_id, title } => {
                policy::check_new_name(title, "page")?;
                self.require_page(page_id)?;
                ensure_page_name_available(self.doc, page_id, title)?;
                NormalizedTransition::new(
                    SemanticEvent::PageRenamed,
                    vec![PrimitiveOp::AssignName {
                        target: LifecycleEntity::Page(page_id.clone()),
                        name: title.clone(),
                    }],
                    HistoryShape::PageChanged {
                        page_id: page_id.clone(),
                        reveal_on_undo: true,
                        reveal_on_redo: true,
                    },
                )
            }
            Command::DeletePage { page_id } => {
                self.require_page(page_id)?;
                NormalizedTransition::new(
                    SemanticEvent::PageDeleted,
                    vec![PrimitiveOp::AssignDeleted {
                        target: LifecycleEntity::Page(page_id.clone()),
                        deleted: true,
                    }],
                    HistoryShape::PageChanged {
                        page_id: page_id.clone(),
                        reveal_on_undo: true,
                        reveal_on_redo: false,
                    },
                )
            }
            Command::RestorePage { page_id } => {
                let title = self
                    .require_page(page_id)?
                    .name()
                    .ok_or_else(|| CoreError::PageNotFound(page_id.clone()))?;
                policy::require_name(&title, "page")?;
                ensure_page_name_available(self.doc, page_id, &title)?;
                NormalizedTransition::new(
                    SemanticEvent::PageRestored,
                    vec![PrimitiveOp::AssignDeleted {
                        target: LifecycleEntity::Page(page_id.clone()),
                        deleted: false,
                    }],
                    HistoryShape::PageChanged {
                        page_id: page_id.clone(),
                        reveal_on_undo: false,
                        reveal_on_redo: true,
                    },
                )
            }
            Command::EnsureTag { tag_id, name } => {
                policy::check_new_name(name, "tag")?;
                if !entity::contains(self.doc, tag_id.as_str()) {
                    ensure_tag_name_available(self.doc, tag_id, name)?;
                }
                NormalizedTransition::ensure(EntitySeed::Tag {
                    tag_id: tag_id.clone(),
                    name: name.clone(),
                })
            }
            Command::RenameTag { tag_id, name } => {
                policy::check_new_name(name, "tag")?;
                self.require_tag(tag_id)?;
                ensure_tag_name_available(self.doc, tag_id, name)?;
                NormalizedTransition::new(
                    SemanticEvent::TagRenamed,
                    vec![PrimitiveOp::AssignName {
                        target: LifecycleEntity::Tag(tag_id.clone()),
                        name: name.clone(),
                    }],
                    HistoryShape::Graph,
                )
            }
            Command::DeleteTag { tag_id } => {
                self.require_live_tag(tag_id)?;
                let mut operations = vec![PrimitiveOp::AssignDeleted {
                    target: LifecycleEntity::Tag(tag_id.clone()),
                    deleted: true,
                }];
                operations.extend(self.tagged_nodes(tag_id)?.into_iter().map(|target| {
                    PrimitiveOp::RemoveTagReference {
                        target,
                        tag_id: tag_id.clone(),
                    }
                }));
                NormalizedTransition::new(
                    SemanticEvent::TagDeleted,
                    operations,
                    HistoryShape::Graph,
                )
            }
            Command::RestoreTag { tag_id } => {
                let tag = self.require_tag(tag_id)?;
                let name = tag
                    .name()
                    .ok_or_else(|| CoreError::TagNotFound(tag_id.clone()))?;
                policy::require_name(&name, "tag")?;
                ensure_tag_name_available(self.doc, tag_id, &name)?;
                NormalizedTransition::new(
                    SemanticEvent::TagRestored,
                    vec![PrimitiveOp::AssignDeleted {
                        target: LifecycleEntity::Tag(tag_id.clone()),
                        deleted: false,
                    }],
                    HistoryShape::Graph,
                )
            }
            _ => unreachable!("not a entity command"),
        };
        Ok(transition)
    }
}

pub(crate) fn ensure_page_name_available(
    doc: &LoroDoc,
    page_id: &PageId,
    name: &str,
) -> Result<(), CoreError> {
    if let Some(existing) = NameIndex::build(doc).holder_other_than(page_id.as_str(), name) {
        return Err(CoreError::PageNameConflict {
            name: name.to_owned(),
            existing: existing.clone(),
        });
    }
    Ok(())
}

pub(crate) fn ensure_tag_name_available(
    doc: &LoroDoc,
    tag_id: &TagId,
    name: &str,
) -> Result<(), CoreError> {
    if let Some(existing) = NameIndex::build(doc).holder_other_than(tag_id.as_str(), name) {
        return Err(CoreError::TagNameConflict {
            name: name.to_owned(),
            existing: TagId::new(existing.as_str()).expect("valid entity ID"),
        });
    }
    Ok(())
}
