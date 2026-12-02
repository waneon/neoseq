//! The vocabulary a registry entry is written in: what a property holds, where
//! it may live and who may write it, how it copies, and how it orders.

use super::{Cardinality, PropertyType};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyTarget {
    Page,
    Block,
    TagMetadata,
    TagDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyAccess {
    User,
    Core,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyCopyPolicy {
    Portable,
    Regenerate,
    Omit,
}

/// A property's semantic order. Display labels and picker placement are client
/// concerns; this contract says when the declared choices themselves are an
/// ordered domain, and where a subject without a value sorts in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PropertyOrdering {
    ChoiceOrder {
        #[serde(skip_serializing_if = "MissingRank::is_last")]
        missing: MissingRank,
    },
}

/// Where a subject without a value sorts in an ordered domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingRank {
    /// Outside the domain: after every value in either direction.
    Last,
    /// Inside the domain, below its lowest value: no priority is weaker than low.
    Lowest,
}

impl MissingRank {
    pub fn is_last(&self) -> bool {
        matches!(self, Self::Last)
    }
}

/// A date that is one half of a moment: its time of day lives under `time`, and
/// the task status under `status` decides whether it still has urgency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MomentSpec {
    pub time: &'static str,
    pub status: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PropertyPlacement {
    pub target: PropertyTarget,
    pub access: PropertyAccess,
}

impl PropertyPlacement {
    pub(super) const fn user(target: PropertyTarget) -> Self {
        Self {
            target,
            access: PropertyAccess::User,
        }
    }

    pub(super) const fn core(target: PropertyTarget) -> Self {
        Self {
            target,
            access: PropertyAccess::Core,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StringSpec {
    Any,
    Suggested(&'static [&'static str]),
    OneOf(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyValueSpec {
    Number,
    String(StringSpec),
    Page,
    Checkbox,
    Date,
    Document(DocumentSpec),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DocumentSpec {
    pub schema: &'static str,
    pub version: u32,
}

impl PropertyValueSpec {
    pub const fn property_type(self) -> PropertyType {
        match self {
            Self::Number => PropertyType::Number,
            Self::String(_) => PropertyType::String,
            Self::Page => PropertyType::Page,
            Self::Checkbox => PropertyType::Checkbox,
            Self::Date => PropertyType::Date,
            Self::Document(_) => PropertyType::Document,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyShape {
    Single(PropertyValueSpec),
    Set(PropertyValueSpec),
}

impl PropertyShape {
    pub const fn cardinality(self) -> Cardinality {
        match self {
            Self::Single(_) => Cardinality::Single,
            Self::Set(_) => Cardinality::Set,
        }
    }

    pub const fn value(self) -> PropertyValueSpec {
        match self {
            Self::Single(value) | Self::Set(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PropertySpec {
    pub shape: PropertyShape,
    pub ordering: Option<PropertyOrdering>,
    pub moment: Option<MomentSpec>,
    pub placements: &'static [PropertyPlacement],
    pub copy: PropertyCopyPolicy,
}

impl PropertySpec {
    pub fn access(&self, target: PropertyTarget) -> Option<PropertyAccess> {
        self.placements
            .iter()
            .find(|placement| placement.target == target)
            .map(|placement| placement.access)
    }
}
