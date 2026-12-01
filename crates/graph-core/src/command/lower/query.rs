//! Query document and graph default query commands.

use super::*;
use crate::{
    core::CoreError,
    policy,
    project::derived_query_source,
    schema::query_doc::{self, ViewPresentation},
};
use domain::{
    Command, MAX_QUERY_SOURCE_BYTES, PropertyDocument, PropertyError, QueryDefinition, QueryOwner,
    QueryView, QueryViewId,
};

impl ReadView<'_> {
    pub(crate) fn lower_query(&self, command: &Command) -> Result<NormalizedTransition, CoreError> {
        let transition = match command {
            Command::CreateDefaultQuery {
                default_query_id,
                title,
                document,
            } => {
                validate_default_query_title(title)?;
                let document = normalized_query_document(document)?;
                if query_doc::require_default_queries(self.doc)?
                    .get(default_query_id.as_str())
                    .is_some()
                {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "default query id already exists: {default_query_id}"
                    )));
                }
                let current = super::graph_settings_snapshot(self.doc)?.default_queries;
                if current.len() >= policy::MAX_DEFAULT_QUERIES {
                    return Err(CoreError::InvalidHierarchy(
                        "graph already has the maximum number of default queries".to_owned(),
                    ));
                }
                let position = current
                    .last()
                    .map_or(0, |query| query.position.saturating_add(1));
                NormalizedTransition::graph_settings(vec![PrimitiveOp::InsertDefaultQuery {
                    seed: Box::new(DefaultQuerySeed {
                        default_query_id: default_query_id.clone(),
                        title: title.clone(),
                        document,
                        position,
                    }),
                }])
            }
            Command::RenameDefaultQuery {
                default_query_id,
                title,
            } => {
                self.require_default_query(default_query_id)?;
                validate_default_query_title(title)?;
                NormalizedTransition::graph_settings(vec![PrimitiveOp::AssignDefaultQueryTitle {
                    default_query_id: default_query_id.clone(),
                    title: title.clone(),
                }])
            }
            Command::MoveDefaultQuery {
                default_query_id,
                index,
            } => {
                self.require_default_query(default_query_id)?;
                let mut order = super::graph_settings_snapshot(self.doc)?
                    .default_queries
                    .into_iter()
                    .map(|query| query.id)
                    .collect::<Vec<_>>();
                if *index >= order.len() {
                    return Err(CoreError::InvalidHierarchy(
                        "default query move is out of bounds".to_owned(),
                    ));
                }
                let from = order
                    .iter()
                    .position(|id| id == default_query_id)
                    .ok_or_else(|| {
                        CoreError::InvalidHierarchy(format!(
                            "default query is outside the visible order: {default_query_id}"
                        ))
                    })?;
                let moved = order.remove(from);
                order.insert(*index, moved);
                let positions = order
                    .into_iter()
                    .enumerate()
                    .map(|(position, id)| {
                        (
                            id,
                            u32::try_from(position).expect("default query count is bounded"),
                        )
                    })
                    .collect();
                NormalizedTransition::graph_settings(vec![
                    PrimitiveOp::AssignDefaultQueryPositions { positions },
                ])
            }
            Command::DeleteDefaultQuery { default_query_id } => {
                self.require_default_query(default_query_id)?;
                NormalizedTransition::graph_settings(vec![PrimitiveOp::AssignDefaultQueryDeleted {
                    default_query_id: default_query_id.clone(),
                    deleted: true,
                }])
            }
            Command::SetQuerySource {
                owner,
                view_id,
                source,
            } => {
                let initialize = self.validate_query_definition_target(owner, view_id, true)?;
                if source.len() > MAX_QUERY_SOURCE_BYTES {
                    return Err(CoreError::TextTooLong);
                }
                let target = QueryDefinitionTarget {
                    owner: owner.clone(),
                    view_id: view_id.clone(),
                };
                let mut operations = Vec::with_capacity(3);
                if initialize {
                    operations.push(PrimitiveOp::InitializeQueryDocument {
                        owner: owner.clone(),
                    });
                }
                operations.push(PrimitiveOp::ReplaceQuerySource {
                    target: target.clone(),
                    source: source.clone(),
                });
                operations.push(PrimitiveOp::AssignQueryPlan { target, plan: None });
                NormalizedTransition::query(operations)
            }
            Command::SpliceQuerySource {
                owner,
                view_id,
                index,
                delete,
                insert,
            } => {
                self.validate_query_owner(owner)?;
                let document = self.query_document(owner)?;
                let definition = &document
                    .views
                    .iter()
                    .find(|view| &view.id == view_id)
                    .ok_or_else(|| {
                        PropertyError::InvalidDocument("query view does not exist".to_owned())
                    })?
                    .definition;
                if definition.plan.is_some() {
                    return Err(PropertyError::InvalidDocument(
                        "a built query must be replaced with explicit raw source".to_owned(),
                    )
                    .into());
                }
                let target = QueryDefinitionTarget {
                    owner: owner.clone(),
                    view_id: view_id.clone(),
                };
                let splice = checked_query_source_target(
                    target.clone(),
                    &definition.source,
                    *index,
                    *delete,
                    insert.len(),
                )?;
                NormalizedTransition::query(vec![
                    PrimitiveOp::SpliceQuerySource {
                        target: splice,
                        insert: insert.clone(),
                    },
                    PrimitiveOp::AssignQueryPlan { target, plan: None },
                ])
            }
            Command::SetQueryPlan {
                owner,
                view_id,
                plan,
            } => {
                let initialize = self.validate_query_definition_target(owner, view_id, true)?;
                plan.validate()?;
                let _ = super::derived_query_source(plan)?;
                let target = QueryDefinitionTarget {
                    owner: owner.clone(),
                    view_id: view_id.clone(),
                };
                let mut operations = Vec::with_capacity(2);
                if initialize {
                    operations.push(PrimitiveOp::InitializeQueryDocument {
                        owner: owner.clone(),
                    });
                }
                operations.push(PrimitiveOp::AssignQueryPlan {
                    target,
                    plan: Some(plan.clone()),
                });
                NormalizedTransition::query(operations)
            }
            Command::PutQueryView { owner, view } => {
                self.validate_query_owner(owner)?;
                let mut document = self.query_document(owner)?;
                let normalized = if let Some(existing) =
                    document.views.iter_mut().find(|item| item.id == view.id)
                {
                    let definition = existing.definition.clone();
                    *existing = view.clone();
                    existing.definition = definition;
                    None
                } else {
                    let normalized = normalized_query_view(view)?;
                    document.views.push(normalized.clone());
                    Some(normalized)
                };
                document.validate()?;

                let stored = self.stored_query_document(owner)?;
                let raw_view_exists = query_doc::has_view_entry(&stored, &view.id);
                let definition = if raw_view_exists {
                    None
                } else {
                    Some(
                        normalized
                            .expect("a missing raw query view is not visible")
                            .definition,
                    )
                };
                NormalizedTransition::query(vec![PrimitiveOp::PutQueryView {
                    owner: owner.clone(),
                    write: Box::new(QueryViewWrite {
                        presentation: ViewPresentation::from(view),
                        definition,
                    }),
                }])
            }
            Command::RemoveQueryView { owner, view_id } => {
                self.validate_query_owner(owner)?;
                let document = self.query_document(owner)?;
                let visible = document.views.iter().any(|view| &view.id == view_id);
                let stored = self.stored_query_document(owner)?;
                let stored_view_exists = query_doc::has_view_entry(&stored, view_id);
                if !visible && !stored_view_exists {
                    return Err(PropertyError::InvalidDocument(
                        "query view does not exist".to_owned(),
                    )
                    .into());
                }
                if visible && document.views.len() == 1 {
                    return Err(PropertyError::InvalidDocument(
                        "the last query view cannot be removed".to_owned(),
                    )
                    .into());
                }
                let next_default = (visible && document.default_view_id == *view_id).then(|| {
                    document
                        .views
                        .iter()
                        .find(|view| &view.id != view_id)
                        .expect("a removable query view has a successor")
                        .id
                        .clone()
                });
                NormalizedTransition::query(vec![PrimitiveOp::RemoveQueryView {
                    owner: owner.clone(),
                    view_id: view_id.clone(),
                    next_default,
                }])
            }
            Command::SetQueryDefaultView { owner, view_id } => {
                self.validate_query_owner(owner)?;
                let document = self.query_document(owner)?;
                if !document.views.iter().any(|view| &view.id == view_id) {
                    return Err(PropertyError::InvalidDocument(
                        "default query view does not exist".to_owned(),
                    )
                    .into());
                }
                NormalizedTransition::query(vec![PrimitiveOp::AssignQueryDefaultView {
                    owner: owner.clone(),
                    view_id: view_id.clone(),
                }])
            }
            _ => unreachable!("not a query command"),
        };
        Ok(transition)
    }

    /// Resolves the only query-definition creation rule into an owned plan bit.
    /// Downstream operations can therefore require their exact document/view
    /// target without interpreting whether the wire command meant create or edit.
    pub(crate) fn validate_query_definition_target(
        &self,
        owner: &QueryOwner,
        view_id: &QueryViewId,
        allow_initialize: bool,
    ) -> Result<bool, CoreError> {
        self.validate_query_owner(owner)?;
        match self.query_document_if_present(owner)? {
            Some(document) => {
                if !document.views.iter().any(|view| &view.id == view_id) {
                    return Err(PropertyError::InvalidDocument(
                        "query view does not exist".to_owned(),
                    )
                    .into());
                }
                Ok(false)
            }
            None if allow_initialize && view_id.as_str() == "all" => Ok(true),
            None if allow_initialize => Err(PropertyError::InvalidDocument(
                "a new query must begin with view all".to_owned(),
            )
            .into()),
            None => {
                // Preserve the public missing-document error furnished by the
                // canonical decoder instead of inventing a second spelling.
                self.query_document(owner)?;
                unreachable!("a missing query document cannot decode")
            }
        }
    }
}

pub(crate) fn checked_query_source_target(
    definition: QueryDefinitionTarget,
    source: &str,
    index: usize,
    delete: usize,
    inserted_bytes: usize,
) -> Result<QuerySourceTarget, CoreError> {
    let points = source.chars().count();
    if index.saturating_add(delete) > points {
        return Err(CoreError::InvalidHierarchy(
            "query source splice is out of bounds".to_owned(),
        ));
    }
    let start_byte = source
        .char_indices()
        .nth(index)
        .map_or(source.len(), |(offset, _)| offset);
    let end_byte = source
        .char_indices()
        .nth(index.saturating_add(delete))
        .map_or(source.len(), |(offset, _)| offset);
    let next_len = source
        .len()
        .saturating_sub(end_byte - start_byte)
        .saturating_add(inserted_bytes);
    if next_len > MAX_QUERY_SOURCE_BYTES {
        return Err(CoreError::TextTooLong);
    }
    Ok(QuerySourceTarget {
        definition,
        index,
        delete,
    })
}

pub(crate) fn validate_default_query_title(value: &str) -> Result<(), CoreError> {
    if value.chars().count() > policy::MAX_DEFAULT_QUERY_TITLE {
        Err(CoreError::TextTooLong)
    } else {
        Ok(())
    }
}

pub(crate) fn normalized_query_definition(
    snapshot: &QueryDefinition,
) -> Result<QueryDefinition, CoreError> {
    if let Some(plan) = &snapshot.plan {
        let _ = derived_query_source(plan)?;
    }
    Ok(snapshot.clone())
}

pub(crate) fn normalized_query_view(view: &QueryView) -> Result<QueryView, CoreError> {
    let mut normalized = view.clone();
    normalized.definition = normalized_query_definition(&view.definition)?;
    normalized.validate()?;
    Ok(normalized)
}

pub(crate) fn normalized_query_document(
    document: &PropertyDocument,
) -> Result<PropertyDocument, CoreError> {
    let mut normalized = document.clone();
    normalized.views = document
        .views
        .iter()
        .map(normalized_query_view)
        .collect::<Result<_, _>>()?;
    normalized.validate()?;
    Ok(normalized)
}
