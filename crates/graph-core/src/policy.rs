//! Graph policy decided once: resource limits, entity names, liveness and
//! journals. Validation, projection and commands ask these questions here
//! instead of answering them from their own reading of the document.

use crate::{
    core::CoreError,
    schema::{
        entity::{self, EntityRecord},
        field::{self, Payload},
        keys::{builtin, inline},
    },
};
use domain::{EntityKind, GraphConflict, LocalDate, PageId, PropertyKey, PropertyValue};
use loro::{LoroDoc, LoroMap};
use std::collections::BTreeMap;

pub(crate) const MAX_ENTITY_NAME_BYTES: usize = 1024;
pub(crate) const MAX_BLOCK_TEXT_BYTES: usize = 1_048_576;
pub(crate) const MAX_OUTLINE_FRAGMENT_BYTES: usize = 4 * MAX_BLOCK_TEXT_BYTES;
pub(crate) const MAX_DEFAULT_QUERIES: usize = 8;
pub(crate) const MAX_DEFAULT_QUERY_TITLE: usize = 80;
pub(crate) const MAX_STRUCTURAL_TARGETS: usize = 10_000;
pub(crate) const MAX_PROPERTY_CHANGES: usize = 64;
pub(crate) const MAX_BATCH_COMMANDS: usize = 64;

/// The one canonical form names are compared in.
pub(crate) fn canonical_name(value: &str) -> String {
    value
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// User text a command writes: bounded, and free of the reserved atom that
/// only a page reference may hold.
pub(crate) fn check_text(value: &str, max: usize) -> Result<(), CoreError> {
    if value.len() > max {
        Err(CoreError::TextTooLong)
    } else if value.contains(inline::PAGE_REFERENCE_ATOM) {
        Err(CoreError::InvalidHierarchy(
            "text contains the reserved page-reference atom".to_owned(),
        ))
    } else {
        Ok(())
    }
}

/// A name must not canonicalize to nothing.
pub(crate) fn require_name(value: &str, entity: &'static str) -> Result<(), CoreError> {
    if canonical_name(value).is_empty() {
        Err(CoreError::EmptyName { entity })
    } else {
        Ok(())
    }
}

/// A name a command writes.
pub(crate) fn check_new_name(value: &str, entity: &'static str) -> Result<(), CoreError> {
    check_text(value, MAX_ENTITY_NAME_BYTES)?;
    require_name(value, entity)
}

/// A stored name. A schema-8 page title was collaborative text, so concurrent
/// valid edits may exceed the command limit; a name register is atomic and
/// cannot, so only a register is held to the byte limit.
pub(crate) fn check_stored_name(
    value: &str,
    entity: &'static str,
    required: bool,
    atomic: bool,
) -> Result<(), CoreError> {
    if value.contains(inline::PAGE_REFERENCE_ATOM) {
        return Err(CoreError::InvalidHierarchy(format!(
            "{entity} name contains the reserved page-reference atom"
        )));
    }
    if atomic && value.len() > MAX_ENTITY_NAME_BYTES {
        return Err(CoreError::TextTooLong);
    }
    if required {
        require_name(value, entity)?;
    }
    Ok(())
}

/// Whether a node's properties mark it deleted. Validation requires a
/// deletion field to carry its timestamp, so the field's presence decides.
pub(crate) fn is_deleted(properties: &LoroMap) -> bool {
    field::contains(
        properties,
        &PropertyKey::new(builtin::DELETED_AT).expect("static key"),
    )
}

/// The stored page kind, when its field decodes.
pub(crate) fn page_kind(properties: &LoroMap) -> Option<String> {
    field::decode_in(properties, builtin::PAGE_KIND)?
        .ok()?
        .single_string()
        .map(str::to_owned)
}

/// A journal is a page whose kind is journal. Its name is its date, so it
/// is exempt from the name requirement and from name uniqueness.
pub(crate) fn is_journal(kind: EntityKind, properties: &LoroMap) -> bool {
    kind == EntityKind::Page && has_journal_kind(properties)
}

/// The day a journal stands for, when its field decodes.
pub(crate) fn journal_date(properties: &LoroMap) -> Option<LocalDate> {
    match field::decode_in(properties, builtin::JOURNAL_DATE)?
        .ok()?
        .payload
    {
        Payload::Single(Some(PropertyValue::Date(date))) => Some(date),
        _ => None,
    }
}

/// Whether a page kind property says journal, whatever the record's kind.
pub(crate) fn has_journal_kind(properties: &LoroMap) -> bool {
    page_kind(properties).as_deref() == Some(builtin::PAGE_KIND_JOURNAL)
}

/// Whether a record must carry a non-empty name: every live entity except a
/// journal.
pub(crate) fn name_required(kind: EntityKind, properties: &LoroMap) -> bool {
    !is_deleted(properties) && !is_journal(kind, properties)
}

/// Whether a record takes part in the shared name space.
fn named(record: &EntityRecord) -> Option<String> {
    let properties = record.properties()?;
    name_required(record.kind(), &properties)
        .then(|| record.name())
        .flatten()
}

/// The live, named entities by canonical name: the one name space command
/// uniqueness and projected duplicate conflicts both read.
pub(crate) struct NameIndex {
    names: BTreeMap<String, Vec<(PageId, EntityKind)>>,
}

impl NameIndex {
    pub(crate) fn build(doc: &LoroDoc) -> Self {
        let mut names = BTreeMap::<String, Vec<(PageId, EntityKind)>>::new();
        for record in entity::records(doc) {
            if let Some(name) = named(&record) {
                names
                    .entry(canonical_name(&name))
                    .or_default()
                    .push((record.page_id(), record.kind()));
            }
        }
        for entries in names.values_mut() {
            entries.sort_by(|left, right| left.0.cmp(&right.0));
        }
        Self { names }
    }

    /// Another entity that holds this name, if any.
    pub(crate) fn holder_other_than(&self, id: &str, name: &str) -> Option<&PageId> {
        self.names
            .get(&canonical_name(name))?
            .iter()
            .map(|(holder, _)| holder)
            .find(|holder| holder.as_str() != id)
    }

    /// The entity a name resolves to, optionally of one kind. When concurrent
    /// writes left several holders, the greatest ID wins.
    pub(crate) fn resolve(&self, name: &str, kind: Option<EntityKind>) -> Option<&PageId> {
        self.names
            .get(&canonical_name(name))?
            .iter()
            .rev()
            .find(|(_, holder_kind)| kind.is_none_or(|kind| *holder_kind == kind))
            .map(|(holder, _)| holder)
    }

    /// Reserves a name for an entity a plan will create.
    pub(crate) fn reserve(&mut self, id: PageId, kind: EntityKind, name: &str) {
        let entries = self.names.entry(canonical_name(name)).or_default();
        entries.push((id, kind));
        entries.sort_by(|left, right| left.0.cmp(&right.0));
    }

    /// Names that concurrent writes left on more than one entity.
    pub(crate) fn duplicates(&self) -> Vec<GraphConflict> {
        self.names
            .iter()
            .filter(|(_, entries)| entries.len() > 1)
            .map(
                |(canonical_name, entries)| GraphConflict::DuplicateEntityName {
                    canonical_name: canonical_name.clone(),
                    entity_ids: entries.iter().map(|(id, _)| id.clone()).collect(),
                },
            )
            .collect()
    }
}

/// Every name the policy requires is present. Causal validation enforces the
/// same rule per record; this whole-graph form checks a document that local
/// history rewrote without a full validation.
pub(crate) fn check_live_names(doc: &LoroDoc) -> Result<(), CoreError> {
    for record in entity::records(doc) {
        let Some(properties) = record.properties() else {
            continue;
        };
        if name_required(record.kind(), &properties) {
            let entity = match record.kind() {
                EntityKind::Page => "page",
                EntityKind::Tag => "tag",
            };
            require_name(&record.name().unwrap_or_default(), entity)?;
        }
    }
    Ok(())
}
