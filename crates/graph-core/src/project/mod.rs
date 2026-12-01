//! The lenient read of the canonical document.
//!
//! Projection reads the same schema codecs validation does. Where validation
//! turns a codec issue into an error, projection quarantines the unit it
//! belongs to and keeps the rest of the graph readable; what merges produce
//! from valid writes becomes conflicts.

mod block;
mod conflicts;
mod graph;
mod graph_settings;
mod page;
mod properties;
mod queries;
mod tag;

use block::*;
use conflicts::*;
use graph_settings::*;
use page::*;
use properties::*;
use queries::*;
use tag::*;

pub(crate) use block::{materialize_block_content, outline_snapshot};
pub(crate) use graph_settings::graph_settings_snapshot;
pub(crate) use properties::{decode_bag, project_bag_child};
pub(crate) use queries::{decode_query_document, derived_query_source};

use domain::GraphConflict;

#[derive(Default)]
pub(crate) struct ProjectionDiagnostics {
    pub(crate) quarantined: Vec<String>,
    pub(crate) text_conflicts: Vec<GraphConflict>,
    pub(crate) query_conflicts: Vec<GraphConflict>,
}

impl ProjectionDiagnostics {
    pub(crate) fn sort(&mut self) {
        self.quarantined.sort();
        self.text_conflicts.sort_by_cached_key(conflict_sort_key);
        self.query_conflicts.sort_by_cached_key(conflict_sort_key);
    }
}

pub(crate) fn conflict_sort_key(conflict: &GraphConflict) -> String {
    serde_json::to_string(conflict).expect("graph conflicts are always JSON-serializable")
}
