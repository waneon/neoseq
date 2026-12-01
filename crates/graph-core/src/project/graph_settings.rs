//! Graph settings and their default queries.

use super::*;
use crate::{
    core::CoreError,
    policy::{self},
    schema::query_doc,
};
use domain::{DefaultQueryId, DefaultQuerySnapshot, GraphConflict, GraphSettings, QueryOwner};
use loro::LoroDoc;

pub(crate) struct ProjectedGraphSettings {
    pub(crate) settings: GraphSettings,
    pub(crate) overflow_ids: Vec<DefaultQueryId>,
    pub(crate) query_conflicts: Vec<GraphConflict>,
}

/// Decodes every canonical entry, then bounds only the published projection.
/// A merge may exceed the local creation limit; dropping those entries would
/// lose valid CRDT operations, while rejecting them would break merge closure.
pub(crate) fn project_graph_settings(doc: &LoroDoc) -> Result<ProjectedGraphSettings, CoreError> {
    let mut visible = Vec::new();
    let mut overflow_ids = Vec::new();
    let mut query_conflicts = Vec::new();
    let queries = query_doc::decode_default_queries(doc)
        .map_err(|issue| issue.into_error("graph settings"))?;
    for (index, stored) in queries.into_iter().enumerate() {
        let query_projection =
            project_query_document(&stored.document).map_err(CoreError::InvalidHierarchy)?;
        append_query_projection_conflicts(
            &mut query_conflicts,
            QueryOwner::GraphDefault {
                default_query_id: stored.id.clone(),
            },
            &query_projection,
        );
        if index < policy::MAX_DEFAULT_QUERIES {
            visible.push(DefaultQuerySnapshot {
                id: stored.id,
                title: stored.title,
                position: stored.position,
                document: query_projection.document,
            });
        } else {
            overflow_ids.push(stored.id);
        }
    }
    Ok(ProjectedGraphSettings {
        settings: GraphSettings {
            default_queries: visible,
        },
        overflow_ids,
        query_conflicts,
    })
}

pub(crate) fn graph_settings_snapshot(doc: &LoroDoc) -> Result<GraphSettings, CoreError> {
    Ok(project_graph_settings(doc)?.settings)
}
