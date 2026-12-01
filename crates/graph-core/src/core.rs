mod outline;
mod transition;

use self::transition::{CreationSlot, NormalizedTransition};
use crate::schema::{
    self,
    entity::{self, EntityRecord},
    field::{self},
    keys::{builtin, meta, node, record, root, settings},
    query_doc::{self, replace_text},
    raw::{as_map, as_tree, child_map},
    walk,
};
use crate::{
    SemanticEvent,
    changes::{ChangeTracker, ContentMappings, GraphChangeSet},
    document::validate_causal_document,
    policy::{self, NameIndex},
    project::{decode_bag, decode_query_document, derived_query_source, graph_settings_snapshot},
};
use domain::{
    BlockId, BlockSnapshot, Cardinality, Command, CommandEnvelope, CommandId, CommandResult,
    DefaultQueryId, EntityId, EntityKind, GraphChanges, GraphId, HistoryEffect, HistoryScope,
    MAX_QUERY_SOURCE_BYTES, OUTLINE_FRAGMENT_KIND, OUTLINE_FRAGMENT_VERSION, OutlineFragment,
    OutlineFragmentItem, OutlineFragmentPage, OutlineItem, OutlineOwner, PageId,
    PropertyCopyPolicy, PropertyDocument, PropertyError, PropertyKey, PropertyOwner,
    PropertyTarget, PropertyType, PropertyValue, QUERY_DOCUMENT_SCHEMA, QUERY_DOCUMENT_VERSION,
    QUERY_PROPERTY_KEY, QueryDefinition, QueryOwner, QueryView, TagId, property_copy_policy,
    validate_property_field, validate_property_write,
};
use loro::{
    ExportMode, ID, IdSpan, LoroDoc, LoroEncodeError, LoroError, LoroMap, LoroText, LoroTree,
    LoroValue, TreeID, TreeParentId, UndoManager, ValueOrContainer, VersionVector,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use thiserror::Error;

pub use domain::SCHEMA_VERSION;

/// Encoded causal baseline for a replica that has no operations yet.
pub fn empty_version_vector() -> Vec<u8> {
    VersionVector::default().encode()
}
const IDEMPOTENCY_CAPACITY: usize = 1024;

#[derive(Debug)]
pub(crate) enum PreparedCommandKind {
    Transition(Box<NormalizedTransition>),
    Batch { commands: Vec<Command> },
}

#[derive(Debug)]
pub(crate) struct PreparedBatch {
    affected_outlines: Vec<OutlineOwner>,
}

#[derive(Debug)]
pub(crate) struct PreparedCommand {
    kind: PreparedCommandKind,
    history: HistoryPlan,
}

impl PreparedCommand {
    fn semantic(&self) -> SemanticEvent {
        match &self.kind {
            PreparedCommandKind::Transition(transition) => transition.semantic(),
            PreparedCommandKind::Batch { .. } => SemanticEvent::CommandBatchApplied,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct HistoryEntry {
    scope: HistoryScope,
    affected_outlines: Vec<OutlineOwner>,
    undo_candidates: Vec<HistoryTarget>,
    redo_candidates: Vec<HistoryTarget>,
}

#[derive(Debug, Clone)]
pub(crate) enum HistoryTarget {
    Entity(EntityId),
    BlockPosition {
        owner: OutlineOwner,
        parent: Option<BlockId>,
        index: usize,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct HistoryPlan {
    entry: HistoryEntry,
    redo_created_block: bool,
    redo_created_page: bool,
}

#[derive(Debug)]
pub(crate) struct FragmentResolution {
    tags: BTreeMap<TagId, TagId>,
    pages: BTreeMap<PageId, PageId>,
    new_tags: Vec<(TagId, String)>,
    new_pages: Vec<(PageId, OutlineFragmentPage)>,
}

pub(crate) trait InsertableOutlineItem {
    fn depth(&self) -> usize;
    fn markdown(&self) -> &str;
}

impl InsertableOutlineItem for OutlineItem {
    fn depth(&self) -> usize {
        self.depth
    }

    fn markdown(&self) -> &str {
        &self.markdown
    }
}

impl InsertableOutlineItem for OutlineFragmentItem {
    fn depth(&self) -> usize {
        self.depth
    }

    fn markdown(&self) -> &str {
        &self.markdown
    }
}

pub(crate) struct OutlineInsertion<'a, T> {
    owner: &'a OutlineOwner,
    parent: Option<&'a BlockId>,
    index: usize,
    replace: Option<&'a BlockId>,
    items: &'a [T],
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum HistoryDirection {
    Undo,
    Redo,
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("command targets graph {actual}, runtime owns {expected}")]
    WrongGraph { expected: GraphId, actual: GraphId },
    #[error("page does not exist: {0}")]
    PageNotFound(PageId),
    #[error("page is deleted: {0}")]
    PageDeleted(PageId),
    #[error("tag does not exist: {0}")]
    TagNotFound(TagId),
    #[error("tag is deleted: {0}")]
    TagDeleted(TagId),
    #[error("invalid command batch: {0}")]
    InvalidBatch(String),
    #[error("page name already exists: {name} (page {existing})")]
    PageNameConflict { name: String, existing: PageId },
    #[error("tag name already exists: {name} (tag {existing})")]
    TagNameConflict { name: String, existing: TagId },
    #[error("{entity} name must not be empty")]
    EmptyName { entity: &'static str },
    #[error("block does not exist or is deleted: {0}")]
    BlockNotFound(BlockId),
    #[error("first sibling cannot be indented")]
    FirstSiblingIndent,
    #[error("root block cannot be outdented")]
    RootBlockOutdent,
    #[error("invalid block hierarchy: {0}")]
    InvalidHierarchy(String),
    #[error("text exceeds the resource limit")]
    TextTooLong,
    #[error("property validation failed: {0}")]
    Property(#[from] PropertyError),
    #[error("invalid property encoding: {0}")]
    PropertyEncoding(#[from] serde_json::Error),
    #[error("Loro operation failed: {0}")]
    Loro(#[from] LoroError),
    #[error("Loro export failed: {0}")]
    Encode(#[from] LoroEncodeError),
    #[error("snapshot graph id is missing or does not match")]
    SnapshotGraphMismatch,
    #[error("clone target graph id must differ from its source")]
    CloneTargetMatchesSource,
    #[error("unsupported schema version {0}")]
    UnsupportedSchema(i64),
    #[error("invalid schema metadata: {0}")]
    InvalidSchemaMetadata(&'static str),
    #[error("local history metadata is not aligned with the undo manager")]
    HistoryMetadataMismatch,
    #[error("Loro update is missing causal dependencies")]
    MissingDependencies,
}

impl CoreError {
    /// The stable code a port reports this error under.
    pub fn port_code(&self) -> domain::CorePortErrorCode {
        use domain::CorePortErrorCode as Code;
        match self {
            Self::WrongGraph { .. } => Code::WrongGraph,
            Self::UnsupportedSchema(_) => Code::UnsupportedSchema,
            Self::PageNameConflict { .. } => Code::PageNameConflict,
            Self::TagNameConflict { .. } => Code::TagNameConflict,
            Self::FirstSiblingIndent => Code::FirstSiblingIndent,
            Self::RootBlockOutdent => Code::RootBlockOutdent,
            Self::PageNotFound(_)
            | Self::PageDeleted(_)
            | Self::TagNotFound(_)
            | Self::TagDeleted(_)
            | Self::BlockNotFound(_) => Code::TargetMissing,
            _ => Code::InvalidRequest,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoreExecution {
    pub result: CommandResult,
    pub update: Vec<u8>,
    pub semantic: SemanticEvent,
    pub changes: GraphChangeSet,
    pub(crate) content_only: bool,
    pub(crate) content_mappings: ContentMappings,
}

/// Mutation-local bookkeeping used while applying a prepared command.
///
/// `changed` controls internal follow-up work such as timestamps and batch
/// aggregation. It is deliberately not part of `CommandResult`: exported
/// update bytes are the sole authority at the core boundary.
#[derive(Debug, Default)]
pub(crate) struct MutationOutcome {
    created_page: Option<PageId>,
    created_block: Option<BlockId>,
    created_tag: Option<TagId>,
    changed: bool,
}

impl MutationOutcome {
    fn merge(&mut self, nested: Self) {
        self.created_page = self.created_page.take().or(nested.created_page);
        self.created_block = self.created_block.take().or(nested.created_block);
        self.created_tag = self.created_tag.take().or(nested.created_tag);
        self.changed |= nested.changed;
    }

    fn into_result(
        self,
        command_id: CommandId,
        history_effect: Option<HistoryEffect>,
    ) -> CommandResult {
        CommandResult {
            command_id,
            created_page: self.created_page,
            created_block: self.created_block,
            created_tag: self.created_tag,
            history_effect,
        }
    }
}

pub struct GraphCore {
    pub(crate) graph_id: GraphId,
    pub(crate) doc: LoroDoc,
    undo: UndoManager,
    command_results: BTreeMap<String, CommandResult>,
    command_order: VecDeque<String>,
    undo_history: Vec<HistoryEntry>,
    redo_history: Vec<HistoryEntry>,
}

impl HistoryPlan {
    fn finish(mut self, outcome: &MutationOutcome, core: &GraphCore) -> HistoryEntry {
        if self.redo_created_block
            && let Some(block_id) = &outcome.created_block
            && let Some(owner) = self.entry.affected_outlines.first()
        {
            let target = core
                .outline_state(owner)
                .ok()
                .and_then(|state| {
                    let parent = state.parents.get(block_id)?.clone();
                    let index = state
                        .children
                        .get(&parent)?
                        .iter()
                        .position(|item| item == block_id)?;
                    Some(HistoryTarget::BlockPosition {
                        owner: owner.clone(),
                        parent,
                        index,
                    })
                })
                .unwrap_or_else(|| {
                    HistoryTarget::Entity(EntityId::Block {
                        owner: owner.clone(),
                        id: block_id.clone(),
                    })
                });
            self.entry.redo_candidates.insert(0, target);
        }
        if self.redo_created_page
            && let Some(page_id) = &outcome.created_page
        {
            self.entry.redo_candidates.insert(
                0,
                HistoryTarget::Entity(EntityId::Page {
                    id: page_id.clone(),
                }),
            );
        }
        self.entry
    }
}

/// Commit origin of changes a view makes on the reader's behalf.
const VIEW_ORIGIN: &str = "view:ensure";

fn local_undo(doc: &LoroDoc) -> UndoManager {
    let mut undo = UndoManager::new(doc);
    undo.add_exclude_origin_prefix(VIEW_ORIGIN);
    undo
}

impl GraphCore {
    pub fn new(graph_id: GraphId, peer_id: u64, now: &str) -> Result<Self, CoreError> {
        let doc = schema::doc::create(&graph_id, peer_id, now)?;
        let undo = local_undo(&doc);
        Ok(Self {
            graph_id,
            doc,
            undo,
            command_results: BTreeMap::new(),
            command_order: VecDeque::new(),
            undo_history: Vec::new(),
            redo_history: Vec::new(),
        })
    }

    pub fn from_snapshot(
        graph_id: GraphId,
        peer_id: u64,
        snapshot: &[u8],
    ) -> Result<Self, CoreError> {
        let mut core = Self::from_unvalidated_snapshot(graph_id, peer_id, snapshot)?;
        core.finish_recovery()?;
        Ok(core)
    }

    /// Loads a persistence Base without validating it on its own. The caller
    /// stages the complete Tail and calls `finish_recovery`, which validates the
    /// result once. If that fails, recovery restarts from
    /// `from_recovery_snapshot`, which can tell which record is invalid.
    pub fn from_unvalidated_snapshot(
        graph_id: GraphId,
        peer_id: u64,
        snapshot: &[u8],
    ) -> Result<Self, CoreError> {
        let doc = schema::doc::open(snapshot, peer_id)?;
        let undo = local_undo(&doc);
        Ok(Self {
            graph_id,
            doc,
            undo,
            command_results: BTreeMap::new(),
            command_order: VecDeque::new(),
            undo_history: Vec::new(),
            redo_history: Vec::new(),
        })
    }

    /// Loads a persistence Base. Recovery adapters must
    /// replay the complete durable Tail with `import_recovery_update`, then
    /// call `finish_recovery` before exposing the graph to normal reads or
    /// writes.
    pub fn from_recovery_snapshot(
        graph_id: GraphId,
        peer_id: u64,
        snapshot: &[u8],
    ) -> Result<Self, CoreError> {
        let core = Self::from_unvalidated_snapshot(graph_id, peer_id, snapshot)?;
        verify_schema(&core.doc, &core.graph_id)?;
        Ok(core)
    }

    /// Replays a durable Tail while preserving current-schema invariants.
    pub fn import_recovery_update(&mut self, update: &[u8]) -> Result<(), CoreError> {
        let candidate = schema::doc::fork(&self.doc)?;
        let status = candidate.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        verify_schema(&candidate, &self.graph_id)?;

        let status = self.doc.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        Ok(())
    }

    /// Stages one checksummed Tail update for the recovery fast path.
    ///
    /// The persistence adapter owns the surrounding transaction: it builds a
    /// disposable core from the selected Base, stages the complete Tail, then
    /// calls `finish_recovery` once. If either import or final validation fails,
    /// the adapter discards this core and replays through
    /// `import_recovery_update` to identify the first invalid record.
    pub fn stage_recovery_update(&mut self, update: &[u8]) -> Result<(), CoreError> {
        let status = self.doc.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        Ok(())
    }

    /// Validates Base+Tail and starts a fresh undo epoch.
    pub fn finish_recovery(&mut self) -> Result<(), CoreError> {
        // Validation only reads, so a failure leaves the document as staged.
        verify_schema(&self.doc, &self.graph_id)?;
        schema::doc::enable_outlines(&self.doc);
        self.reset_local_history();
        Ok(())
    }

    pub fn graph_id(&self) -> &GraphId {
        &self.graph_id
    }

    /// Starts a new session-local undo boundary at the document's current
    /// frontier. Persistence recovery must call this only after the complete
    /// Base+Tail has been replayed: imported operations from this replica are
    /// durable graph state, not commands from the newly opened session.
    pub fn reset_local_history(&mut self) {
        self.undo = local_undo(&self.doc);
        self.undo_history.clear();
        self.redo_history.clear();
    }

    /// Restores the exact pre-command document after a history operation was
    /// rejected. Loro has no transactional undo preview; replacing the fork
    /// prevents compensating undo/redo operations from leaking into the local
    /// causal frontier. The rare rejection deliberately starts a fresh history
    /// boundary because Loro's old stacks are bound to the discarded document.
    pub(crate) fn restore_history_backup(&mut self, backup: LoroDoc) {
        self.doc = backup;
        self.reset_local_history();
    }

    pub fn execute(
        &mut self,
        envelope: CommandEnvelope,
        now: &str,
    ) -> Result<CoreExecution, CoreError> {
        if envelope.graph_id != self.graph_id {
            return Err(CoreError::WrongGraph {
                expected: self.graph_id.clone(),
                actual: envelope.graph_id,
            });
        }
        if let Some(result) = self.command_results.get(envelope.command_id.as_str()) {
            return Ok(CoreExecution {
                result: result.clone(),
                update: Vec::new(),
                semantic: SemanticEvent::CommandDeduplicated,
                changes: GraphChangeSet::default(),
                content_only: false,
                content_mappings: ContentMappings::new(),
            });
        }

        let before = self.doc.oplog_vv();
        let semantic;
        let mut history_plan = None;
        let mut outcome = MutationOutcome::default();
        let mut history_effect = None;
        let mut content_only = false;
        let change_tracker = ChangeTracker::new(&self.doc);

        match &envelope.command {
            Command::Undo => {
                semantic = SemanticEvent::LocalUndo;
                if self.undo_history.is_empty() {
                    if self.undo.can_undo() {
                        self.reset_local_history();
                        return Err(CoreError::HistoryMetadataMismatch);
                    }
                    self.doc.commit();
                    let changes = change_tracker.finish(&self.doc);
                    let result = outcome.into_result(envelope.command_id.clone(), None);
                    self.remember(envelope.command_id.as_str(), result.clone());
                    return Ok(CoreExecution {
                        result,
                        update: Vec::new(),
                        semantic,
                        changes,
                        content_only: false,
                        content_mappings: ContentMappings::new(),
                    });
                }
                if !self.undo.can_undo() {
                    self.reset_local_history();
                    return Err(CoreError::HistoryMetadataMismatch);
                }
                let backup = schema::doc::fork(&self.doc)?;
                let changed = match self.undo.undo() {
                    Ok(changed) => changed,
                    Err(error) => {
                        self.restore_history_backup(backup);
                        return Err(error.into());
                    }
                };
                if !changed {
                    self.restore_history_backup(backup);
                    return Err(CoreError::HistoryMetadataMismatch);
                }
                if let Err(error) = policy::check_live_names(&self.doc) {
                    self.restore_history_backup(backup);
                    return Err(error);
                }
                let entry = self
                    .undo_history
                    .pop()
                    .expect("history metadata was checked before undo");
                history_effect = Some(self.history_effect(&entry, HistoryDirection::Undo));
                self.redo_history.push(entry);
                self.doc.commit();
            }
            Command::Redo => {
                semantic = SemanticEvent::LocalRedo;
                if self.redo_history.is_empty() {
                    if self.undo.can_redo() {
                        self.reset_local_history();
                        return Err(CoreError::HistoryMetadataMismatch);
                    }
                    self.doc.commit();
                    let changes = change_tracker.finish(&self.doc);
                    let result = outcome.into_result(envelope.command_id.clone(), None);
                    self.remember(envelope.command_id.as_str(), result.clone());
                    return Ok(CoreExecution {
                        result,
                        update: Vec::new(),
                        semantic,
                        changes,
                        content_only: false,
                        content_mappings: ContentMappings::new(),
                    });
                }
                if !self.undo.can_redo() {
                    self.reset_local_history();
                    return Err(CoreError::HistoryMetadataMismatch);
                }
                let backup = schema::doc::fork(&self.doc)?;
                let changed = match self.undo.redo() {
                    Ok(changed) => changed,
                    Err(error) => {
                        self.restore_history_backup(backup);
                        return Err(error.into());
                    }
                };
                if !changed {
                    self.restore_history_backup(backup);
                    return Err(CoreError::HistoryMetadataMismatch);
                }
                if let Err(error) = policy::check_live_names(&self.doc) {
                    self.restore_history_backup(backup);
                    return Err(error);
                }
                let entry = self
                    .redo_history
                    .pop()
                    .expect("history metadata was checked before redo");
                history_effect = Some(self.history_effect(&entry, HistoryDirection::Redo));
                self.undo_history.push(entry);
                self.doc.commit();
            }
            command => {
                let prepared = self.prepare(command)?;
                if let PreparedCommandKind::Transition(transition) = &prepared.kind {
                    content_only = transition.is_content_only();
                }
                semantic = prepared.semantic();
                // Opening a journal day creates it; that is the view's doing,
                // not an edit for undo to take back.
                let view_owned = matches!(command, Command::EnsureJournal { .. });
                if !view_owned {
                    history_plan = Some(prepared.history.clone());
                }
                self.undo.group_start()?;
                self.doc.set_next_commit_origin(if view_owned {
                    VIEW_ORIGIN
                } else {
                    "local:command"
                });
                self.doc
                    .set_next_commit_message(envelope.command_id.as_str());
                self.doc
                    .get_map(root::META)
                    .insert(meta::SCHEMA_VERSION, i64::from(SCHEMA_VERSION))?;
                let apply_result = self.apply(&prepared, now, &mut outcome);
                if apply_result.is_ok() {
                    self.doc.commit();
                }
                self.undo.group_end();
                apply_result?;
            }
        }

        let content_mappings = change_tracker.content_mappings(&self.doc, None);
        let changes = change_tracker.finish(&self.doc);
        let update = if self.doc.oplog_vv() == before {
            Vec::new()
        } else {
            self.doc.export(ExportMode::updates(&before))?
        };
        if !update.is_empty()
            && let Some(plan) = history_plan
        {
            let entry = plan.finish(&outcome, self);
            self.undo_history.push(entry);
            self.redo_history.clear();
        }
        let result = outcome.into_result(envelope.command_id.clone(), history_effect);
        self.remember(envelope.command_id.as_str(), result.clone());
        Ok(CoreExecution {
            result,
            update,
            semantic,
            changes,
            content_only,
            content_mappings,
        })
    }

    pub fn import_remote(&mut self, update: &[u8]) -> Result<(), CoreError> {
        self.import_remote_with_changes(update).map(|_| ())
    }

    pub fn import_remote_with_changes(
        &mut self,
        update: &[u8],
    ) -> Result<GraphChangeSet, CoreError> {
        self.import_remote_with_publication(update)
            .map(|(changes, _)| changes)
    }

    pub fn import_remote_with_publication(
        &mut self,
        update: &[u8],
    ) -> Result<(GraphChangeSet, GraphChanges), CoreError> {
        self.validate_remote(update)?;

        let change_tracker = ChangeTracker::new(&self.doc);
        self.doc.set_next_commit_origin("remote:import");
        let status = self.doc.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        // A remote tree op concurrent with a local block creation makes Loro
        // replay that creation and resend the block's text as one full insert,
        // although no imported op touched it.
        let written: HashSet<_> = status
            .success
            .iter()
            .flat_map(|(peer, (start, end))| {
                self.doc
                    .get_changed_containers_in(ID::new(*peer, *start), (end - start) as usize)
            })
            .collect();
        let mappings = change_tracker.content_mappings(&self.doc, Some(&written));
        let mut changes = change_tracker.finish(&self.doc);
        // Merged text can cross its limit without either side exceeding it,
        // which the summary reports as a conflict.
        changes.include_summary();
        let publication = self.refresh_publication(&changes, self.content_publication(&mappings));
        Ok((changes, publication))
    }

    /// Validates a remote update without mutating canonical state.
    pub fn validate_remote(&self, update: &[u8]) -> Result<(), CoreError> {
        self.validated_remote_candidate_doc(update).map(|_| ())
    }

    pub(crate) fn validated_remote_candidate_doc(
        &self,
        update: &[u8],
    ) -> Result<LoroDoc, CoreError> {
        // Validate on a deep fork first: a rejected remote update must not
        // partially enter the canonical document. A fork receives a new random
        // peer, so restore the live server/client peer before it can be adopted.
        let candidate = schema::doc::fork(&self.doc)?;
        let status = candidate.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        verify_schema(&candidate, &self.graph_id)?;
        // Outlines the update created are enabled for the adopting replica.
        schema::doc::enable_outlines(&candidate);
        Ok(candidate)
    }

    pub fn export_snapshot(&self) -> Result<Vec<u8>, CoreError> {
        Ok(self.doc.export(ExportMode::Snapshot)?)
    }

    /// Exports the current state as a garbage-collected persistence baseline.
    ///
    /// Unlike `export_snapshot`, this intentionally drops operation history
    /// before the current frontier. It is suitable for a local recovery
    /// checkpoint only when the caller owns the history-retention decision.
    /// Synced replicas must use a server-approved history frontier instead of
    /// compacting independently.
    pub fn export_gc_checkpoint(&self) -> Result<Vec<u8>, CoreError> {
        let frontiers = self.doc.oplog_frontiers();
        Ok(self.doc.export(ExportMode::shallow_snapshot(&frontiers))?)
    }

    /// Creates an independent graph baseline with a new graph and replica
    /// identity while retaining every current CRDT container, including soft
    /// deleted entities and forward-compatible property data.
    ///
    /// Stable entity IDs remain stable across a copy. The new graph ID keeps
    /// the replica outside the source graph's sync unit, and the shallow export
    /// intentionally starts the copy at a fresh history-retention boundary.
    pub fn export_clone_snapshot(
        &self,
        target_graph_id: GraphId,
        target_peer_id: u64,
    ) -> Result<Vec<u8>, CoreError> {
        let source_graph_id = self.graph_id.clone();
        if target_graph_id == source_graph_id {
            return Err(CoreError::CloneTargetMatchesSource);
        }
        let baseline = self.export_gc_checkpoint()?;
        let doc = schema::doc::open(&baseline, target_peer_id)?;
        rewrite_graph_scoped_query_iris(&doc, &source_graph_id, &target_graph_id)?;
        doc.get_map(root::META)
            .insert(meta::GRAPH_ID, target_graph_id.as_str())?;
        doc.set_next_commit_origin("system:clone");
        doc.set_next_commit_message("clone graph into a new identity");
        doc.commit();
        verify_schema(&doc, &target_graph_id)?;
        let frontiers = doc.oplog_frontiers();
        Ok(doc.export(ExportMode::shallow_snapshot(&frontiers))?)
    }

    pub fn export_all(&self) -> Result<Vec<u8>, CoreError> {
        Ok(self.doc.export(ExportMode::all_updates())?)
    }

    /// Encodes the Loro version vector used as the CRDT synchronization truth.
    /// Durable transport cursors deliberately do not participate in this value.
    pub fn version_vector(&self) -> Vec<u8> {
        self.doc.oplog_vv().encode()
    }

    /// Validates only the binary encoding of a Loro version vector without
    /// exporting or allocating a missing-update payload.
    pub fn validate_version_vector(&self, encoded: &[u8]) -> Result<(), CoreError> {
        VersionVector::decode(encoded)?;
        Ok(())
    }

    /// Exports operations absent from an encoded remote Loro version vector.
    pub fn export_updates_since(&self, encoded: &[u8]) -> Result<Vec<u8>, CoreError> {
        let version = VersionVector::decode(encoded)?;
        Ok(self.doc.export(ExportMode::updates(&version))?)
    }

    /// Re-exports the operations of several updates as one, or `None` when
    /// this replica no longer holds all of them.
    pub fn merge_updates<'a>(
        &self,
        updates: impl IntoIterator<Item = &'a [u8]>,
    ) -> Result<Option<Vec<u8>>, CoreError> {
        let held = self.doc.oplog_vv();
        let trimmed = self.doc.shallow_since_vv();
        let mut spans = Vec::new();
        for update in updates {
            let meta = LoroDoc::decode_import_blob_meta(update, false)?;
            for (&peer, &end) in meta.partial_end_vv.iter() {
                let start = meta.partial_start_vv.get(&peer).copied().unwrap_or(0);
                if start >= end {
                    continue;
                }
                // Export silently omits spans the oplog lacks.
                if held.get(&peer).copied().unwrap_or(0) < end
                    || trimmed.get(&peer).copied().unwrap_or(0) > start
                {
                    return Ok(None);
                }
                spans.push(IdSpan::new(peer, start, end));
            }
        }
        Ok(Some(self.doc.export(ExportMode::updates_in_range(spans))?))
    }

    pub fn frontier(&self) -> String {
        let mut ids = self
            .doc
            .state_frontiers()
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>();
        ids.sort();
        ids.join(",")
    }

    pub(crate) fn remember(&mut self, id: &str, result: CommandResult) {
        if self.command_results.contains_key(id) {
            return;
        }
        self.command_results.insert(id.to_owned(), result);
        self.command_order.push_back(id.to_owned());
        if self.command_order.len() > IDEMPOTENCY_CAPACITY
            && let Some(expired) = self.command_order.pop_front()
        {
            self.command_results.remove(&expired);
        }
    }

    /// Turns one user intent into the complete, immutable work description the
    /// transaction will consume. User-rejectable checks and structural reads
    /// happen here exactly once; history and mutation never re-plan against a
    /// subtly different view of the document.
    pub(crate) fn prepare(&self, command: &Command) -> Result<PreparedCommand, CoreError> {
        match command {
            Command::Batch { commands } => {
                if commands.is_empty() || commands.len() > policy::MAX_BATCH_COMMANDS {
                    return Err(CoreError::InvalidBatch(format!(
                        "expected between 1 and {} commands",
                        policy::MAX_BATCH_COMMANDS
                    )));
                }
                let plan = self.prepare_batch(commands)?;
                let mut affected_outlines = plan.affected_outlines.clone();
                affected_outlines.sort();
                affected_outlines.dedup();
                Ok(PreparedCommand {
                    kind: PreparedCommandKind::Batch {
                        commands: commands.to_vec(),
                    },
                    history: HistoryPlan {
                        entry: HistoryEntry {
                            scope: HistoryScope::Graph,
                            affected_outlines,
                            undo_candidates: Vec::new(),
                            redo_candidates: Vec::new(),
                        },
                        redo_created_block: false,
                        redo_created_page: false,
                    },
                })
            }
            Command::Undo | Command::Redo => {
                unreachable!("history commands are handled before preparation")
            }
            _ => {
                let transition = self.prepare_transition(command)?;
                let history = transition.history().clone();
                Ok(PreparedCommand {
                    kind: PreparedCommandKind::Transition(Box::new(transition)),
                    history,
                })
            }
        }
    }

    pub(crate) fn prepare_batch(&self, commands: &[Command]) -> Result<PreparedBatch, CoreError> {
        // Later steps may intentionally target an entity created by an earlier
        // one. Prepare and apply them against a disposable fork in order. Plans
        // may contain fork-local generated TreeIDs, so only portable history
        // scope leaves this validation boundary.
        let mut staged = self.validation_fork()?;
        let mut affected_outlines = Vec::new();
        let mut created_pages = 0;
        let mut created_tags = 0;
        let mut created_blocks = 0;
        for command in commands {
            if matches!(
                command,
                Command::Batch { .. } | Command::Undo | Command::Redo
            ) {
                return Err(CoreError::InvalidBatch(
                    "nested batches and history commands are not allowed".into(),
                ));
            }
            let prepared = staged.prepare(command)?;
            if let PreparedCommandKind::Transition(transition) = &prepared.kind {
                match transition.creation_slot() {
                    Some(CreationSlot::Page) => created_pages += 1,
                    Some(CreationSlot::Block) => created_blocks += 1,
                    Some(CreationSlot::Tag) => created_tags += 1,
                    None => {}
                }
            }
            if created_pages > 1 || created_tags > 1 || created_blocks > 1 {
                return Err(CoreError::InvalidBatch(
                    "at most one page, block, and tag creation may report a result".into(),
                ));
            }
            let mut outcome = MutationOutcome::default();
            affected_outlines.extend(prepared.history.entry.affected_outlines.iter().cloned());
            staged.apply(&prepared, "1970-01-01T00:00:00Z", &mut outcome)?;
            staged.doc.commit();
        }
        Ok(PreparedBatch { affected_outlines })
    }

    pub(crate) fn validation_fork(&self) -> Result<Self, CoreError> {
        let doc = schema::doc::fork(&self.doc)?;
        let undo = local_undo(&doc);
        Ok(Self {
            graph_id: self.graph_id.clone(),
            doc,
            undo,
            command_results: BTreeMap::new(),
            command_order: VecDeque::new(),
            undo_history: Vec::new(),
            redo_history: Vec::new(),
        })
    }

    pub(crate) fn apply(
        &mut self,
        prepared: &PreparedCommand,
        now: &str,
        outcome: &mut MutationOutcome,
    ) -> Result<(), CoreError> {
        match &prepared.kind {
            PreparedCommandKind::Transition(transition) => {
                self.apply_transition(transition, now, outcome)
            }
            PreparedCommandKind::Batch { commands, .. } => {
                outcome.changed = false;
                for command in commands {
                    // Preflight proved the complete sequence valid, but opaque
                    // TreeIDs created on its fork cannot safely cross into the
                    // live document. Resolve each live plan against the state
                    // produced by the preceding live step.
                    let prepared = self.prepare(command)?;
                    let mut nested = MutationOutcome::default();
                    self.apply(&prepared, now, &mut nested)?;
                    outcome.merge(nested);
                }
                Ok(())
            }
        }
    }
    pub(crate) fn insert_outline_items<T>(
        &self,
        insertion: OutlineInsertion<'_, T>,
        now: &str,
        mut decorate: impl FnMut(&LoroMap, &T) -> Result<(), CoreError>,
    ) -> Result<Option<BlockId>, CoreError>
    where
        T: InsertableOutlineItem,
    {
        let OutlineInsertion {
            owner,
            parent,
            index,
            replace,
            items,
        } = insertion;
        let outline = self.outline(owner)?;
        let mut base_parent = parent.map(tree_id).transpose()?;
        let mut base_index = index;
        let mut root_offset = 0;

        if let Some(replace_id) = replace {
            let target = require_block_in(&outline, replace_id)?;
            let actual_parent = outline
                .parent(target)
                .ok_or_else(|| CoreError::BlockNotFound(replace_id.clone()))?;
            let siblings = outline.children(actual_parent).unwrap_or_default();
            base_index = siblings
                .iter()
                .position(|candidate| *candidate == target)
                .ok_or_else(|| CoreError::BlockNotFound(replace_id.clone()))?;
            base_parent = match actual_parent {
                TreeParentId::Node(parent) => Some(parent),
                TreeParentId::Root => None,
                TreeParentId::Deleted | TreeParentId::Unexist => {
                    return Err(CoreError::BlockNotFound(replace_id.clone()));
                }
            };
            root_offset = 1;
        }

        let mut levels = Vec::<TreeID>::new();
        let mut inserted_children = BTreeMap::<TreeID, usize>::new();
        let mut last_created = None;

        for (position, item) in items.iter().enumerate() {
            let node = if position == 0
                && let Some(replace_id) = replace
            {
                let target = require_block_in(&outline, replace_id)?;
                replace_text(&self.block_text(owner, replace_id)?, item.markdown())?;
                target
            } else if item.depth() == 0 {
                let available = base_parent.map_or_else(
                    || outline.roots().len(),
                    |parent| outline.children(parent).map_or(0, |rows| rows.len()),
                );
                let target =
                    outline.create_at(base_parent, (base_index + root_offset).min(available))?;
                initialize_created_node(&outline.get_meta(target)?, item.markdown(), now)?;
                root_offset += 1;
                target
            } else {
                let parent_node = *levels.get(item.depth() - 1).ok_or_else(|| {
                    CoreError::InvalidHierarchy("outline insert skips a depth".into())
                })?;
                let child_index = inserted_children.entry(parent_node).or_default();
                let target = outline.create_at(Some(parent_node), *child_index)?;
                *child_index += 1;
                initialize_created_node(&outline.get_meta(target)?, item.markdown(), now)?;
                target
            };

            let meta = outline.get_meta(node)?;
            decorate(&meta, item)?;
            if levels.len() <= item.depth() {
                levels.push(node);
            } else {
                levels[item.depth()] = node;
                levels.truncate(item.depth() + 1);
            }
            let created_id = block_id(node);
            self.touch_block(owner, &created_id, now)?;
            last_created = Some(created_id);
        }

        Ok(last_created)
    }

    pub(crate) fn touch_page(&self, page_id: &PageId, now: &str) -> Result<(), CoreError> {
        field::set_single(
            &self.page_properties(page_id)?,
            &key(builtin::UPDATED_AT),
            &PropertyValue::String(now.to_owned()),
        )
    }

    pub(crate) fn touch_block(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        now: &str,
    ) -> Result<(), CoreError> {
        field::set_single(
            &self.block_bag(owner, block_id)?,
            &key(builtin::UPDATED_AT),
            &PropertyValue::String(now.to_owned()),
        )
    }

    pub(crate) fn touch_tag(&self, tag_id: &TagId, now: &str) -> Result<(), CoreError> {
        field::set_single(
            &self.tag_bag(tag_id, node::PROPERTIES)?,
            &key(builtin::UPDATED_AT),
            &PropertyValue::String(now.to_owned()),
        )
    }

    pub(crate) fn touch_outline_owner(
        &self,
        owner: &OutlineOwner,
        now: &str,
    ) -> Result<(), CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.touch_page(id, now),
            OutlineOwner::Tag { id } => self.touch_tag(id, now),
        }
    }

    pub(crate) fn ensure_page(
        &self,
        page_id: &PageId,
        kind: &str,
        title: Option<&str>,
        date: Option<domain::LocalDate>,
        now: &str,
    ) -> Result<Option<PageId>, CoreError> {
        if entity::contains(&self.doc, page_id.as_str()) {
            return Ok(None);
        }
        let page = self
            .doc
            .get_map(root::ENTITIES)
            .ensure_mergeable_map(page_id.as_str())?;
        page.insert(record::KIND, record::KIND_PAGE)?;
        page.ensure_mergeable_map(record::DEFAULTS)?;
        let root = page.ensure_mergeable_map(record::ROOT)?;
        initialize_node(&root, "")?;
        let properties = root.ensure_mergeable_map(node::PROPERTIES)?;
        let outline = page.ensure_mergeable_tree(record::OUTLINE)?;
        outline.enable_fractional_index(0);
        page.insert(record::NAME, title.unwrap_or_default())?;
        field::set_single(
            &properties,
            &key(builtin::PAGE_KIND),
            &PropertyValue::String(kind.to_owned()),
        )?;
        if let Some(date) = date {
            field::set_single(
                &properties,
                &key(builtin::JOURNAL_DATE),
                &PropertyValue::Date(date),
            )?;
        }
        initialize_lifecycle(&properties, now)?;
        Ok(Some(page_id.clone()))
    }

    /// Normal graph creation uses the deterministic graph/date ID. A portable
    /// copy keeps stable entity IDs, so it may contain a journal created under
    /// the source graph ID. Resolve the semantic journal date first to avoid
    /// creating a duplicate day after import.
    pub(crate) fn journal_page_id(&self, date: &domain::LocalDate) -> PageId {
        let mut matches = Vec::new();
        for record in entity::records(&self.doc) {
            let Some(properties) = record.properties() else {
                continue;
            };
            let (fields, _) = decode_bag(&properties);
            let is_journal = fields.get(builtin::PAGE_KIND).is_some_and(|field| {
                field.values == [PropertyValue::String(builtin::PAGE_KIND_JOURNAL.to_owned())]
            });
            let is_date = fields
                .get(builtin::JOURNAL_DATE)
                .is_some_and(|field| field.values == [PropertyValue::Date(date.clone())]);
            if is_journal && is_date {
                matches.push(record.page_id());
            }
        }
        matches.sort();
        matches
            .into_iter()
            .next()
            .unwrap_or_else(|| PageId::journal(&self.graph_id, date))
    }

    pub(crate) fn ensure_tag(
        &self,
        tag_id: &TagId,
        name: &str,
        now: &str,
    ) -> Result<Option<TagId>, CoreError> {
        let id = PageId::new(tag_id.as_str()).expect("valid entity ID");
        if entity::contains(&self.doc, tag_id.as_str()) {
            return Ok(None);
        }
        self.ensure_page(&id, builtin::PAGE_KIND_REGULAR, Some(name), None, now)?;
        self.require_page(&id)?.set_kind(EntityKind::Tag)?;
        Ok(Some(tag_id.clone()))
    }

    pub(crate) fn validate_outline_fragment(
        &self,
        fragment: &OutlineFragment,
    ) -> Result<(), CoreError> {
        if fragment.kind != OUTLINE_FRAGMENT_KIND || fragment.version != OUTLINE_FRAGMENT_VERSION {
            return Err(CoreError::InvalidHierarchy(
                "unsupported outline fragment".to_owned(),
            ));
        }
        validate_outline_items(&fragment.items, "paste")?;
        if fragment.tags.len() > policy::MAX_STRUCTURAL_TARGETS
            || fragment.pages.len() > policy::MAX_STRUCTURAL_TARGETS
        {
            return Err(CoreError::InvalidHierarchy(
                "outline paste exceeds the reference limit".to_owned(),
            ));
        }
        if serde_json::to_vec(fragment)?.len() > policy::MAX_OUTLINE_FRAGMENT_BYTES {
            return Err(CoreError::InvalidHierarchy(
                "outline fragment exceeds the payload limit".to_owned(),
            ));
        }

        let mut tag_ids = BTreeSet::new();
        for tag in &fragment.tags {
            if !tag_ids.insert(tag.id.clone()) {
                return Err(CoreError::InvalidHierarchy(
                    "outline fragment contains a duplicate tag reference".to_owned(),
                ));
            }
            policy::check_text(&tag.name, policy::MAX_ENTITY_NAME_BYTES)?;
            policy::require_name(&tag.name, "tag")?;
        }
        let mut page_ids = BTreeSet::new();
        for page in &fragment.pages {
            if !page_ids.insert(page.id.clone()) {
                return Err(CoreError::InvalidHierarchy(
                    "outline fragment contains a duplicate page reference".to_owned(),
                ));
            }
            if page.journal_date.is_none() {
                policy::check_text(&page.title, policy::MAX_ENTITY_NAME_BYTES)?;
                policy::require_name(&page.title, "page")?;
            }
        }

        let same_graph = fragment.source_graph_id == self.graph_id;
        let mut total_fields = 0usize;
        let mut referenced_tags = BTreeSet::new();
        let mut referenced_pages = BTreeSet::new();
        for item in &fragment.items {
            validate_fragment_page_references(item)?;
            for reference in &item.page_references {
                if !page_ids.contains(&reference.page_id) {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "outline fragment page reference is missing: {}",
                        reference.page_id
                    )));
                }
                referenced_pages.insert(reference.page_id.clone());
            }
            total_fields = total_fields.saturating_add(item.properties.len());
            if total_fields > policy::MAX_STRUCTURAL_TARGETS {
                return Err(CoreError::InvalidHierarchy(
                    "outline paste exceeds the property limit".to_owned(),
                ));
            }
            let mut property_keys = BTreeSet::new();
            for field in &item.properties {
                if !property_keys.insert(&field.key) {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "outline fragment contains a duplicate property: {}",
                        field.key
                    )));
                }
                if property_copy_policy(&field.key) != PropertyCopyPolicy::Portable {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "property is not portable: {}",
                        field.key
                    )));
                }
                validate_property_write(&field.key, PropertyTarget::Block)?;
                validate_property_field(field)?;
                if field.value_type == PropertyType::Document
                    && (field.key.as_str() != QUERY_PROPERTY_KEY
                        || field.cardinality != Cardinality::Single
                        || !matches!(field.values.as_slice(), [PropertyValue::Document(_)]))
                {
                    return Err(CoreError::InvalidHierarchy(
                        "outline fragment contains an unsupported document property".to_owned(),
                    ));
                }
                if let [PropertyValue::Document(document)] = field.values.as_slice() {
                    // A plan's source must derive before the document is written.
                    normalized_query_document(document)?;
                }
                for value in &field.values {
                    if let PropertyValue::Page(page_id) = value {
                        referenced_pages.insert(page_id.clone());
                        let resolves_directly =
                            same_graph && self.require_live_page(page_id).is_ok();
                        if !resolves_directly && !page_ids.contains(page_id) {
                            return Err(CoreError::InvalidHierarchy(format!(
                                "outline fragment page reference is missing: {page_id}"
                            )));
                        }
                    }
                }
            }
            let mut item_tags = BTreeSet::new();
            for tag_id in &item.tags {
                if !item_tags.insert(tag_id) || !tag_ids.contains(tag_id) {
                    return Err(CoreError::InvalidHierarchy(format!(
                        "outline fragment tag reference is missing or duplicated: {tag_id}"
                    )));
                }
                referenced_tags.insert(tag_id.clone());
            }
        }
        if tag_ids.iter().any(|id| !referenced_tags.contains(id))
            || page_ids.iter().any(|id| !referenced_pages.contains(id))
        {
            return Err(CoreError::InvalidHierarchy(
                "outline fragment contains an unused reference descriptor".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn resolve_outline_fragment(
        &self,
        fragment: &OutlineFragment,
    ) -> Result<FragmentResolution, CoreError> {
        let same_graph = fragment.source_graph_id == self.graph_id;
        let mut tags = BTreeMap::new();
        let mut new_tags = Vec::new();
        let mut names = NameIndex::build(&self.doc);
        let mut reserved_tag_ids = entity::records(&self.doc)
            .iter()
            .map(EntityRecord::tag_id)
            .collect::<BTreeSet<_>>();
        for reference in &fragment.tags {
            let target = if same_graph && self.require_live_tag(&reference.id).is_ok() {
                reference.id.clone()
            } else if let Some(existing) = names.resolve(&reference.name, Some(EntityKind::Tag)) {
                TagId::new(existing.as_str()).expect("valid entity ID")
            } else {
                let id = fresh_fragment_tag_id(
                    &self.graph_id,
                    &fragment.source_graph_id,
                    &reference.id,
                    &reserved_tag_ids,
                )?;
                ensure_tag_name_available(&self.doc, &id, &reference.name)?;
                reserved_tag_ids.insert(id.clone());
                names.reserve(
                    PageId::new(id.as_str()).expect("valid entity ID"),
                    EntityKind::Tag,
                    &reference.name,
                );
                new_tags.push((id.clone(), reference.name.clone()));
                id
            };
            tags.insert(reference.id.clone(), target);
        }

        let mut pages = BTreeMap::new();
        let mut new_pages = Vec::new();
        let mut reserved_page_ids = entity::records(&self.doc)
            .iter()
            .map(EntityRecord::page_id)
            .collect::<BTreeSet<_>>();
        for (id, _) in &new_tags {
            reserved_page_ids.insert(PageId::new(id.as_str()).expect("valid entity ID"));
        }
        for reference in &fragment.pages {
            let target = if same_graph && self.require_live_page(&reference.id).is_ok() {
                reference.id.clone()
            } else if let Some(date) = &reference.journal_date {
                let id = self.journal_page_id(date);
                if self.require_page(&id).is_err() {
                    new_pages.push((id.clone(), reference.clone()));
                    reserved_page_ids.insert(id.clone());
                }
                id
            } else if let Some(existing) = names.resolve(&reference.title, None) {
                existing.clone()
            } else {
                let id = fresh_fragment_page_id(
                    &self.graph_id,
                    &fragment.source_graph_id,
                    &reference.id,
                    &reserved_page_ids,
                )?;
                reserved_page_ids.insert(id.clone());
                names.reserve(id.clone(), EntityKind::Page, &reference.title);
                new_pages.push((id.clone(), reference.clone()));
                id
            };
            pages.insert(reference.id.clone(), target);
        }

        Ok(FragmentResolution {
            tags,
            pages,
            new_tags,
            new_pages,
        })
    }

    pub(crate) fn block_is_plain_empty(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<bool, CoreError> {
        let outline = self.outline_snapshot(owner)?;
        let block = find_snapshot_block(&outline.blocks, block_id)
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        Ok(block.markdown.is_empty()
            && block.tags.is_empty()
            && block.children.is_empty()
            && block
                .properties
                .iter()
                .all(|field| property_copy_policy(&field.key) != PropertyCopyPolicy::Portable))
    }

    pub(crate) fn history_effect(
        &self,
        entry: &HistoryEntry,
        direction: HistoryDirection,
    ) -> HistoryEffect {
        let candidates = match direction {
            HistoryDirection::Undo => &entry.undo_candidates,
            HistoryDirection::Redo => &entry.redo_candidates,
        };
        HistoryEffect {
            scope: entry.scope,
            affected_outlines: entry.affected_outlines.clone(),
            reveal: candidates
                .iter()
                .find_map(|target| self.resolve_history_target(target)),
        }
    }

    pub(crate) fn resolve_history_target(&self, target: &HistoryTarget) -> Option<EntityId> {
        match target {
            HistoryTarget::Entity(entity) => self.entity_is_live(entity).then(|| entity.clone()),
            HistoryTarget::BlockPosition {
                owner,
                parent,
                index,
            } => {
                let state = self.outline_state(owner).ok()?;
                let id = state.children.get(parent)?.get(*index)?.clone();
                Some(EntityId::Block {
                    owner: owner.clone(),
                    id,
                })
            }
        }
    }

    pub(crate) fn entity_is_live(&self, entity: &EntityId) -> bool {
        match entity {
            EntityId::Page { id } => self.require_live_page(id).is_ok(),
            EntityId::Block { owner, id } => {
                self.require_live_outline_owner(owner).is_ok()
                    && self.require_block(owner, id).is_ok()
            }
        }
    }

    pub(crate) fn move_blocks(
        &self,
        block_ids: &[BlockId],
        owner: &OutlineOwner,
        parent: Option<&BlockId>,
        after: Option<&BlockId>,
    ) -> Result<(), CoreError> {
        let outline = self.outline(owner)?;
        let parent_tree = parent.map(tree_id).transpose()?;
        let mut anchor = after.map(tree_id).transpose()?;

        for block_id in block_ids {
            let block = tree_id(block_id)?;
            if let Some(previous) = anchor {
                outline.mov_after(block, previous)?;
            } else {
                outline.mov_to(block, parent_tree, 0)?;
            }
            anchor = Some(block);
        }
        Ok(())
    }

    pub(crate) fn require_page(&self, page_id: &PageId) -> Result<EntityRecord, CoreError> {
        entity::get(&self.doc, page_id.as_str())
            .ok_or_else(|| CoreError::PageNotFound(page_id.clone()))
    }

    pub(crate) fn require_live_page(&self, page_id: &PageId) -> Result<EntityRecord, CoreError> {
        let page = self.require_page(page_id)?;
        if policy::is_deleted(
            &page
                .require_node()?
                .ensure_mergeable_map(node::PROPERTIES)?,
        ) {
            return Err(CoreError::PageDeleted(page_id.clone()));
        }
        Ok(page)
    }

    pub(crate) fn outline(&self, owner: &OutlineOwner) -> Result<LoroTree, CoreError> {
        self.require_outline_owner(owner)?.require_outline()
    }

    pub(crate) fn require_outline_owner(
        &self,
        owner: &OutlineOwner,
    ) -> Result<EntityRecord, CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.require_page(id),
            OutlineOwner::Tag { id } => self.require_tag(id),
        }
    }

    pub(crate) fn require_live_outline_owner(
        &self,
        owner: &OutlineOwner,
    ) -> Result<EntityRecord, CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.require_live_page(id),
            OutlineOwner::Tag { id } => {
                self.require_live_page(&PageId::new(id.as_str()).expect("valid entity ID"))
            }
        }
    }

    pub(crate) fn require_block(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<TreeID, CoreError> {
        let outline = self.outline(owner)?;
        require_block_in(&outline, block_id)
    }

    pub(crate) fn page_properties(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        Ok(self
            .page_root(page_id)?
            .ensure_mergeable_map(node::PROPERTIES)?)
    }

    pub(crate) fn page_root(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        self.require_page(page_id)?.require_node()
    }

    pub(crate) fn require_tag(&self, tag_id: &TagId) -> Result<EntityRecord, CoreError> {
        entity::get(&self.doc, tag_id.as_str())
            .ok_or_else(|| CoreError::TagNotFound(tag_id.clone()))
    }

    pub(crate) fn require_live_tag(&self, tag_id: &TagId) -> Result<EntityRecord, CoreError> {
        let tag = self.require_tag(tag_id)?;
        if policy::is_deleted(&tag.require_node()?.ensure_mergeable_map(node::PROPERTIES)?) {
            return Err(CoreError::TagDeleted(tag_id.clone()));
        }
        if tag.kind() != EntityKind::Tag {
            return Err(CoreError::TagNotFound(tag_id.clone()));
        }
        Ok(tag)
    }

    pub(crate) fn tag_bag(&self, tag_id: &TagId, name: &str) -> Result<LoroMap, CoreError> {
        let record = self.require_tag(tag_id)?;
        let container = if name == node::PROPERTIES {
            record.require_node()?
        } else {
            record.map().clone()
        };
        Ok(container.ensure_mergeable_map(name)?)
    }

    pub(crate) fn block_bag(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroMap, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline
            .get_meta(require_block_in(&outline, block_id)?)?
            .ensure_mergeable_map(node::PROPERTIES)?)
    }

    pub(crate) fn block_text(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroText, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline
            .get_meta(require_block_in(&outline, block_id)?)?
            .ensure_mergeable_text(node::CONTENT)?)
    }

    pub(crate) fn entity_bag(&self, entity: &EntityId) -> Result<LoroMap, CoreError> {
        match entity {
            EntityId::Page { id } => self.page_properties(id),
            EntityId::Block { owner, id } => self.block_bag(owner, id),
        }
    }

    pub(crate) fn property_owner_bag(&self, owner: &PropertyOwner) -> Result<LoroMap, CoreError> {
        match owner {
            PropertyOwner::Page { id } => self.page_properties(id),
            PropertyOwner::Block { owner, id } => self.block_bag(owner, id),
            PropertyOwner::Tag { tag_id } => self.tag_bag(tag_id, node::PROPERTIES),
            PropertyOwner::TagDefault { tag_id } => self.tag_bag(tag_id, record::DEFAULTS),
        }
    }

    pub(crate) fn require_default_query(&self, id: &DefaultQueryId) -> Result<LoroMap, CoreError> {
        query_doc::require_default_queries(&self.doc)?;
        query_doc::default_query(&self.doc, id).ok_or_else(|| {
            CoreError::InvalidHierarchy(format!("default query does not exist: {id}"))
        })
    }

    pub(crate) fn validate_query_owner(&self, owner: &QueryOwner) -> Result<(), CoreError> {
        if let QueryOwner::GraphDefault { default_query_id } = owner {
            self.require_default_query(default_query_id)?;
            return Ok(());
        }
        let owner = property_owner_from_query_owner(owner)
            .expect("non-graph query owner has a property owner");
        self.validate_property_owner(&owner)?;
        let query_key = key(QUERY_PROPERTY_KEY);
        validate_property_write(&query_key, property_owner_target(&owner))?;
        Ok(())
    }

    pub(crate) fn require_query_document_for_owner(
        &self,
        owner: &QueryOwner,
    ) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { default_query_id } => self
                .require_default_query(default_query_id)
                .and_then(|entry| {
                    child_map(&entry, settings::ENTRY_DOCUMENT).ok_or_else(|| {
                        CoreError::InvalidHierarchy("default query document is missing".to_owned())
                    })
                }),
            _ => {
                let property = property_owner_from_query_owner(owner)
                    .expect("non-graph query owner has a property owner");
                field::require_document(
                    &self.property_owner_bag(&property)?,
                    &key(QUERY_PROPERTY_KEY),
                )
            }
        }
    }

    pub(crate) fn ensure_query_document_for_owner(
        &self,
        owner: &QueryOwner,
    ) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { .. } => self.require_query_document_for_owner(owner),
            _ => {
                let property = property_owner_from_query_owner(owner)
                    .expect("non-graph query owner has a property owner");
                ensure_query_document(&self.property_owner_bag(&property)?)
            }
        }
    }

    pub(crate) fn query_document(&self, owner: &QueryOwner) -> Result<PropertyDocument, CoreError> {
        let document = self.require_query_document_for_owner(owner)?;
        decode_query_document(&document).map_err(CoreError::InvalidHierarchy)
    }

    pub(crate) fn query_document_if_present(
        &self,
        owner: &QueryOwner,
    ) -> Result<Option<PropertyDocument>, CoreError> {
        if matches!(owner, QueryOwner::GraphDefault { .. }) {
            return self.query_document(owner).map(Some);
        }
        let property = property_owner_from_query_owner(owner)
            .expect("non-graph query owner has a property owner");
        let bag = self.property_owner_bag(&property)?;
        if !field::contains(&bag, &key(QUERY_PROPERTY_KEY)) {
            return Ok(None);
        }
        let document = field::require_document(&bag, &key(QUERY_PROPERTY_KEY))?;
        decode_query_document(&document)
            .map(Some)
            .map_err(CoreError::InvalidHierarchy)
    }

    pub(crate) fn entity_tags(&self, entity: &EntityId) -> Result<LoroMap, CoreError> {
        match entity {
            EntityId::Page { id } => {
                Ok(self.page_root(id)?.ensure_mergeable_map(node::TAG_REFS)?)
            }
            EntityId::Block { owner, id } => {
                let outline = self.outline(owner)?;
                Ok(outline
                    .get_meta(require_block_in(&outline, id)?)?
                    .ensure_mergeable_map(node::TAG_REFS)?)
            }
        }
    }

    pub(crate) fn validate_entity(&self, entity: &EntityId) -> Result<(), CoreError> {
        match entity {
            EntityId::Page { id } => {
                self.require_page(id)?;
            }
            EntityId::Block { owner, id } => {
                self.require_block(owner, id)?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_property_owner(&self, owner: &PropertyOwner) -> Result<(), CoreError> {
        match owner {
            PropertyOwner::Page { id } => {
                self.require_page(id)?;
            }
            PropertyOwner::Block { owner, id } => {
                self.require_block(owner, id)?;
            }
            PropertyOwner::Tag { tag_id } | PropertyOwner::TagDefault { tag_id } => {
                self.require_tag(tag_id)?;
            }
        }
        Ok(())
    }
}

fn rewrite_graph_scoped_query_iris(
    doc: &LoroDoc,
    source_graph_id: &GraphId,
    target_graph_id: &GraphId,
) -> Result<(), CoreError> {
    let property_bags = walk::property_bags(doc);

    let replacements = ["page", "block", "tag"]
        .into_iter()
        .map(|kind| {
            let source = query::entity_iri(source_graph_id, kind, "")
                .map_err(|error| CoreError::InvalidHierarchy(error.to_string()))?;
            let target = query::entity_iri(target_graph_id, kind, "")
                .map_err(|error| CoreError::InvalidHierarchy(error.to_string()))?;
            let alias = |iri: &str| {
                if kind == "tag" {
                    iri.replacen(":page:", ":tag:", 1)
                } else {
                    iri.to_owned()
                }
            };
            Ok((alias(source.as_str()), alias(target.as_str())))
        })
        .collect::<Result<Vec<_>, CoreError>>()?;

    for bag in property_bags {
        let Some(document) = field::document_in(&bag, QUERY_PROPERTY_KEY) else {
            continue;
        };
        rewrite_query_document_iris(&document, &replacements)?;
    }
    let queries = query_doc::decode_default_queries(doc)
        .map_err(|issue| issue.into_error("graph settings"))?;
    for query in queries {
        rewrite_query_document_iris(&query.document, &replacements)?;
    }
    Ok(())
}

fn rewrite_query_document_iris(
    document: &LoroMap,
    replacements: &[(String, String)],
) -> Result<(), CoreError> {
    if query_doc::header(document) != Ok((QUERY_DOCUMENT_SCHEMA.to_owned(), QUERY_DOCUMENT_VERSION))
    {
        return Ok(());
    }
    for source in query_doc::source_texts(document) {
        let current = source.to_string();
        let rewritten = replacements
            .iter()
            .fold(current.clone(), |value, (from, to)| value.replace(from, to));
        if rewritten != current {
            replace_text(&source, &rewritten)?;
        }
    }
    Ok(())
}

/// Validates a document a replica is about to adopt. The server room runs the
/// same validation, scoped to what an update changed.
pub(crate) fn verify_schema(doc: &LoroDoc, graph_id: &GraphId) -> Result<(), CoreError> {
    validate_causal_document(doc, graph_id)
}

fn validate_outline_items<T: InsertableOutlineItem>(
    items: &[T],
    operation: &str,
) -> Result<(), CoreError> {
    if items.is_empty() {
        return Err(CoreError::InvalidHierarchy(format!(
            "outline {operation} requires at least one item"
        )));
    }
    if items.len() > policy::MAX_STRUCTURAL_TARGETS {
        return Err(CoreError::InvalidHierarchy(format!(
            "outline {operation} exceeds the block target limit"
        )));
    }
    if items[0].depth() != 0 {
        return Err(CoreError::InvalidHierarchy(format!(
            "outline {operation} must start at depth zero"
        )));
    }

    let mut previous_depth = 0usize;
    let mut total_text = 0usize;
    for item in items {
        if item.depth() > previous_depth.saturating_add(1) {
            return Err(CoreError::InvalidHierarchy(format!(
                "outline {operation} skips a depth"
            )));
        }
        policy::check_text(item.markdown(), policy::MAX_BLOCK_TEXT_BYTES)?;
        total_text = total_text.saturating_add(item.markdown().len());
        if total_text > policy::MAX_BLOCK_TEXT_BYTES {
            return Err(CoreError::InvalidHierarchy(format!(
                "outline {operation} exceeds the text limit"
            )));
        }
        previous_depth = item.depth();
    }
    Ok(())
}

fn validate_default_query_title(value: &str) -> Result<(), CoreError> {
    if value.chars().count() > policy::MAX_DEFAULT_QUERY_TITLE {
        Err(CoreError::TextTooLong)
    } else {
        Ok(())
    }
}

fn ensure_page_name_available(
    doc: &LoroDoc,
    page_id: &PageId,
    name: &str,
) -> Result<(), CoreError> {
    if let Some(existing) = NameIndex::build(doc).holder_other_than(page_id.as_str(), name) {
        return Err(CoreError::PageNameConflict {
            name: name.to_owned(),
            existing: existing.clone(),
        });
    }
    Ok(())
}

fn ensure_tag_name_available(doc: &LoroDoc, tag_id: &TagId, name: &str) -> Result<(), CoreError> {
    if let Some(existing) = NameIndex::build(doc).holder_other_than(tag_id.as_str(), name) {
        return Err(CoreError::TagNameConflict {
            name: name.to_owned(),
            existing: TagId::new(existing.as_str()).expect("valid entity ID"),
        });
    }
    Ok(())
}

fn property_owner_target(owner: &PropertyOwner) -> PropertyTarget {
    match owner {
        PropertyOwner::Page { .. } => PropertyTarget::Page,
        PropertyOwner::Block { .. } => PropertyTarget::Block,
        PropertyOwner::Tag { .. } => PropertyTarget::TagMetadata,
        PropertyOwner::TagDefault { .. } => PropertyTarget::TagDefault,
    }
}

fn property_owner_from_query_owner(owner: &QueryOwner) -> Option<PropertyOwner> {
    match owner {
        QueryOwner::Page { id } => Some(PropertyOwner::Page { id: id.clone() }),
        QueryOwner::Block { owner, id } => Some(PropertyOwner::Block {
            owner: owner.clone(),
            id: id.clone(),
        }),
        QueryOwner::Tag { tag_id } => Some(PropertyOwner::Tag {
            tag_id: tag_id.clone(),
        }),
        QueryOwner::GraphDefault { .. } => None,
    }
}

pub(crate) fn query_owner_from_property_owner(owner: &PropertyOwner) -> Option<QueryOwner> {
    match owner {
        PropertyOwner::Page { id } => Some(QueryOwner::Page { id: id.clone() }),
        PropertyOwner::Block { owner, id } => Some(QueryOwner::Block {
            owner: owner.clone(),
            id: id.clone(),
        }),
        PropertyOwner::Tag { tag_id } => Some(QueryOwner::Tag {
            tag_id: tag_id.clone(),
        }),
        PropertyOwner::TagDefault { .. } => None,
    }
}

fn key(value: &str) -> PropertyKey {
    PropertyKey::new(value).expect("static key")
}
fn block_id(value: TreeID) -> BlockId {
    BlockId::new(value.to_string()).expect("Loro tree id")
}
pub(crate) fn tree_id(value: &BlockId) -> Result<TreeID, CoreError> {
    TreeID::try_from(value.as_str()).map_err(CoreError::Loro)
}

fn require_block_in(outline: &LoroTree, block_id: &BlockId) -> Result<TreeID, CoreError> {
    let tree = tree_id(block_id).map_err(|_| CoreError::BlockNotFound(block_id.clone()))?;
    if !outline.contains(tree) || outline.is_node_deleted(&tree)? {
        return Err(CoreError::BlockNotFound(block_id.clone()));
    }
    Ok(tree)
}

fn initialize_node(node: &LoroMap, content: &str) -> Result<(), CoreError> {
    let text = node.ensure_mergeable_text(node::CONTENT)?;
    if text.len_unicode() == 0 && !content.is_empty() {
        text.insert(0, content)?;
    }
    let _ = node.ensure_mergeable_map(node::PROPERTIES)?;
    let _ = node.ensure_mergeable_map(node::TAG_REFS)?;
    Ok(())
}

fn initialize_created_node(node: &LoroMap, content: &str, now: &str) -> Result<(), CoreError> {
    initialize_node(node, content)?;
    initialize_lifecycle(&node.ensure_mergeable_map(node::PROPERTIES)?, now)
}

fn find_snapshot_block<'a>(
    blocks: &'a [BlockSnapshot],
    block_id: &BlockId,
) -> Option<&'a BlockSnapshot> {
    for block in blocks {
        if &block.id == block_id {
            return Some(block);
        }
        if let Some(found) = find_snapshot_block(&block.children, block_id) {
            return Some(found);
        }
    }
    None
}

fn fresh_fragment_tag_id(
    target_graph: &GraphId,
    source_graph: &GraphId,
    source_id: &TagId,
    occupied: &BTreeSet<TagId>,
) -> Result<TagId, CoreError> {
    let base = fragment_entity_id("t-copy", target_graph, source_graph, source_id.as_str());
    for suffix in 0..=policy::MAX_STRUCTURAL_TARGETS {
        let value = if suffix == 0 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        let id =
            TagId::new(value).map_err(|error| CoreError::InvalidHierarchy(error.to_string()))?;
        if !occupied.contains(&id) {
            return Ok(id);
        }
    }
    Err(CoreError::InvalidHierarchy(
        "cannot allocate a copied tag id".to_owned(),
    ))
}

fn fresh_fragment_page_id(
    target_graph: &GraphId,
    source_graph: &GraphId,
    source_id: &PageId,
    occupied: &BTreeSet<PageId>,
) -> Result<PageId, CoreError> {
    let base = fragment_entity_id("p-copy", target_graph, source_graph, source_id.as_str());
    for suffix in 0..=policy::MAX_STRUCTURAL_TARGETS {
        let value = if suffix == 0 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        let id =
            PageId::new(value).map_err(|error| CoreError::InvalidHierarchy(error.to_string()))?;
        if !occupied.contains(&id) {
            return Ok(id);
        }
    }
    Err(CoreError::InvalidHierarchy(
        "cannot allocate a copied page id".to_owned(),
    ))
}

fn fragment_entity_id(
    prefix: &str,
    target_graph: &GraphId,
    source_graph: &GraphId,
    source_id: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(b"neoseq-outline-fragment-v1\0");
    digest.update(target_graph.as_str().as_bytes());
    digest.update(b"\0");
    digest.update(source_graph.as_str().as_bytes());
    digest.update(b"\0");
    digest.update(source_id.as_bytes());
    format!("{prefix}-{}", hex::encode(&digest.finalize()[..12]))
}

fn validate_fragment_page_references(item: &OutlineFragmentItem) -> Result<(), CoreError> {
    let length = item.markdown.chars().count();
    let mut previous_end = 0usize;
    let mut collapsed = 0usize;
    for reference in &item.page_references {
        if reference.start < previous_end
            || reference.start >= reference.end
            || reference.end > length
            || reference.index != reference.start.saturating_sub(collapsed)
        {
            return Err(CoreError::InvalidHierarchy(
                "outline fragment contains an invalid inline page reference".to_owned(),
            ));
        }
        collapsed += reference.end - reference.start - 1;
        previous_end = reference.end;
    }
    Ok(())
}

fn write_query_document_snapshot(
    bag: &LoroMap,
    snapshot: &PropertyDocument,
) -> Result<(), CoreError> {
    let query_key = key(QUERY_PROPERTY_KEY);
    field::ensure(bag, &query_key, PropertyType::Document, Cardinality::Single)?;
    query_doc::write_document(&field::require_document(bag, &query_key)?, snapshot)
}

fn initialize_lifecycle(properties: &LoroMap, now: &str) -> Result<(), CoreError> {
    let value = PropertyValue::String(now.to_owned());
    field::set_single(properties, &key(builtin::CREATED_AT), &value)?;
    field::set_single(properties, &key(builtin::UPDATED_AT), &value)
}

fn ensure_query_document(map: &LoroMap) -> Result<LoroMap, CoreError> {
    let query_key = key(QUERY_PROPERTY_KEY);
    let created = !field::contains(map, &query_key);
    field::ensure(map, &query_key, PropertyType::Document, Cardinality::Single)?;
    let document = field::require_document(map, &query_key)?;
    if created {
        query_doc::write_document(&document, &PropertyDocument::default_query(String::new()))?;
    } else {
        let decoded = decode_query_document(&document).map_err(CoreError::InvalidHierarchy)?;
        decoded.validate()?;
    }
    Ok(document)
}

fn normalized_query_definition(snapshot: &QueryDefinition) -> Result<QueryDefinition, CoreError> {
    if let Some(plan) = &snapshot.plan {
        let _ = derived_query_source(plan)?;
    }
    Ok(snapshot.clone())
}

fn normalized_query_view(view: &QueryView) -> Result<QueryView, CoreError> {
    let mut normalized = view.clone();
    normalized.definition = normalized_query_definition(&view.definition)?;
    normalized.validate()?;
    Ok(normalized)
}

fn normalized_query_document(document: &PropertyDocument) -> Result<PropertyDocument, CoreError> {
    let mut normalized = document.clone();
    normalized.views = document
        .views
        .iter()
        .map(normalized_query_view)
        .collect::<Result<_, _>>()?;
    normalized.validate()?;
    Ok(normalized)
}

fn node_has_tag(node: &LoroMap, tag_id: &TagId) -> bool {
    node.get(node::TAG_REFS)
        .and_then(as_map)
        .and_then(|refs| refs.get(tag_id.as_str()))
        .is_some_and(|value| matches!(value, ValueOrContainer::Value(LoroValue::Bool(true))))
}

fn collect_tagged_blocks(
    outline: &LoroTree,
    node: TreeID,
    tag_id: &TagId,
    blocks: &mut Vec<BlockId>,
) -> Result<(), CoreError> {
    if node_has_tag(&outline.get_meta(node)?, tag_id) {
        blocks.push(block_id(node));
    }
    for child in outline.children(node).unwrap_or_default() {
        collect_tagged_blocks(outline, child, tag_id, blocks)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
