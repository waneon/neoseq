//! Graph conflicts: what merges of valid writes left for a reader to resolve.

use crate::policy::{self, NameIndex};
use domain::{DefaultQueryId, GraphConflict, PageId, TextTarget};

pub(crate) fn page_title_limit_conflicts<'a>(
    pages: impl IntoIterator<Item = (&'a PageId, &'a str)>,
) -> Vec<GraphConflict> {
    pages
        .into_iter()
        .filter(|(_, title)| title.len() > policy::MAX_ENTITY_NAME_BYTES)
        .map(|(page_id, title)| GraphConflict::TextLimitExceeded {
            target: TextTarget::PageTitle {
                page_id: page_id.clone(),
            },
            actual_bytes: title.len(),
            limit: policy::MAX_ENTITY_NAME_BYTES,
        })
        .collect()
}

/// Combines conflicts after entity-name projection. Each input is already in
/// canonical order, so the public conflict order is independent of map
/// iteration order.
pub(crate) fn projection_conflicts(
    names: &NameIndex,
    overflow_ids: Vec<DefaultQueryId>,
    text_conflicts: Vec<GraphConflict>,
    query_conflicts: Vec<GraphConflict>,
) -> Vec<GraphConflict> {
    let mut conflicts = names.duplicates();
    if !overflow_ids.is_empty() {
        conflicts.push(GraphConflict::DefaultQueryOverflow { overflow_ids });
    }
    conflicts.extend(text_conflicts);
    conflicts.extend(query_conflicts);
    conflicts
}
