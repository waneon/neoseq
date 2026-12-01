//! Property and tag membership commands.

use super::*;
use crate::{core::CoreError, policy, project::decode_bag, schema::field};
use domain::{
    Cardinality, Command, EntityId, PropertyChange, PropertyError, PropertyKey, PropertyOwner,
    PropertyType, QUERY_PROPERTY_KEY, validate_property, validate_property_shape,
    validate_property_write,
};
use std::collections::BTreeSet;

impl ReadView<'_> {
    pub(crate) fn lower_property(
        &self,
        command: &Command,
    ) -> Result<NormalizedTransition, CoreError> {
        let transition = match command {
            Command::AddTag { entity, tag_id } => {
                self.validate_entity(entity)?;
                self.require_live_tag(tag_id)?;
                let owner = property_owner_from_entity(entity);
                let entity_bag = self.property_bag(&owner)?;
                let mut operations = vec![PrimitiveOp::SetTagMembership {
                    entity: entity.clone(),
                    tag_id: tag_id.clone(),
                    present: true,
                }];
                let defaults = self
                    .require_tag(tag_id)?
                    .defaults()
                    .map(|bag| decode_bag(&bag).0)
                    .unwrap_or_default();
                for field in defaults {
                    if entity_bag
                        .as_ref()
                        .is_some_and(|bag| field::contains(bag, &field.key))
                    {
                        continue;
                    }
                    operations.push(PrimitiveOp::DeclareProperty {
                        owner: owner.clone(),
                        key: field.key.clone(),
                        value_type: field.value_type,
                        cardinality: field.cardinality,
                    });
                    operations.extend(field.values.into_iter().map(
                        |value| match field.cardinality {
                            Cardinality::Single => PrimitiveOp::AssignProperty {
                                owner: owner.clone(),
                                key: field.key.clone(),
                                value,
                            },
                            Cardinality::Set => PrimitiveOp::AddPropertyValue {
                                owner: owner.clone(),
                                key: field.key.clone(),
                                value,
                            },
                        },
                    ));
                }
                NormalizedTransition::tag_membership(operations)
            }
            Command::RemoveTag { entity, tag_id } => {
                self.validate_entity(entity)?;
                self.require_tag(tag_id)?;
                NormalizedTransition::tag_membership(vec![PrimitiveOp::SetTagMembership {
                    entity: entity.clone(),
                    tag_id: tag_id.clone(),
                    present: false,
                }])
            }
            Command::EnsureProperty {
                owner,
                key,
                value_type,
                cardinality,
            } => {
                self.validate_property_address(owner, key)?;
                validate_property_shape(key, *value_type, *cardinality)?;
                reject_document_property(key, *value_type)?;
                NormalizedTransition::properties(vec![PrimitiveOp::DeclareProperty {
                    owner: owner.clone(),
                    key: key.clone(),
                    value_type: *value_type,
                    cardinality: *cardinality,
                }])
            }
            Command::SetProperty { owner, key, value } => {
                self.validate_property_address(owner, key)?;
                validate_property(key, value, Cardinality::Single)?;
                reject_document_property(key, value.property_type())?;
                NormalizedTransition::properties(vec![PrimitiveOp::AssignProperty {
                    owner: owner.clone(),
                    key: key.clone(),
                    value: value.clone(),
                }])
            }
            Command::SetProperties { owner, changes } => {
                self.validate_property_owner(owner)?;
                if changes.is_empty() || changes.len() > policy::MAX_PROPERTY_CHANGES {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "property patch must contain between 1 and {} changes",
                        policy::MAX_PROPERTY_CHANGES
                    )));
                }
                let mut keys = BTreeSet::new();
                let mut operations = Vec::with_capacity(changes.len());
                for PropertyChange { key, value } in changes {
                    if !keys.insert(key) {
                        return Err(CoreError::InvalidHierarchy(format!(
                            "property patch contains a duplicate key: {key}"
                        )));
                    }
                    validate_property_write(key, property_owner_target(owner))?;
                    let operation = match value {
                        Some(value) => {
                            validate_property(key, value, Cardinality::Single)?;
                            reject_document_property(key, value.property_type())?;
                            PrimitiveOp::AssignProperty {
                                owner: owner.clone(),
                                key: key.clone(),
                                value: value.clone(),
                            }
                        }
                        None => PrimitiveOp::RemoveProperty {
                            owner: owner.clone(),
                            key: key.clone(),
                        },
                    };
                    operations.push(operation);
                }
                NormalizedTransition::properties(operations)
            }
            Command::ClearPropertyValues { owner, key } => {
                self.validate_property_address(owner, key)?;
                if key.as_str() == QUERY_PROPERTY_KEY {
                    return Err(PropertyError::DocumentCommandRequired(key.to_string()).into());
                }
                NormalizedTransition::properties(vec![PrimitiveOp::ClearPropertyValues {
                    owner: owner.clone(),
                    key: key.clone(),
                }])
            }
            Command::RemoveProperty { owner, key } => {
                self.validate_property_address(owner, key)?;
                NormalizedTransition::properties(vec![PrimitiveOp::RemoveProperty {
                    owner: owner.clone(),
                    key: key.clone(),
                }])
            }
            Command::AddRepeatedProperty { owner, key, value } => {
                self.validate_property_address(owner, key)?;
                validate_property(key, value, Cardinality::Set)?;
                NormalizedTransition::properties(vec![PrimitiveOp::AddPropertyValue {
                    owner: owner.clone(),
                    key: key.clone(),
                    value: value.clone(),
                }])
            }
            Command::RemoveRepeatedProperty { owner, key, value } => {
                self.validate_property_address(owner, key)?;
                validate_property(key, value, Cardinality::Set)?;
                NormalizedTransition::properties(vec![PrimitiveOp::RemovePropertyValue {
                    owner: owner.clone(),
                    key: key.clone(),
                    value: value.clone(),
                }])
            }
            _ => unreachable!("not a property command"),
        };
        Ok(transition)
    }

    pub(crate) fn validate_property_address(
        &self,
        owner: &PropertyOwner,
        key: &PropertyKey,
    ) -> Result<(), CoreError> {
        self.validate_property_owner(owner)?;
        validate_property_write(key, property_owner_target(owner)).map_err(CoreError::Property)
    }
}

pub(crate) fn reject_document_property(
    key: &PropertyKey,
    value_type: PropertyType,
) -> Result<(), CoreError> {
    if value_type == PropertyType::Document {
        return Err(PropertyError::DocumentCommandRequired(key.to_string()).into());
    }
    Ok(())
}

pub(crate) fn property_owner_from_entity(entity: &EntityId) -> PropertyOwner {
    match entity {
        EntityId::Page { id } => PropertyOwner::Page { id: id.clone() },
        EntityId::Block { owner, id } => PropertyOwner::Block {
            owner: owner.clone(),
            id: id.clone(),
        },
    }
}
