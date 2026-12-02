//! Property fields on any owner's bag.

use super::{query::write_query_document_snapshot, *};
use domain::{Cardinality, PropertyError, PropertyField};

impl GraphCore {
    pub(super) fn apply_property(&self, operation: &PrimitiveOp) -> Result<bool, CoreError> {
        match operation {
            PrimitiveOp::DeclareProperty {
                owner,
                key,
                value_type,
                cardinality,
            } => {
                field::ensure(
                    &self.property_owner_bag(owner)?,
                    key,
                    *value_type,
                    *cardinality,
                )?;
            }
            PrimitiveOp::AssignProperty { owner, key, value } => {
                field::set_single(&self.property_owner_bag(owner)?, key, value)?;
            }
            PrimitiveOp::ClearPropertyValues { owner, key } => {
                field::clear_values(&self.property_owner_bag(owner)?, key)?;
            }
            PrimitiveOp::RemoveProperty { owner, key } => {
                field::remove(&self.property_owner_bag(owner)?, key)?;
            }
            PrimitiveOp::AddPropertyValue { owner, key, value } => {
                field::add_member(&self.property_owner_bag(owner)?, key, value)?;
            }
            PrimitiveOp::RemovePropertyValue { owner, key, value } => {
                field::remove_member(&self.property_owner_bag(owner)?, key, value)?;
            }
            _ => unreachable!("not a property operation"),
        }
        Ok(true)
    }
}

/// Writes a field a planned block carries into the new block's bag.
pub(super) fn write_planned_property(
    bag: &LoroMap,
    field: &PropertyField,
) -> Result<(), CoreError> {
    field::ensure(bag, &field.key, field.value_type, field.cardinality)?;
    for value in &field.values {
        match value {
            PropertyValue::Document(document) => {
                write_query_document_snapshot(bag, document)?;
            }
            PropertyValue::UnsupportedDocument(document) => {
                return Err(PropertyError::UnsupportedDocument {
                    schema: document.schema.clone(),
                    version: document.version,
                }
                .into());
            }
            _ => match field.cardinality {
                Cardinality::Single => field::set_single(bag, &field.key, value)?,
                Cardinality::Set => field::add_member(bag, &field.key, value)?,
            },
        }
    }
    Ok(())
}
