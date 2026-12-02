//! The built-in property registry: every key the core knows, with its shape,
//! placements, copy policy, and order. The checked-in contract the client
//! reads, `contracts/property-registry.json`, must match this table.

use super::{
    DocumentSpec, MissingRank, MomentSpec, PropertyCopyPolicy, PropertyOrdering, PropertyPlacement,
    PropertyShape, PropertySpec, PropertyTarget, PropertyValueSpec, QUERY_DOCUMENT_SCHEMA,
    QUERY_DOCUMENT_VERSION, QUERY_PROPERTY_KEY, StringSpec,
};
use crate::PropertyKey;

pub const REGISTRY_VERSION: u32 = 10;

/// A query is authored on the three things that can *ask* one: a page, a block,
/// and a tag — whose query is the tag's own view of the graph it names.
const USER_PAGE_BLOCK_TAG: &[PropertyPlacement] = &[
    PropertyPlacement::user(PropertyTarget::Page),
    PropertyPlacement::user(PropertyTarget::Block),
    PropertyPlacement::user(PropertyTarget::TagMetadata),
];
const USER_PAGE_BLOCK_DEFAULT: &[PropertyPlacement] = &[
    PropertyPlacement::user(PropertyTarget::Page),
    PropertyPlacement::user(PropertyTarget::Block),
    PropertyPlacement::user(PropertyTarget::TagDefault),
];
/// What a tag *is* rather than what it copies: how it is filed, and how it looks
/// wherever it appears. None of these is ever materialized onto a block.
const USER_TAG: &[PropertyPlacement] = &[PropertyPlacement::user(PropertyTarget::TagMetadata)];
/// The two things a reader navigates to, and therefore the two a reader stars.
const USER_PAGE_TAG: &[PropertyPlacement] = &[
    PropertyPlacement::user(PropertyTarget::Page),
    PropertyPlacement::user(PropertyTarget::TagMetadata),
];
const CORE_PAGE: &[PropertyPlacement] = &[PropertyPlacement::core(PropertyTarget::Page)];
const CORE_PAGE_TAG: &[PropertyPlacement] = &[
    PropertyPlacement::core(PropertyTarget::Page),
    PropertyPlacement::core(PropertyTarget::TagMetadata),
];
const CORE_PAGE_BLOCK_TAG: &[PropertyPlacement] = &[
    PropertyPlacement::core(PropertyTarget::Page),
    PropertyPlacement::core(PropertyTarget::Block),
    PropertyPlacement::core(PropertyTarget::TagMetadata),
];
const PAGE_KINDS: &[&str] = &["regular", "journal"];
/// The eight named hue steps the accent itself offers. A tag names one of them,
/// never a colour: lightness and chroma stay the mode's, so every tag a reader
/// can paint lands on the measured row of the contrast table in both modes.
const TAG_COLORS: &[&str] = &[
    "red", "orange", "green", "teal", "blue", "iris", "violet", "rose",
];
const TASK_STATUSES: &[&str] = &["backlog", "todo", "doing", "done", "cancelled"];
const TASK_PRIORITIES: &[&str] = &["low", "medium", "high"];

pub const REGISTRY: &[(&str, PropertySpec)] = &[
    (
        QUERY_PROPERTY_KEY,
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::Document(DocumentSpec {
                schema: QUERY_DOCUMENT_SCHEMA,
                version: QUERY_DOCUMENT_VERSION,
            })),
            ordering: None,
            moment: None,
            placements: USER_PAGE_BLOCK_TAG,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        // What a reader keeps to hand. It sits on the page or the tag rather than
        // in a list of its own, so nothing has to be kept in step when one is
        // deleted, and it travels with the graph rather than with the browser
        // that starred it.
        "builtin.favorite",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::Checkbox),
            ordering: None,
            moment: None,
            placements: USER_PAGE_TAG,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        // Where it sits in that list. One number, exactly as a tag's own order
        // is: favourites sort by it and a move lands on the midpoint between
        // its new neighbours, so an ordinary move writes only what moved. It
        // lives beside the flag rather than in a list, for the same reason the
        // flag does — nothing to keep in step when one is deleted.
        "builtin.favorite-order",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::Number),
            ordering: None,
            moment: None,
            placements: USER_PAGE_TAG,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.tag-group",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: USER_TAG,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.tag-order",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::Number),
            ordering: None,
            moment: None,
            placements: USER_TAG,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.tag-color",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Suggested(
                TAG_COLORS,
            ))),
            ordering: None,
            moment: None,
            placements: USER_TAG,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.tag-icon",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: USER_TAG,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.task-status",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Suggested(
                TASK_STATUSES,
            ))),
            ordering: Some(PropertyOrdering::ChoiceOrder {
                missing: MissingRank::Last,
            }),
            moment: None,
            placements: USER_PAGE_BLOCK_DEFAULT,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.task-scheduled",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::Date),
            ordering: None,
            moment: Some(MomentSpec {
                time: "builtin.task-scheduled-time",
                status: "builtin.task-status",
            }),
            placements: USER_PAGE_BLOCK_DEFAULT,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.task-scheduled-time",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: USER_PAGE_BLOCK_DEFAULT,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.task-deadline",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::Date),
            ordering: None,
            moment: Some(MomentSpec {
                time: "builtin.task-deadline-time",
                status: "builtin.task-status",
            }),
            placements: USER_PAGE_BLOCK_DEFAULT,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.task-deadline-time",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: USER_PAGE_BLOCK_DEFAULT,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.task-repeat",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: USER_PAGE_BLOCK_DEFAULT,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.task-priority",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Suggested(
                TASK_PRIORITIES,
            ))),
            ordering: Some(PropertyOrdering::ChoiceOrder {
                missing: MissingRank::Lowest,
            }),
            moment: None,
            placements: USER_PAGE_BLOCK_DEFAULT,
            copy: PropertyCopyPolicy::Portable,
        },
    ),
    (
        "builtin.page-kind",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::OneOf(PAGE_KINDS))),
            ordering: None,
            moment: None,
            placements: CORE_PAGE,
            copy: PropertyCopyPolicy::Omit,
        },
    ),
    (
        "builtin.journal-date",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::Date),
            ordering: None,
            moment: None,
            placements: CORE_PAGE,
            copy: PropertyCopyPolicy::Omit,
        },
    ),
    (
        "builtin.created-at",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: CORE_PAGE_BLOCK_TAG,
            copy: PropertyCopyPolicy::Regenerate,
        },
    ),
    (
        "builtin.updated-at",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: CORE_PAGE_BLOCK_TAG,
            copy: PropertyCopyPolicy::Regenerate,
        },
    ),
    (
        "builtin.deleted-at",
        PropertySpec {
            shape: PropertyShape::Single(PropertyValueSpec::String(StringSpec::Any)),
            ordering: None,
            moment: None,
            placements: CORE_PAGE_TAG,
            copy: PropertyCopyPolicy::Omit,
        },
    ),
];

pub fn definition(key: &PropertyKey) -> Option<&'static PropertySpec> {
    REGISTRY
        .iter()
        .find(|(name, _)| *name == key.as_str())
        .map(|(_, spec)| spec)
}

pub fn registry_fixture() -> serde_json::Value {
    let properties: serde_json::Map<_, _> = REGISTRY
        .iter()
        .map(|(key, spec)| {
            let placements: serde_json::Map<_, _> = spec
                .placements
                .iter()
                .map(|placement| {
                    (
                        target_name(placement.target),
                        serde_json::json!(placement.access),
                    )
                })
                .collect();
            ((*key).to_owned(), {
                let mut entry = serde_json::json!({
                    "shape": spec.shape,
                    "placements": placements,
                    "copy": spec.copy,
                });
                if let Some(ordering) = spec.ordering {
                    entry["ordering"] = serde_json::json!(ordering);
                }
                if let Some(moment) = spec.moment {
                    entry["moment"] = serde_json::json!(moment);
                }
                entry
            })
        })
        .collect();
    serde_json::json!({"schema": REGISTRY_VERSION, "properties": properties})
}

/// A target's wire name, as its own serialization spells it.
fn target_name(target: PropertyTarget) -> String {
    match serde_json::to_value(target) {
        Ok(serde_json::Value::String(name)) => name,
        _ => unreachable!("a property target serializes as a string"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_matches_the_checked_in_contract() {
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../../../../contracts/property-registry.json"))
                .unwrap();
        assert_eq!(registry_fixture(), expected);
    }
}
