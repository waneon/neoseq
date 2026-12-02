//! Property bags, through the field codec.

use super::*;
use crate::{
    command::query_owner_from_property_owner,
    schema::{
        field::{self, Payload},
        keys::node,
        query_doc,
        raw::child_map,
    },
};
use domain::{
    GraphConflict, PropertyBag, PropertyDocumentHeader, PropertyField, PropertyKey, PropertyOwner,
    PropertyValue, QUERY_DOCUMENT_SCHEMA, QUERY_DOCUMENT_VERSION,
    validate_projected_property_field,
};
use loro::LoroMap;
use std::collections::BTreeMap;

pub(crate) fn decode_bag(map: &LoroMap) -> (PropertyBag, Vec<String>) {
    let mut ignored_query_conflicts = Vec::new();
    decode_bag_with_owner(map, None, &mut ignored_query_conflicts)
}

pub(crate) fn project_bag_child(
    parent: &LoroMap,
    name: &str,
    owner: Option<&PropertyOwner>,
    diagnostics: &mut ProjectionDiagnostics,
) -> (PropertyBag, Vec<String>) {
    match child_map(parent, name) {
        Some(map) => decode_bag_with_owner(&map, owner, &mut diagnostics.query_conflicts),
        None => (
            PropertyBag::new(),
            vec![format!("property-bag:{name}:missing-or-invalid")],
        ),
    }
}

/// The properties bag of a node that may be missing.
pub(crate) fn project_node_bag(
    node: Option<&LoroMap>,
    owner: Option<&PropertyOwner>,
    diagnostics: &mut ProjectionDiagnostics,
) -> (PropertyBag, Vec<String>) {
    match node {
        Some(node) => project_bag_child(node, node::PROPERTIES, owner, diagnostics),
        None => (
            PropertyBag::new(),
            vec![format!(
                "property-bag:{}:missing-or-invalid",
                node::PROPERTIES
            )],
        ),
    }
}

pub(crate) fn decode_bag_with_owner(
    map: &LoroMap,
    owner: Option<&PropertyOwner>,
    query_conflicts: &mut Vec<GraphConflict>,
) -> (PropertyBag, Vec<String>) {
    let mut fields = BTreeMap::<PropertyKey, PropertyField>::new();
    let mut issues = Vec::new();
    map.for_each(|slot, value| {
        let stored = match field::decode(slot, value) {
            Ok(stored) => stored,
            Err(issue) => {
                issues.push(format!("property-slot:{slot}:{}", issue.code()));
                return;
            }
        };
        let key = stored.key.clone();
        let mut projected = PropertyField {
            key: key.clone(),
            value_type: stored.shape.value_type,
            cardinality: stored.shape.cardinality,
            values: stored.values(),
        };
        if let Payload::Document(document) = &stored.payload {
            match query_doc::header(document).ok().unzip() {
                (Some(schema), Some(version))
                    if schema != QUERY_DOCUMENT_SCHEMA || version != QUERY_DOCUMENT_VERSION =>
                {
                    projected.values =
                        vec![PropertyValue::UnsupportedDocument(PropertyDocumentHeader {
                            schema,
                            version,
                        })];
                }
                (Some(_), Some(_)) => {
                    let Ok(projection) = project_query_document(document) else {
                        issues.push(format!("property-slot:{slot}:invalid-document"));
                        fields.insert(key, projected);
                        return;
                    };
                    if let Some(owner) = owner.and_then(query_owner_from_property_owner) {
                        append_query_projection_conflicts(query_conflicts, owner, &projection);
                    }
                    projected.values = vec![PropertyValue::Document(projection.document)];
                }
                _ => {
                    issues.push(format!("property-slot:{slot}:invalid-document-header"));
                    fields.insert(key, projected);
                    return;
                }
            }
        }
        if validate_projected_property_field(&projected).is_err() {
            issues.push(format!("property-slot:{slot}:contract-violation"));
            return;
        }
        projected
            .values
            .sort_by_key(|value| serde_json::to_string(value).unwrap_or_default());
        fields.insert(key, projected);
    });
    issues.sort();
    let fields = PropertyBag::try_from_fields(fields.into_values())
        .expect("property fields decoded from distinct Loro map slots are valid and unique");
    (fields, issues)
}
