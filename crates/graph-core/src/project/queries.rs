//! Query documents, through the query-document codec.

use crate::{core::CoreError, schema::query_doc};
use domain::{
    GraphConflict, MAX_QUERY_SOURCE_BYTES, MAX_QUERY_VIEWS, PropertyDocument, PropertyError,
    QUERY_DOCUMENT_SCHEMA, QUERY_DOCUMENT_VERSION, QueryOwner, QueryPlan, QueryViewId, TextTarget,
};
use loro::LoroMap;
use query::derive_plan_source;

pub(crate) struct ProjectedQueryDocument {
    pub(crate) document: PropertyDocument,
    pub(crate) overflow_ids: Vec<QueryViewId>,
    pub(crate) unavailable_default: Option<(QueryViewId, QueryViewId)>,
    pub(crate) source_overflows: Vec<(QueryViewId, usize)>,
}

pub(crate) fn append_query_projection_conflicts(
    conflicts: &mut Vec<GraphConflict>,
    owner: QueryOwner,
    projection: &ProjectedQueryDocument,
) {
    if !projection.overflow_ids.is_empty() {
        conflicts.push(GraphConflict::QueryViewOverflow {
            owner: owner.clone(),
            overflow_ids: projection.overflow_ids.clone(),
        });
    }
    if let Some((requested_view_id, fallback_view_id)) = &projection.unavailable_default {
        conflicts.push(GraphConflict::QueryDefaultViewUnavailable {
            owner: owner.clone(),
            requested_view_id: requested_view_id.clone(),
            fallback_view_id: fallback_view_id.clone(),
        });
    }
    for (view_id, actual_bytes) in &projection.source_overflows {
        conflicts.push(GraphConflict::TextLimitExceeded {
            target: TextTarget::QuerySource {
                owner: owner.clone(),
                view_id: view_id.clone(),
            },
            actual_bytes: *actual_bytes,
            limit: MAX_QUERY_SOURCE_BYTES,
        });
    }
}

pub(crate) fn decode_query_document(document: &LoroMap) -> Result<PropertyDocument, String> {
    Ok(project_query_document(document)?.document)
}

/// The lenient read of a stored document: the codec decides validity, and
/// what a merge produced from valid writes becomes conflicts.
pub(crate) fn project_query_document(document: &LoroMap) -> Result<ProjectedQueryDocument, String> {
    let stored = query_doc::decode(document).map_err(|issue| issue.describe("query document"))?;
    let requested_default_view_id = stored.default_view_id;
    let mut decoded = stored.views;
    for view in &mut decoded {
        // A plan is the authority; its derived source is the explanation shown.
        if let Some(plan) = &view.definition.plan
            && let Ok(source) = derived_query_source(plan)
        {
            view.definition.source = source;
        }
    }
    decoded.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.cmp(&right.id))
    });
    if decoded.is_empty() {
        // Distinct locally valid removals can jointly delete every view. Keep
        // reads total with an ephemeral, deterministic fallback; the raw
        // tombstones and unavailable canonical selection stay untouched.
        decoded.push(
            PropertyDocument::default_query(String::new())
                .views
                .remove(0),
        );
    }
    // Source length is not corruption: each branch can stay within budget
    // while LoroText retains both insertions, so it is a projected conflict.
    let source_overflows = decoded
        .iter()
        .filter(|view| view.definition.source.len() > MAX_QUERY_SOURCE_BYTES)
        .map(|view| (view.id.clone(), view.definition.source.len()))
        .collect();
    let overflow = if decoded.len() > MAX_QUERY_VIEWS {
        decoded.split_off(MAX_QUERY_VIEWS)
    } else {
        Vec::new()
    };
    let overflow_ids = overflow.into_iter().map(|view| view.id).collect();
    let default_view_id = if decoded
        .iter()
        .any(|view| view.id == requested_default_view_id)
    {
        requested_default_view_id.clone()
    } else {
        decoded[0].id.clone()
    };
    let unavailable_default = (default_view_id != requested_default_view_id)
        .then(|| (requested_default_view_id, default_view_id.clone()));
    let snapshot = PropertyDocument {
        schema: QUERY_DOCUMENT_SCHEMA.to_owned(),
        version: QUERY_DOCUMENT_VERSION,
        views: decoded,
        default_view_id,
    };
    snapshot
        .validate_structure()
        .map_err(|error| error.to_string())?;
    Ok(ProjectedQueryDocument {
        document: snapshot,
        overflow_ids,
        unavailable_default,
        source_overflows,
    })
}

pub(crate) fn derived_query_source(plan: &QueryPlan) -> Result<String, CoreError> {
    let source = derive_plan_source(plan)
        .map_err(|error| CoreError::Property(PropertyError::InvalidDocument(error.to_string())))?;
    if source.len() > MAX_QUERY_SOURCE_BYTES {
        return Err(CoreError::TextTooLong);
    }
    Ok(source)
}
