//! What a local command or a remote import changed, in projection units.
//!
//! The tracker records Loro events while a change is applied, and reads their
//! paths through the one schema path classifier the import validator uses.

use crate::{
    command::tree_id,
    core::{CoreExecution, GraphCore},
    project::{ProjectionDiagnostics, materialize_block_content, project_bag_child},
    schema::{
        entity::{self, EntityRecord},
        keys::{builtin, node, record},
        path::{self, Location, Within},
        walk::block_id,
    },
};
use domain::{
    BlockContentUpdate, BlockId, ContentRangeChange, GraphChanges, OutlineOwner, PageId,
    PropertyOwner, TagId,
};
use loro::{ContainerID, ContainerTrait, Index, LoroDoc, Subscription, TextDelta, event::Diff};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::{Arc, Mutex},
};

/// Projection publication units affected by one local command or remote
/// import. An unclassifiable relevant diff requests a safe full rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphChangeSet {
    Incremental {
        pages: BTreeSet<PageId>,
        tags: BTreeSet<TagId>,
        /// Whether anything outside an outline changed: a header, a name, the
        /// set of entities, or graph settings.
        summary: bool,
    },
    Rebuild,
}

impl Default for GraphChangeSet {
    fn default() -> Self {
        Self::Incremental {
            pages: BTreeSet::new(),
            tags: BTreeSet::new(),
            summary: false,
        }
    }
}

impl GraphChangeSet {
    pub fn is_rebuild(&self) -> bool {
        matches!(self, Self::Rebuild)
    }

    pub fn pages(&self) -> Option<&BTreeSet<PageId>> {
        match self {
            Self::Incremental { pages, .. } => Some(pages),
            Self::Rebuild => None,
        }
    }

    pub fn tags(&self) -> Option<&BTreeSet<TagId>> {
        match self {
            Self::Incremental { tags, .. } => Some(tags),
            Self::Rebuild => None,
        }
    }

    fn require_rebuild(&mut self) {
        *self = Self::Rebuild;
    }

    fn include_owner(&mut self, owner: OutlineOwner) {
        if let Self::Incremental { pages, tags, .. } = self {
            match owner {
                OutlineOwner::Page { id } => {
                    pages.insert(id);
                }
                OutlineOwner::Tag { id } => {
                    tags.insert(id);
                }
            }
        }
    }

    pub(crate) fn include_summary(&mut self) {
        if let Self::Incremental { summary, .. } = self {
            *summary = true;
        }
    }

    pub(crate) fn changes_summary(&self) -> bool {
        match self {
            Self::Incremental { summary, .. } => *summary,
            Self::Rebuild => true,
        }
    }
}

/// Text range changes per block, in Unicode scalars.
pub(crate) type ContentMappings = BTreeMap<(OutlineOwner, BlockId), Vec<ContentRangeChange>>;

#[derive(Debug, Clone)]
struct CapturedChange {
    target: ContainerID,
    path: Vec<(ContainerID, Index)>,
    map_keys: Vec<String>,
    text: Option<Vec<TextDelta>>,
    unknown: bool,
}

/// The live record a located path passes through, if it is still current.
fn current_record(doc: &LoroDoc, id: &str, container: &ContainerID) -> Option<EntityRecord> {
    entity::get(doc, id).filter(|record| record.container_id() == *container)
}

pub(crate) struct ChangeTracker {
    captured: Arc<Mutex<Vec<CapturedChange>>>,
    subscription: Subscription,
}

impl ChangeTracker {
    pub(crate) fn new(doc: &LoroDoc) -> Self {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let callback_captured = Arc::clone(&captured);
        let subscription = doc.subscribe_root(Arc::new(move |event| {
            let mut batch = callback_captured
                .lock()
                .expect("projection change tracker mutex poisoned");
            for change in event.events {
                let map_keys = match &change.diff {
                    Diff::Map(delta) => delta.updated.keys().map(|key| key.to_string()).collect(),
                    _ => Vec::new(),
                };
                batch.push(CapturedChange {
                    target: change.target.clone(),
                    path: change.path.to_vec(),
                    map_keys,
                    text: match change.diff {
                        Diff::Text(delta) => Some(delta.clone()),
                        _ => None,
                    },
                    unknown: change.is_unknown,
                });
            }
        }));
        Self {
            captured,
            subscription,
        }
    }

    /// `written` limits mappings to text containers an operation wrote; `None`
    /// trusts every text event.
    pub(crate) fn content_mappings(
        &self,
        doc: &LoroDoc,
        written: Option<&HashSet<ContainerID>>,
    ) -> ContentMappings {
        let captured = self
            .captured
            .lock()
            .expect("projection change tracker mutex poisoned");
        let mut mappings = ContentMappings::new();
        for change in captured.iter() {
            let Some(delta) = &change.text else { continue };
            if change.unknown || written.is_some_and(|written| !written.contains(&change.target)) {
                continue;
            }
            let Location::Record {
                id,
                container,
                within: Within::BlockContent(node),
                ..
            } = path::locate(&change.path)
            else {
                continue;
            };
            let Some(record) = current_record(doc, id, container) else {
                continue;
            };
            let mapping = mappings
                .entry((record.owner(), block_id(node)))
                .or_default();
            // The Rust `loro` dependency does not enable loro-internal's `wasm`
            // feature: event positions are Unicode scalars on both platforms.
            let mut index = 0;
            for part in delta {
                match part {
                    TextDelta::Retain { retain, .. } => index += retain,
                    TextDelta::Insert { insert, .. } => {
                        let length = insert.chars().count();
                        mapping.push(ContentRangeChange {
                            index,
                            delete: 0,
                            insert: length,
                        });
                        index += length;
                    }
                    TextDelta::Delete { delete } => mapping.push(ContentRangeChange {
                        index,
                        delete: *delete,
                        insert: 0,
                    }),
                }
            }
        }
        mappings
    }

    pub(crate) fn finish(self, doc: &LoroDoc) -> GraphChangeSet {
        drop(self.subscription);
        let captured = self
            .captured
            .lock()
            .expect("projection change tracker mutex poisoned");
        let mut result = GraphChangeSet::default();
        let created: BTreeSet<_> = captured
            .iter()
            .filter(|change| matches!(path::locate(&change.path), Location::Home(_)))
            .flat_map(|change| change.map_keys.iter().cloned())
            .collect();
        for change in captured.iter() {
            if change.unknown {
                result.require_rebuild();
                continue;
            }
            let location = path::locate(&change.path);
            // Everything an outline holds is outline news. The `updated-at`
            // stamp every edit leaves on its document is not summary news
            // either; like typing, it reaches the reader with the next
            // summary read.
            let in_outline = matches!(
                location,
                Location::Record {
                    within: Within::Outline
                        | Within::Block(_)
                        | Within::BlockContent(_)
                        | Within::OutlineOther,
                    ..
                }
            );
            let stamp = path::passes_key(&change.path, builtin::UPDATED_AT)
                || (!change.map_keys.is_empty()
                    && change.map_keys.iter().all(|key| key == builtin::UPDATED_AT));
            if !in_outline && !stamp {
                result.include_summary();
            }
            match location {
                Location::Home(_) => {
                    for id in &change.map_keys {
                        match entity::get(doc, id) {
                            Some(record) => result.include_owner(record.owner()),
                            None => result.require_rebuild(),
                        }
                    }
                }
                Location::Record {
                    id,
                    container,
                    within,
                    ..
                } => {
                    let Some(record) = current_record(doc, id, container) else {
                        continue;
                    };
                    let register_changed = |key: &str| {
                        within == Within::Record
                            && change.map_keys.iter().any(|changed| changed == key)
                    };
                    let renamed = register_changed(record::NAME)
                        || record
                            .title_text()
                            .is_some_and(|text| text.id() == change.target);
                    // A name or kind change moves the record across the
                    // name space and the page and tag lists.
                    if !created.contains(id) && (renamed || register_changed(record::KIND)) {
                        result.require_rebuild();
                    }
                    result.include_owner(record.owner());
                }
                Location::Meta | Location::Settings | Location::Unclassified => {}
            }
        }
        result
    }
}

impl GraphCore {
    pub fn publication(&self, execution: &CoreExecution) -> GraphChanges {
        let blocks = self.content_publication(&execution.content_mappings);
        if execution.content_only && !blocks.is_empty() {
            return GraphChanges::Content { blocks };
        }
        self.refresh_publication(&execution.changes, blocks)
    }

    pub(crate) fn refresh_publication(
        &self,
        changes: &GraphChangeSet,
        blocks: Vec<BlockContentUpdate>,
    ) -> GraphChanges {
        let outlines = match changes {
            GraphChangeSet::Rebuild => None,
            GraphChangeSet::Incremental { pages, tags, .. } => Some(
                pages
                    .iter()
                    .cloned()
                    .map(|id| OutlineOwner::Page { id })
                    .chain(tags.iter().cloned().map(|id| OutlineOwner::Tag { id }))
                    .collect(),
            ),
        };
        GraphChanges::Refresh {
            outlines,
            blocks,
            summary: changes.changes_summary(),
        }
    }

    pub(crate) fn content_publication(
        &self,
        mappings: &ContentMappings,
    ) -> Vec<BlockContentUpdate> {
        let mut diagnostics = ProjectionDiagnostics::default();
        mappings
            .iter()
            .filter_map(|((owner, block_id), mapping)| {
                // A structural transaction may remove a text target after editing it.
                let text = self.block_text(owner, block_id).ok()?;
                let (markdown, page_references, content) = materialize_block_content(
                    &text,
                    &self.doc,
                    block_id.as_str(),
                    &mut diagnostics.quarantined,
                );
                let meta = self
                    .outline(owner)
                    .ok()?
                    .get_meta(tree_id(block_id).ok()?)
                    .ok()?;
                let property_owner = PropertyOwner::Block {
                    owner: owner.clone(),
                    id: block_id.clone(),
                };
                let (properties, _) = project_bag_child(
                    &meta,
                    node::PROPERTIES,
                    Some(&property_owner),
                    &mut diagnostics,
                );
                Some(BlockContentUpdate {
                    owner: owner.clone(),
                    block_id: block_id.clone(),
                    content,
                    markdown,
                    page_references,
                    properties,
                    mapping: mapping.clone(),
                })
            })
            .collect()
    }
}
