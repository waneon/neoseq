use crate::command::{MutationOutcome, PreparedCommandKind, ReadView};
use crate::schema::{
    self, field,
    keys::{meta, root},
    query_doc::{self, replace_text},
    walk,
};
use crate::{
    SemanticEvent,
    changes::{ChangeTracker, ContentMappings, GraphChangeSet},
    history::{HistoryDirection, HistoryEntry, HistoryStep, VIEW_ORIGIN, local_undo},
    validate::validate_causal_document,
};
use domain::{
    BlockId, Command, CommandEnvelope, CommandResult, GraphChanges, GraphId, PageId, PropertyError,
    QUERY_DOCUMENT_SCHEMA, QUERY_DOCUMENT_VERSION, QUERY_PROPERTY_KEY, TagId,
};
use loro::{
    ExportMode, ID, IdSpan, LoroDoc, LoroEncodeError, LoroError, LoroMap, UndoManager,
    VersionVector,
};
use std::collections::{BTreeMap, HashSet, VecDeque};
use thiserror::Error;

pub use domain::SCHEMA_VERSION;

/// Encoded causal baseline for a replica that has no operations yet.
pub fn empty_version_vector() -> Vec<u8> {
    VersionVector::default().encode()
}
const IDEMPOTENCY_CAPACITY: usize = 1024;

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
    /// A command argument the graph policy rejects.
    #[error("invalid command: {0}")]
    InvalidCommand(String),
    /// Stored state that breaks the storage contract.
    #[error("invalid stored document: {0}")]
    InvalidDocument(String),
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

pub struct GraphCore {
    pub(crate) graph_id: GraphId,
    pub(crate) doc: LoroDoc,
    pub(crate) undo: UndoManager,
    pub(crate) command_results: BTreeMap<String, CommandResult>,
    pub(crate) command_order: VecDeque<String>,
    pub(crate) undo_history: Vec<HistoryEntry>,
    pub(crate) redo_history: Vec<HistoryEntry>,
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
        validate_causal_document(&core.doc, &core.graph_id)?;
        Ok(core)
    }

    /// Replays a durable Tail while preserving current-schema invariants.
    pub fn import_recovery_update(&mut self, update: &[u8]) -> Result<(), CoreError> {
        let candidate = schema::doc::fork(&self.doc)?;
        let status = candidate.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        validate_causal_document(&candidate, &self.graph_id)?;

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
        validate_causal_document(&self.doc, &self.graph_id)?;
        schema::doc::enable_outlines(&self.doc);
        self.reset_local_history();
        Ok(())
    }

    /// The read-only view commands are planned against and reads go through.
    pub(crate) fn view(&self) -> ReadView<'_> {
        ReadView::new(&self.doc, &self.graph_id)
    }

    pub fn graph_id(&self) -> &GraphId {
        &self.graph_id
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
            Command::Undo | Command::Redo => {
                let direction = if matches!(envelope.command, Command::Undo) {
                    HistoryDirection::Undo
                } else {
                    HistoryDirection::Redo
                };
                semantic = direction.semantic();
                match self.undo_or_redo(direction)? {
                    HistoryStep::Applied(effect) => history_effect = Some(effect),
                    HistoryStep::Nothing => {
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
                }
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
        validate_causal_document(&candidate, &self.graph_id)?;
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
        validate_causal_document(&doc, &target_graph_id)?;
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
                .map_err(|error| CoreError::InvalidCommand(error.to_string()))?;
            let target = query::entity_iri(target_graph_id, kind, "")
                .map_err(|error| CoreError::InvalidCommand(error.to_string()))?;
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

#[cfg(test)]
mod tests;
