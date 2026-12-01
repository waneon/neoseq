//! Validation for the canonical causal document.
//!
//! This module deliberately depends on Loro and the domain envelope only. It
//! validates persisted container shapes without constructing a graph
//! projection, compiling a query, or applying editor policy.

use crate::core::CoreError;
use crate::policy;
use crate::schema::{
    entity::{EntityRecord, KindRegister, Layout, RecordIssue},
    field::{self, Payload},
    keys::{builtin, inline, meta, node, record, root},
    query_doc::{self as stored_query, QueryDocIssue},
    raw::{map_i64, map_string},
};
use domain::{Cardinality, EntityKind, GraphId, PageId, PropertyType, TagId};
use loro::{
    Container, Index, LoroDoc, LoroMap, LoroText, LoroTree, LoroValue, TextDelta, TreeExternalDiff,
    TreeID, ValueOrContainer,
    event::{ContainerDiff, Diff, DiffEvent},
};
use std::collections::BTreeSet;

/// Validates only the merge-closed storage contract shared by interactive and
/// server replicas. Query execution and visible projection belong to
/// `GraphCore`, not to this causal boundary.
pub(crate) fn validate_causal_document(doc: &LoroDoc, graph_id: &GraphId) -> Result<(), CoreError> {
    validate_metadata(doc, graph_id)?;
    let homes = Homes::new(doc);
    for (home, records) in root::HOMES.into_iter().zip(&homes.0) {
        for raw_id in records.keys() {
            homes.require_single(&raw_id)?;
            validate_document(home, &raw_id, records, &homes, true)?;
        }
    }
    validate_graph_settings(doc)
}

/// The containers an imported update changed, as validation units. A change
/// that does not fit a unit asks for the whole document to be validated.
#[derive(Debug, Default)]
pub(crate) struct CausalChanges {
    full: bool,
    metadata: bool,
    settings: bool,
    /// Documents whose record-level fields changed: names, properties, kinds.
    headers: BTreeSet<(&'static str, String)>,
    /// Documents to validate completely: new, or with a replaced outline.
    documents: BTreeSet<(&'static str, String)>,
    /// Blocks created or edited, by document.
    blocks: BTreeSet<(&'static str, String, TreeID)>,
}

impl CausalChanges {
    /// (whole document, headers, documents, blocks) — for tests.
    #[cfg(test)]
    pub(crate) fn scope(&self) -> (bool, usize, usize, usize) {
        (
            self.full,
            self.headers.len(),
            self.documents.len(),
            self.blocks.len(),
        )
    }

    pub(crate) fn record(&mut self, event: &DiffEvent<'_>) {
        for change in &event.events {
            if !self.full && !self.classify(change) {
                self.full = true;
            }
        }
    }

    /// Returns false for a change no unit covers.
    fn classify(&mut self, change: &ContainerDiff<'_>) -> bool {
        if change.is_unknown {
            return false;
        }
        let key = |index: usize| match change.path.get(index) {
            Some((_, Index::Key(key))) => Some(key.to_string()),
            _ => None,
        };
        let Some(root) = key(0) else {
            return false;
        };
        match root.as_str() {
            root::META => self.metadata = true,
            root::GRAPH_SETTINGS => self.settings = true,
            _ => {
                let Some(home) = root::HOMES.into_iter().find(|home| *home == root) else {
                    return false;
                };
                let Some(id) = key(1) else {
                    // The home map itself: documents added, replaced, or removed.
                    let Diff::Map(delta) = &change.diff else {
                        return false;
                    };
                    for (id, value) in &delta.updated {
                        if value.is_none() {
                            return false;
                        }
                        self.documents.insert((home, id.to_string()));
                    }
                    return true;
                };
                match (key(2).as_deref(), change.path.get(3)) {
                    (None, _) => {
                        self.documents.insert((home, id));
                    }
                    (Some(record::OUTLINE), None) => {
                        // The tree itself: blocks created, moved, or deleted.
                        let Diff::Tree(diff) = &change.diff else {
                            return false;
                        };
                        for item in &diff.diff {
                            if matches!(item.action, TreeExternalDiff::Create { .. }) {
                                self.blocks.insert((home, id.clone(), item.target));
                            }
                        }
                    }
                    (Some(record::OUTLINE), Some((_, Index::Node(node)))) => {
                        self.blocks.insert((home, id, *node));
                    }
                    (Some(record::OUTLINE), Some(_)) => return false,
                    (Some(_), _) => {
                        self.headers.insert((home, id));
                    }
                }
            }
        }
        true
    }
}

/// Validates what an update changed, given a document that was valid before it.
/// Equivalent to [`validate_causal_document`] for every change it can classify.
pub(crate) fn validate_causal_changes(
    doc: &LoroDoc,
    graph_id: &GraphId,
    changes: &CausalChanges,
) -> Result<(), CoreError> {
    if changes.full {
        return validate_causal_document(doc, graph_id);
    }
    if changes.metadata {
        validate_metadata(doc, graph_id)?;
    }
    if changes.settings {
        validate_graph_settings(doc)?;
    }
    if changes.headers.is_empty() && changes.documents.is_empty() && changes.blocks.is_empty() {
        return Ok(());
    }
    // The room was valid before, so only a document this update added can
    // share its ID with another home or have broken a reference.
    let homes = Homes::new(doc);
    for (home, raw_id) in &changes.documents {
        homes.require_single(raw_id)?;
        validate_document(home, raw_id, &doc.get_map(*home), &homes, true)?;
    }
    for (home, raw_id) in &changes.headers {
        if changes.documents.contains(&(*home, raw_id.clone())) {
            continue;
        }
        validate_document(home, raw_id, &doc.get_map(*home), &homes, false)?;
    }
    for (home, raw_id, node) in &changes.blocks {
        if changes.documents.contains(&(*home, raw_id.clone())) {
            continue;
        }
        let record = require_record(raw_id, &doc.get_map(*home))?;
        let outline = required_child_tree(
            record.map(),
            record::OUTLINE,
            &format!("{home} {raw_id} outline"),
        )?;
        validate_outline_node(&outline, *node, &homes, &owner_label(&record))?;
    }
    Ok(())
}

/// The storage homes, answering document lookups in place.
struct Homes([LoroMap; 3]);

impl Homes {
    fn new(doc: &LoroDoc) -> Self {
        Self(root::HOMES.map(|home| doc.get_map(home)))
    }

    fn contains(&self, id: &PageId) -> bool {
        self.0
            .iter()
            .any(|records| records.get(id.as_str()).is_some())
    }

    /// A document ID lives in exactly one storage home.
    fn require_single(&self, raw_id: &str) -> Result<(), CoreError> {
        let homes = self
            .0
            .iter()
            .filter(|records| records.get(raw_id).is_some())
            .count();
        if homes > 1 {
            return Err(invalid(
                "document ID appears in multiple storage homes".into(),
            ));
        }
        Ok(())
    }
}

/// One document record; `with_outline` also validates every block.
fn validate_document(
    home: &'static str,
    raw_id: &str,
    records: &LoroMap,
    homes: &Homes,
    with_outline: bool,
) -> Result<(), CoreError> {
    let record = require_record(raw_id, records)?;
    validate_entity_fields(&record)?;
    // Only the schema-7 tag home holds the legacy layout, and it holds nothing
    // else; every later home writes the page layout.
    let expected = if home == root::LEGACY_TAGS {
        Layout::LegacyTag
    } else {
        Layout::Page
    };
    if record.layout() != expected {
        return Err(invalid(format!(
            "document {raw_id} layout does not match its storage home"
        )));
    }
    let outline = match expected {
        Layout::Page => validate_page_header(&record)?,
        Layout::LegacyTag => validate_tag_header(&record)?,
    };
    if with_outline {
        let owner = owner_label(&record);
        for node in outline.nodes() {
            validate_outline_node(&outline, node, homes, &owner)?;
        }
    }
    Ok(())
}

fn require_record(raw_id: &str, records: &LoroMap) -> Result<EntityRecord, CoreError> {
    let value = records
        .get(raw_id)
        .ok_or_else(|| invalid(format!("document {raw_id} is missing or not a map")))?;
    EntityRecord::decode(raw_id, value).map_err(|issue| match issue {
        RecordIssue::InvalidId => invalid(format!("document id is invalid: {raw_id}")),
        RecordIssue::NotMap => invalid(format!("document {raw_id} is missing or not a map")),
    })
}

fn owner_label(record: &EntityRecord) -> String {
    match record.layout() {
        Layout::Page => format!("page:{}", record.id()),
        Layout::LegacyTag => format!("tag:{}", record.id()),
    }
}

/// The kind register and defaults any home may carry after a conversion.
fn validate_entity_fields(record: &EntityRecord) -> Result<(), CoreError> {
    if record.kind_register() == KindRegister::Invalid {
        return Err(invalid("invalid document kind or defaults".into()));
    }
    if let Some(value) = record.map().get(record::DEFAULTS) {
        required_map(Some(value), "document defaults")
            .and_then(|bag| validate_property_bag(&bag, "document defaults"))
            .map_err(|_| invalid("invalid document kind or defaults".into()))?;
    }
    Ok(())
}

fn validate_metadata(doc: &LoroDoc, graph_id: &GraphId) -> Result<(), CoreError> {
    let meta = doc.get_map(root::META);
    match map_string(&meta, meta::GRAPH_ID) {
        Some(value) if value == graph_id.as_str() => {}
        _ => return Err(CoreError::SnapshotGraphMismatch),
    }
    let stored = map_i64(&meta, meta::SCHEMA_VERSION).unwrap_or(0);
    let schema = u32::try_from(stored).map_err(|_| CoreError::UnsupportedSchema(stored))?;
    if !domain::supports_document_schema(schema) {
        return Err(CoreError::UnsupportedSchema(stored));
    }
    Ok(())
}

/// A page record without its blocks; returns its outline.
fn validate_page_header(record: &EntityRecord) -> Result<LoroTree, CoreError> {
    let page_id = record.id();
    let page = record.map();
    let root = required_child_map(page, record::ROOT, &format!("page {page_id} root"))?;
    let text = required_child_text(&root, node::CONTENT, &format!("page {page_id} title"))?;
    let register = match page.get(record::NAME) {
        None => None,
        Some(ValueOrContainer::Value(LoroValue::String(name))) => Some(name.to_string()),
        Some(_) => return Err(invalid(format!("page {page_id} name is invalid"))),
    };
    let properties = required_child_map(
        &root,
        node::PROPERTIES,
        &format!("page {page_id} properties"),
    )?;
    let tag_refs = required_child_map(
        &root,
        node::TAG_REFS,
        &format!("page {page_id} tag references"),
    )?;
    validate_tag_references(&tag_refs, &format!("page {page_id}"))?;
    validate_property_bag(&properties, &format!("page {page_id} properties"))?;
    validate_lifecycle(&properties, true, &format!("page {page_id}"))?;

    let kind = validate_single_string_property(
        &properties,
        builtin::PAGE_KIND,
        true,
        &format!("page {page_id}"),
    )?
    .expect("required property was validated");
    if kind != builtin::PAGE_KIND_REGULAR && kind != builtin::PAGE_KIND_JOURNAL {
        return Err(invalid(format!("page {page_id} kind is invalid")));
    }
    let require_name = policy::name_required(record.kind(), &properties);
    let entity = entity_label(record);
    if let Some(name) = &register {
        policy::check_stored_name(name, entity, require_name, true)?;
    }
    // Without a register the schema-8 text is the name; beside one it is an
    // emptied leftover that still may not hold an atom.
    policy::check_stored_name(
        &text.to_string(),
        entity,
        register.is_none() && require_name,
        false,
    )?;
    required_child_tree(page, record::OUTLINE, &format!("page {page_id} outline"))
}

/// A tag record without its blocks; returns its outline.
fn validate_tag_header(record: &EntityRecord) -> Result<LoroTree, CoreError> {
    let tag_id = record.id();
    let tag = record.map();
    let name = map_string(tag, record::NAME)
        .ok_or_else(|| invalid(format!("tag {tag_id} name is missing or invalid")))?;
    let properties =
        required_child_map(tag, node::PROPERTIES, &format!("tag {tag_id} properties"))?;
    let defaults = required_child_map(tag, record::DEFAULTS, &format!("tag {tag_id} defaults"))?;
    validate_property_bag(&properties, &format!("tag {tag_id} properties"))?;
    validate_property_bag(&defaults, &format!("tag {tag_id} defaults"))?;
    validate_lifecycle(&properties, true, &format!("tag {tag_id}"))?;
    // A conversion to a page adds the node's tag references in place.
    if let Some(value) = tag.get(node::TAG_REFS) {
        let tag_refs = required_map(Some(value), &format!("tag {tag_id} tag references"))?;
        validate_tag_references(&tag_refs, &format!("tag {tag_id}"))?;
    }
    policy::check_stored_name(
        &name,
        entity_label(record),
        policy::name_required(record.kind(), &properties),
        true,
    )?;
    required_child_tree(tag, record::OUTLINE, &format!("tag {tag_id} outline"))
}

fn validate_outline_node(
    outline: &LoroTree,
    node: TreeID,
    homes: &Homes,
    owner: &str,
) -> Result<(), CoreError> {
    let block_id = node.to_string();
    let meta = outline.get_meta(node)?;
    // Shallow snapshots can retain a deleted tree identity after its
    // metadata has been collected. A live node must always have metadata;
    // any attempted resurrection is validated again before admission.
    if meta.is_empty() && outline.is_node_deleted(&node)? {
        return Ok(());
    }
    let content = required_child_text(
        &meta,
        node::CONTENT,
        &format!("{owner}: block {block_id} content"),
    )?;
    let properties = required_child_map(
        &meta,
        node::PROPERTIES,
        &format!("{owner}: block {block_id} properties"),
    )?;
    let tag_refs = required_child_map(
        &meta,
        node::TAG_REFS,
        &format!("{owner}: block {block_id} tag references"),
    )?;
    validate_property_bag(
        &properties,
        &format!("{owner}: block {block_id} properties"),
    )?;
    validate_lifecycle(&properties, false, &format!("{owner}: block {block_id}"))?;
    validate_tag_references(&tag_refs, &format!("{owner}: block {block_id}"))?;
    validate_inline_page_references(&content, homes, owner)
}

fn validate_tag_references(tag_refs: &LoroMap, owner: &str) -> Result<(), CoreError> {
    for raw_id in tag_refs.keys() {
        TagId::new(raw_id.to_string())
            .map_err(|_| invalid(format!("{owner}: tag reference identity is invalid")))?;
        if !matches!(
            tag_refs.get(&raw_id),
            Some(ValueOrContainer::Value(LoroValue::Bool(true)))
        ) {
            return Err(invalid(format!("{owner}: tag reference value is invalid")));
        }
    }
    Ok(())
}

fn validate_inline_page_references(
    text: &LoroText,
    homes: &Homes,
    owner: &str,
) -> Result<(), CoreError> {
    for segment in text.to_delta() {
        let TextDelta::Insert { insert, attributes } = segment else {
            return Err(invalid(format!(
                "{owner}: block content contains a non-insert delta"
            )));
        };
        let reference = attributes
            .as_ref()
            .and_then(|attributes| attributes.get(inline::PAGE_REFERENCE_MARK));
        match reference {
            Some(LoroValue::String(raw)) => {
                let page_id = PageId::new(raw.as_ref()).map_err(|_| {
                    invalid(format!("{owner}: page reference has an invalid identity"))
                })?;
                if !homes.contains(&page_id)
                    || insert
                        .chars()
                        .any(|character| character != inline::PAGE_REFERENCE_ATOM)
                {
                    return Err(invalid(format!("{owner}: page reference atom is invalid")));
                }
            }
            Some(_) => {
                return Err(invalid(format!(
                    "{owner}: page reference identity is not a string"
                )));
            }
            None if insert.contains(inline::PAGE_REFERENCE_ATOM) => {
                return Err(invalid(format!("{owner}: unmarked page reference atom")));
            }
            None => {}
        }
    }
    Ok(())
}

fn validate_lifecycle(
    properties: &LoroMap,
    deletable: bool,
    owner: &str,
) -> Result<bool, CoreError> {
    validate_single_string_property(properties, builtin::CREATED_AT, true, owner)?;
    validate_single_string_property(properties, builtin::UPDATED_AT, true, owner)?;
    let deleted =
        validate_single_string_property(properties, builtin::DELETED_AT, false, owner)?.is_some();
    if deleted && !deletable {
        return Err(invalid(format!("{owner}: block lifecycle is invalid")));
    }
    Ok(deleted)
}

fn validate_single_string_property(
    properties: &LoroMap,
    raw_key: &str,
    required: bool,
    owner: &str,
) -> Result<Option<String>, CoreError> {
    let label = format!("{owner}: property {raw_key}");
    let stored = match field::decode_in(properties, raw_key) {
        None if required => return Err(invalid(format!("{label} is missing"))),
        None => return Ok(None),
        Some(stored) => stored.map_err(|issue| invalid(issue.describe(&label)))?,
    };
    if stored.shape.value_type != PropertyType::String
        || stored.shape.cardinality != Cardinality::Single
    {
        return Err(invalid(format!("{label} shape is invalid")));
    }
    stored
        .single_string()
        .map(|value| Some(value.to_owned()))
        .ok_or_else(|| invalid(format!("{label} value is missing")))
}

/// Every field of a bag, strictly: any issue the codec reports is an error.
fn validate_property_bag(properties: &LoroMap, owner: &str) -> Result<(), CoreError> {
    for raw_key in properties.keys() {
        let label = format!("{owner}: property {raw_key}");
        let value = properties
            .get(&raw_key)
            .ok_or_else(|| invalid(format!("{label} disappeared during validation")))?;
        let stored =
            field::decode(&raw_key, value).map_err(|issue| invalid(issue.describe(&label)))?;
        if let Payload::Document(document) = &stored.payload {
            validate_query_document(document, &label)?;
        }
    }
    Ok(())
}

/// The graph settings and every live default query, strictly.
fn validate_graph_settings(doc: &LoroDoc) -> Result<(), CoreError> {
    let queries = stored_query::decode_default_queries(doc).map_err(|issue| match issue {
        QueryDocIssue::Invalid(reason) => invalid(reason),
        issue => issue.into_error("graph settings"),
    })?;
    for query in queries {
        validate_query_document(
            &query.document,
            &format!("default query {} document", query.id),
        )?;
    }
    Ok(())
}

/// One stored query document, strictly: any issue the codec reports is an
/// error.
fn validate_query_document(document: &LoroMap, label: &str) -> Result<(), CoreError> {
    stored_query::decode(document)
        .map(|_| ())
        .map_err(|issue| issue.into_error(label))
}

fn entity_label(record: &EntityRecord) -> &'static str {
    match record.kind() {
        EntityKind::Page => "page",
        EntityKind::Tag => "tag",
    }
}

fn invalid(message: String) -> CoreError {
    CoreError::InvalidHierarchy(message)
}

fn required_child_map(parent: &LoroMap, key: &str, label: &str) -> Result<LoroMap, CoreError> {
    required_map(parent.get(key), label)
}

fn required_map(value: Option<ValueOrContainer>, label: &str) -> Result<LoroMap, CoreError> {
    match value {
        Some(ValueOrContainer::Container(Container::Map(map))) => Ok(map),
        _ => Err(invalid(format!("{label} is missing or not a map"))),
    }
}

fn required_child_tree(parent: &LoroMap, key: &str, label: &str) -> Result<LoroTree, CoreError> {
    match parent.get(key) {
        Some(ValueOrContainer::Container(Container::Tree(tree))) => Ok(tree),
        _ => Err(invalid(format!("{label} is missing or not a tree"))),
    }
}

fn required_child_text(parent: &LoroMap, key: &str, label: &str) -> Result<LoroText, CoreError> {
    match parent.get(key) {
        Some(ValueOrContainer::Container(Container::Text(text))) => Ok(text),
        _ => Err(invalid(format!("{label} is missing or not text"))),
    }
}
