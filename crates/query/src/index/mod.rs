//! One open graph's derived RDF index and its lifecycle.

pub(crate) mod catalog;
mod maintenance;
pub(crate) mod postings;
pub(crate) mod store;
pub(crate) mod text;

use crate::api::index_error;
use crate::{QueryEntityRef, QueryError};
use domain::{GraphId, GraphSnapshot, OutlineOwner, PageId, PageSnapshot, TagId, TagSnapshot};
use oxigraph::model::Triple;
use oxigraph::store::Store;
use postings::PropertyIndex;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use store::{ProjectionStream, snapshot_fingerprint};
use text::TextIndex;

/// One independently projected unit consumed by the cold index builder.
#[derive(Debug, Clone)]
pub enum IndexUnit {
    Page(PageSnapshot),
    Tag(TagSnapshot),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum IndexUnitId {
    Page(PageId),
    Tag(TagId),
}

impl IndexUnit {
    fn id(&self) -> IndexUnitId {
        match self {
            Self::Page(page) => IndexUnitId::Page(page.id.clone()),
            Self::Tag(tag) => IndexUnitId::Tag(tag.id.clone()),
        }
    }
}

/// One replacement or retraction in the derived index. Pages are the
/// structural publication unit because a tree edit may change parent and
/// sibling-index triples for more than the command's directly targeted block.
#[derive(Debug, Clone)]
pub enum IndexChange {
    Upsert(IndexUnit),
    Remove(IndexUnitId),
}

impl IndexUnitId {
    fn owner(&self) -> OutlineOwner {
        match self {
            Self::Page(id) => OutlineOwner::Page { id: id.clone() },
            Self::Tag(id) => OutlineOwner::Tag { id: id.clone() },
        }
    }
}

impl IndexChange {
    fn key(&self) -> IndexUnitId {
        match self {
            Self::Upsert(unit) => unit.id(),
            Self::Remove(id) => id.clone(),
        }
    }
}

/// A canonical replacement set for the derived index.
///
/// The keyed representation makes it impossible for one publication unit to
/// be both replaced and removed in the same delta. If a producer names the
/// same unit more than once, its final change is the canonical one.
#[derive(Debug, Clone)]
pub struct IndexDelta {
    changes: BTreeMap<IndexUnitId, IndexChange>,
    frontier: String,
}

impl IndexDelta {
    pub fn new(
        frontier: impl Into<String>,
        changes: impl IntoIterator<Item = IndexChange>,
    ) -> Self {
        Self {
            changes: changes
                .into_iter()
                .map(|change| (change.key(), change))
                .collect(),
            frontier: frontier.into(),
        }
    }

    pub fn frontier(&self) -> &str {
        &self.frontier
    }

    pub fn changes(&self) -> impl Iterator<Item = &IndexChange> {
        self.changes.values()
    }
}

/// One open graph's derived RDF index. Oxigraph's in-memory store provides the
/// dictionary and SPO/POS/OSP-family indexes. The compact page ledger names
/// subjects to retract and replace atomically without duplicating their triples.
pub struct GraphIndex {
    pub(crate) graph_id: GraphId,
    pub(crate) store: Store,
    pub(crate) entity_refs: HashMap<String, QueryEntityRef>,
    pub(crate) owner_entities: HashMap<OutlineOwner, BTreeSet<String>>,
    pub(crate) text_index: TextIndex,
    pub(crate) property_index: PropertyIndex,
    pub(crate) normalized_text: Arc<HashMap<String, String>>,
    pub(crate) triple_count: usize,
    pub(crate) revision: u64,
    pub(crate) frontier: String,
}

impl GraphIndex {
    pub fn new(snapshot: &GraphSnapshot) -> Result<Self, QueryError> {
        let frontier = snapshot_fingerprint(snapshot)?;
        Self::new_at(snapshot, frontier)
    }

    pub fn new_at(snapshot: &GraphSnapshot, frontier: String) -> Result<Self, QueryError> {
        let units = snapshot
            .tags
            .iter()
            .cloned()
            .map(IndexUnit::Tag)
            .chain(snapshot.pages.iter().cloned().map(IndexUnit::Page))
            .map(Ok::<_, String>);
        Self::from_units(snapshot.graph_id.clone(), frontier, units)
    }

    /// Builds an index while retaining at most one projected page outside the
    /// RDF store and its bounded bulk-loader buffers.
    pub fn from_units<E>(
        graph_id: GraphId,
        frontier: String,
        units: impl IntoIterator<Item = Result<IndexUnit, E>>,
    ) -> Result<Self, QueryError>
    where
        E: std::fmt::Display,
    {
        let store = Store::new().map_err(index_error)?;
        let units = units
            .into_iter()
            .map(|unit| unit.map_err(|error| QueryError::Index(error.to_string())));
        let mut projected = ProjectionStream::new(graph_id.clone(), units);
        {
            let mut loader = store
                .bulk_loader()
                .with_num_threads(1)
                .with_max_memory_size_in_megabytes(256);
            loader.load_ok_quads::<QueryError, QueryError>(&mut projected)?;
            loader.commit().map_err(index_error)?;
        }
        let projected = projected.finish();
        Ok(Self {
            graph_id,
            store,
            entity_refs: projected.entity_refs,
            owner_entities: projected.owner_entities,
            text_index: projected.text_index,
            property_index: projected.property_index,
            normalized_text: Arc::new(projected.normalized_text),
            triple_count: projected.triple_count,
            revision: 1,
            frontier,
        })
    }

    /// Rebuilds from an immutable domain snapshot when its frontier changed.
    pub fn refresh(&mut self, snapshot: &GraphSnapshot) -> Result<bool, QueryError> {
        let frontier = snapshot_fingerprint(snapshot)?;
        self.refresh_at(snapshot, frontier)
    }

    pub fn refresh_at(
        &mut self,
        snapshot: &GraphSnapshot,
        next_frontier: String,
    ) -> Result<bool, QueryError> {
        if snapshot.graph_id != self.graph_id {
            return Err(QueryError::Index(
                "snapshot belongs to another graph".into(),
            ));
        }
        if self.frontier == next_frontier {
            return Ok(false);
        }
        let units = snapshot
            .tags
            .iter()
            .cloned()
            .map(IndexUnit::Tag)
            .chain(snapshot.pages.iter().cloned().map(IndexUnit::Page))
            .map(Ok::<_, String>);
        self.rebuild_from_units(snapshot.graph_id.clone(), next_frontier, units)
    }

    pub fn rebuild_from_units<E>(
        &mut self,
        graph_id: GraphId,
        next_frontier: String,
        units: impl IntoIterator<Item = Result<IndexUnit, E>>,
    ) -> Result<bool, QueryError>
    where
        E: std::fmt::Display,
    {
        if graph_id != self.graph_id {
            return Err(QueryError::Index(
                "projection units belong to another graph".into(),
            ));
        }
        if self.frontier == next_frontier {
            return Ok(false);
        }
        let revision = self.revision.saturating_add(1);
        let mut rebuilt = Self::from_units(graph_id, next_frontier, units)?;
        rebuilt.revision = revision;
        *self = rebuilt;
        Ok(true)
    }

    pub fn frontier(&self) -> &str {
        &self.frontier
    }

    pub fn triple_count(&self) -> usize {
        self.triple_count
    }

    pub fn semantic_triples(&self) -> Vec<String> {
        let mut triples = self
            .store
            .iter()
            .map(|quad| quad.expect("in-memory RDF store should remain readable"))
            .map(|quad| Triple::new(quad.subject, quad.predicate, quad.object).to_string())
            .collect::<Vec<_>>();
        triples.sort();
        triples
    }
}
