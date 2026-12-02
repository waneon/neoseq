//! Property values: the types a value can have, a value itself, and a keyed
//! field of values. A value checks only what holds regardless of its key; the
//! registry's rules for a key live in `rules`.

use super::{PropertyDocument, PropertyError};
use crate::{LocalDate, PageId, PropertyKey};
use serde::{Deserialize, Serialize};

/// The largest string a property value may hold.
pub(super) const MAX_PROPERTY_STRING_BYTES: usize = 65_536;

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyType {
    Number,
    String,
    Page,
    Checkbox,
    Date,
    Document,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cardinality {
    Single,
    Set,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PropertyValue {
    Number(f64),
    String(String),
    Page(PageId),
    Checkbox(bool),
    Date(LocalDate),
    Document(PropertyDocument),
    UnsupportedDocument(PropertyDocumentHeader),
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertyDocumentHeader {
    pub schema: String,
    pub version: u32,
}

impl PropertyDocumentHeader {
    pub(super) fn unsupported(&self) -> PropertyError {
        PropertyError::UnsupportedDocument {
            schema: self.schema.clone(),
            version: self.version,
        }
    }
}

impl PropertyValue {
    pub fn property_type(&self) -> PropertyType {
        match self {
            Self::Number(_) => PropertyType::Number,
            Self::String(_) => PropertyType::String,
            Self::Page(_) => PropertyType::Page,
            Self::Checkbox(_) => PropertyType::Checkbox,
            Self::Date(_) => PropertyType::Date,
            Self::Document(_) => PropertyType::Document,
            Self::UnsupportedDocument(_) => PropertyType::Document,
        }
    }

    pub fn validate_shape(&self) -> Result<(), PropertyError> {
        match self {
            Self::Number(value) if !value.is_finite() => Err(PropertyError::NonFiniteNumber),
            Self::String(value) if value.len() > MAX_PROPERTY_STRING_BYTES => {
                Err(PropertyError::StringTooLong)
            }
            Self::Document(value) => value.validate(),
            Self::UnsupportedDocument(value) => Err(value.unsupported()),
            _ => Ok(()),
        }
    }
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyField {
    pub key: PropertyKey,
    pub value_type: PropertyType,
    pub cardinality: Cardinality,
    pub values: Vec<PropertyValue>,
}
