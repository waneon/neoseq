//! The whole-graph projection and its index units.

use super::*;
use crate::{
    changes::GraphChangeSet,
    core::{CoreError, GraphCore},
    policy::NameIndex,
    schema::entity::{self, EntityRecord},
};
use domain::{
    EntityKind, GraphConflict, GraphSettings, GraphSnapshot, GraphSummary, OutlineOwner,
    PageDirectoryEntry, PageId, PageSnapshot, PageSummary, SCHEMA_VERSION, TagId, TagSnapshot,
    TagSummary,
};
use query::{IndexChange, IndexDelta, IndexUnit, IndexUnitId};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

impl GraphCore {
    /// Projects the complete public graph and its diagnostics in one walk per
    /// canonical entity. Snapshot and summary are views of this same result;
    /// neither performs a second interpretation of CRDT state.
    pub(crate) fn project_graph(&self, blocks: Blocks) -> Result<ProjectedGraph, CoreError> {
        let mut diagnostics = ProjectionDiagnostics::default();
        let mut tag_headers = BTreeMap::<TagId, (TagSummary, EntityRecord)>::new();
        let mut page_directory = BTreeMap::<PageId, PageDirectoryEntry>::new();
        let mut page_headers = BTreeMap::<PageId, (PageSnapshot, EntityRecord)>::new();
        for (raw_id, entry) in entity::entries(&self.doc) {
            let record = match entry {
                Ok(record) => record,
                Err(issue) => {
                    diagnostics
                        .quarantined
                        .push(format!("page:{raw_id}:{}", issue.code()));
                    continue;
                }
            };
            if record.kind() == EntityKind::Tag
                && let Some(summary) = project_tag_summary(&record, &mut diagnostics)
            {
                tag_headers.insert(record.tag_id(), (summary, record.clone()));
            }
            let Some(header) = project_page_header(&record, &self.doc, &mut diagnostics) else {
                continue;
            };
            page_directory.insert(record.page_id(), header.directory);
            if let Some(snapshot) = header.snapshot {
                page_headers.insert(record.page_id(), (snapshot, record));
            }
        }
        let mut tags = Vec::with_capacity(tag_headers.len());
        for (tag_id, (summary, tag)) in tag_headers {
            let owner = OutlineOwner::Tag { id: tag_id };
            let outline = tag.require_outline()?;
            tags.push(TagSnapshot {
                id: summary.id,
                name: summary.name,
                properties: summary.properties,
                defaults: summary.defaults,
                blocks: blocks.project(&self.doc, &outline, &owner, &mut diagnostics)?,
            });
        }

        let mut pages = BTreeMap::new();
        for (page_id, (mut snapshot, page)) in page_headers {
            let owner = OutlineOwner::Page {
                id: page_id.clone(),
            };
            let Some(outline) = page.outline() else {
                diagnostics
                    .quarantined
                    .push(format!("page:{page_id}:outline:missing-or-invalid"));
                pages.insert(page_id, snapshot);
                continue;
            };
            snapshot.blocks = blocks.project(&self.doc, &outline, &owner, &mut diagnostics)?;
            pages.insert(page_id, snapshot);
        }

        let ProjectedGraphSettings {
            settings,
            overflow_ids,
            query_conflicts,
        } = project_graph_settings(&self.doc)?;
        diagnostics.query_conflicts.extend(query_conflicts);
        diagnostics.sort();

        let mut text_conflicts = page_title_limit_conflicts(
            page_directory
                .values()
                .map(|page| (&page.id, page.title.as_str())),
        );
        text_conflicts.extend(diagnostics.text_conflicts);
        let conflicts = projection_conflicts(
            &NameIndex::build(&self.doc),
            overflow_ids,
            text_conflicts,
            diagnostics.query_conflicts,
        );

        Ok(ProjectedGraph {
            pages,
            page_directory: page_directory.into_values().collect(),
            tags,
            settings,
            conflicts,
            quarantined: diagnostics.quarantined,
        })
    }

    pub fn snapshot(&self) -> Result<GraphSnapshot, CoreError> {
        let projection = self.project_graph(Blocks::Project)?;
        Ok(GraphSnapshot {
            schema_version: SCHEMA_VERSION,
            graph_id: self.graph_id.clone(),
            pages: projection.pages.into_values().collect(),
            page_directory: projection.page_directory,
            tags: projection.tags,
            settings: projection.settings,
            conflicts: projection.conflicts,
            quarantined: projection.quarantined,
        })
    }

    pub fn summary(&self) -> Result<GraphSummary, CoreError> {
        let projection = self.project_graph(Blocks::CheckLimits)?;
        Ok(GraphSummary {
            schema_version: SCHEMA_VERSION,
            graph_id: self.graph_id.clone(),
            pages: projection
                .pages
                .into_values()
                .map(|page| PageSummary {
                    id: page.id,
                    title: page.title,
                    properties: page.properties,
                    tags: page.tags,
                })
                .collect(),
            page_directory: projection.page_directory,
            tags: projection
                .tags
                .into_iter()
                .map(|tag| TagSummary {
                    id: tag.id,
                    name: tag.name,
                    properties: tag.properties,
                    defaults: tag.defaults,
                })
                .collect(),
            settings: projection.settings,
            conflicts: projection.conflicts,
            quarantined: projection.quarantined,
        })
    }

    /// Materializes only the projection units named by a change set. `None`
    /// means the Loro diff could not be classified safely and the caller must
    /// rebuild from a complete snapshot.
    pub fn index_delta(&self, changes: &GraphChangeSet) -> Result<Option<IndexDelta>, CoreError> {
        let GraphChangeSet::Incremental {
            pages: affected_pages,
            tags: affected_tags,
            ..
        } = changes
        else {
            return Ok(None);
        };
        let mut index_changes = Vec::with_capacity(affected_pages.len() + affected_tags.len());
        for page_id in affected_pages {
            match self.page_snapshot(page_id) {
                Ok(page) => index_changes.push(IndexChange::Upsert(IndexUnit::Page(page))),
                Err(CoreError::PageNotFound(_)) | Err(CoreError::PageDeleted(_)) => {
                    index_changes.push(IndexChange::Remove(IndexUnitId::Page(page_id.clone())));
                }
                Err(error) => return Err(error),
            }
        }

        for tag_id in affected_tags {
            let mut quarantined = Vec::new();
            if let Some(tag) = tag_snapshot_by_id(&self.doc, tag_id, &mut quarantined)? {
                index_changes.push(IndexChange::Upsert(IndexUnit::Tag(tag)));
            } else {
                index_changes.push(IndexChange::Remove(IndexUnitId::Tag(tag_id.clone())));
            }
        }
        Ok(Some(IndexDelta::new(self.frontier(), index_changes)))
    }

    /// Streams the validated projection units without materializing a complete
    /// `GraphSnapshot`. Tags are emitted first, followed by live pages in ID
    /// order; each page owns its complete visible block tree.
    pub fn index_units(
        &self,
    ) -> Result<impl Iterator<Item = Result<IndexUnit, CoreError>> + '_, CoreError> {
        let mut quarantined = Vec::new();
        let tags = tag_snapshots(&self.doc, &mut quarantined)?;
        let page_ids = entity::records(&self.doc)
            .into_iter()
            .map(|record| record.page_id())
            .collect::<BTreeSet<_>>();

        let tag_units = tags.into_iter().map(|tag| Ok(IndexUnit::Tag(tag)));
        let page_units = page_ids.into_iter().filter_map(move |page_id| {
            match self.projection_page_snapshot(&page_id) {
                Ok(Some(page)) => Some(Ok(IndexUnit::Page(page))),
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            }
        });
        Ok(tag_units.chain(page_units))
    }

    pub fn canonical_json(&self) -> Result<String, CoreError> {
        Ok(serde_json::to_string(&self.snapshot()?)?)
    }

    pub fn fingerprint(&self) -> Result<String, CoreError> {
        let digest = Sha256::digest(self.canonical_json()?.as_bytes());
        Ok(hex::encode(digest))
    }
}

pub(crate) struct ProjectedGraph {
    pub(crate) pages: BTreeMap<PageId, PageSnapshot>,
    pub(crate) page_directory: Vec<PageDirectoryEntry>,
    pub(crate) tags: Vec<TagSnapshot>,
    pub(crate) settings: GraphSettings,
    pub(crate) conflicts: Vec<GraphConflict>,
    pub(crate) quarantined: Vec<String>,
}
