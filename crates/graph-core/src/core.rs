mod outline;
mod transition;

use self::transition::{CreationSlot, NormalizedTransition};
use crate::{
    SemanticEvent,
    document::{
        GRAPH_SETTINGS_SCHEMA_VERSION, MAX_DEFAULT_QUERY_TITLE, MAX_ENTITY_NAME_BYTES,
        PAGE_REFERENCE_CHAR, PAGE_REFERENCE_MARK, PROPERTY_DOCUMENT_KEY, PROPERTY_SET_KEY,
        PROPERTY_SHAPE_KEY, PROPERTY_SINGLE_KEY, QUERY_PLAN_STATE_KEY, QUERY_PLAN_STATE_VERSION,
        StoredPlanState, StoredPropertyShape, decode_query_plan_state, validate_causal_document,
    },
};
use domain::{
    BlockContentUpdate, BlockId, BlockSnapshot, Cardinality, Command, CommandEnvelope, CommandId,
    CommandResult, ContentRangeChange, DefaultQueryId, DefaultQuerySnapshot, EntityId,
    GraphChanges, GraphConflict, GraphId, GraphSettings, GraphSnapshot, GraphSummary,
    HistoryEffect, HistoryScope, InlineContent, MAX_QUERY_SOURCE_BYTES, MAX_QUERY_VIEWS,
    OUTLINE_FRAGMENT_KIND, OUTLINE_FRAGMENT_VERSION, OutlineFragment, OutlineFragmentItem,
    OutlineFragmentPage, OutlineItem, OutlineOwner, OutlineSnapshot, PageDirectoryEntry, PageId,
    PageReferenceSpan, PageSnapshot, PageSummary, PropertyBag, PropertyCopyPolicy,
    PropertyDocument, PropertyDocumentHeader, PropertyError, PropertyField, PropertyKey,
    PropertyOwner, PropertyTarget, PropertyType, PropertyValue, QUERY_DOCUMENT_SCHEMA,
    QUERY_DOCUMENT_VERSION, QUERY_PROPERTY_KEY, QueryDefinition, QueryOwner, QueryPlan, QueryView,
    QueryViewColumn, QueryViewId, QueryViewKind, QueryViewOptions, TagId, TagSnapshot, TagSummary,
    TextTarget, property_copy_policy, validate_property, validate_property_field,
    validate_property_shape, validate_property_target, validate_property_write,
};
use loro::{
    Container, ContainerID, ContainerTrait, ExpandType, ExportMode, ID, IdSpan, Index, LoroDoc,
    LoroEncodeError, LoroError, LoroMap, LoroText, LoroTree, LoroValue, StyleConfig,
    StyleConfigMap, Subscription, TextDelta, TreeID, TreeParentId, UndoManager, ValueOrContainer,
    VersionVector, event::Diff,
};
use query::{IndexChange, IndexDelta, IndexUnit, IndexUnitId, derive_plan_source};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    sync::{Arc, Mutex},
};
use thiserror::Error;

pub use domain::SCHEMA_VERSION;

const MAX_DEFAULT_QUERIES: usize = 8;
const MAX_BLOCK_TEXT_BYTES: usize = 1_048_576;
const MAX_OUTLINE_FRAGMENT_BYTES: usize = 4 * MAX_BLOCK_TEXT_BYTES;

/// Encoded causal baseline for a replica that has no operations yet.
pub fn empty_version_vector() -> Vec<u8> {
    VersionVector::default().encode()
}
const IDEMPOTENCY_CAPACITY: usize = 1024;
const MAX_STRUCTURAL_TARGETS: usize = 10_000;
const MAX_PROPERTY_CHANGES: usize = 64;
const MAX_BATCH_COMMANDS: usize = 64;

#[derive(Debug)]
enum PreparedCommandKind {
    Transition(Box<NormalizedTransition>),
    Batch { commands: Vec<Command> },
}

#[derive(Debug)]
struct PreparedBatch {
    affected_outlines: Vec<OutlineOwner>,
}

#[derive(Debug)]
struct PreparedCommand {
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
struct HistoryEntry {
    scope: HistoryScope,
    affected_outlines: Vec<OutlineOwner>,
    undo_candidates: Vec<HistoryTarget>,
    redo_candidates: Vec<HistoryTarget>,
}

#[derive(Debug, Clone)]
enum HistoryTarget {
    Entity(EntityId),
    BlockPosition {
        owner: OutlineOwner,
        parent: Option<BlockId>,
        index: usize,
    },
}

#[derive(Debug, Clone)]
struct HistoryPlan {
    entry: HistoryEntry,
    redo_created_block: bool,
    redo_created_page: bool,
}

#[derive(Debug)]
struct FragmentResolution {
    tags: BTreeMap<TagId, TagId>,
    pages: BTreeMap<PageId, PageId>,
    new_tags: Vec<(TagId, String)>,
    new_pages: Vec<(PageId, OutlineFragmentPage)>,
}

trait InsertableOutlineItem {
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

struct OutlineInsertion<'a, T> {
    owner: &'a OutlineOwner,
    parent: Option<&'a BlockId>,
    index: usize,
    replace: Option<&'a BlockId>,
    items: &'a [T],
}

#[derive(Debug, Clone, Copy)]
enum HistoryDirection {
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
    content_only: bool,
    content_mappings: ContentMappings,
}

/// Mutation-local bookkeeping used while applying a prepared command.
///
/// `changed` controls internal follow-up work such as timestamps and batch
/// aggregation. It is deliberately not part of `CommandResult`: exported
/// update bytes are the sole authority at the core boundary.
#[derive(Debug, Default)]
struct MutationOutcome {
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

    fn include_page(&mut self, page: PageId) {
        if let Self::Incremental { pages, .. } = self {
            pages.insert(page);
        }
    }

    fn include_tag(&mut self, tag: TagId) {
        if let Self::Incremental { tags, .. } = self {
            tags.insert(tag);
        }
    }

    fn include_summary(&mut self) {
        if let Self::Incremental { summary, .. } = self {
            *summary = true;
        }
    }

    fn changes_summary(&self) -> bool {
        match self {
            Self::Incremental { summary, .. } => *summary,
            Self::Rebuild => true,
        }
    }
}

const UPDATED_AT: &str = "builtin.updated-at";

type ContentMappings = BTreeMap<(OutlineOwner, BlockId), Vec<ContentRangeChange>>;

#[derive(Debug, Clone)]
struct CapturedChange {
    target: ContainerID,
    path: Vec<(ContainerID, Index)>,
    map_keys: Vec<String>,
    text: Option<Vec<TextDelta>>,
    unknown: bool,
}

struct ProjectionChangeTracker {
    captured: Arc<Mutex<Vec<CapturedChange>>>,
    subscription: Subscription,
}

pub struct GraphCore {
    graph_id: GraphId,
    doc: LoroDoc,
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

impl ProjectionChangeTracker {
    fn new(doc: &LoroDoc) -> Self {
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
    fn content_mappings(
        &self,
        doc: &LoroDoc,
        written: Option<&HashSet<ContainerID>>,
    ) -> ContentMappings {
        let captured = self
            .captured
            .lock()
            .expect("projection change tracker mutex poisoned");
        let pages = crate::entities::all(doc);
        let mut mappings = ContentMappings::new();
        for change in captured.iter() {
            let Some(delta) = &change.text else { continue };
            if change.unknown
                || !matches!(change.path.last(), Some((_, Index::Key(key))) if key.as_ref() == "content")
                || written.is_some_and(|written| !written.contains(&change.target))
            {
                continue;
            }
            let Some(block_id) = change.path.iter().find_map(|(_, index)| match index {
                Index::Node(id) => BlockId::new(id.to_string()).ok(),
                _ => None,
            }) else {
                continue;
            };
            let owner = change.path.iter().find_map(|(container, index)| {
                let Index::Key(key) = index else { return None };
                let record = pages.get(key).and_then(value_into_map)?;
                (record.id() == *container).then(|| crate::entities::owner(key, &record))
            });
            let Some(owner) = owner else { continue };
            let mapping = mappings.entry((owner, block_id)).or_default();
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

    fn finish(self, doc: &LoroDoc) -> GraphChangeSet {
        drop(self.subscription);
        let captured = self
            .captured
            .lock()
            .expect("projection change tracker mutex poisoned");
        let mut result = GraphChangeSet::default();
        let records = crate::entities::all(doc);
        let roots = ["entities", "pages", "tags"].map(|name| doc.get_map(name).id());
        let created: BTreeSet<_> = captured
            .iter()
            .filter(|change| roots.contains(&change.target))
            .flat_map(|change| change.map_keys.iter().cloned())
            .collect();
        for change in captured.iter() {
            if change.unknown {
                result.require_rebuild();
                continue;
            }
            // Everything an outline holds lives under its entity's `outline` key:
            // root map, then the entity record, then that key. The `updated-at`
            // stamp every edit leaves on its document is not summary news either;
            // like typing, it reaches the reader with the next summary read.
            let in_outline = change
                .path
                .first()
                .is_some_and(|(root, _)| roots.contains(root))
                && matches!(change.path.get(2), Some((_, Index::Key(key))) if key.as_ref() == "outline");
            let stamp =
                change.path.iter().any(
                    |(_, index)| matches!(index, Index::Key(key) if key.as_ref() == UPDATED_AT),
                ) || (!change.map_keys.is_empty()
                    && change.map_keys.iter().all(|key| key == UPDATED_AT));
            if !in_outline && !stamp {
                result.include_summary();
            }
            if roots.contains(&change.target) {
                for id in &change.map_keys {
                    if let Some(record) = records.get(id).and_then(value_into_map) {
                        match crate::entities::owner(id, &record) {
                            OutlineOwner::Page { id } => result.include_page(id),
                            OutlineOwner::Tag { id } => result.include_tag(id),
                        }
                    } else {
                        result.require_rebuild();
                    }
                }
            }
            if let Some((id, record)) = change.path.iter().find_map(|(container, index)| {
                let Index::Key(key) = index else { return None };
                let record = records.get(key).and_then(value_into_map)?;
                (record.id() == *container).then_some((key.as_ref(), record))
            }) {
                let name_changed = (change.target == record.id()
                    && change.map_keys.iter().any(|key| key == "name"))
                    || matches!(
                        crate::entities::root(&record).get("content"),
                        Some(ValueOrContainer::Container(Container::Text(text)))
                            if text.id() == change.target
                    );
                if !created.contains(id)
                    && (name_changed
                        || (change.target == record.id()
                            && change.map_keys.iter().any(|key| key == "kind")))
                {
                    result.require_rebuild();
                }
                match crate::entities::owner(id, &record) {
                    OutlineOwner::Page { id } => result.include_page(id),
                    OutlineOwner::Tag { id } => result.include_tag(id),
                }
            }
        }
        result
    }
}

/// Commit origin of changes a view makes on the reader's behalf.
const VIEW_ORIGIN: &str = "view:ensure";

fn local_undo(doc: &LoroDoc) -> UndoManager {
    let mut undo = UndoManager::new(doc);
    undo.add_exclude_origin_prefix(VIEW_ORIGIN);
    undo
}

pub(crate) fn configure_inline_content(doc: &LoroDoc) {
    let mut styles = StyleConfigMap::default_rich_text_config();
    styles.insert(
        PAGE_REFERENCE_MARK.into(),
        StyleConfig::new().expand(ExpandType::None),
    );
    doc.config_text_style(styles);
}

pub(crate) fn new_document(
    graph_id: &GraphId,
    peer_id: u64,
    now: &str,
) -> Result<LoroDoc, CoreError> {
    let doc = LoroDoc::new();
    configure_inline_content(&doc);
    doc.set_peer_id(peer_id)?;
    let meta = doc.get_map("meta");
    meta.insert("graph_id", graph_id.as_str())?;
    meta.insert("schema_version", i64::from(SCHEMA_VERSION))?;
    let settings = doc.get_map("graph_settings");
    settings.insert("schema_version", i64::from(GRAPH_SETTINGS_SCHEMA_VERSION))?;
    let _ = settings.ensure_mergeable_map("default_queries")?;
    let _ = doc.get_map("entities");
    doc.set_next_commit_origin("system:init");
    doc.set_next_commit_message(&format!("initialize graph at {now}"));
    doc.commit();
    Ok(doc)
}

impl GraphCore {
    pub fn new(graph_id: GraphId, peer_id: u64, now: &str) -> Result<Self, CoreError> {
        let doc = new_document(&graph_id, peer_id, now)?;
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
        let doc = LoroDoc::from_snapshot(snapshot)?;
        configure_inline_content(&doc);
        doc.set_peer_id(peer_id)?;
        enable_outlines(&doc)?;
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
        validate_entity_names(&core.doc)?;
        Ok(core)
    }

    /// Replays a durable Tail while preserving current-schema invariants.
    pub fn import_recovery_update(&mut self, update: &[u8]) -> Result<(), CoreError> {
        let candidate = self.doc.fork();
        let status = candidate.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        verify_schema(&candidate, &self.graph_id)?;
        validate_entity_names(&candidate)?;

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
        validate_entity_names(&self.doc)?;
        enable_outlines(&self.doc)?;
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
    fn restore_history_backup(&mut self, backup: LoroDoc) -> Result<(), CoreError> {
        let peer_id = self.doc.peer_id();
        self.doc = backup;
        configure_inline_content(&self.doc);
        self.doc.set_peer_id(peer_id)?;
        enable_outlines(&self.doc)?;
        self.reset_local_history();
        Ok(())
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
        let change_tracker = ProjectionChangeTracker::new(&self.doc);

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
                let backup = self.doc.fork();
                let changed = match self.undo.undo() {
                    Ok(changed) => changed,
                    Err(error) => {
                        self.restore_history_backup(backup)?;
                        return Err(error.into());
                    }
                };
                if !changed {
                    self.restore_history_backup(backup)?;
                    return Err(CoreError::HistoryMetadataMismatch);
                }
                if let Err(error) = validate_entity_names(&self.doc) {
                    self.restore_history_backup(backup)?;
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
                let backup = self.doc.fork();
                let changed = match self.undo.redo() {
                    Ok(changed) => changed,
                    Err(error) => {
                        self.restore_history_backup(backup)?;
                        return Err(error.into());
                    }
                };
                if !changed {
                    self.restore_history_backup(backup)?;
                    return Err(CoreError::HistoryMetadataMismatch);
                }
                if let Err(error) = validate_entity_names(&self.doc) {
                    self.restore_history_backup(backup)?;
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
                    .get_map("meta")
                    .insert("schema_version", i64::from(SCHEMA_VERSION))?;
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

    pub fn publication(&self, execution: &CoreExecution) -> GraphChanges {
        let blocks = self.content_publication(&execution.content_mappings);
        if execution.content_only && !blocks.is_empty() {
            return GraphChanges::Content { blocks };
        }
        self.refresh_publication(&execution.changes, blocks)
    }

    fn refresh_publication(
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

    fn content_publication(&self, mappings: &ContentMappings) -> Vec<BlockContentUpdate> {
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
                let (properties, _) =
                    project_bag_child(&meta, "properties", Some(&property_owner), &mut diagnostics);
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

        let change_tracker = ProjectionChangeTracker::new(&self.doc);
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

    fn validated_remote_candidate_doc(&self, update: &[u8]) -> Result<LoroDoc, CoreError> {
        // Validate on a deep fork first: a rejected remote update must not
        // partially enter the canonical document. A fork receives a new random
        // peer, so restore the live server/client peer before it can be adopted.
        let candidate = self.doc.fork();
        configure_inline_content(&candidate);
        candidate.set_peer_id(self.doc.peer_id())?;
        let status = candidate.import(update)?;
        if status.pending.is_some() {
            return Err(CoreError::MissingDependencies);
        }
        verify_schema(&candidate, &self.graph_id)?;
        validate_entity_names(&candidate)?;
        enable_outlines(&candidate)?;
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
        let doc = LoroDoc::from_snapshot(&baseline)?;
        configure_inline_content(&doc);
        doc.set_peer_id(target_peer_id)?;
        rewrite_graph_scoped_query_iris(&doc, &source_graph_id, &target_graph_id)?;
        doc.get_map("meta")
            .insert("graph_id", target_graph_id.as_str())?;
        doc.set_next_commit_origin("system:clone");
        doc.set_next_commit_message("clone graph into a new identity");
        doc.commit();
        verify_schema(&doc, &target_graph_id)?;
        validate_entity_names(&doc)?;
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

    /// Projects the complete public graph and its diagnostics in one walk per
    /// canonical entity. Snapshot and summary are views of this same result;
    /// neither performs a second interpretation of CRDT state.
    fn project_graph(&self, blocks: Blocks) -> Result<ProjectedGraph, CoreError> {
        let mut diagnostics = ProjectionDiagnostics::default();
        let mut tag_headers = BTreeMap::<TagId, (TagSummary, LoroMap)>::new();
        crate::entities::tags(&self.doc).for_each(|raw_id, value| {
            let Ok(tag_id) = TagId::new(raw_id) else {
                diagnostics
                    .quarantined
                    .push(format!("tag:{raw_id}:invalid-id"));
                return;
            };
            let Some(tag) = value_into_map(value) else {
                diagnostics
                    .quarantined
                    .push(format!("tag:{raw_id}:not-map"));
                return;
            };
            if let Some(summary) = project_tag_summary(&tag_id, &tag, &mut diagnostics) {
                tag_headers.insert(tag_id, (summary, tag));
            }
        });
        let mut page_directory = BTreeMap::<PageId, PageDirectoryEntry>::new();
        let mut page_headers = BTreeMap::<PageId, (PageSnapshot, LoroMap)>::new();
        crate::entities::all(&self.doc).for_each(|raw_id, value| {
            let Ok(page_id) = PageId::new(raw_id) else {
                diagnostics
                    .quarantined
                    .push(format!("page:{raw_id}:invalid-id"));
                return;
            };
            let Some(page) = value_into_map(value) else {
                diagnostics
                    .quarantined
                    .push(format!("page:{raw_id}:not-map"));
                return;
            };
            let Some(header) = project_page_header(&page_id, &page, &self.doc, &mut diagnostics)
            else {
                return;
            };
            page_directory.insert(page_id.clone(), header.directory);
            if let Some(snapshot) = header.snapshot {
                page_headers.insert(page_id, (snapshot, page));
            }
        });
        let mut tags = Vec::with_capacity(tag_headers.len());
        for (tag_id, (summary, tag)) in tag_headers {
            let owner = OutlineOwner::Tag { id: tag_id };
            let outline = tag_outline(&tag)?;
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
            let Some(outline) = page.get("outline").and_then(value_into_tree) else {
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
            pages
                .values()
                .filter(|page| !is_journal_page(&page.properties))
                .map(|page| (&page.id, page.title.as_str())),
            tags.iter().map(|tag| (&tag.id, tag.name.as_str())),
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

    pub fn page_snapshot(&self, page_id: &PageId) -> Result<PageSnapshot, CoreError> {
        let page = self.require_live_page(page_id)?;
        let mut quarantined = Vec::new();
        let mut snapshot = page_metadata(page_id, &page, &self.doc, &mut quarantined)
            .ok_or_else(|| CoreError::PageDeleted(page_id.clone()))?;
        snapshot.blocks = self
            .outline_snapshot(&OutlineOwner::Page {
                id: page_id.clone(),
            })?
            .blocks;
        Ok(snapshot)
    }

    pub fn outline_snapshot(&self, owner: &OutlineOwner) -> Result<OutlineSnapshot, CoreError> {
        self.require_live_outline_owner(owner)?;
        let outline = self.outline(owner)?;
        let mut quarantined = Vec::new();
        let mut blocks = Vec::new();
        for root in outline.roots() {
            blocks.push(block_snapshot(
                &outline,
                root,
                owner,
                &self.doc,
                &mut quarantined,
            )?);
        }
        Ok(OutlineSnapshot {
            owner: owner.clone(),
            blocks,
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
        let pages = crate::entities::all(&self.doc);
        let mut page_ids = BTreeSet::new();
        pages.for_each(|raw_id, value| {
            if value_into_map(value).is_some()
                && let Ok(page_id) = PageId::new(raw_id)
            {
                page_ids.insert(page_id);
            }
        });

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

    fn projection_page_snapshot(
        &self,
        page_id: &PageId,
    ) -> Result<Option<PageSnapshot>, CoreError> {
        let page = self.require_page(page_id)?;
        let mut quarantined = Vec::new();
        let Some(mut snapshot) = page_metadata(page_id, &page, &self.doc, &mut quarantined) else {
            return Ok(None);
        };
        let Some(outline) = page.get("outline").and_then(value_into_tree) else {
            return Ok(Some(snapshot));
        };
        for root in outline.roots() {
            snapshot.blocks.push(block_snapshot(
                &outline,
                root,
                &OutlineOwner::Page {
                    id: page_id.clone(),
                },
                &self.doc,
                &mut quarantined,
            )?);
        }
        Ok(Some(snapshot))
    }

    pub fn canonical_json(&self) -> Result<String, CoreError> {
        Ok(serde_json::to_string(&self.snapshot()?)?)
    }

    pub fn fingerprint(&self) -> Result<String, CoreError> {
        let digest = Sha256::digest(self.canonical_json()?.as_bytes());
        Ok(hex::encode(digest))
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

    fn remember(&mut self, id: &str, result: CommandResult) {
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
    fn prepare(&self, command: &Command) -> Result<PreparedCommand, CoreError> {
        match command {
            Command::Batch { commands } => {
                if commands.is_empty() || commands.len() > MAX_BATCH_COMMANDS {
                    return Err(CoreError::InvalidBatch(format!(
                        "expected between 1 and {MAX_BATCH_COMMANDS} commands"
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

    fn prepare_batch(&self, commands: &[Command]) -> Result<PreparedBatch, CoreError> {
        // Later steps may intentionally target an entity created by an earlier
        // one. Prepare and apply them against a disposable fork in order. Plans
        // may contain fork-local generated TreeIDs, so only portable history
        // scope leaves this validation boundary.
        let mut staged = self.validation_fork();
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

    fn validation_fork(&self) -> Self {
        let doc = self.doc.fork();
        let undo = local_undo(&doc);
        Self {
            graph_id: self.graph_id.clone(),
            doc,
            undo,
            command_results: BTreeMap::new(),
            command_order: VecDeque::new(),
            undo_history: Vec::new(),
            redo_history: Vec::new(),
        }
    }

    fn apply(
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
    fn insert_outline_items<T>(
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

    fn touch_page(&self, page_id: &PageId, now: &str) -> Result<(), CoreError> {
        set_single(
            &self.page_properties(page_id)?,
            &key("builtin.updated-at"),
            &PropertyValue::String(now.to_owned()),
        )
    }

    fn touch_block(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        now: &str,
    ) -> Result<(), CoreError> {
        set_single(
            &self.block_bag(owner, block_id)?,
            &key("builtin.updated-at"),
            &PropertyValue::String(now.to_owned()),
        )
    }

    fn touch_tag(&self, tag_id: &TagId, now: &str) -> Result<(), CoreError> {
        set_single(
            &self.tag_bag(tag_id, "properties")?,
            &key("builtin.updated-at"),
            &PropertyValue::String(now.to_owned()),
        )
    }

    fn touch_outline_owner(&self, owner: &OutlineOwner, now: &str) -> Result<(), CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.touch_page(id, now),
            OutlineOwner::Tag { id } => self.touch_tag(id, now),
        }
    }

    fn ensure_page(
        &self,
        page_id: &PageId,
        kind: &str,
        title: Option<&str>,
        date: Option<domain::LocalDate>,
        now: &str,
    ) -> Result<Option<PageId>, CoreError> {
        let pages = crate::entities::all(&self.doc);
        if pages.get(page_id.as_str()).is_some() {
            return Ok(None);
        }
        let page = self
            .doc
            .get_map("entities")
            .ensure_mergeable_map(page_id.as_str())?;
        page.insert("kind", "page")?;
        page.ensure_mergeable_map("defaults")?;
        let root = page.ensure_mergeable_map("root")?;
        initialize_node(&root, "")?;
        let properties = root.ensure_mergeable_map("properties")?;
        let outline = page.ensure_mergeable_tree("outline")?;
        outline.enable_fractional_index(0);
        crate::entities::set_name(&page, title.unwrap_or_default())?;
        set_single(
            &properties,
            &key("builtin.page-kind"),
            &PropertyValue::String(kind.to_owned()),
        )?;
        if let Some(date) = date {
            set_single(
                &properties,
                &key("builtin.journal-date"),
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
    fn journal_page_id(&self, date: &domain::LocalDate) -> PageId {
        let pages = crate::entities::all(&self.doc);
        let mut matches = Vec::new();
        pages.for_each(|raw_id, value| {
            let Ok(page_id) = PageId::new(raw_id) else {
                return;
            };
            let Some(page) = value_into_map(value) else {
                return;
            };
            let root = crate::entities::root(&page);
            let Some(properties) = root.get("properties").and_then(value_into_map) else {
                return;
            };
            let (fields, _) = decode_bag(&properties);
            let is_journal = fields
                .get("builtin.page-kind")
                .is_some_and(|field| field.values == [PropertyValue::String("journal".to_owned())]);
            let is_date = fields
                .get("builtin.journal-date")
                .is_some_and(|field| field.values == [PropertyValue::Date(date.clone())]);
            if is_journal && is_date {
                matches.push(page_id);
            }
        });
        matches.sort();
        matches
            .into_iter()
            .next()
            .unwrap_or_else(|| PageId::journal(&self.graph_id, date))
    }

    fn ensure_tag(
        &self,
        tag_id: &TagId,
        name: &str,
        now: &str,
    ) -> Result<Option<TagId>, CoreError> {
        let id = PageId::new(tag_id.as_str()).expect("valid entity ID");
        if crate::entities::all(&self.doc)
            .get(tag_id.as_str())
            .is_some()
        {
            return Ok(None);
        }
        self.ensure_page(&id, "regular", Some(name), None, now)?;
        self.require_page(&id)?.insert("kind", "tag")?;
        Ok(Some(tag_id.clone()))
    }

    fn validate_outline_fragment(&self, fragment: &OutlineFragment) -> Result<(), CoreError> {
        if fragment.kind != OUTLINE_FRAGMENT_KIND || fragment.version != OUTLINE_FRAGMENT_VERSION {
            return Err(CoreError::InvalidHierarchy(
                "unsupported outline fragment".to_owned(),
            ));
        }
        validate_outline_items(&fragment.items, "paste")?;
        if fragment.tags.len() > MAX_STRUCTURAL_TARGETS
            || fragment.pages.len() > MAX_STRUCTURAL_TARGETS
        {
            return Err(CoreError::InvalidHierarchy(
                "outline paste exceeds the reference limit".to_owned(),
            ));
        }
        if serde_json::to_vec(fragment)?.len() > MAX_OUTLINE_FRAGMENT_BYTES {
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
            validate_text(&tag.name, MAX_ENTITY_NAME_BYTES)?;
            validate_name(&tag.name, "tag")?;
        }
        let mut page_ids = BTreeSet::new();
        for page in &fragment.pages {
            if !page_ids.insert(page.id.clone()) {
                return Err(CoreError::InvalidHierarchy(
                    "outline fragment contains a duplicate page reference".to_owned(),
                ));
            }
            if page.journal_date.is_none() {
                validate_text(&page.title, MAX_ENTITY_NAME_BYTES)?;
                validate_name(&page.title, "page")?;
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
            if total_fields > MAX_STRUCTURAL_TARGETS {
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

    fn resolve_outline_fragment(
        &self,
        fragment: &OutlineFragment,
    ) -> Result<FragmentResolution, CoreError> {
        let same_graph = fragment.source_graph_id == self.graph_id;
        let mut tags = BTreeMap::new();
        let mut new_tags = Vec::new();
        let mut tag_names = live_tag_names(&self.doc)
            .into_iter()
            .map(|(id, name)| (canonical_entity_name(&name), id))
            .collect::<BTreeMap<_, _>>();
        let mut reserved_tag_ids = crate::entities::all(&self.doc)
            .keys()
            .filter_map(|id| TagId::new(id.to_string()).ok())
            .collect::<BTreeSet<_>>();
        for reference in &fragment.tags {
            let target = if same_graph && self.require_live_tag(&reference.id).is_ok() {
                reference.id.clone()
            } else if let Some(existing) = tag_names.get(&canonical_entity_name(&reference.name)) {
                existing.clone()
            } else {
                let id = fresh_fragment_tag_id(
                    &self.graph_id,
                    &fragment.source_graph_id,
                    &reference.id,
                    &reserved_tag_ids,
                )?;
                ensure_tag_name_available(&self.doc, &id, &reference.name)?;
                reserved_tag_ids.insert(id.clone());
                tag_names.insert(canonical_entity_name(&reference.name), id.clone());
                new_tags.push((id.clone(), reference.name.clone()));
                id
            };
            tags.insert(reference.id.clone(), target);
        }

        let mut pages = BTreeMap::new();
        let mut new_pages = Vec::new();
        let mut page_names = live_page_names(&self.doc)
            .into_iter()
            .map(|(id, name)| (canonical_entity_name(&name), id))
            .collect::<BTreeMap<_, _>>();
        let mut reserved_page_ids = crate::entities::all(&self.doc)
            .keys()
            .filter_map(|id| PageId::new(id.to_string()).ok())
            .collect::<BTreeSet<_>>();
        for (id, name) in &new_tags {
            page_names.insert(
                canonical_entity_name(name),
                PageId::new(id.as_str()).expect("valid entity ID"),
            );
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
            } else if let Some(existing) = page_names.get(&canonical_entity_name(&reference.title))
            {
                existing.clone()
            } else {
                let id = fresh_fragment_page_id(
                    &self.graph_id,
                    &fragment.source_graph_id,
                    &reference.id,
                    &reserved_page_ids,
                )?;
                reserved_page_ids.insert(id.clone());
                page_names.insert(canonical_entity_name(&reference.title), id.clone());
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

    fn block_is_plain_empty(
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

    fn history_effect(&self, entry: &HistoryEntry, direction: HistoryDirection) -> HistoryEffect {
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

    fn resolve_history_target(&self, target: &HistoryTarget) -> Option<EntityId> {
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

    fn entity_is_live(&self, entity: &EntityId) -> bool {
        match entity {
            EntityId::Page { id } => self.require_live_page(id).is_ok(),
            EntityId::Block { owner, id } => {
                self.require_live_outline_owner(owner).is_ok()
                    && self.require_block(owner, id).is_ok()
            }
        }
    }

    fn move_blocks(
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

    fn require_page(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        crate::entities::all(&self.doc)
            .get(page_id.as_str())
            .and_then(value_into_map)
            .ok_or_else(|| CoreError::PageNotFound(page_id.clone()))
    }

    fn require_live_page(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        let page = self.require_page(page_id)?;
        if bag_contains_key(
            &crate::entities::root(&page).ensure_mergeable_map("properties")?,
            &key("builtin.deleted-at"),
        ) {
            return Err(CoreError::PageDeleted(page_id.clone()));
        }
        Ok(page)
    }

    fn outline(&self, owner: &OutlineOwner) -> Result<LoroTree, CoreError> {
        let value = self
            .require_outline_owner(owner)?
            .get("outline")
            .ok_or_else(|| CoreError::InvalidHierarchy("owner outline is missing".to_owned()))?;
        let outline = value_into_tree(value)
            .ok_or_else(|| CoreError::InvalidHierarchy("owner outline is invalid".to_owned()))?;
        outline.enable_fractional_index(0);
        Ok(outline)
    }

    fn require_outline_owner(&self, owner: &OutlineOwner) -> Result<LoroMap, CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.require_page(id),
            OutlineOwner::Tag { id } => self.require_tag(id),
        }
    }

    fn require_live_outline_owner(&self, owner: &OutlineOwner) -> Result<LoroMap, CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.require_live_page(id),
            OutlineOwner::Tag { id } => {
                self.require_live_page(&PageId::new(id.as_str()).expect("valid entity ID"))
            }
        }
    }

    fn require_block(&self, owner: &OutlineOwner, block_id: &BlockId) -> Result<TreeID, CoreError> {
        let outline = self.outline(owner)?;
        require_block_in(&outline, block_id)
    }

    fn page_properties(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        Ok(self
            .page_root(page_id)?
            .ensure_mergeable_map("properties")?)
    }

    fn page_root(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        Ok(crate::entities::root(&self.require_page(page_id)?))
    }

    fn require_tag(&self, tag_id: &TagId) -> Result<LoroMap, CoreError> {
        crate::entities::tags(&self.doc)
            .get(tag_id.as_str())
            .and_then(value_into_map)
            .ok_or_else(|| CoreError::TagNotFound(tag_id.clone()))
    }

    fn require_live_tag(&self, tag_id: &TagId) -> Result<LoroMap, CoreError> {
        let tag = self.require_tag(tag_id)?;
        if bag_contains_key(
            &crate::entities::root(&tag).ensure_mergeable_map("properties")?,
            &key("builtin.deleted-at"),
        ) {
            return Err(CoreError::TagDeleted(tag_id.clone()));
        }
        if crate::entities::kind(&tag) != domain::EntityKind::Tag {
            return Err(CoreError::TagNotFound(tag_id.clone()));
        }
        Ok(tag)
    }

    fn tag_bag(&self, tag_id: &TagId, name: &str) -> Result<LoroMap, CoreError> {
        let record = self.require_tag(tag_id)?;
        let container = if name == "properties" {
            crate::entities::root(&record)
        } else {
            record
        };
        Ok(container.ensure_mergeable_map(name)?)
    }

    fn block_bag(&self, owner: &OutlineOwner, block_id: &BlockId) -> Result<LoroMap, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline
            .get_meta(require_block_in(&outline, block_id)?)?
            .ensure_mergeable_map("properties")?)
    }

    fn block_text(&self, owner: &OutlineOwner, block_id: &BlockId) -> Result<LoroText, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline
            .get_meta(require_block_in(&outline, block_id)?)?
            .ensure_mergeable_text("content")?)
    }

    fn entity_bag(&self, entity: &EntityId) -> Result<LoroMap, CoreError> {
        match entity {
            EntityId::Page { id } => self.page_properties(id),
            EntityId::Block { owner, id } => self.block_bag(owner, id),
        }
    }

    fn property_owner_bag(&self, owner: &PropertyOwner) -> Result<LoroMap, CoreError> {
        match owner {
            PropertyOwner::Page { id } => self.page_properties(id),
            PropertyOwner::Block { owner, id } => self.block_bag(owner, id),
            PropertyOwner::Tag { tag_id } => self.tag_bag(tag_id, "properties"),
            PropertyOwner::TagDefault { tag_id } => self.tag_bag(tag_id, "defaults"),
        }
    }

    fn require_default_query(&self, id: &DefaultQueryId) -> Result<LoroMap, CoreError> {
        let entry = default_queries_map(&self.doc)?
            .get(id.as_str())
            .and_then(value_into_map)
            .ok_or_else(|| {
                CoreError::InvalidHierarchy(format!("default query does not exist: {id}"))
            })?;
        if map_bool(&entry, "deleted") != Some(false) {
            return Err(CoreError::InvalidHierarchy(format!(
                "default query does not exist: {id}"
            )));
        }
        Ok(entry)
    }

    fn validate_query_owner(&self, owner: &QueryOwner) -> Result<(), CoreError> {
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

    fn require_query_document_for_owner(&self, owner: &QueryOwner) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { default_query_id } => self
                .require_default_query(default_query_id)?
                .get("document")
                .and_then(value_into_map)
                .ok_or_else(|| {
                    CoreError::InvalidHierarchy("default query document is missing".to_owned())
                }),
            _ => {
                let property = property_owner_from_query_owner(owner)
                    .expect("non-graph query owner has a property owner");
                require_query_document(&self.property_owner_bag(&property)?)
            }
        }
    }

    fn ensure_query_document_for_owner(&self, owner: &QueryOwner) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { .. } => self.require_query_document_for_owner(owner),
            _ => {
                let property = property_owner_from_query_owner(owner)
                    .expect("non-graph query owner has a property owner");
                ensure_query_document(&self.property_owner_bag(&property)?)
            }
        }
    }

    fn query_document(&self, owner: &QueryOwner) -> Result<PropertyDocument, CoreError> {
        let document = self.require_query_document_for_owner(owner)?;
        decode_query_document(&document).map_err(CoreError::InvalidHierarchy)
    }

    fn query_document_if_present(
        &self,
        owner: &QueryOwner,
    ) -> Result<Option<PropertyDocument>, CoreError> {
        if matches!(owner, QueryOwner::GraphDefault { .. }) {
            return self.query_document(owner).map(Some);
        }
        let property = property_owner_from_query_owner(owner)
            .expect("non-graph query owner has a property owner");
        let bag = self.property_owner_bag(&property)?;
        if !bag_contains_key(&bag, &key(QUERY_PROPERTY_KEY)) {
            return Ok(None);
        }
        let document = require_query_document(&bag)?;
        decode_query_document(&document)
            .map(Some)
            .map_err(CoreError::InvalidHierarchy)
    }

    fn entity_tags(&self, entity: &EntityId) -> Result<LoroMap, CoreError> {
        match entity {
            EntityId::Page { id } => Ok(self.page_root(id)?.ensure_mergeable_map("tag_refs")?),
            EntityId::Block { owner, id } => {
                let outline = self.outline(owner)?;
                Ok(outline
                    .get_meta(require_block_in(&outline, id)?)?
                    .ensure_mergeable_map("tag_refs")?)
            }
        }
    }

    fn validate_entity(&self, entity: &EntityId) -> Result<(), CoreError> {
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

    fn validate_property_owner(&self, owner: &PropertyOwner) -> Result<(), CoreError> {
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
    let mut property_bags = Vec::new();
    crate::entities::all(doc).for_each(|_, value| {
        let Some(record) = value_into_map(value) else {
            return;
        };
        for container in [crate::entities::root(&record), record.clone()] {
            for name in ["properties", "defaults"] {
                if let Some(bag) = container.get(name).and_then(value_into_map) {
                    property_bags.push(bag);
                }
            }
        }
        if let Some(outline) = record.get("outline").and_then(value_into_tree) {
            for node in outline.nodes() {
                if let Ok(meta) = outline.get_meta(node)
                    && let Some(bag) = meta.get("properties").and_then(value_into_map)
                {
                    property_bags.push(bag);
                }
            }
        }
    });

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
        let Some(document) = query_document_from_bag(&bag) else {
            continue;
        };
        rewrite_query_document_iris(&document, &replacements)?;
    }
    for query in graph_settings_snapshot(doc)?.default_queries {
        let queries = default_queries_map(doc)?;
        let entry = queries
            .get(query.id.as_str())
            .and_then(value_into_map)
            .ok_or_else(|| CoreError::InvalidHierarchy("default query is missing".to_owned()))?;
        let document = entry
            .get("document")
            .and_then(value_into_map)
            .ok_or_else(|| {
                CoreError::InvalidHierarchy("default query document is missing".to_owned())
            })?;
        rewrite_query_document_iris(&document, &replacements)?;
    }
    Ok(())
}

fn rewrite_query_document_iris(
    document: &LoroMap,
    replacements: &[(String, String)],
) -> Result<(), CoreError> {
    if map_string(document, "schema").as_deref() != Some(QUERY_DOCUMENT_SCHEMA)
        || map_i64(document, "version") != Some(i64::from(QUERY_DOCUMENT_VERSION))
    {
        return Ok(());
    }
    let Some(views) = document.get("views").and_then(value_into_map) else {
        return Ok(());
    };
    let mut sources = Vec::new();
    views.for_each(|_, value| {
        let Some(view) = value_into_map(value) else {
            return;
        };
        let Some(definition) = view.get("definition").and_then(value_into_map) else {
            return;
        };
        let Some(source) = definition.get("source").and_then(value_into_text) else {
            return;
        };
        sources.push(source);
    });
    for source in sources {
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

struct StoredQueryDocument {
    owner: Option<QueryOwner>,
    document: LoroMap,
}

fn query_document_from_bag(bag: &LoroMap) -> Option<LoroMap> {
    let query_key = key(QUERY_PROPERTY_KEY);
    bag.get(query_key.as_str())
        .and_then(value_into_map)
        .filter(|field| {
            stored_property_shape(field, &query_key).is_ok_and(|shape| {
                shape.value_type == PropertyType::Document
                    && shape.cardinality == Cardinality::Single
            })
        })
        .and_then(|field| field.get(PROPERTY_DOCUMENT_KEY))
        .and_then(value_into_map)
}

fn push_query_document(
    documents: &mut Vec<StoredQueryDocument>,
    bag: &LoroMap,
    owner: Option<QueryOwner>,
) {
    if let Some(document) = query_document_from_bag(bag) {
        documents.push(StoredQueryDocument { owner, document });
    }
}

/// Enumerates non-settings query documents with their stable semantic owner.
/// Graph-default documents are projected once by `project_graph_settings`.
fn stored_query_documents(doc: &LoroDoc) -> Vec<StoredQueryDocument> {
    let mut documents = Vec::new();
    crate::entities::all(doc).for_each(|id, value| {
        let Some(record) = value_into_map(value) else {
            return;
        };
        let owner = crate::entities::owner(id, &record);
        let query_owner = match &owner {
            OutlineOwner::Page { id } => QueryOwner::Page { id: id.clone() },
            OutlineOwner::Tag { id } => QueryOwner::Tag { tag_id: id.clone() },
        };
        if let Some(bag) = crate::entities::root(&record)
            .get("properties")
            .and_then(value_into_map)
        {
            push_query_document(&mut documents, &bag, Some(query_owner));
        }
        if let Some(bag) = record.get("defaults").and_then(value_into_map) {
            push_query_document(&mut documents, &bag, None);
        }
        if let Some(outline) = record.get("outline").and_then(value_into_tree) {
            for node in outline.nodes() {
                if let Ok(meta) = outline.get_meta(node)
                    && let Some(bag) = meta.get("properties").and_then(value_into_map)
                {
                    push_query_document(
                        &mut documents,
                        &bag,
                        Some(QueryOwner::Block {
                            owner: owner.clone(),
                            id: block_id(node),
                        }),
                    );
                }
            }
        }
    });
    documents.sort_by(|a, b| a.owner.cmp(&b.owner));
    documents
}

fn validate_current_query_documents(doc: &LoroDoc) -> Result<(), CoreError> {
    for stored in stored_query_documents(doc) {
        project_query_document(&stored.document).map_err(CoreError::InvalidHierarchy)?;
    }
    Ok(())
}

pub(crate) fn verify_schema(doc: &LoroDoc, graph_id: &GraphId) -> Result<(), CoreError> {
    validate_causal_document(doc, graph_id)?;
    validate_current_graph_settings(doc)?;
    validate_current_query_documents(doc)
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
    if items.len() > MAX_STRUCTURAL_TARGETS {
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
        validate_text(item.markdown(), MAX_BLOCK_TEXT_BYTES)?;
        total_text = total_text.saturating_add(item.markdown().len());
        if total_text > MAX_BLOCK_TEXT_BYTES {
            return Err(CoreError::InvalidHierarchy(format!(
                "outline {operation} exceeds the text limit"
            )));
        }
        previous_depth = item.depth();
    }
    Ok(())
}

fn validate_text(value: &str, max: usize) -> Result<(), CoreError> {
    if value.len() > max {
        Err(CoreError::TextTooLong)
    } else if value.contains(PAGE_REFERENCE_CHAR) {
        Err(CoreError::InvalidHierarchy(
            "text contains the reserved page-reference atom".to_owned(),
        ))
    } else {
        Ok(())
    }
}

fn validate_default_query_title(value: &str) -> Result<(), CoreError> {
    if value.chars().count() > MAX_DEFAULT_QUERY_TITLE {
        Err(CoreError::TextTooLong)
    } else {
        Ok(())
    }
}

fn canonical_entity_name(value: &str) -> String {
    value
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn validate_name(value: &str, entity: &'static str) -> Result<(), CoreError> {
    if canonical_entity_name(value).is_empty() {
        Err(CoreError::EmptyName { entity })
    } else {
        Ok(())
    }
}

fn live_page_names(doc: &LoroDoc) -> Vec<(PageId, String)> {
    page_directory(doc, &mut Vec::new())
        .into_iter()
        .filter(|entry| !entry.deleted && entry.journal_date.is_none())
        .map(|entry| (entry.id, entry.title))
        .collect()
}

fn live_tag_names(doc: &LoroDoc) -> Vec<(TagId, String)> {
    let mut quarantined = Vec::new();
    tag_summaries(doc, &mut quarantined)
        .into_iter()
        .map(|tag| (tag.id, tag.name))
        .collect()
}

/// Whether a tag reference names a live entity. Projection asks per
/// reference, so its cost follows the outline rather than the graph.
fn tag_is_live(doc: &LoroDoc, tag_id: &TagId) -> bool {
    crate::entities::all(doc)
        .get(tag_id.as_str())
        .and_then(value_into_map)
        .and_then(|record| {
            crate::entities::root(&record)
                .get("properties")
                .and_then(value_into_map)
        })
        .is_some_and(|properties| !bag_contains_key(&properties, &key("builtin.deleted-at")))
}

/// The directory title of one referenced page, read from that page alone.
fn page_title(doc: &LoroDoc, page_id: &PageId) -> Option<String> {
    let page = crate::entities::all(doc)
        .get(page_id.as_str())
        .and_then(value_into_map)?;
    project_page_header(page_id, &page, doc, &mut ProjectionDiagnostics::default())
        .map(|header| header.directory.title)
}

fn ensure_page_name_available(
    doc: &LoroDoc,
    page_id: &PageId,
    name: &str,
) -> Result<(), CoreError> {
    let canonical = canonical_entity_name(name);
    if let Some((existing, _)) = live_page_names(doc)
        .into_iter()
        .find(|(id, title)| id != page_id && canonical_entity_name(title) == canonical)
    {
        return Err(CoreError::PageNameConflict {
            name: name.to_owned(),
            existing,
        });
    }
    Ok(())
}

fn ensure_tag_name_available(doc: &LoroDoc, tag_id: &TagId, name: &str) -> Result<(), CoreError> {
    ensure_page_name_available(
        doc,
        &PageId::new(tag_id.as_str()).expect("valid entity ID"),
        name,
    )
    .map_err(|error| match error {
        CoreError::PageNameConflict { name, existing } => CoreError::TagNameConflict {
            name,
            existing: TagId::new(existing.as_str()).expect("valid entity ID"),
        },
        error => error,
    })
}

pub(crate) fn validate_entity_names(doc: &LoroDoc) -> Result<(), CoreError> {
    for (_, name) in live_page_names(doc) {
        validate_name(&name, "page")?;
    }
    for (_, name) in live_tag_names(doc) {
        validate_name(&name, "tag")?;
    }
    Ok(())
}

fn is_journal_page(properties: &PropertyBag) -> bool {
    properties
        .get("builtin.page-kind")
        .is_some_and(|entry| entry.values == [PropertyValue::String("journal".to_owned())])
}

fn page_title_limit_conflicts<'a>(
    pages: impl IntoIterator<Item = (&'a PageId, &'a str)>,
) -> Vec<GraphConflict> {
    pages
        .into_iter()
        .filter(|(_, title)| title.len() > MAX_ENTITY_NAME_BYTES)
        .map(|(page_id, title)| GraphConflict::TextLimitExceeded {
            target: TextTarget::PageTitle {
                page_id: page_id.clone(),
            },
            actual_bytes: title.len(),
            limit: MAX_ENTITY_NAME_BYTES,
        })
        .collect()
}

/// Combines conflicts after entity-name projection. Each input is already in
/// canonical order, so the public conflict order is independent of map
/// iteration order.
fn projection_conflicts<'page, 'tag>(
    pages: impl IntoIterator<Item = (&'page PageId, &'page str)>,
    tags: impl IntoIterator<Item = (&'tag TagId, &'tag str)>,
    overflow_ids: Vec<DefaultQueryId>,
    text_conflicts: Vec<GraphConflict>,
    query_conflicts: Vec<GraphConflict>,
) -> Vec<GraphConflict> {
    let mut names = BTreeMap::<String, Vec<PageId>>::new();
    for (id, name) in pages {
        names
            .entry(canonical_entity_name(name))
            .or_default()
            .push(id.clone());
    }
    for (id, name) in tags {
        names
            .entry(canonical_entity_name(name))
            .or_default()
            .push(PageId::new(id.as_str()).expect("valid entity ID"));
    }
    let mut conflicts = names
        .into_iter()
        .filter_map(|(canonical_name, mut entity_ids)| {
            if entity_ids.len() < 2 {
                return None;
            }
            entity_ids.sort();
            Some(GraphConflict::DuplicateEntityName {
                canonical_name,
                entity_ids,
            })
        })
        .collect::<Vec<_>>();
    if !overflow_ids.is_empty() {
        conflicts.push(GraphConflict::DefaultQueryOverflow { overflow_ids });
    }
    conflicts.extend(text_conflicts);
    conflicts.extend(query_conflicts);
    conflicts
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

fn query_owner_from_property_owner(owner: &PropertyOwner) -> Option<QueryOwner> {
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
fn tree_id(value: &BlockId) -> Result<TreeID, CoreError> {
    TreeID::try_from(value.as_str()).map_err(CoreError::Loro)
}

fn require_block_in(outline: &LoroTree, block_id: &BlockId) -> Result<TreeID, CoreError> {
    let tree = tree_id(block_id).map_err(|_| CoreError::BlockNotFound(block_id.clone()))?;
    if !outline.contains(tree) || outline.is_node_deleted(&tree)? {
        return Err(CoreError::BlockNotFound(block_id.clone()));
    }
    Ok(tree)
}

fn property_member_slot(value: &PropertyValue) -> Result<String, CoreError> {
    let encoded = serde_json::to_vec(value)?;
    Ok(hex::encode(Sha256::digest(encoded)))
}

fn initialize_node(node: &LoroMap, content: &str) -> Result<(), CoreError> {
    let text = node.ensure_mergeable_text("content")?;
    if text.len_unicode() == 0 && !content.is_empty() {
        text.insert(0, content)?;
    }
    let _ = node.ensure_mergeable_map("properties")?;
    let _ = node.ensure_mergeable_map("tag_refs")?;
    Ok(())
}

fn initialize_created_node(node: &LoroMap, content: &str, now: &str) -> Result<(), CoreError> {
    initialize_node(node, content)?;
    initialize_lifecycle(&node.ensure_mergeable_map("properties")?, now)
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
    for suffix in 0..=MAX_STRUCTURAL_TARGETS {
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
    for suffix in 0..=MAX_STRUCTURAL_TARGETS {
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
    let field =
        ensure_property_field(bag, &query_key, PropertyType::Document, Cardinality::Single)?;
    let document = required_property_payload_map(&field, PROPERTY_DOCUMENT_KEY, &query_key)?;
    write_query_document_map(&document, snapshot)
}

fn write_query_document_map(
    document: &LoroMap,
    snapshot: &PropertyDocument,
) -> Result<(), CoreError> {
    snapshot.validate()?;
    document.insert("schema", snapshot.schema.as_str())?;
    document.insert("version", i64::from(snapshot.version))?;
    document.insert("default_view_id", snapshot.default_view_id.as_str())?;
    let views = document.ensure_mergeable_map("views")?;
    for view_id in views.keys() {
        views.delete(&view_id)?;
    }
    for view in &snapshot.views {
        put_query_view(document, view)?;
    }
    Ok(())
}

fn initialize_lifecycle(properties: &LoroMap, now: &str) -> Result<(), CoreError> {
    let value = PropertyValue::String(now.to_owned());
    set_single(properties, &key("builtin.created-at"), &value)?;
    set_single(properties, &key("builtin.updated-at"), &value)
}

fn replace_text(text: &LoroText, content: &str) -> Result<(), CoreError> {
    if text.len_unicode() > 0 {
        text.delete(0, text.len_unicode())?;
    }
    if !content.is_empty() {
        text.insert(0, content)?;
    }
    Ok(())
}

fn encode_value(value: &PropertyValue) -> Result<String, CoreError> {
    Ok(serde_json::to_string(value)?)
}

fn ensure_property_field(
    map: &LoroMap,
    key: &PropertyKey,
    value_type: PropertyType,
    cardinality: Cardinality,
) -> Result<LoroMap, CoreError> {
    validate_property_shape(key, value_type, cardinality)?;
    if value_type == PropertyType::Document && cardinality == Cardinality::Set {
        return Err(CoreError::Property(PropertyError::WrongCardinality {
            key: key.to_string(),
            expected: Cardinality::Single,
            actual: Cardinality::Set,
        }));
    }
    if let Some(value) = map.get(key.as_str()) {
        let field = value_into_map(value).ok_or_else(|| {
            CoreError::InvalidHierarchy(format!("property field {key} is not a map"))
        })?;
        let existing = stored_property_shape(&field, key)?;
        validate_property_shape(key, existing.value_type, existing.cardinality)?;
        if existing.value_type != value_type {
            return Err(CoreError::Property(PropertyError::WrongType {
                key: key.to_string(),
                expected: existing.value_type,
                actual: value_type,
            }));
        }
        if existing.cardinality != cardinality {
            return Err(CoreError::Property(PropertyError::WrongCardinality {
                key: key.to_string(),
                expected: existing.cardinality,
                actual: cardinality,
            }));
        }
        validate_property_payload_shape(&field, key, existing)?;
        return Ok(field);
    }

    // A regular child has a fresh op-derived identity. Removing the outer map
    // reference therefore makes every edit inside the old generation inert,
    // while recreating cannot surface its preserved payload.
    let field = map.insert_container(key.as_str(), LoroMap::new())?;
    let shape = StoredPropertyShape {
        value_type,
        cardinality,
    };
    field.insert(PROPERTY_SHAPE_KEY, serde_json::to_string(&shape)?)?;
    match (value_type, cardinality) {
        (PropertyType::Document, Cardinality::Single) => {
            let _ = field.ensure_mergeable_map(PROPERTY_DOCUMENT_KEY)?;
        }
        (PropertyType::Document, Cardinality::Set) => unreachable!(),
        (_, Cardinality::Set) => {
            let _ = field.ensure_mergeable_map(PROPERTY_SET_KEY)?;
        }
        (_, Cardinality::Single) => {}
    }
    Ok(field)
}

fn set_single(map: &LoroMap, key: &PropertyKey, value: &PropertyValue) -> Result<(), CoreError> {
    let field = ensure_property_field(map, key, value.property_type(), Cardinality::Single)?;
    field.insert(PROPERTY_SINGLE_KEY, encode_value(value)?)?;
    Ok(())
}

fn set_repeated(map: &LoroMap, key: &PropertyKey, value: &PropertyValue) -> Result<(), CoreError> {
    let field = ensure_property_field(map, key, value.property_type(), Cardinality::Set)?;
    required_property_payload_map(&field, PROPERTY_SET_KEY, key)?
        .insert(&property_member_slot(value)?, encode_value(value)?)?;
    Ok(())
}

fn ensure_query_document(map: &LoroMap) -> Result<LoroMap, CoreError> {
    let query_key = key(QUERY_PROPERTY_KEY);
    let created = !bag_contains_key(map, &query_key);
    let field =
        ensure_property_field(map, &query_key, PropertyType::Document, Cardinality::Single)?;
    let document = required_property_payload_map(&field, PROPERTY_DOCUMENT_KEY, &query_key)?;
    if created {
        document.insert("schema", QUERY_DOCUMENT_SCHEMA)?;
        document.insert("version", i64::from(QUERY_DOCUMENT_VERSION))?;
        let defaults = PropertyDocument::default_query(String::new());
        document.insert("default_view_id", defaults.default_view_id.as_str())?;
        for view in &defaults.views {
            put_query_view(&document, view)?;
        }
    } else {
        let decoded = decode_query_document(&document).map_err(CoreError::InvalidHierarchy)?;
        decoded.validate()?;
    }
    Ok(document)
}

/// Writes the complete query authority with one LWW map operation.
fn write_query_plan_state(definition: &LoroMap, plan: Option<&QueryPlan>) -> Result<(), CoreError> {
    let state = plan.map_or(StoredPlanState::Raw, |plan| StoredPlanState::Built {
        version: QUERY_PLAN_STATE_VERSION,
        plan: plan.clone(),
    });
    definition.insert(QUERY_PLAN_STATE_KEY, serde_json::to_string(&state)?)?;
    Ok(())
}

fn require_query_document(map: &LoroMap) -> Result<LoroMap, CoreError> {
    let query_key = key(QUERY_PROPERTY_KEY);
    let Some(field) = map.get(query_key.as_str()).and_then(value_into_map) else {
        return Err(PropertyError::InvalidDocument("query document is missing".to_owned()).into());
    };
    let shape = stored_property_shape(&field, &query_key)?;
    if shape.value_type != PropertyType::Document || shape.cardinality != Cardinality::Single {
        return Err(
            PropertyError::InvalidDocument("query property shape is invalid".to_owned()).into(),
        );
    }
    required_property_payload_map(&field, PROPERTY_DOCUMENT_KEY, &query_key)
}

fn stored_property_shape(
    field: &LoroMap,
    key: &PropertyKey,
) -> Result<StoredPropertyShape, CoreError> {
    let encoded = field
        .get(PROPERTY_SHAPE_KEY)
        .and_then(value_into_string)
        .ok_or_else(|| {
            CoreError::InvalidHierarchy(format!("property field {key} has no valid shape"))
        })?;
    Ok(serde_json::from_str(&encoded)?)
}

fn required_property_payload_map(
    field: &LoroMap,
    slot: &str,
    key: &PropertyKey,
) -> Result<LoroMap, CoreError> {
    field.get(slot).and_then(value_into_map).ok_or_else(|| {
        CoreError::InvalidHierarchy(format!("property field {key} has no valid {slot} payload"))
    })
}

fn validate_property_payload_shape(
    field: &LoroMap,
    key: &PropertyKey,
    shape: StoredPropertyShape,
) -> Result<(), CoreError> {
    match (shape.value_type, shape.cardinality) {
        (PropertyType::Document, Cardinality::Single) => {
            required_property_payload_map(field, PROPERTY_DOCUMENT_KEY, key)?;
        }
        (PropertyType::Document, Cardinality::Set) => {
            return Err(CoreError::InvalidHierarchy(format!(
                "property field {key} has invalid document cardinality"
            )));
        }
        (_, Cardinality::Set) => {
            required_property_payload_map(field, PROPERTY_SET_KEY, key)?;
        }
        (_, Cardinality::Single) => {}
    }
    Ok(())
}

fn put_query_view(document: &LoroMap, view: &QueryView) -> Result<(), CoreError> {
    let views = document.ensure_mergeable_map("views")?;
    let created = views.get(view.id.as_str()).is_none();
    let stored = views.ensure_mergeable_map(view.id.as_str())?;
    stored.insert("name", view.name.as_str())?;
    stored.insert(
        "kind",
        match view.kind {
            QueryViewKind::Table => "table",
            QueryViewKind::List => "list",
        },
    )?;
    stored.insert("position", i64::from(view.position))?;
    stored.insert("columns", serde_json::to_string(&view.columns)?)?;
    stored.insert("options", serde_json::to_string(&view.options)?)?;
    // Editing an existing view never clears its tombstone. A concurrent remove
    // therefore wins over writes to the view's other fields; recreating a view
    // uses a new stable ID.
    if created {
        stored.insert("deleted", false)?;
        write_query_definition(
            &stored.ensure_mergeable_map("definition")?,
            &view.definition,
        )?;
    }
    Ok(())
}

fn write_query_definition(
    definition: &LoroMap,
    snapshot: &QueryDefinition,
) -> Result<(), CoreError> {
    let snapshot = normalized_query_definition(snapshot)?;
    definition.insert("language", snapshot.language.as_str())?;
    replace_text(
        &definition.ensure_mergeable_text("source")?,
        &snapshot.source,
    )?;
    write_query_plan_state(definition, snapshot.plan.as_ref())
}

fn derived_query_source(plan: &QueryPlan) -> Result<String, CoreError> {
    let source = derive_plan_source(plan)
        .map_err(|error| CoreError::Property(PropertyError::InvalidDocument(error.to_string())))?;
    if source.len() > MAX_QUERY_SOURCE_BYTES {
        return Err(CoreError::TextTooLong);
    }
    Ok(source)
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

fn require_query_view(document: &LoroMap, view_id: &QueryViewId) -> Result<LoroMap, CoreError> {
    let view = document
        .get("views")
        .and_then(value_into_map)
        .and_then(|views| views.get(view_id.as_str()))
        .and_then(value_into_map)
        .ok_or_else(|| PropertyError::InvalidDocument("query view does not exist".to_owned()))?;
    if map_bool(&view, "deleted") == Some(true) {
        return Err(PropertyError::InvalidDocument("query view does not exist".to_owned()).into());
    }
    Ok(view)
}

fn require_query_definition(
    document: &LoroMap,
    view_id: &QueryViewId,
) -> Result<LoroMap, CoreError> {
    require_query_view(document, view_id)?
        .get("definition")
        .and_then(value_into_map)
        .ok_or_else(|| {
            PropertyError::InvalidDocument("query view definition is missing".to_owned()).into()
        })
}

struct ProjectedQueryDocument {
    document: PropertyDocument,
    overflow_ids: Vec<QueryViewId>,
    unavailable_default: Option<(QueryViewId, QueryViewId)>,
    source_overflows: Vec<(QueryViewId, usize)>,
}

fn append_query_projection_conflicts(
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

fn decode_query_document(document: &LoroMap) -> Result<PropertyDocument, String> {
    Ok(project_query_document(document)?.document)
}

fn project_query_document(document: &LoroMap) -> Result<ProjectedQueryDocument, String> {
    let schema = map_string(document, "schema")
        .ok_or_else(|| "query document schema is missing".to_owned())?;
    let version = map_i64(document, "version")
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| "query document version is invalid".to_owned())?;
    project_query_document_with(document, schema, version, |view, raw_id| {
        read_query_definition(
            &view
                .get("definition")
                .and_then(value_into_map)
                .ok_or_else(|| format!("query view {raw_id} definition is missing"))?,
            &format!("query view {raw_id}"),
        )
    })
}

fn project_query_document_with(
    document: &LoroMap,
    schema: String,
    version: u32,
    mut decode_definition: impl FnMut(&LoroMap, &str) -> Result<QueryDefinition, String>,
) -> Result<ProjectedQueryDocument, String> {
    let requested_default_view_id = QueryViewId::new(
        map_string(document, "default_view_id")
            .ok_or_else(|| "query document default view is missing".to_owned())?,
    )
    .map_err(|error| error.to_string())?;
    let views = document
        .get("views")
        .and_then(value_into_map)
        .ok_or_else(|| "query document views are missing".to_owned())?;
    let mut decoded = Vec::new();
    let mut issues = Vec::new();
    views.for_each(|raw_id, value| {
        let Some(view) = value_into_map(value) else {
            issues.push(format!("query view {raw_id} is not a map"));
            return;
        };
        if map_bool(&view, "deleted") == Some(true) {
            return;
        }
        let parsed = (|| {
            let id = QueryViewId::new(raw_id).map_err(|error| error.to_string())?;
            let name = map_string(&view, "name")
                .ok_or_else(|| format!("query view {raw_id} name is missing"))?;
            let definition = decode_definition(&view, raw_id)?;
            let kind = match map_string(&view, "kind").as_deref() {
                Some("table") => QueryViewKind::Table,
                Some("list") => QueryViewKind::List,
                _ => return Err(format!("query view {raw_id} kind is invalid")),
            };
            let position = map_i64(&view, "position")
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| format!("query view {raw_id} position is invalid"))?;
            let columns = map_string(&view, "columns")
                .and_then(|value| serde_json::from_str::<Vec<QueryViewColumn>>(&value).ok())
                .ok_or_else(|| format!("query view {raw_id} columns are invalid"))?;
            // Presentation switches decode leniently: a view written by a peer
            // that predates them, or by one that added a switch this build does
            // not know, still opens on this build's defaults.
            let options = map_string(&view, "options")
                .and_then(|value| serde_json::from_str::<QueryViewOptions>(&value).ok())
                .unwrap_or_default();
            Ok(QueryView {
                id,
                name,
                definition,
                kind,
                position,
                columns,
                options,
            })
        })();
        match parsed {
            Ok(view) => decoded.push(view),
            Err(issue) => issues.push(issue),
        }
    });
    if let Some(issue) = issues.into_iter().next() {
        return Err(issue);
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
    // Shape corruption is never mergeable. Source length is different: each
    // branch can stay within budget while LoroText retains both insertions, so
    // it belongs to the conflict projection rather than import validation.
    for view in &decoded {
        view.validate_structure()
            .map_err(|error| error.to_string())?;
    }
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
        schema,
        version,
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

fn read_query_definition(map: &LoroMap, label: &str) -> Result<QueryDefinition, String> {
    let language =
        map_string(map, "language").ok_or_else(|| format!("{label} language is missing"))?;
    let raw_source = map
        .get("source")
        .and_then(value_into_text)
        .map(|text| text.to_string())
        .ok_or_else(|| format!("{label} source is missing"))?;
    let candidate = decode_query_plan_state(map, label).map_err(|error| error.to_string())?;
    let (source, plan) = match candidate {
        Some(plan) => (
            derived_query_source(&plan).unwrap_or(raw_source),
            Some(plan),
        ),
        None => (raw_source, None),
    };
    Ok(QueryDefinition {
        source,
        language,
        plan,
    })
}

fn default_queries_map(doc: &LoroDoc) -> Result<LoroMap, CoreError> {
    let settings = doc.get_map("graph_settings");
    if map_i64(&settings, "schema_version") != Some(i64::from(GRAPH_SETTINGS_SCHEMA_VERSION)) {
        return Err(CoreError::InvalidHierarchy(
            "graph settings schema is missing or unsupported".to_owned(),
        ));
    }
    settings
        .get("default_queries")
        .and_then(value_into_map)
        .ok_or_else(|| {
            CoreError::InvalidHierarchy("graph default queries map is missing".to_owned())
        })
}

struct StoredDefaultQuery {
    id: DefaultQueryId,
    title: String,
    position: u32,
    document: LoroMap,
}

fn stored_default_queries(doc: &LoroDoc) -> Result<Vec<StoredDefaultQuery>, CoreError> {
    let queries = default_queries_map(doc)?;
    let mut stored = Vec::new();
    let mut issue = None;
    queries.for_each(|raw_id, value| {
        if issue.is_some() {
            return;
        }
        let parsed = (|| {
            let id = DefaultQueryId::new(raw_id).map_err(|error| error.to_string())?;
            let entry = value_into_map(value)
                .ok_or_else(|| format!("default query {raw_id} is not a map"))?;
            let deleted = map_bool(&entry, "deleted")
                .ok_or_else(|| format!("default query {raw_id} tombstone is missing"))?;
            if deleted {
                return Ok(None);
            }
            let title = map_string(&entry, "title")
                .ok_or_else(|| format!("default query {raw_id} title is missing"))?;
            if title.chars().count() > MAX_DEFAULT_QUERY_TITLE {
                return Err(format!("default query {raw_id} title is too long"));
            }
            let position = map_i64(&entry, "position")
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| format!("default query {raw_id} position is invalid"))?;
            let document = entry
                .get("document")
                .and_then(value_into_map)
                .ok_or_else(|| format!("default query {raw_id} document is missing"))?;
            Ok(Some(StoredDefaultQuery {
                id,
                title,
                position,
                document,
            }))
        })();
        match parsed {
            Ok(Some(query)) => stored.push(query),
            Ok(None) => {}
            Err(error) => issue = Some(error),
        }
    });
    if let Some(issue) = issue {
        return Err(CoreError::InvalidHierarchy(issue));
    }
    stored.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(stored)
}

struct ProjectedGraphSettings {
    settings: GraphSettings,
    overflow_ids: Vec<DefaultQueryId>,
    query_conflicts: Vec<GraphConflict>,
}

struct ProjectedGraph {
    pages: BTreeMap<PageId, PageSnapshot>,
    page_directory: Vec<PageDirectoryEntry>,
    tags: Vec<TagSnapshot>,
    settings: GraphSettings,
    conflicts: Vec<GraphConflict>,
    quarantined: Vec<String>,
}

#[derive(Default)]
struct ProjectionDiagnostics {
    quarantined: Vec<String>,
    text_conflicts: Vec<GraphConflict>,
    query_conflicts: Vec<GraphConflict>,
}

impl ProjectionDiagnostics {
    fn sort(&mut self) {
        self.quarantined.sort();
        self.text_conflicts.sort_by_cached_key(conflict_sort_key);
        self.query_conflicts.sort_by_cached_key(conflict_sort_key);
    }
}

fn conflict_sort_key(conflict: &GraphConflict) -> String {
    serde_json::to_string(conflict).expect("graph conflicts are always JSON-serializable")
}

/// Decodes every canonical entry, then bounds only the published projection.
/// A merge may exceed the local creation limit; dropping those entries would
/// lose valid CRDT operations, while rejecting them would break merge closure.
fn project_graph_settings(doc: &LoroDoc) -> Result<ProjectedGraphSettings, CoreError> {
    let mut visible = Vec::new();
    let mut overflow_ids = Vec::new();
    let mut query_conflicts = Vec::new();
    for (index, stored) in stored_default_queries(doc)?.into_iter().enumerate() {
        let query_projection =
            project_query_document(&stored.document).map_err(CoreError::InvalidHierarchy)?;
        append_query_projection_conflicts(
            &mut query_conflicts,
            QueryOwner::GraphDefault {
                default_query_id: stored.id.clone(),
            },
            &query_projection,
        );
        if index < MAX_DEFAULT_QUERIES {
            visible.push(DefaultQuerySnapshot {
                id: stored.id,
                title: stored.title,
                position: stored.position,
                document: query_projection.document,
            });
        } else {
            overflow_ids.push(stored.id);
        }
    }
    Ok(ProjectedGraphSettings {
        settings: GraphSettings {
            default_queries: visible,
        },
        overflow_ids,
        query_conflicts,
    })
}

fn graph_settings_snapshot(doc: &LoroDoc) -> Result<GraphSettings, CoreError> {
    Ok(project_graph_settings(doc)?.settings)
}

fn validate_current_graph_settings(doc: &LoroDoc) -> Result<(), CoreError> {
    project_graph_settings(doc).map(|_| ())
}

fn bag_contains_key(map: &LoroMap, key: &PropertyKey) -> bool {
    map.get(key.as_str()).is_some()
}

fn clear_property_values(map: &LoroMap, key: &PropertyKey) -> Result<(), CoreError> {
    let Some(field) = map.get(key.as_str()).and_then(value_into_map) else {
        return Ok(());
    };
    let shape = stored_property_shape(&field, key)?;
    match (shape.value_type, shape.cardinality) {
        (PropertyType::Document, _) => {
            return Err(PropertyError::DocumentCommandRequired(key.to_string()).into());
        }
        (_, Cardinality::Single) => {
            field.delete(PROPERTY_SINGLE_KEY)?;
        }
        (_, Cardinality::Set) => {
            let values = required_property_payload_map(&field, PROPERTY_SET_KEY, key)?;
            for member in values.keys() {
                values.delete(&member)?;
            }
        }
    }
    Ok(())
}

fn remove_property_field(map: &LoroMap, key: &PropertyKey) -> Result<(), CoreError> {
    // Deleting only the selected generation is the remove-wins boundary. Any
    // concurrent operation against that generation remains causally valid but
    // unreachable; a later declaration inserts a fresh regular child.
    map.delete(key.as_str())?;
    Ok(())
}

fn remove_repeated_value(
    map: &LoroMap,
    key: &PropertyKey,
    value: &PropertyValue,
) -> Result<(), CoreError> {
    let Some(field) = map.get(key.as_str()).and_then(value_into_map) else {
        return Ok(());
    };
    let shape = stored_property_shape(&field, key)?;
    if shape.value_type != value.property_type() || shape.cardinality != Cardinality::Set {
        return Ok(());
    }
    required_property_payload_map(&field, PROPERTY_SET_KEY, key)?
        .delete(&property_member_slot(value)?)?;
    Ok(())
}

fn decode_bag(map: &LoroMap) -> (PropertyBag, Vec<String>) {
    let mut ignored_query_conflicts = Vec::new();
    decode_bag_with_owner(map, None, &mut ignored_query_conflicts)
}

fn project_bag_child(
    parent: &LoroMap,
    name: &str,
    owner: Option<&PropertyOwner>,
    diagnostics: &mut ProjectionDiagnostics,
) -> (PropertyBag, Vec<String>) {
    match parent.get(name).and_then(value_into_map) {
        Some(map) => decode_bag_with_owner(&map, owner, &mut diagnostics.query_conflicts),
        None => (
            PropertyBag::new(),
            vec![format!("property-bag:{name}:missing-or-invalid")],
        ),
    }
}

fn decode_bag_with_owner(
    map: &LoroMap,
    owner: Option<&PropertyOwner>,
    query_conflicts: &mut Vec<GraphConflict>,
) -> (PropertyBag, Vec<String>) {
    let mut fields = BTreeMap::<PropertyKey, PropertyField>::new();
    let mut issues = Vec::new();
    map.for_each(|slot, value| {
        let Ok(key) = PropertyKey::new(slot) else {
            issues.push(format!("property-slot:{slot}:invalid-key"));
            return;
        };
        let Some(stored) = value_into_map(value) else {
            issues.push(format!("property-slot:{slot}:not-field-map"));
            return;
        };
        let Ok(shape) = stored_property_shape(&stored, &key) else {
            issues.push(format!("property-slot:{slot}:invalid-shape"));
            return;
        };
        if validate_property_shape(&key, shape.value_type, shape.cardinality).is_err() {
            issues.push(format!("property-slot:{slot}:contract-violation"));
            return;
        }
        let payload_key = match (shape.value_type, shape.cardinality) {
            (PropertyType::Document, Cardinality::Single) => PROPERTY_DOCUMENT_KEY,
            (PropertyType::Document, Cardinality::Set) => {
                issues.push(format!("property-slot:{slot}:invalid-document-cardinality"));
                return;
            }
            (_, Cardinality::Single) => PROPERTY_SINGLE_KEY,
            (_, Cardinality::Set) => PROPERTY_SET_KEY,
        };
        if stored
            .keys()
            .any(|name| name.as_ref() != PROPERTY_SHAPE_KEY && name.as_ref() != payload_key)
        {
            issues.push(format!("property-slot:{slot}:invalid-payload-slot"));
            return;
        }
        let mut field = PropertyField {
            key: key.clone(),
            value_type: shape.value_type,
            cardinality: shape.cardinality,
            values: Vec::new(),
        };
        match (shape.value_type, shape.cardinality) {
            (PropertyType::Document, Cardinality::Single) => {
                let Some(document) = stored.get(PROPERTY_DOCUMENT_KEY).and_then(value_into_map)
                else {
                    issues.push(format!("property-slot:{slot}:not-document-map"));
                    return;
                };
                let schema = map_string(&document, "schema");
                let version =
                    map_i64(&document, "version").and_then(|value| u32::try_from(value).ok());
                match (schema, version) {
                    (Some(schema), Some(version))
                        if schema != QUERY_DOCUMENT_SCHEMA || version != QUERY_DOCUMENT_VERSION =>
                    {
                        field.values =
                            vec![PropertyValue::UnsupportedDocument(PropertyDocumentHeader {
                                schema,
                                version,
                            })];
                    }
                    (Some(_), Some(_)) => {
                        let Ok(projection) = project_query_document(&document) else {
                            issues.push(format!("property-slot:{slot}:invalid-document"));
                            fields.insert(key, field);
                            return;
                        };
                        if let Some(owner) = owner.and_then(query_owner_from_property_owner) {
                            append_query_projection_conflicts(query_conflicts, owner, &projection);
                        }
                        field.values = vec![PropertyValue::Document(projection.document)];
                    }
                    _ => {
                        issues.push(format!("property-slot:{slot}:invalid-document-header"));
                        fields.insert(key, field);
                        return;
                    }
                }
            }
            (PropertyType::Document, Cardinality::Set) => unreachable!(),
            (_, Cardinality::Single) => {
                let Some(value) = stored.get(PROPERTY_SINGLE_KEY) else {
                    fields.insert(key, field);
                    return;
                };
                let Some(encoded) = value_into_string(value) else {
                    issues.push(format!("property-slot:{slot}:not-atomic-string"));
                    return;
                };
                let Ok(value) = serde_json::from_str::<PropertyValue>(&encoded) else {
                    issues.push(format!("property-slot:{slot}:invalid-value"));
                    return;
                };
                if value.property_type() != shape.value_type
                    || validate_property(&key, &value, Cardinality::Single).is_err()
                {
                    issues.push(format!("property-slot:{slot}:contract-violation"));
                    return;
                }
                field.values.push(value);
            }
            (_, Cardinality::Set) => {
                let Some(values) = stored.get(PROPERTY_SET_KEY).and_then(value_into_map) else {
                    issues.push(format!("property-slot:{slot}:not-set-map"));
                    return;
                };
                let mut valid = true;
                values.for_each(|member, value| {
                    let Some(encoded) = value_into_string(value) else {
                        issues.push(format!(
                            "property-slot:{slot}:member:{member}:not-atomic-string"
                        ));
                        valid = false;
                        return;
                    };
                    let Ok(value) = serde_json::from_str::<PropertyValue>(&encoded) else {
                        issues.push(format!(
                            "property-slot:{slot}:member:{member}:invalid-value"
                        ));
                        valid = false;
                        return;
                    };
                    let member_matches =
                        property_member_slot(&value).is_ok_and(|expected| expected == member);
                    if value.property_type() != shape.value_type
                        || validate_property(&key, &value, Cardinality::Set).is_err()
                        || !member_matches
                    {
                        issues.push(format!(
                            "property-slot:{slot}:member:{member}:contract-violation"
                        ));
                        valid = false;
                        return;
                    }
                    field.values.push(value);
                });
                if !valid {
                    return;
                }
            }
        }
        if validate_property_field(&field).is_err() {
            issues.push(format!("property-slot:{slot}:contract-violation"));
            return;
        }
        field
            .values
            .sort_by_key(|value| serde_json::to_string(value).unwrap_or_default());
        fields.insert(key, field);
    });
    issues.sort();
    let fields = PropertyBag::try_from_fields(fields.into_values())
        .expect("property fields decoded from distinct Loro map slots are valid and unique");
    (fields, issues)
}

struct ProjectedPageHeader {
    directory: PageDirectoryEntry,
    snapshot: Option<PageSnapshot>,
}

fn project_page_header(
    page_id: &PageId,
    page: &LoroMap,
    doc: &LoroDoc,
    diagnostics: &mut ProjectionDiagnostics,
) -> Option<ProjectedPageHeader> {
    let root = crate::entities::root(page);
    let title = crate::entities::name(page).unwrap_or_default();
    if crate::entities::kind(page) == domain::EntityKind::Tag {
        let deleted = root
            .get("properties")
            .and_then(value_into_map)
            .is_some_and(|bag| bag_contains_key(&bag, &key("builtin.deleted-at")));
        return Some(ProjectedPageHeader {
            directory: PageDirectoryEntry {
                id: page_id.clone(),
                title,
                journal_date: None,
                deleted,
            },
            snapshot: None,
        });
    }
    let property_owner = PropertyOwner::Page {
        id: page_id.clone(),
    };
    let (mut properties, mut issues) =
        project_bag_child(&root, "properties", Some(&property_owner), diagnostics);
    diagnostics.quarantined.append(&mut issues);
    properties.retain(|entry| {
        if validate_property_target(&entry.key, PropertyTarget::Page).is_ok()
            || validate_property_target(&entry.key, PropertyTarget::TagMetadata).is_ok()
        {
            true
        } else {
            diagnostics.quarantined.push(format!(
                "page:{page_id}:property:{}:invalid-target",
                entry.key
            ));
            false
        }
    });
    let deleted = properties.contains_key("builtin.deleted-at");
    let journal_date = properties
        .get("builtin.journal-date")
        .and_then(|field| field.values.first())
        .and_then(|value| match value {
            PropertyValue::Date(date) => Some(date.clone()),
            _ => None,
        });
    let directory = PageDirectoryEntry {
        id: page_id.clone(),
        title: journal_date
            .as_ref()
            .map_or_else(|| title.clone(), ToString::to_string),
        journal_date,
        deleted,
    };
    let snapshot = if deleted || crate::entities::kind(page) == domain::EntityKind::Tag {
        None
    } else {
        Some(PageSnapshot {
            id: page_id.clone(),
            title,
            properties,
            tags: decode_tag_refs(
                &root,
                &format!("page:{page_id}"),
                doc,
                &mut diagnostics.quarantined,
            ),
            blocks: Vec::new(),
        })
    };
    Some(ProjectedPageHeader {
        directory,
        snapshot,
    })
}

fn page_metadata(
    page_id: &PageId,
    page: &LoroMap,
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Option<PageSnapshot> {
    let mut diagnostics = ProjectionDiagnostics::default();
    let snapshot = project_page_header(page_id, page, doc, &mut diagnostics)
        .and_then(|header| header.snapshot);
    quarantined.append(&mut diagnostics.quarantined);
    snapshot
}

fn page_directory(doc: &LoroDoc, quarantined: &mut Vec<String>) -> Vec<PageDirectoryEntry> {
    let mut diagnostics = ProjectionDiagnostics::default();
    let mut entries = BTreeMap::new();
    crate::entities::all(doc).for_each(|raw_id, value| {
        let Ok(page_id) = PageId::new(raw_id) else {
            diagnostics
                .quarantined
                .push(format!("page:{raw_id}:invalid-id"));
            return;
        };
        let Some(page) = value_into_map(value) else {
            diagnostics
                .quarantined
                .push(format!("page:{raw_id}:not-map"));
            return;
        };
        let Some(header) = project_page_header(&page_id, &page, doc, &mut diagnostics) else {
            return;
        };
        entries.insert(page_id, header.directory);
    });
    quarantined.append(&mut diagnostics.quarantined);
    entries.into_values().collect()
}

fn materialize_block_content(
    text: &LoroText,
    doc: &LoroDoc,
    owner: &str,
    quarantined: &mut Vec<String>,
) -> (String, Vec<PageReferenceSpan>, Vec<InlineContent>) {
    let mut markdown = String::new();
    let mut references = Vec::new();
    let mut content = Vec::new();
    let mut plain = String::new();
    let mut display_index = 0;
    let mut logical_index = 0;

    for segment in text.to_delta() {
        let TextDelta::Insert { insert, attributes } = segment else {
            quarantined.push(format!("{owner}:page-reference:invalid-delta"));
            continue;
        };
        let marked_page = attributes
            .as_ref()
            .and_then(|attributes| attributes.get(PAGE_REFERENCE_MARK))
            .and_then(|value| match value {
                LoroValue::String(value) => PageId::new(value.as_ref()).ok(),
                _ => None,
            });
        if marked_page.is_some() && !insert.contains(PAGE_REFERENCE_CHAR) {
            quarantined.push(format!("{owner}:page-reference:mark-without-atom"));
        }

        for character in insert.chars() {
            if character == PAGE_REFERENCE_CHAR {
                if let Some(page_id) = &marked_page {
                    if !plain.is_empty() {
                        content.push(InlineContent::Markdown {
                            value: std::mem::take(&mut plain),
                        });
                    }
                    content.push(InlineContent::PageReference {
                        page_id: page_id.clone(),
                    });
                    let title = page_title(doc, page_id);
                    let title = title.as_deref().unwrap_or_else(|| page_id.as_str());
                    let source = format!("[[{title}]]");
                    let length = source.chars().count();
                    markdown.push_str(&source);
                    references.push(PageReferenceSpan {
                        start: display_index,
                        end: display_index + length,
                        index: logical_index,
                        page_id: page_id.clone(),
                    });
                    display_index += length;
                } else {
                    markdown.push('\u{fffd}');
                    plain.push('\u{fffd}');
                    display_index += 1;
                    quarantined.push(format!("{owner}:page-reference:invalid-atom"));
                }
            } else {
                markdown.push(character);
                plain.push(character);
                display_index += 1;
            }
            logical_index += 1;
        }
    }

    if !plain.is_empty() {
        content.push(InlineContent::Markdown { value: plain });
    }
    (markdown, references, content)
}

fn tag_summaries(doc: &LoroDoc, quarantined: &mut Vec<String>) -> Vec<TagSummary> {
    let tags = crate::entities::tags(doc);
    let mut snapshots = BTreeMap::new();
    tags.for_each(|raw_id, value| {
        let Ok(tag_id) = TagId::new(raw_id) else {
            quarantined.push(format!("tag:{raw_id}:invalid-id"));
            return;
        };
        let Some(tag) = value_into_map(value) else {
            quarantined.push(format!("tag:{raw_id}:not-map"));
            return;
        };
        if let Some(snapshot) = tag_summary(&tag_id, &tag, quarantined) {
            snapshots.insert(tag_id, snapshot);
        }
    });
    snapshots.into_values().collect()
}

fn tag_outline(tag: &LoroMap) -> Result<LoroTree, CoreError> {
    let value = tag
        .get("outline")
        .ok_or_else(|| CoreError::InvalidHierarchy("tag outline is missing".to_owned()))?;
    let outline = value_into_tree(value)
        .ok_or_else(|| CoreError::InvalidHierarchy("tag outline is invalid".to_owned()))?;
    outline.enable_fractional_index(0);
    Ok(outline)
}

fn tag_snapshots(
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Result<Vec<TagSnapshot>, CoreError> {
    let mut snapshots = Vec::new();
    for summary in tag_summaries(doc, quarantined) {
        let tag = crate::entities::tags(doc)
            .get(summary.id.as_str())
            .and_then(value_into_map)
            .ok_or_else(|| CoreError::TagNotFound(summary.id.clone()))?;
        let mut blocks = Vec::new();
        let outline = tag_outline(&tag)?;
        let owner = OutlineOwner::Tag {
            id: summary.id.clone(),
        };
        for root in outline.roots() {
            blocks.push(block_snapshot(&outline, root, &owner, doc, quarantined)?);
        }
        snapshots.push(TagSnapshot {
            id: summary.id,
            name: summary.name,
            properties: summary.properties,
            defaults: summary.defaults,
            blocks,
        });
    }
    Ok(snapshots)
}

fn tag_snapshot_by_id(
    doc: &LoroDoc,
    tag_id: &TagId,
    quarantined: &mut Vec<String>,
) -> Result<Option<TagSnapshot>, CoreError> {
    let tag = crate::entities::tags(doc)
        .get(tag_id.as_str())
        .and_then(value_into_map);
    let Some(tag) = tag else {
        return Ok(None);
    };
    let Some(summary) = tag_summary(tag_id, &tag, quarantined) else {
        return Ok(None);
    };
    let mut blocks = Vec::new();
    let outline = tag_outline(&tag)?;
    let owner = OutlineOwner::Tag { id: tag_id.clone() };
    for root in outline.roots() {
        blocks.push(block_snapshot(&outline, root, &owner, doc, quarantined)?);
    }
    Ok(Some(TagSnapshot {
        id: summary.id,
        name: summary.name,
        properties: summary.properties,
        defaults: summary.defaults,
        blocks,
    }))
}

fn project_tag_summary(
    tag_id: &TagId,
    tag: &LoroMap,
    diagnostics: &mut ProjectionDiagnostics,
) -> Option<TagSummary> {
    if crate::entities::kind(tag) != domain::EntityKind::Tag {
        return None;
    }
    let Some(name) = crate::entities::name(tag) else {
        diagnostics
            .quarantined
            .push(format!("tag:{tag_id}:missing-name"));
        return None;
    };
    let property_owner = PropertyOwner::Tag {
        tag_id: tag_id.clone(),
    };
    let (mut properties, mut issues) = project_bag_child(
        &crate::entities::root(tag),
        "properties",
        Some(&property_owner),
        diagnostics,
    );
    diagnostics.quarantined.append(&mut issues);
    if properties.contains_key("builtin.deleted-at") {
        return None;
    }
    properties
        .retain(|entry| validate_property_target(&entry.key, PropertyTarget::TagMetadata).is_ok());
    let default_owner = PropertyOwner::TagDefault {
        tag_id: tag_id.clone(),
    };
    let (mut defaults, mut issues) =
        project_bag_child(tag, "defaults", Some(&default_owner), diagnostics);
    diagnostics.quarantined.append(&mut issues);
    defaults.retain(|field| {
        validate_property_write(&field.key, PropertyTarget::TagDefault).is_ok()
            && validate_property_field(field).is_ok()
    });
    Some(TagSummary {
        id: tag_id.clone(),
        name,
        properties,
        defaults,
    })
}

fn tag_summary(tag_id: &TagId, tag: &LoroMap, quarantined: &mut Vec<String>) -> Option<TagSummary> {
    let mut diagnostics = ProjectionDiagnostics::default();
    let summary = project_tag_summary(tag_id, tag, &mut diagnostics);
    quarantined.append(&mut diagnostics.quarantined);
    summary
}

fn decode_tag_refs(
    node: &LoroMap,
    owner: &str,
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Vec<TagId> {
    let Some(refs) = node.get("tag_refs").and_then(value_into_map) else {
        quarantined.push(format!("{owner}:tag-refs:missing-or-invalid"));
        return Vec::new();
    };
    let mut tags = Vec::new();
    refs.for_each(|raw_id, value| {
        let valid = matches!(value, ValueOrContainer::Value(LoroValue::Bool(true)));
        match (TagId::new(raw_id), valid) {
            (Ok(tag_id), true) if tag_is_live(doc, &tag_id) => tags.push(tag_id),
            (Ok(_), true) => quarantined.push(format!("{owner}:tag-ref:{raw_id}:dangling")),
            _ => quarantined.push(format!("{owner}:tag-ref:{raw_id}:invalid")),
        }
    });
    tags.sort();
    tags
}

/// What a whole-graph projection does with each outline. A summary carries no
/// blocks, but must still report every block whose text exceeds its limit.
#[derive(Clone, Copy)]
enum Blocks {
    Project,
    CheckLimits,
}

impl Blocks {
    fn project(
        self,
        doc: &LoroDoc,
        outline: &LoroTree,
        owner: &OutlineOwner,
        diagnostics: &mut ProjectionDiagnostics,
    ) -> Result<Vec<BlockSnapshot>, CoreError> {
        match self {
            Self::Project => outline
                .roots()
                .into_iter()
                .map(|root| project_block_snapshot(outline, root, owner, doc, diagnostics))
                .collect(),
            Self::CheckLimits => {
                let mut pending = outline.roots();
                while let Some(node) = pending.pop() {
                    if let Ok(meta) = outline.get_meta(node)
                        && let Some(ValueOrContainer::Container(Container::Text(text))) =
                            meta.get("content")
                    {
                        diagnostics.text_conflicts.extend(block_text_limit(
                            &text,
                            owner,
                            &block_id(node),
                        ));
                    }
                    pending.extend(outline.children(node).unwrap_or_default());
                }
                Ok(Vec::new())
            }
        }
    }
}

fn block_text_limit(text: &LoroText, owner: &OutlineOwner, id: &BlockId) -> Option<GraphConflict> {
    let actual_bytes = text.len_utf8();
    (actual_bytes > MAX_BLOCK_TEXT_BYTES).then(|| GraphConflict::TextLimitExceeded {
        target: TextTarget::BlockContent {
            owner: owner.clone(),
            block_id: id.clone(),
        },
        actual_bytes,
        limit: MAX_BLOCK_TEXT_BYTES,
    })
}

fn block_snapshot(
    outline: &LoroTree,
    node: TreeID,
    owner: &OutlineOwner,
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Result<BlockSnapshot, CoreError> {
    let mut diagnostics = ProjectionDiagnostics::default();
    let snapshot = project_block_snapshot(outline, node, owner, doc, &mut diagnostics)?;
    quarantined.append(&mut diagnostics.quarantined);
    Ok(snapshot)
}

fn project_block_snapshot(
    outline: &LoroTree,
    node: TreeID,
    owner: &OutlineOwner,
    doc: &LoroDoc,
    diagnostics: &mut ProjectionDiagnostics,
) -> Result<BlockSnapshot, CoreError> {
    let meta = outline.get_meta(node)?;
    let id = block_id(node);
    let (markdown, page_references, content) = match meta.get("content") {
        Some(ValueOrContainer::Container(Container::Text(text))) => {
            diagnostics
                .text_conflicts
                .extend(block_text_limit(&text, owner, &id));
            materialize_block_content(
                &text,
                doc,
                &format!("block:{node}"),
                &mut diagnostics.quarantined,
            )
        }
        _ => {
            diagnostics
                .quarantined
                .push(format!("block:{node}:missing-content"));
            (String::new(), Vec::new(), Vec::new())
        }
    };
    let property_owner = PropertyOwner::Block {
        owner: owner.clone(),
        id: id.clone(),
    };
    let (mut properties, mut issues) =
        project_bag_child(&meta, "properties", Some(&property_owner), diagnostics);
    diagnostics.quarantined.append(&mut issues);
    properties.retain(|entry| {
        let valid = validate_property_target(&entry.key, PropertyTarget::Block).is_ok();
        if !valid {
            diagnostics.quarantined.push(format!(
                "block:{node}:property:{}:invalid-target",
                entry.key
            ));
        }
        valid
    });
    let tags = decode_tag_refs(
        &meta,
        &format!("block:{node}"),
        doc,
        &mut diagnostics.quarantined,
    );
    let mut children = Vec::new();
    for child in outline.children(node).unwrap_or_default() {
        children.push(project_block_snapshot(
            outline,
            child,
            owner,
            doc,
            diagnostics,
        )?);
    }
    Ok(BlockSnapshot {
        id,
        content,
        markdown,
        page_references,
        properties,
        tags,
        children,
    })
}

fn node_has_tag(node: &LoroMap, tag_id: &TagId) -> bool {
    node.get("tag_refs")
        .and_then(value_into_map)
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

fn value_into_map(value: ValueOrContainer) -> Option<LoroMap> {
    match value {
        ValueOrContainer::Container(Container::Map(map)) => Some(map),
        _ => None,
    }
}

fn value_into_tree(value: ValueOrContainer) -> Option<LoroTree> {
    match value {
        ValueOrContainer::Container(Container::Tree(tree)) => Some(tree),
        _ => None,
    }
}

fn value_into_text(value: ValueOrContainer) -> Option<LoroText> {
    match value {
        ValueOrContainer::Container(Container::Text(text)) => Some(text),
        _ => None,
    }
}

pub(crate) fn enable_outlines(doc: &LoroDoc) -> Result<(), CoreError> {
    let mut outlines = Vec::new();
    crate::entities::all(doc).for_each(|_, value| {
        if let Some(owner) = value_into_map(value)
            && let Some(outline) = owner.get("outline").and_then(value_into_tree)
        {
            outlines.push(outline);
        }
    });
    for outline in outlines {
        outline.enable_fractional_index(0);
    }
    Ok(())
}

fn value_into_string(value: ValueOrContainer) -> Option<String> {
    match value {
        ValueOrContainer::Value(LoroValue::String(value)) => Some((*value).clone()),
        _ => None,
    }
}

fn map_string(map: &LoroMap, key: &str) -> Option<String> {
    map.get(key).and_then(value_into_string)
}
fn map_i64(map: &LoroMap, key: &str) -> Option<i64> {
    match map.get(key) {
        Some(ValueOrContainer::Value(LoroValue::I64(value))) => Some(value),
        _ => None,
    }
}

fn map_bool(map: &LoroMap, key: &str) -> Option<bool> {
    match map.get(key) {
        Some(ValueOrContainer::Value(LoroValue::Bool(value))) => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
