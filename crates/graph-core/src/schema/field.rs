//! The one codec for a stored property field.
//!
//! A property field is one regular child-container generation selected by the
//! containing bag's LWW register. Payloads merge only after replicas share
//! that generation; concurrent first creations choose one whole child.
//!
//! [`decode`] reads a field and reports the first way it departs from the
//! storage contract as a [`FieldIssue`]. Validation treats any issue as an
//! error, projection quarantines the field; neither has rules of its own.

use super::{
    keys::field,
    raw::{as_map, as_string, child_map},
};
use crate::core::CoreError;
use domain::{
    Cardinality, PropertyError, PropertyKey, PropertyType, PropertyValue, validate_property,
    validate_property_shape,
};
use loro::{LoroMap, ValueOrContainer};
use sha2::{Digest, Sha256};

/// The register that fixes a field generation's type and cardinality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredShape {
    pub(crate) value_type: PropertyType,
    pub(crate) cardinality: Cardinality,
}

impl StoredShape {
    /// The slot holding this shape's payload.
    fn payload_slot(self) -> Option<&'static str> {
        match (self.value_type, self.cardinality) {
            (PropertyType::Document, Cardinality::Single) => Some(field::DOCUMENT),
            (PropertyType::Document, Cardinality::Set) => None,
            (_, Cardinality::Single) => Some(field::SINGLE),
            (_, Cardinality::Set) => Some(field::SET),
        }
    }
}

/// How a stored field departs from the storage contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FieldIssue {
    InvalidKey,
    NotFieldMap,
    InvalidShape,
    ShapeContract,
    DocumentCardinality,
    PayloadSlot(String),
    NotDocumentMap,
    NotSetMap,
    Value(ValueIssue),
    Member { member: String, issue: ValueIssue },
}

/// How one stored value departs from its field's contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueIssue {
    NotAtomicString,
    InvalidValue,
    Contract,
}

impl ValueIssue {
    fn code(self) -> &'static str {
        match self {
            Self::NotAtomicString => "not-atomic-string",
            Self::InvalidValue => "invalid-value",
            Self::Contract => "contract-violation",
        }
    }
}

impl FieldIssue {
    /// The stable quarantine code of this issue.
    pub(crate) fn code(&self) -> String {
        match self {
            Self::InvalidKey => "invalid-key".to_owned(),
            Self::NotFieldMap => "not-field-map".to_owned(),
            Self::InvalidShape => "invalid-shape".to_owned(),
            Self::ShapeContract => "contract-violation".to_owned(),
            Self::DocumentCardinality => "invalid-document-cardinality".to_owned(),
            Self::PayloadSlot(_) => "invalid-payload-slot".to_owned(),
            Self::NotDocumentMap => "not-document-map".to_owned(),
            Self::NotSetMap => "not-set-map".to_owned(),
            Self::Value(issue) => issue.code().to_owned(),
            Self::Member { member, issue } => format!("member:{member}:{}", issue.code()),
        }
    }

    /// A human-readable description for validation errors.
    pub(crate) fn describe(&self, label: &str) -> String {
        match self {
            Self::InvalidKey => format!("{label}: property key is invalid"),
            Self::NotFieldMap => format!("{label} is missing or not a map"),
            Self::InvalidShape => format!("{label} shape is missing or invalid"),
            Self::ShapeContract => format!("{label} shape violates its key's contract"),
            Self::DocumentCardinality => format!("{label} document cardinality is invalid"),
            Self::PayloadSlot(slot) => format!("{label} contains an invalid slot: {slot}"),
            Self::NotDocumentMap => format!("{label} document is missing or not a map"),
            Self::NotSetMap => format!("{label} set is missing or not a map"),
            Self::Value(issue) => format!("{label} value is invalid ({})", issue.code()),
            Self::Member { issue, .. } => {
                format!("{label} member is invalid ({})", issue.code())
            }
        }
    }
}

/// A decoded field generation.
#[derive(Debug, Clone)]
pub(crate) struct StoredField {
    pub(crate) key: PropertyKey,
    pub(crate) shape: StoredShape,
    pub(crate) payload: Payload,
}

/// A field's payload. Values are decoded and checked against the shape; a
/// document is left to the query-document codec.
#[derive(Debug, Clone)]
pub(crate) enum Payload {
    /// A single field, possibly without a value.
    Single(Option<PropertyValue>),
    /// A set field's members in storage order.
    Set(Vec<PropertyValue>),
    Document(LoroMap),
}

impl StoredField {
    /// The field's values, without a document.
    pub(crate) fn values(&self) -> Vec<PropertyValue> {
        match &self.payload {
            Payload::Single(value) => value.iter().cloned().collect(),
            Payload::Set(values) => values.clone(),
            Payload::Document(_) => Vec::new(),
        }
    }

    /// The value of a single string field.
    pub(crate) fn single_string(&self) -> Option<&str> {
        match &self.payload {
            Payload::Single(Some(PropertyValue::String(value))) => Some(value),
            _ => None,
        }
    }
}

/// A property key the core names statically.
pub(crate) fn key(value: &str) -> PropertyKey {
    PropertyKey::new(value).expect("static key")
}

/// The member slot of a set value: the hash of its encoding.
pub(crate) fn member_slot(value: &PropertyValue) -> Result<String, CoreError> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}

fn decode_shape(field: &LoroMap) -> Result<StoredShape, FieldIssue> {
    let encoded = field
        .get(field::SHAPE)
        .and_then(as_string)
        .ok_or(FieldIssue::InvalidShape)?;
    serde_json::from_str(&encoded).map_err(|_| FieldIssue::InvalidShape)
}

fn decode_value(
    value: ValueOrContainer,
    key: &PropertyKey,
    shape: StoredShape,
) -> Result<PropertyValue, ValueIssue> {
    let encoded = as_string(value).ok_or(ValueIssue::NotAtomicString)?;
    let value: PropertyValue =
        serde_json::from_str(&encoded).map_err(|_| ValueIssue::InvalidValue)?;
    if value.property_type() != shape.value_type
        || validate_property(key, &value, shape.cardinality).is_err()
    {
        return Err(ValueIssue::Contract);
    }
    Ok(value)
}

/// Decodes the field stored under `slot` in a property bag.
pub(crate) fn decode(slot: &str, value: ValueOrContainer) -> Result<StoredField, FieldIssue> {
    let key = PropertyKey::new(slot).map_err(|_| FieldIssue::InvalidKey)?;
    let stored = as_map(value).ok_or(FieldIssue::NotFieldMap)?;
    let shape = decode_shape(&stored)?;
    validate_property_shape(&key, shape.value_type, shape.cardinality)
        .map_err(|_| FieldIssue::ShapeContract)?;
    let payload_slot = shape
        .payload_slot()
        .ok_or(FieldIssue::DocumentCardinality)?;
    if let Some(slot) = stored
        .keys()
        .find(|slot| slot.as_ref() != field::SHAPE && slot.as_ref() != payload_slot)
    {
        return Err(FieldIssue::PayloadSlot(slot.to_string()));
    }
    let payload = match (shape.value_type, shape.cardinality) {
        (PropertyType::Document, _) => Payload::Document(
            child_map(&stored, field::DOCUMENT).ok_or(FieldIssue::NotDocumentMap)?,
        ),
        (_, Cardinality::Single) => Payload::Single(
            stored
                .get(field::SINGLE)
                .map(|value| decode_value(value, &key, shape))
                .transpose()
                .map_err(FieldIssue::Value)?,
        ),
        (_, Cardinality::Set) => {
            let members = child_map(&stored, field::SET).ok_or(FieldIssue::NotSetMap)?;
            let mut values = Vec::new();
            let mut issue = None;
            members.for_each(|member, value| {
                if issue.is_some() {
                    return;
                }
                let decoded = decode_value(value, &key, shape).and_then(|value| {
                    if member_slot(&value).is_ok_and(|expected| expected == member) {
                        Ok(value)
                    } else {
                        Err(ValueIssue::Contract)
                    }
                });
                match decoded {
                    Ok(value) => values.push(value),
                    Err(error) => {
                        issue = Some(FieldIssue::Member {
                            member: member.to_owned(),
                            issue: error,
                        });
                    }
                }
            });
            if let Some(issue) = issue {
                return Err(issue);
            }
            Payload::Set(values)
        }
    };
    Ok(StoredField {
        key,
        shape,
        payload,
    })
}

/// Decodes the field under `key` in `bag`, if the bag holds one.
pub(crate) fn decode_in(bag: &LoroMap, key: &str) -> Option<Result<StoredField, FieldIssue>> {
    bag.get(key).map(|value| decode(key, value))
}

/// Whether a bag holds a field generation under this key.
pub(crate) fn contains(bag: &LoroMap, key: &PropertyKey) -> bool {
    bag.get(key.as_str()).is_some()
}

/// The document payload of a well-formed single document field.
pub(crate) fn document_in(bag: &LoroMap, key: &str) -> Option<LoroMap> {
    match decode_in(bag, key)?.ok()?.payload {
        Payload::Document(document) => Some(document),
        _ => None,
    }
}

// Writers. They refuse to write into a generation whose envelope the codec
// would not accept, so a local write never extends a corrupt field.

fn invalid(message: String) -> CoreError {
    CoreError::InvalidHierarchy(message)
}

/// The writable generation under `key`, created with this shape if absent.
pub(crate) fn ensure(
    bag: &LoroMap,
    key: &PropertyKey,
    value_type: PropertyType,
    cardinality: Cardinality,
) -> Result<LoroMap, CoreError> {
    validate_property_shape(key, value_type, cardinality)?;
    if value_type == PropertyType::Document && cardinality == Cardinality::Set {
        return Err(CoreError::Property(PropertyError::WrongCardinality {
            key: key.to_string(),
            expected: Cardinality::Single,
            actual: Cardinality::Set,
        }));
    }
    if let Some(value) = bag.get(key.as_str()) {
        let stored =
            as_map(value).ok_or_else(|| invalid(format!("property field {key} is not a map")))?;
        let existing = decode_shape(&stored)
            .map_err(|_| invalid(format!("property field {key} has no valid shape")))?;
        validate_property_shape(key, existing.value_type, existing.cardinality)?;
        if existing.value_type != value_type {
            return Err(CoreError::Property(PropertyError::WrongType {
                key: key.to_string(),
                expected: existing.value_type,
                actual: value_type,
            }));
        }
        if existing.cardinality != cardinality {
            return Err(CoreError::Property(PropertyError::WrongCardinality {
                key: key.to_string(),
                expected: existing.cardinality,
                actual: cardinality,
            }));
        }
        if let Some(slot) = existing.payload_slot()
            && slot != field::SINGLE
        {
            payload_map(&stored, slot, key)?;
        }
        return Ok(stored);
    }
    create(
        bag,
        key,
        StoredShape {
            value_type,
            cardinality,
        },
    )
}

/// Inserts a fresh generation. A regular child has a fresh op-derived
/// identity: removing the outer reference makes every edit inside the old
/// generation inert, while recreating cannot surface its preserved payload.
pub(crate) fn create(
    bag: &LoroMap,
    key: &PropertyKey,
    shape: StoredShape,
) -> Result<LoroMap, CoreError> {
    let stored = bag.insert_container(key.as_str(), LoroMap::new())?;
    stored.insert(field::SHAPE, serde_json::to_string(&shape)?)?;
    match shape.payload_slot() {
        Some(slot) if slot != field::SINGLE => {
            let _ = stored.ensure_mergeable_map(slot)?;
        }
        _ => {}
    }
    Ok(stored)
}

fn payload_map(stored: &LoroMap, slot: &str, key: &PropertyKey) -> Result<LoroMap, CoreError> {
    child_map(stored, slot)
        .ok_or_else(|| invalid(format!("property field {key} has no valid {slot} payload")))
}

fn encode(value: &PropertyValue) -> Result<String, CoreError> {
    Ok(serde_json::to_string(value)?)
}

pub(crate) fn set_single(
    bag: &LoroMap,
    key: &PropertyKey,
    value: &PropertyValue,
) -> Result<(), CoreError> {
    let stored = ensure(bag, key, value.property_type(), Cardinality::Single)?;
    stored.insert(field::SINGLE, encode(value)?)?;
    Ok(())
}

pub(crate) fn add_member(
    bag: &LoroMap,
    key: &PropertyKey,
    value: &PropertyValue,
) -> Result<(), CoreError> {
    let stored = ensure(bag, key, value.property_type(), Cardinality::Set)?;
    payload_map(&stored, field::SET, key)?.insert(&member_slot(value)?, encode(value)?)?;
    Ok(())
}

/// Removes one set member; a field of another shape is left alone.
pub(crate) fn remove_member(
    bag: &LoroMap,
    key: &PropertyKey,
    value: &PropertyValue,
) -> Result<(), CoreError> {
    let Some(stored) = child_map(bag, key.as_str()) else {
        return Ok(());
    };
    let shape = decode_shape(&stored)
        .map_err(|_| invalid(format!("property field {key} has no valid shape")))?;
    if shape.value_type != value.property_type() || shape.cardinality != Cardinality::Set {
        return Ok(());
    }
    payload_map(&stored, field::SET, key)?.delete(&member_slot(value)?)?;
    Ok(())
}

/// Clears a field's values while keeping its generation.
pub(crate) fn clear_values(bag: &LoroMap, key: &PropertyKey) -> Result<(), CoreError> {
    let Some(stored) = child_map(bag, key.as_str()) else {
        return Ok(());
    };
    let shape = decode_shape(&stored)
        .map_err(|_| invalid(format!("property field {key} has no valid shape")))?;
    match (shape.value_type, shape.cardinality) {
        (PropertyType::Document, _) => {
            return Err(PropertyError::DocumentCommandRequired(key.to_string()).into());
        }
        (_, Cardinality::Single) => {
            stored.delete(field::SINGLE)?;
        }
        (_, Cardinality::Set) => {
            let members = payload_map(&stored, field::SET, key)?;
            for member in members.keys() {
                members.delete(&member)?;
            }
        }
    }
    Ok(())
}

/// Deleting only the selected generation is the remove-wins boundary. Any
/// concurrent operation against that generation remains causally valid but
/// unreachable; a later declaration inserts a fresh regular child.
pub(crate) fn remove(bag: &LoroMap, key: &PropertyKey) -> Result<(), CoreError> {
    bag.delete(key.as_str())?;
    Ok(())
}

/// The document payload of a single document field, for writing.
pub(crate) fn require_document(bag: &LoroMap, key: &PropertyKey) -> Result<LoroMap, CoreError> {
    let Some(stored) = child_map(bag, key.as_str()) else {
        return Err(PropertyError::InvalidDocument("query document is missing".to_owned()).into());
    };
    let shape = decode_shape(&stored)
        .map_err(|_| invalid(format!("property field {key} has no valid shape")))?;
    if shape.value_type != PropertyType::Document || shape.cardinality != Cardinality::Single {
        return Err(
            PropertyError::InvalidDocument("query property shape is invalid".to_owned()).into(),
        );
    }
    payload_map(&stored, field::DOCUMENT, key)
}
