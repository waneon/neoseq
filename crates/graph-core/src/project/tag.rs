//! Tag summaries and snapshots.

use super::*;
use crate::{
    core::CoreError,
    policy::{self},
    schema::{
        entity::{self, EntityRecord},
        keys::record,
    },
};
use domain::{
    EntityKind, OutlineOwner, PropertyOwner, PropertyTarget, TagId, TagSnapshot, TagSummary,
    validate_property_field, validate_property_target, validate_property_write,
};
use loro::LoroDoc;
use std::collections::BTreeMap;

pub(crate) fn tag_summaries(doc: &LoroDoc, quarantined: &mut Vec<String>) -> Vec<TagSummary> {
    let mut snapshots = BTreeMap::new();
    for record in entity::records_of(doc, EntityKind::Tag) {
        if let Some(snapshot) = tag_summary(&record, quarantined) {
            snapshots.insert(record.tag_id(), snapshot);
        }
    }
    snapshots.into_values().collect()
}

pub(crate) fn tag_snapshots(
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Result<Vec<TagSnapshot>, CoreError> {
    let mut snapshots = Vec::new();
    for summary in tag_summaries(doc, quarantined) {
        let tag = entity::get(doc, summary.id.as_str())
            .ok_or_else(|| CoreError::TagNotFound(summary.id.clone()))?;
        let mut blocks = Vec::new();
        let outline = tag.require_outline()?;
        let owner = OutlineOwner::Tag {
            id: summary.id.clone(),
        };
        for root in outline.roots() {
            blocks.push(block_snapshot(&outline, root, &owner, doc, quarantined)?);
        }
        snapshots.push(TagSnapshot {
            id: summary.id,
            name: summary.name,
            properties: summary.properties,
            defaults: summary.defaults,
            blocks,
        });
    }
    Ok(snapshots)
}

pub(crate) fn tag_snapshot_by_id(
    doc: &LoroDoc,
    tag_id: &TagId,
    quarantined: &mut Vec<String>,
) -> Result<Option<TagSnapshot>, CoreError> {
    let Some(tag) = entity::get(doc, tag_id.as_str()) else {
        return Ok(None);
    };
    let Some(summary) = tag_summary(&tag, quarantined) else {
        return Ok(None);
    };
    let mut blocks = Vec::new();
    let outline = tag.require_outline()?;
    let owner = OutlineOwner::Tag { id: tag_id.clone() };
    for root in outline.roots() {
        blocks.push(block_snapshot(&outline, root, &owner, doc, quarantined)?);
    }
    Ok(Some(TagSnapshot {
        id: summary.id,
        name: summary.name,
        properties: summary.properties,
        defaults: summary.defaults,
        blocks,
    }))
}

pub(crate) fn project_tag_summary(
    tag: &EntityRecord,
    diagnostics: &mut ProjectionDiagnostics,
) -> Option<TagSummary> {
    if tag.kind() != EntityKind::Tag {
        return None;
    }
    let tag_id = &tag.tag_id();
    let Some(name) = tag.name() else {
        diagnostics
            .quarantined
            .push(format!("tag:{tag_id}:missing-name"));
        return None;
    };
    let property_owner = PropertyOwner::Tag {
        tag_id: tag_id.clone(),
    };
    let (mut properties, mut issues) =
        project_node_bag(tag.node().as_ref(), Some(&property_owner), diagnostics);
    diagnostics.quarantined.append(&mut issues);
    if tag.properties().is_some_and(|bag| policy::is_deleted(&bag)) {
        return None;
    }
    properties
        .retain(|entry| validate_property_target(&entry.key, PropertyTarget::TagMetadata).is_ok());
    let default_owner = PropertyOwner::TagDefault {
        tag_id: tag_id.clone(),
    };
    let (mut defaults, mut issues) = project_bag_child(
        tag.map(),
        record::DEFAULTS,
        Some(&default_owner),
        diagnostics,
    );
    diagnostics.quarantined.append(&mut issues);
    defaults.retain(|field| {
        validate_property_write(&field.key, PropertyTarget::TagDefault).is_ok()
            && validate_property_field(field).is_ok()
    });
    Some(TagSummary {
        id: tag_id.clone(),
        name,
        properties,
        defaults,
    })
}

pub(crate) fn tag_summary(tag: &EntityRecord, quarantined: &mut Vec<String>) -> Option<TagSummary> {
    let mut diagnostics = ProjectionDiagnostics::default();
    let summary = project_tag_summary(tag, &mut diagnostics);
    quarantined.append(&mut diagnostics.quarantined);
    summary
}

/// Whether a tag reference names a live entity. Projection asks per
/// reference, so its cost follows the outline rather than the graph.
pub(crate) fn tag_is_live(doc: &LoroDoc, tag_id: &TagId) -> bool {
    entity::get(doc, tag_id.as_str())
        .and_then(|record| record.properties())
        .is_some_and(|properties| !policy::is_deleted(&properties))
}
