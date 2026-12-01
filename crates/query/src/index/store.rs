//! Streaming the projection into the RDF store and diffing entity triples.

use super::IndexUnit;
use super::postings::PropertyIndex;
use super::text::TextIndex;
use crate::api::{index_error, term_error};
use crate::projection::{Projection, project_page, project_tag};
use crate::{QueryEntityRef, QueryError};
use domain::{GraphId, GraphSnapshot, OutlineOwner};
use oxigraph::model::{GraphNameRef, NamedNode, Quad, QuadRef, Triple};
use oxigraph::store::{Store, Transaction};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(crate) struct ProjectionStream<I> {
    pub(crate) graph_id: GraphId,
    pub(crate) units: I,
    pub(crate) pending: std::vec::IntoIter<Quad>,
    pub(crate) entity_refs: HashMap<String, QueryEntityRef>,
    pub(crate) owner_entities: HashMap<OutlineOwner, BTreeSet<String>>,
    pub(crate) text_index: TextIndex,
    pub(crate) property_index: PropertyIndex,
    pub(crate) normalized_text: HashMap<String, String>,
    pub(crate) triple_count: usize,
}

pub(crate) struct ProjectionBuild {
    pub(crate) entity_refs: HashMap<String, QueryEntityRef>,
    pub(crate) owner_entities: HashMap<OutlineOwner, BTreeSet<String>>,
    pub(crate) text_index: TextIndex,
    pub(crate) property_index: PropertyIndex,
    pub(crate) normalized_text: HashMap<String, String>,
    pub(crate) triple_count: usize,
}

impl<I> ProjectionStream<I>
where
    I: Iterator<Item = Result<IndexUnit, QueryError>>,
{
    pub(crate) fn new(graph_id: GraphId, units: I) -> Self {
        Self {
            graph_id,
            units,
            pending: Vec::new().into_iter(),
            entity_refs: HashMap::new(),
            owner_entities: HashMap::new(),
            text_index: TextIndex::default(),
            property_index: PropertyIndex::default(),
            normalized_text: HashMap::new(),
            triple_count: 0,
        }
    }

    pub(crate) fn finish(self) -> ProjectionBuild {
        ProjectionBuild {
            entity_refs: self.entity_refs,
            owner_entities: self.owner_entities,
            text_index: self.text_index,
            property_index: self.property_index,
            normalized_text: self.normalized_text,
            triple_count: self.triple_count,
        }
    }

    pub(crate) fn project_unit(&mut self, unit: IndexUnit) -> Result<(), QueryError> {
        let mut projected = Projection::default();
        let owner = match unit {
            IndexUnit::Page(page) => {
                let owner = OutlineOwner::Page {
                    id: page.id.clone(),
                };
                project_page(&mut projected, &self.graph_id, &page)?;
                owner
            }
            IndexUnit::Tag(tag) => {
                let owner = OutlineOwner::Tag { id: tag.id.clone() };
                project_tag(&mut projected, &self.graph_id, &tag)?;
                owner
            }
        };
        if projected
            .entity_refs
            .keys()
            .any(|key| self.entity_refs.contains_key(key))
        {
            return Err(QueryError::Index(
                "projection contains a duplicate entity subject".into(),
            ));
        }

        let keys = projected.owner_entities.remove(&owner).unwrap_or_default();
        self.owner_entities.insert(owner, keys);
        for (key, value) in projected.entity_text {
            self.text_index
                .insert(key, value, &mut self.normalized_text)?;
        }
        for (key, triples) in &projected.entities {
            let id = self
                .text_index
                .id(key)
                .ok_or_else(|| QueryError::Index("projected entity has no text subject".into()))?;
            self.property_index.insert_subject(id, triples);
        }
        self.entity_refs.extend(projected.entity_refs);
        self.triple_count = self
            .triple_count
            .checked_add(projected.entities.values().map(HashSet::len).sum())
            .ok_or_else(|| QueryError::Index("triple count overflow".into()))?;
        self.pending = projected
            .entities
            .into_values()
            .flatten()
            .map(|triple| {
                Quad::new(
                    triple.subject,
                    triple.predicate,
                    triple.object,
                    GraphNameRef::DefaultGraph,
                )
            })
            .collect::<Vec<_>>()
            .into_iter();
        Ok(())
    }
}

impl<I> Iterator for ProjectionStream<I>
where
    I: Iterator<Item = Result<IndexUnit, QueryError>>,
{
    type Item = Result<Quad, QueryError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(quad) = self.pending.next() {
                return Some(Ok(quad));
            }
            let unit = match self.units.next()? {
                Ok(unit) => unit,
                Err(error) => return Some(Err(error)),
            };
            if let Err(error) = self.project_unit(unit) {
                return Some(Err(error));
            }
        }
    }
}

pub(crate) fn triples_for_subject(store: &Store, key: &str) -> Result<HashSet<Triple>, QueryError> {
    let subject = NamedNode::new(key).map_err(term_error)?;
    store
        .quads_for_pattern(
            Some(subject.as_ref().into()),
            None,
            None,
            Some(GraphNameRef::DefaultGraph),
        )
        .map(|quad| {
            let quad = quad.map_err(index_error)?;
            Ok(Triple::new(quad.subject, quad.predicate, quad.object))
        })
        .collect()
}

pub(crate) fn write_entity_diff(
    transaction: &mut Transaction<'_>,
    previous: Option<&HashSet<Triple>>,
    next: Option<&HashSet<Triple>>,
) {
    if let Some(previous) = previous {
        for triple in previous {
            if next.is_none_or(|next| !next.contains(triple)) {
                transaction.remove(QuadRef::new(
                    triple.subject.as_ref(),
                    triple.predicate.as_ref(),
                    triple.object.as_ref(),
                    GraphNameRef::DefaultGraph,
                ));
            }
        }
    }
    if let Some(next) = next {
        for triple in next {
            if previous.is_none_or(|previous| !previous.contains(triple)) {
                transaction.insert(QuadRef::new(
                    triple.subject.as_ref(),
                    triple.predicate.as_ref(),
                    triple.object.as_ref(),
                    GraphNameRef::DefaultGraph,
                ));
            }
        }
    }
}

pub(crate) fn snapshot_fingerprint(snapshot: &GraphSnapshot) -> Result<String, QueryError> {
    let bytes =
        serde_json::to_vec(snapshot).map_err(|error| QueryError::Index(error.to_string()))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}
