//! What the registry decides about a key: the value shape it accepts, the
//! targets it may live on, whether a user may write it there, and how it
//! copies. A key the registry does not name falls back to its namespace: a
//! `user.` key is free-form and portable, and an unknown `builtin.` key belongs
//! to a newer core that alone may write it.

use super::{
    Cardinality, PropertyAccess, PropertyCopyPolicy, PropertyError, PropertyField, PropertyTarget,
    PropertyType, PropertyValue, PropertyValueSpec, StringSpec, definition,
};
use crate::PropertyKey;

/// Whether the core owns the key's namespace. Property keys are either
/// `builtin.` or `user.`; the key type enforces that.
fn is_builtin(key: &PropertyKey) -> bool {
    key.as_str().starts_with("builtin.")
}

pub fn property_copy_policy(key: &PropertyKey) -> PropertyCopyPolicy {
    definition(key).map_or_else(
        || {
            if is_builtin(key) {
                PropertyCopyPolicy::Omit
            } else {
                PropertyCopyPolicy::Portable
            }
        },
        |spec| spec.copy,
    )
}

/// Where a value is validated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Boundary {
    /// A local write into canonical storage: every bound applies.
    Write,
    /// A read of merged storage. A document a newer core wrote, or a query
    /// source concurrent edits grew past the local budget, is still data; the
    /// strict validator rejects writing either back.
    Projection,
}

pub fn validate_property(
    key: &PropertyKey,
    value: &PropertyValue,
    cardinality: Cardinality,
) -> Result<(), PropertyError> {
    validate_value(key, value, cardinality, Boundary::Write)
}

fn validate_value(
    key: &PropertyKey,
    value: &PropertyValue,
    cardinality: Cardinality,
    boundary: Boundary,
) -> Result<(), PropertyError> {
    match (boundary, value) {
        (Boundary::Projection, PropertyValue::UnsupportedDocument(_)) => {}
        (Boundary::Projection, PropertyValue::Document(document)) => {
            document.validate_structure()?;
        }
        _ => value.validate_shape()?,
    }
    validate_property_shape(key, value.property_type(), cardinality)?;
    let Some(item) = definition(key) else {
        return Ok(());
    };
    // The value already passed its own shape check, so what remains is
    // whether it is one this key accepts.
    match (item.shape.value(), value) {
        (PropertyValueSpec::String(StringSpec::OneOf(allowed)), PropertyValue::String(value))
            if !allowed.contains(&value.as_str()) =>
        {
            Err(PropertyError::InvalidString {
                key: key.to_string(),
                value: value.clone(),
            })
        }
        (PropertyValueSpec::Document(spec), PropertyValue::Document(document))
            if document.schema != spec.schema || document.version != spec.version =>
        {
            Err(PropertyError::UnsupportedDocument {
                schema: document.schema.clone(),
                version: document.version,
            })
        }
        _ => Ok(()),
    }
}

pub fn validate_property_shape(
    key: &PropertyKey,
    value_type: PropertyType,
    cardinality: Cardinality,
) -> Result<(), PropertyError> {
    let Some(item) = definition(key) else {
        return Ok(());
    };
    let expected_type = item.shape.value().property_type();
    if value_type != expected_type {
        return Err(PropertyError::WrongType {
            key: key.to_string(),
            expected: expected_type,
            actual: value_type,
        });
    }
    let expected_cardinality = item.shape.cardinality();
    if cardinality != expected_cardinality {
        return Err(PropertyError::WrongCardinality {
            key: key.to_string(),
            expected: expected_cardinality,
            actual: cardinality,
        });
    }
    Ok(())
}

/// Validates a field about to be written into canonical storage.
pub fn validate_property_field(field: &PropertyField) -> Result<(), PropertyError> {
    validate_field(field, Boundary::Write)
}

/// Validates a field projected out of merged storage, which may carry a
/// document a newer core wrote or a query source past the local budget.
pub fn validate_projected_property_field(field: &PropertyField) -> Result<(), PropertyError> {
    validate_field(field, Boundary::Projection)
}

fn validate_field(field: &PropertyField, boundary: Boundary) -> Result<(), PropertyError> {
    validate_property_shape(&field.key, field.value_type, field.cardinality)?;
    if field.cardinality == Cardinality::Single && field.values.len() > 1 {
        return Err(PropertyError::TooManySingleValues(field.key.to_string()));
    }
    for value in &field.values {
        if value.property_type() != field.value_type {
            return Err(PropertyError::WrongType {
                key: field.key.to_string(),
                expected: field.value_type,
                actual: value.property_type(),
            });
        }
        validate_value(&field.key, value, field.cardinality, boundary)?;
    }
    Ok(())
}

pub fn validate_property_target(
    key: &PropertyKey,
    target: PropertyTarget,
) -> Result<(), PropertyError> {
    let valid = definition(key).map_or_else(
        || is_builtin(key) || target != PropertyTarget::TagMetadata,
        |item| item.access(target).is_some(),
    );
    if valid {
        Ok(())
    } else {
        Err(PropertyError::InvalidTarget {
            key: key.to_string(),
            target,
        })
    }
}

pub fn validate_property_write(
    key: &PropertyKey,
    target: PropertyTarget,
) -> Result<(), PropertyError> {
    validate_property_target(key, target)?;
    let access = definition(key).map_or_else(
        || {
            if is_builtin(key) {
                PropertyAccess::Core
            } else {
                PropertyAccess::User
            }
        },
        |item| item.access(target).unwrap_or(PropertyAccess::User),
    );
    if access == PropertyAccess::Core {
        return Err(PropertyError::CoreManaged(key.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_QUERY_SOURCE_BYTES, PropertyDocument, QUERY_PROPERTY_KEY};
    use super::*;

    fn key(value: &str) -> PropertyKey {
        PropertyKey::new(value).unwrap()
    }

    #[test]
    fn a_merged_query_source_past_the_budget_projects_but_cannot_be_written() {
        let field = PropertyField {
            key: key(QUERY_PROPERTY_KEY),
            value_type: PropertyType::Document,
            cardinality: Cardinality::Single,
            values: vec![PropertyValue::Document(PropertyDocument::default_query(
                "x".repeat(MAX_QUERY_SOURCE_BYTES + 2),
            ))],
        };
        assert!(validate_projected_property_field(&field).is_ok());
        assert!(matches!(
            validate_property_field(&field),
            Err(PropertyError::StringTooLong)
        ));
    }

    #[test]
    fn validates_well_known_contracts_and_preserves_unknown_types() {
        assert!(
            validate_property(
                &key("builtin.task-status"),
                &PropertyValue::String("done".into()),
                Cardinality::Single
            )
            .is_ok()
        );
        assert!(
            validate_property(
                &key("builtin.task-status"),
                &PropertyValue::String("later".into()),
                Cardinality::Single
            )
            .is_ok()
        );
        assert!(
            validate_property(
                &key("user.number"),
                &PropertyValue::Number(3.5),
                Cardinality::Set
            )
            .is_ok()
        );
    }

    #[test]
    fn registry_placements_own_target_and_access_policy() {
        assert!(validate_property_write(&key("builtin.task-status"), PropertyTarget::Page).is_ok());
        assert!(
            validate_property_write(&key("builtin.task-status"), PropertyTarget::Block).is_ok()
        );
        assert!(
            validate_property_write(&key("builtin.task-status"), PropertyTarget::TagDefault)
                .is_ok()
        );
        assert!(
            validate_property_target(&key(QUERY_PROPERTY_KEY), PropertyTarget::TagDefault).is_err()
        );
        assert!(
            validate_property_target(&key("builtin.created-at"), PropertyTarget::TagMetadata)
                .is_ok()
        );
        assert!(
            validate_property_target(&key("builtin.created-at"), PropertyTarget::Block).is_ok()
        );
        assert!(
            validate_property_target(&key("builtin.updated-at"), PropertyTarget::TagMetadata)
                .is_ok()
        );
        assert!(
            validate_property_target(&key("builtin.deleted-at"), PropertyTarget::Block).is_err()
        );
        assert!(validate_property_write(&key("builtin.page-kind"), PropertyTarget::Page).is_err());
        assert!(validate_property_write(&key("builtin.deleted-at"), PropertyTarget::Page).is_err());
        assert!(validate_property_write(&key("user.value"), PropertyTarget::Block).is_ok());
        assert!(validate_property_target(&key("user.value"), PropertyTarget::TagMetadata).is_err());
        assert!(validate_property_target(&key("builtin.future"), PropertyTarget::Page).is_ok());
        assert!(validate_property_target(&key("builtin.future"), PropertyTarget::Block).is_ok());
        assert!(
            validate_property_target(&key("builtin.future"), PropertyTarget::TagMetadata).is_ok()
        );
        assert!(validate_property_write(&key("builtin.future"), PropertyTarget::Page).is_err());
    }

    #[test]
    fn unknown_keys_copy_by_namespace() {
        assert_eq!(
            property_copy_policy(&key("user.value")),
            PropertyCopyPolicy::Portable
        );
        assert_eq!(
            property_copy_policy(&key("builtin.future")),
            PropertyCopyPolicy::Omit
        );
        assert_eq!(
            property_copy_policy(&key("builtin.created-at")),
            PropertyCopyPolicy::Regenerate
        );
    }

    #[test]
    fn string_policy_distinguishes_suggestions_from_restrictions() {
        assert!(
            validate_property(
                &key("builtin.task-status"),
                &PropertyValue::String("waiting".into()),
                Cardinality::Single,
            )
            .is_ok()
        );
        assert!(
            validate_property(
                &key("builtin.page-kind"),
                &PropertyValue::String("future-page-kind".into()),
                Cardinality::Single,
            )
            .is_err()
        );
    }
}
