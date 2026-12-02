//! Query documents: the graph's default queries, and the query document any
//! owner holds, with its views, sources, and plans.

use super::*;
use crate::{
    project::decode_query_document,
    schema::{
        keys::settings,
        query_doc::{self, replace_text},
        raw::child_map,
    },
};
use domain::{Cardinality, PropertyDocument, PropertyType, QueryOwner};

impl GraphCore {
    pub(super) fn apply_query(&self, operation: &PrimitiveOp) -> Result<bool, CoreError> {
        match operation {
            PrimitiveOp::InsertDefaultQuery { seed } => {
                query_doc::insert_default_query(
                    &self.doc,
                    &seed.default_query_id,
                    &seed.title,
                    seed.position,
                    &seed.document,
                )?;
            }
            PrimitiveOp::AssignDefaultQueryTitle {
                default_query_id,
                title,
            } => {
                query_doc::set_default_query_title(
                    &self.view().require_default_query(default_query_id)?,
                    title,
                )?;
            }
            PrimitiveOp::AssignDefaultQueryPositions { positions } => {
                query_doc::require_default_queries(&self.doc)?;
                for (default_query_id, position) in positions {
                    let entry = query_doc::default_query_entry(&self.doc, default_query_id)
                        .ok_or_else(|| {
                            CoreError::InvalidCommand(format!(
                                "default query does not exist: {default_query_id}"
                            ))
                        })?;
                    query_doc::set_default_query_position(&entry, *position)?;
                }
            }
            PrimitiveOp::AssignDefaultQueryDeleted {
                default_query_id,
                deleted,
            } => {
                query_doc::set_default_query_deleted(
                    &self.view().require_default_query(default_query_id)?,
                    *deleted,
                )?;
            }
            PrimitiveOp::InitializeQueryDocument { owner } => {
                self.ensure_query_document_for_owner(owner)?;
            }
            PrimitiveOp::ReplaceQuerySource { target, source } => {
                replace_text(&self.query_source(target)?, source)?;
            }
            PrimitiveOp::SpliceQuerySource { target, insert } => {
                let source = self.query_source(&target.definition)?;
                if target.delete > 0 {
                    source.delete(target.index, target.delete)?;
                }
                if !insert.is_empty() {
                    source.insert(target.index, insert)?;
                }
            }
            PrimitiveOp::AssignQueryPlan { target, plan } => {
                query_doc::write_plan_state(&self.query_definition(target)?, plan.as_ref())?;
            }
            PrimitiveOp::PutQueryView { owner, write } => {
                let document = self.require_query_document_for_owner(owner)?;
                query_doc::put_view(&document, &write.presentation, write.definition.as_ref())?;
            }
            PrimitiveOp::RemoveQueryView {
                owner,
                view_id,
                next_default,
            } => {
                let document = self.require_query_document_for_owner(owner)?;
                query_doc::remove_view(&document, view_id)?;
                if let Some(next_default) = next_default {
                    query_doc::set_default_view(&document, next_default)?;
                }
            }
            PrimitiveOp::AssignQueryDefaultView { owner, view_id } => {
                query_doc::set_default_view(
                    &self.require_query_document_for_owner(owner)?,
                    view_id,
                )?;
            }
            _ => unreachable!("not a query operation"),
        }
        Ok(true)
    }

    fn query_definition(&self, target: &QueryDefinitionTarget) -> Result<LoroMap, CoreError> {
        let document = self.require_query_document_for_owner(&target.owner)?;
        query_doc::require_definition(&document, &target.view_id)
    }

    fn query_source(&self, target: &QueryDefinitionTarget) -> Result<loro::LoroText, CoreError> {
        query_doc::source_text(&self.query_definition(target)?)
    }

    pub(crate) fn require_query_document_for_owner(
        &self,
        owner: &QueryOwner,
    ) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { default_query_id } => {
                let entry = self.view().require_default_query(default_query_id)?;
                child_map(&entry, settings::ENTRY_DOCUMENT).ok_or_else(|| {
                    CoreError::InvalidDocument("default query document is missing".to_owned())
                })
            }
            _ => field::require_document(&self.query_owner_bag(owner)?, &query_key()),
        }
    }

    fn ensure_query_document_for_owner(&self, owner: &QueryOwner) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { .. } => self.require_query_document_for_owner(owner),
            _ => ensure_query_document(&self.query_owner_bag(owner)?),
        }
    }

    /// The property bag holding the query of an owner other than the graph.
    fn query_owner_bag(&self, owner: &QueryOwner) -> Result<LoroMap, CoreError> {
        let property = property_owner_from_query_owner(owner)
            .expect("non-graph query owner has a property owner");
        self.property_owner_bag(&property)
    }
}

/// The query document slot in a bag, declared if it is not yet there.
fn query_document_slot(bag: &LoroMap) -> Result<LoroMap, CoreError> {
    let query_key = query_key();
    field::ensure(bag, &query_key, PropertyType::Document, Cardinality::Single)?;
    field::require_document(bag, &query_key)
}

pub(super) fn write_query_document_snapshot(
    bag: &LoroMap,
    snapshot: &PropertyDocument,
) -> Result<(), CoreError> {
    query_doc::write_document(&query_document_slot(bag)?, snapshot)
}

/// The bag's query document: a default one if the bag had none, or the
/// existing one once it decodes to a valid document.
fn ensure_query_document(bag: &LoroMap) -> Result<LoroMap, CoreError> {
    let created = !field::contains(bag, &query_key());
    let document = query_document_slot(bag)?;
    if created {
        query_doc::write_document(&document, &PropertyDocument::default_query(String::new()))?;
    } else {
        let decoded = decode_query_document(&document).map_err(CoreError::InvalidDocument)?;
        decoded.validate()?;
    }
    Ok(document)
}
