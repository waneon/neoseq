//! Incremental replacement of page and tag publication units.

use super::store::{triples_for_subject, write_entity_diff};
use super::{GraphIndex, IndexChange, IndexDelta, IndexUnit, IndexUnitId};
use crate::QueryError;
use crate::api::index_error;
use crate::projection::{Projection, project_page, project_tag};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

impl GraphIndex {
    /// Applies page/tag replacements without walking or cloning the rest of the
    /// graph. One store transaction remains the publication boundary.
    pub fn apply_delta(&mut self, delta: IndexDelta) -> Result<bool, QueryError> {
        let IndexDelta { changes, frontier } = delta;
        let mut projected = Projection::default();
        let mut replaced = BTreeSet::new();
        let owners = changes
            .keys()
            .map(IndexUnitId::owner)
            .collect::<BTreeSet<_>>();
        for change in changes.values() {
            match change {
                IndexChange::Upsert(IndexUnit::Page(page)) => {
                    project_page(&mut projected, &self.graph_id, page)?;
                }
                IndexChange::Upsert(IndexUnit::Tag(tag)) => {
                    project_tag(&mut projected, &self.graph_id, tag)?;
                }
                IndexChange::Remove(_) => {}
            }
        }
        for owner in &owners {
            if let Some(keys) = self.owner_entities.get(owner) {
                replaced.extend(keys.iter().cloned());
            }
            if let Some(keys) = projected.owner_entities.get(owner) {
                replaced.extend(keys.iter().cloned());
            }
        }

        let mut previous = BTreeMap::new();
        for key in &replaced {
            let triples = triples_for_subject(&self.store, key)?;
            if !triples.is_empty() {
                previous.insert(key.clone(), triples);
            }
        }
        let triples_changed = replaced
            .iter()
            .any(|key| previous.get(key) != projected.entities.get(key));
        if !triples_changed && self.frontier == frontier {
            return Ok(false);
        }

        let next_triple_count = if triples_changed {
            let removed = previous.values().map(HashSet::len).sum::<usize>();
            let inserted = projected.entities.values().map(HashSet::len).sum::<usize>();
            self.triple_count
                .checked_sub(removed)
                .and_then(|count| count.checked_add(inserted))
                .ok_or_else(|| QueryError::Index("triple count overflow".into()))?
        } else {
            self.triple_count
        };
        if triples_changed {
            let mut transaction = self.store.start_transaction().map_err(index_error)?;
            for key in &replaced {
                write_entity_diff(
                    &mut transaction,
                    previous.get(key),
                    projected.entities.get(key),
                );
            }
            transaction.commit().map_err(index_error)?;
        }
        self.triple_count = next_triple_count;

        for key in &replaced {
            self.entity_refs.remove(key);
        }
        for (key, entity_ref) in projected.entity_refs {
            self.entity_refs.insert(key, entity_ref);
        }
        if triples_changed {
            let normalized_text = Arc::make_mut(&mut self.normalized_text);
            for key in &replaced {
                if let (Some(id), Some(triples)) = (self.text_index.id(key), previous.get(key)) {
                    self.property_index.remove_subject(id, triples);
                }
                self.text_index.remove(key, normalized_text);
            }
            for (key, value) in projected.entity_text {
                self.text_index.insert(key, value, normalized_text)?;
            }
            for (key, triples) in &projected.entities {
                let id = self.text_index.id(key).ok_or_else(|| {
                    QueryError::Index("projected entity has no text subject".into())
                })?;
                self.property_index.insert_subject(id, triples);
            }
        }
        for owner in owners {
            self.owner_entities.remove(&owner);
            if let Some(keys) = projected.owner_entities.remove(&owner) {
                self.owner_entities.insert(owner, keys);
            }
        }
        self.frontier = frontier;
        self.revision = self.revision.saturating_add(1);
        Ok(true)
    }
}
