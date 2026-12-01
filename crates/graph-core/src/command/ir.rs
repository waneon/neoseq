//! The owned command IR: typed storage-independent operations and the
//! metadata derived from them.

use super::*;
use crate::{
    SemanticEvent,
    history::{HistoryEntry, HistoryPlan, HistoryTarget},
    schema::query_doc::ViewPresentation,
};
use domain::{
    BlockId, Cardinality, DefaultQueryId, EntityId, HistoryScope, LocalDate, OutlineFragmentItem,
    OutlineItem, OutlineOwner, PageId, PropertyDocument, PropertyField, PropertyKey, PropertyOwner,
    PropertyType, PropertyValue, QueryDefinition, QueryOwner, QueryPlan, QueryViewId, TagId,
};
use loro::TextDelta;
use std::collections::BTreeSet;

/// The first normalized command representation in the core.
///
/// A transition contains only typed storage-independent operations and the
/// metadata derived from them. Once an intent reaches this form, mutation,
/// timestamps, history, and semantic events no longer interpret `Command`.
#[derive(Debug)]
pub(crate) struct NormalizedTransition {
    pub(crate) semantic: SemanticEvent,
    pub(crate) operations: Vec<PrimitiveOp>,
    pub(crate) footprint: TransitionFootprint,
    pub(crate) history: HistoryPlan,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum CreationSlot {
    Page,
    Block,
    Tag,
}

impl NormalizedTransition {
    pub(crate) fn is_content_only(&self) -> bool {
        self.operations.iter().all(|operation| {
            matches!(
                operation,
                PrimitiveOp::SpliceText { .. } | PrimitiveOp::SpliceInline { .. }
            )
        })
    }

    pub(crate) fn new(
        semantic: SemanticEvent,
        operations: Vec<PrimitiveOp>,
        history: HistoryShape,
    ) -> Self {
        let footprint = TransitionFootprint::from_operations(&operations);
        let history = history.materialize(&footprint);
        Self {
            semantic,
            operations,
            footprint,
            history,
        }
    }

    pub(crate) fn properties(operations: Vec<PrimitiveOp>) -> Self {
        let footprint = TransitionFootprint::from_operations(&operations);
        debug_assert_eq!(footprint.property_owners.len(), 1);
        let semantic = property_semantic(
            footprint
                .property_owners
                .first()
                .expect("a property transition has one owner"),
        );
        let history = HistoryShape::Property.materialize(&footprint);
        Self {
            semantic,
            operations,
            footprint,
            history,
        }
    }

    pub(crate) fn content(operations: Vec<PrimitiveOp>) -> Self {
        debug_assert!(!operations.is_empty());
        Self::new(
            SemanticEvent::BlockTextChanged,
            operations,
            HistoryShape::Content,
        )
    }

    pub(crate) fn structural(operation: PrimitiveOp) -> Self {
        let footprint = TransitionFootprint::from_operations(std::slice::from_ref(&operation));
        let (semantic, history) = structural_metadata(&operation, &footprint);
        Self {
            semantic,
            operations: vec![operation],
            footprint,
            history,
        }
    }

    pub(crate) fn query(operations: Vec<PrimitiveOp>) -> Self {
        let footprint = TransitionFootprint::from_operations(&operations);
        debug_assert_eq!(footprint.query_owners.len(), 1);
        let semantic = query_semantic(
            footprint
                .query_owners
                .first()
                .expect("a query transition has one owner"),
        );
        let history = HistoryShape::Query.materialize(&footprint);
        Self {
            semantic,
            operations,
            footprint,
            history,
        }
    }

    pub(crate) fn graph_settings(operations: Vec<PrimitiveOp>) -> Self {
        debug_assert!(!operations.is_empty());
        Self::new(
            SemanticEvent::GraphSettingsChanged,
            operations,
            HistoryShape::Graph,
        )
    }

    pub(crate) fn ensure(seed: EntitySeed) -> Self {
        let (semantic, history) = match &seed {
            EntitySeed::RegularPage { page_id, .. } => (
                SemanticEvent::PageEnsured,
                HistoryShape::PageCreated(page_id.clone()),
            ),
            EntitySeed::JournalPage { page_id, .. } => (
                SemanticEvent::JournalEnsured,
                HistoryShape::PageCreated(page_id.clone()),
            ),
            EntitySeed::Tag { .. } => (SemanticEvent::TagEnsured, HistoryShape::Graph),
        };
        Self::new(semantic, vec![PrimitiveOp::EnsureEntity { seed }], history)
    }

    pub(crate) fn tag_membership(operations: Vec<PrimitiveOp>) -> Self {
        let present = operations
            .iter()
            .find_map(|operation| match operation {
                PrimitiveOp::SetTagMembership { present, .. } => Some(*present),
                _ => None,
            })
            .expect("a tag membership transition has a membership operation");
        let footprint = TransitionFootprint::from_operations(&operations);
        let semantic = if present {
            SemanticEvent::TagAddedAndDefaultsMaterialized
        } else {
            SemanticEvent::TagRemoved
        };
        let history = HistoryShape::Entity.materialize(&footprint);
        Self {
            semantic,
            operations,
            footprint,
            history,
        }
    }

    pub(crate) fn semantic(&self) -> SemanticEvent {
        self.semantic
    }

    pub(crate) fn history(&self) -> &HistoryPlan {
        &self.history
    }

    pub(crate) fn creation_slot(&self) -> Option<CreationSlot> {
        self.operations
            .iter()
            .find_map(|operation| match operation {
                PrimitiveOp::EnsureEntity {
                    seed: EntitySeed::RegularPage { .. } | EntitySeed::JournalPage { .. },
                } => Some(CreationSlot::Page),
                PrimitiveOp::EnsureEntity {
                    seed: EntitySeed::Tag { .. },
                } => Some(CreationSlot::Tag),
                PrimitiveOp::InsertOutline { .. } | PrimitiveOp::SplitBlock { .. } => {
                    Some(CreationSlot::Block)
                }
                _ => None,
            })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LifecycleEntity {
    Page(PageId),
    Tag(TagId),
}

impl From<&LifecycleEntity> for TouchedEntity {
    fn from(entity: &LifecycleEntity) -> Self {
        match entity {
            LifecycleEntity::Page(page_id) => Self::Page(page_id.clone()),
            LifecycleEntity::Tag(tag_id) => Self::Tag(tag_id.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TouchedEntity {
    Page(PageId),
    Block {
        owner: OutlineOwner,
        block_id: BlockId,
    },
    Tag(TagId),
}

impl TouchedEntity {
    pub(crate) fn from_entity(entity: &EntityId) -> Self {
        match entity {
            EntityId::Page { id } => Self::Page(id.clone()),
            EntityId::Block { owner, id } => Self::Block {
                owner: owner.clone(),
                block_id: id.clone(),
            },
        }
    }

    pub(crate) fn from_property_owner(owner: &PropertyOwner) -> Self {
        match owner {
            PropertyOwner::Page { id } => Self::Page(id.clone()),
            PropertyOwner::Block { owner, id } => Self::Block {
                owner: owner.clone(),
                block_id: id.clone(),
            },
            PropertyOwner::Tag { tag_id } | PropertyOwner::TagDefault { tag_id } => {
                Self::Tag(tag_id.clone())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EntitySeed {
    RegularPage { page_id: PageId, title: String },
    JournalPage { page_id: PageId, date: LocalDate },
    Tag { tag_id: TagId, name: String },
}

impl EntitySeed {
    pub(crate) fn target(&self) -> TouchedEntity {
        match self {
            Self::RegularPage { page_id, .. } | Self::JournalPage { page_id, .. } => {
                TouchedEntity::Page(page_id.clone())
            }
            Self::Tag { tag_id, .. } => TouchedEntity::Tag(tag_id.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PrimitiveOp {
    EnsureEntity {
        seed: EntitySeed,
    },
    AssignKind {
        id: PageId,
        kind: domain::EntityKind,
    },
    AssignName {
        target: LifecycleEntity,
        name: String,
    },
    AssignDeleted {
        target: LifecycleEntity,
        deleted: bool,
    },
    RemoveTagReference {
        target: TagReferenceTarget,
        tag_id: TagId,
    },
    SetTagMembership {
        entity: EntityId,
        tag_id: TagId,
        present: bool,
    },
    DeclareProperty {
        owner: PropertyOwner,
        key: PropertyKey,
        value_type: PropertyType,
        cardinality: Cardinality,
    },
    AssignProperty {
        owner: PropertyOwner,
        key: PropertyKey,
        value: PropertyValue,
    },
    ClearPropertyValues {
        owner: PropertyOwner,
        key: PropertyKey,
    },
    RemoveProperty {
        owner: PropertyOwner,
        key: PropertyKey,
    },
    AddPropertyValue {
        owner: PropertyOwner,
        key: PropertyKey,
        value: PropertyValue,
    },
    RemovePropertyValue {
        owner: PropertyOwner,
        key: PropertyKey,
        value: PropertyValue,
    },
    SpliceText {
        target: TextTarget,
        insert: String,
    },
    SpliceInline {
        target: TextTarget,
        insert: Vec<InlineAtom>,
    },
    InsertOutline {
        plan: Box<OutlineInsertPlan>,
    },
    SplitBlock {
        plan: Box<SplitPlan>,
    },
    MergeBlockBackward {
        owner: OutlineOwner,
        plan: Box<MergePlan>,
    },
    MoveBlocks {
        owner: OutlineOwner,
        requested: Vec<BlockId>,
        plan: Box<MovePlan>,
    },
    IndentBlocks {
        owner: OutlineOwner,
        plan: Box<ReparentPlan>,
    },
    OutdentBlocks {
        owner: OutlineOwner,
        plan: Box<ReparentPlan>,
    },
    DeleteBlocks {
        owner: OutlineOwner,
        plan: Box<OutlinePlan>,
    },
    InsertDefaultQuery {
        seed: Box<DefaultQuerySeed>,
    },
    AssignDefaultQueryTitle {
        default_query_id: DefaultQueryId,
        title: String,
    },
    AssignDefaultQueryPositions {
        positions: Vec<(DefaultQueryId, u32)>,
    },
    AssignDefaultQueryDeleted {
        default_query_id: DefaultQueryId,
        deleted: bool,
    },
    InitializeQueryDocument {
        owner: QueryOwner,
    },
    ReplaceQuerySource {
        target: QueryDefinitionTarget,
        source: String,
    },
    SpliceQuerySource {
        target: QuerySourceTarget,
        insert: String,
    },
    AssignQueryPlan {
        target: QueryDefinitionTarget,
        plan: Option<QueryPlan>,
    },
    PutQueryView {
        owner: QueryOwner,
        write: Box<QueryViewWrite>,
    },
    RemoveQueryView {
        owner: QueryOwner,
        view_id: QueryViewId,
        next_default: Option<QueryViewId>,
    },
    AssignQueryDefaultView {
        owner: QueryOwner,
        view_id: QueryViewId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextTarget {
    pub(crate) owner: OutlineOwner,
    pub(crate) block_id: BlockId,
    pub(crate) index: usize,
    pub(crate) delete: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InlineAtom {
    Text(String),
    PageReference(PageId),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OutlineInsertPlan {
    pub(crate) owner: OutlineOwner,
    pub(crate) parent: Option<BlockId>,
    pub(crate) index: usize,
    pub(crate) replace: Option<BlockId>,
    pub(crate) items: Vec<PlannedOutlineItem>,
    pub(crate) dependencies: Vec<EntitySeed>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlannedOutlineItem {
    pub(crate) depth: usize,
    pub(crate) content: PlannedBlockContent,
    pub(crate) properties: Vec<PropertyField>,
    pub(crate) tags: Vec<TagId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlannedBlockContent {
    Markdown(String),
    Inline(Vec<InlineAtom>),
}

impl InsertableOutlineItem for PlannedOutlineItem {
    fn depth(&self) -> usize {
        self.depth
    }

    fn markdown(&self) -> &str {
        match &self.content {
            PlannedBlockContent::Markdown(markdown) => markdown,
            PlannedBlockContent::Inline(_) => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SplitPlan {
    pub(crate) owner: OutlineOwner,
    pub(crate) target: BlockId,
    pub(crate) destination: BlockPosition,
    pub(crate) index: usize,
    pub(crate) truncate: usize,
    pub(crate) tail: Vec<TextDelta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BlockPosition {
    pub(crate) parent: Option<BlockId>,
    pub(crate) index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DefaultQuerySeed {
    pub(crate) default_query_id: DefaultQueryId,
    pub(crate) title: String,
    pub(crate) document: PropertyDocument,
    pub(crate) position: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueryDefinitionTarget {
    pub(crate) owner: QueryOwner,
    pub(crate) view_id: QueryViewId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuerySourceTarget {
    pub(crate) definition: QueryDefinitionTarget,
    pub(crate) index: usize,
    pub(crate) delete: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueryViewWrite {
    pub(crate) presentation: ViewPresentation,
    pub(crate) definition: Option<QueryDefinition>,
}

#[derive(Debug, Default)]
pub(crate) struct TransitionFootprint {
    pub(crate) entities: BTreeSet<TouchedEntity>,
    pub(crate) blocks: Vec<(OutlineOwner, BlockId)>,
    pub(crate) outlines: BTreeSet<OutlineOwner>,
    pub(crate) property_owners: Vec<PropertyOwner>,
    pub(crate) query_owners: Vec<QueryOwner>,
}

impl TransitionFootprint {
    pub(crate) fn include_query_owner(&mut self, owner: &QueryOwner) {
        if !self.query_owners.contains(owner) {
            self.query_owners.push(owner.clone());
        }
        if let Some(property_owner) = property_owner_from_query_owner(owner) {
            self.entities
                .insert(TouchedEntity::from_property_owner(&property_owner));
        }
    }

    pub(crate) fn from_operations(operations: &[PrimitiveOp]) -> Self {
        let mut footprint = Self::default();
        let mut seen_blocks = BTreeSet::new();
        for operation in operations {
            match operation {
                PrimitiveOp::EnsureEntity { seed } => {
                    footprint.entities.insert(seed.target());
                }
                PrimitiveOp::AssignKind { id, .. } => {
                    footprint.entities.insert(TouchedEntity::Page(id.clone()));
                    footprint
                        .outlines
                        .insert(OutlineOwner::Page { id: id.clone() });
                    footprint.outlines.insert(OutlineOwner::Tag {
                        id: TagId::new(id.as_str()).expect("valid entity ID"),
                    });
                }
                PrimitiveOp::AssignName { target, .. }
                | PrimitiveOp::AssignDeleted { target, .. } => {
                    footprint.entities.insert(target.into());
                }
                PrimitiveOp::RemoveTagReference { target, .. } => match target {
                    TagReferenceTarget::PageRoot(page_id) => {
                        footprint.outlines.insert(OutlineOwner::Page {
                            id: page_id.clone(),
                        });
                    }
                    TagReferenceTarget::Block { owner, block_id } => {
                        let block = (owner.clone(), block_id.clone());
                        if seen_blocks.insert(block.clone()) {
                            footprint.blocks.push(block);
                        }
                        footprint.outlines.insert(owner.clone());
                    }
                },
                PrimitiveOp::SetTagMembership { entity, .. } => {
                    footprint
                        .entities
                        .insert(TouchedEntity::from_entity(entity));
                }
                PrimitiveOp::DeclareProperty { owner, .. }
                | PrimitiveOp::AssignProperty { owner, .. }
                | PrimitiveOp::ClearPropertyValues { owner, .. }
                | PrimitiveOp::RemoveProperty { owner, .. }
                | PrimitiveOp::AddPropertyValue { owner, .. }
                | PrimitiveOp::RemovePropertyValue { owner, .. } => {
                    if !footprint.property_owners.contains(owner) {
                        footprint.property_owners.push(owner.clone());
                    }
                    footprint
                        .entities
                        .insert(TouchedEntity::from_property_owner(owner));
                }
                PrimitiveOp::SpliceText { target, .. }
                | PrimitiveOp::SpliceInline { target, .. } => {
                    let block = (target.owner.clone(), target.block_id.clone());
                    if seen_blocks.insert(block.clone()) {
                        footprint.blocks.push(block);
                    }
                    footprint.outlines.insert(target.owner.clone());
                }
                PrimitiveOp::InsertOutline { plan } => {
                    footprint.outlines.insert(plan.owner.clone());
                }
                PrimitiveOp::SplitBlock { plan } => {
                    if plan.index > 0 {
                        let block = (plan.owner.clone(), plan.target.clone());
                        if seen_blocks.insert(block.clone()) {
                            footprint.blocks.push(block);
                        }
                    }
                    footprint.outlines.insert(plan.owner.clone());
                }
                PrimitiveOp::MergeBlockBackward { owner, .. } => {
                    footprint.outlines.insert(owner.clone());
                }
                PrimitiveOp::MoveBlocks {
                    owner, requested, ..
                } => {
                    for block_id in requested {
                        let block = (owner.clone(), block_id.clone());
                        if seen_blocks.insert(block.clone()) {
                            footprint.blocks.push(block);
                        }
                    }
                    footprint.outlines.insert(owner.clone());
                }
                PrimitiveOp::IndentBlocks { owner, plan }
                | PrimitiveOp::OutdentBlocks { owner, plan } => {
                    for step in &plan.steps {
                        let block = (owner.clone(), step.block_id.clone());
                        if seen_blocks.insert(block.clone()) {
                            footprint.blocks.push(block);
                        }
                    }
                    footprint.outlines.insert(owner.clone());
                }
                PrimitiveOp::DeleteBlocks { owner, .. } => {
                    footprint.outlines.insert(owner.clone());
                }
                PrimitiveOp::InsertDefaultQuery { .. }
                | PrimitiveOp::AssignDefaultQueryTitle { .. }
                | PrimitiveOp::AssignDefaultQueryPositions { .. }
                | PrimitiveOp::AssignDefaultQueryDeleted { .. } => {}
                PrimitiveOp::InitializeQueryDocument { owner }
                | PrimitiveOp::PutQueryView { owner, .. }
                | PrimitiveOp::RemoveQueryView { owner, .. }
                | PrimitiveOp::AssignQueryDefaultView { owner, .. } => {
                    footprint.include_query_owner(owner);
                }
                PrimitiveOp::ReplaceQuerySource { target, .. }
                | PrimitiveOp::AssignQueryPlan { target, .. } => {
                    footprint.include_query_owner(&target.owner);
                }
                PrimitiveOp::SpliceQuerySource { target, .. } => {
                    footprint.include_query_owner(&target.definition.owner);
                }
            }
        }
        footprint
    }
}

#[derive(Debug)]
pub(crate) enum HistoryShape {
    PageCreated(PageId),
    PageChanged {
        page_id: PageId,
        reveal_on_undo: bool,
        reveal_on_redo: bool,
    },
    Graph,
    Property,
    Query,
    Entity,
    Content,
}

impl HistoryShape {
    pub(crate) fn materialize(self, footprint: &TransitionFootprint) -> HistoryPlan {
        let page_target = |page_id: &PageId| {
            HistoryTarget::Entity(EntityId::Page {
                id: page_id.clone(),
            })
        };
        match self {
            Self::PageCreated(page_id) => HistoryPlan {
                entry: HistoryEntry {
                    scope: HistoryScope::Outline,
                    affected_outlines: vec![OutlineOwner::Page { id: page_id }],
                    undo_candidates: Vec::new(),
                    redo_candidates: Vec::new(),
                },
                redo_created_block: false,
                redo_created_page: true,
            },
            Self::PageChanged {
                page_id,
                reveal_on_undo,
                reveal_on_redo,
            } => {
                let target = page_target(&page_id);
                HistoryPlan {
                    entry: HistoryEntry {
                        scope: HistoryScope::Outline,
                        affected_outlines: vec![OutlineOwner::Page { id: page_id }],
                        undo_candidates: reveal_on_undo
                            .then(|| target.clone())
                            .into_iter()
                            .collect(),
                        redo_candidates: reveal_on_redo.then_some(target).into_iter().collect(),
                    },
                    redo_created_block: false,
                    redo_created_page: false,
                }
            }
            Self::Graph => HistoryPlan {
                entry: HistoryEntry {
                    scope: HistoryScope::Graph,
                    affected_outlines: footprint.outlines.iter().cloned().collect(),
                    undo_candidates: Vec::new(),
                    redo_candidates: Vec::new(),
                },
                redo_created_block: false,
                redo_created_page: false,
            },
            Self::Property => {
                let owner = footprint
                    .property_owners
                    .first()
                    .expect("a property transition has one owner");
                entity_history(&TouchedEntity::from_property_owner(owner))
            }
            Self::Query => {
                let owner = footprint
                    .query_owners
                    .first()
                    .expect("a query transition has one owner");
                property_owner_from_query_owner(owner).map_or_else(
                    || HistoryShape::Graph.materialize(footprint),
                    |owner| entity_history(&TouchedEntity::from_property_owner(&owner)),
                )
            }
            Self::Entity => entity_history(
                footprint
                    .entities
                    .first()
                    .expect("an entity transition has one entity"),
            ),
            Self::Content => {
                let candidates = footprint
                    .blocks
                    .iter()
                    .map(|(owner, block_id)| {
                        HistoryTarget::Entity(EntityId::Block {
                            owner: owner.clone(),
                            id: block_id.clone(),
                        })
                    })
                    .collect::<Vec<_>>();
                HistoryPlan {
                    entry: HistoryEntry {
                        scope: HistoryScope::Entity,
                        affected_outlines: footprint.outlines.iter().cloned().collect(),
                        undo_candidates: candidates.clone(),
                        redo_candidates: candidates,
                    },
                    redo_created_block: false,
                    redo_created_page: false,
                }
            }
        }
    }
}

pub(crate) fn entity_history(target: &TouchedEntity) -> HistoryPlan {
    let (scope, affected_outlines, target) = match target {
        TouchedEntity::Page(page_id) => (
            HistoryScope::Outline,
            vec![OutlineOwner::Page {
                id: page_id.clone(),
            }],
            Some(EntityId::Page {
                id: page_id.clone(),
            }),
        ),
        TouchedEntity::Block { owner, block_id } => (
            HistoryScope::Entity,
            vec![owner.clone()],
            Some(EntityId::Block {
                owner: owner.clone(),
                id: block_id.clone(),
            }),
        ),
        TouchedEntity::Tag(_) => (HistoryScope::Graph, Vec::new(), None),
    };
    let candidates: Vec<_> = target.map(HistoryTarget::Entity).into_iter().collect();
    HistoryPlan {
        entry: HistoryEntry {
            scope,
            affected_outlines,
            undo_candidates: candidates.clone(),
            redo_candidates: candidates,
        },
        redo_created_block: false,
        redo_created_page: false,
    }
}

pub(crate) fn structural_metadata(
    operation: &PrimitiveOp,
    footprint: &TransitionFootprint,
) -> (SemanticEvent, HistoryPlan) {
    let block = |owner: &OutlineOwner, block_id: &BlockId| {
        HistoryTarget::Entity(EntityId::Block {
            owner: owner.clone(),
            id: block_id.clone(),
        })
    };
    let outline = |owner: &OutlineOwner| match owner {
        OutlineOwner::Page { id } => Some(HistoryTarget::Entity(EntityId::Page { id: id.clone() })),
        OutlineOwner::Tag { .. } => None,
    };
    let history = |undo_candidates, redo_candidates, redo_created_block| HistoryPlan {
        entry: HistoryEntry {
            scope: HistoryScope::Entity,
            affected_outlines: footprint.outlines.iter().cloned().collect(),
            undo_candidates,
            redo_candidates,
        },
        redo_created_block,
        redo_created_page: false,
    };
    let moved = |semantic, owner: &OutlineOwner, block_ids: Vec<&BlockId>| {
        let candidates = block_ids
            .into_iter()
            .map(|block_id| block(owner, block_id))
            .chain(outline(owner))
            .collect::<Vec<_>>();
        (semantic, history(candidates.clone(), candidates, false))
    };

    match operation {
        PrimitiveOp::InsertOutline { plan } => {
            let undo_candidates = plan
                .parent
                .as_ref()
                .map(|parent| block(&plan.owner, parent))
                .into_iter()
                .chain(outline(&plan.owner))
                .collect();
            (
                SemanticEvent::BlockInserted,
                history(undo_candidates, Vec::new(), true),
            )
        }
        PrimitiveOp::SplitBlock { plan } => {
            let target = block(&plan.owner, &plan.target);
            let undo_candidates = [target.clone()]
                .into_iter()
                .chain(outline(&plan.owner))
                .collect();
            (
                SemanticEvent::BlockSplit,
                history(undo_candidates, vec![target], true),
            )
        }
        PrimitiveOp::MergeBlockBackward { owner, plan } => {
            let parent = plan.before.parents.get(&plan.source).cloned().flatten();
            let index = plan
                .before
                .children
                .get(&parent)
                .and_then(|siblings| siblings.iter().position(|id| id == &plan.source))
                .expect("a prepared merge source has a stable sibling position");
            let target = block(owner, &plan.target);
            (
                SemanticEvent::BlockMergedBackward,
                history(
                    vec![
                        HistoryTarget::BlockPosition {
                            owner: owner.clone(),
                            parent,
                            index,
                        },
                        target.clone(),
                    ],
                    vec![target],
                    false,
                ),
            )
        }
        PrimitiveOp::MoveBlocks { owner, plan, .. } => moved(
            SemanticEvent::SubtreeMoved,
            owner,
            plan.outline.roots.iter().collect(),
        ),
        PrimitiveOp::IndentBlocks { owner, plan } | PrimitiveOp::OutdentBlocks { owner, plan } => {
            moved(
                SemanticEvent::SubtreeMoved,
                owner,
                plan.roots
                    .iter()
                    .chain(
                        plan.steps
                            .iter()
                            .map(|step| &step.block_id)
                            .filter(|block_id| !plan.roots.contains(block_id)),
                    )
                    .collect(),
            )
        }
        PrimitiveOp::DeleteBlocks { owner, plan } => {
            let state = &plan.before;
            let undo_candidates = plan
                .roots
                .iter()
                .map(|block_id| {
                    let parent = state
                        .parents
                        .get(block_id)
                        .cloned()
                        .expect("a prepared deletion root has a parent entry");
                    let index = state
                        .children
                        .get(&parent)
                        .and_then(|siblings| siblings.iter().position(|id| id == block_id))
                        .expect("a prepared deletion root has a sibling position");
                    HistoryTarget::BlockPosition {
                        owner: owner.clone(),
                        parent,
                        index,
                    }
                })
                .chain(outline(owner))
                .collect();
            let mut redo_candidates = Vec::new();
            if let Some(first) = plan.roots.first()
                && let Some(parent) = state.parents.get(first).cloned()
            {
                if let Some(previous) = state.children.get(&parent).and_then(|siblings| {
                    siblings
                        .iter()
                        .position(|id| id == first)
                        .and_then(|position| position.checked_sub(1))
                        .map(|position| siblings[position].clone())
                }) {
                    redo_candidates.push(block(owner, &previous));
                }
                if let Some(parent) = parent {
                    redo_candidates.push(block(owner, &parent));
                }
            }
            redo_candidates.extend(outline(owner));
            (
                SemanticEvent::SubtreesDeleted,
                history(undo_candidates, redo_candidates, false),
            )
        }
        _ => unreachable!("only structural operations have structural metadata"),
    }
}

pub(crate) fn property_semantic(owner: &PropertyOwner) -> SemanticEvent {
    match owner {
        PropertyOwner::Tag { .. } => SemanticEvent::TagPropertiesChanged,
        PropertyOwner::TagDefault { .. } => SemanticEvent::TagDefaultsChanged,
        PropertyOwner::Page { .. } | PropertyOwner::Block { .. } => {
            SemanticEvent::PropertiesChanged
        }
    }
}

pub(crate) fn query_semantic(owner: &QueryOwner) -> SemanticEvent {
    match owner {
        QueryOwner::Tag { .. } => SemanticEvent::TagPropertiesChanged,
        QueryOwner::Page { .. } | QueryOwner::Block { .. } => SemanticEvent::PropertiesChanged,
        QueryOwner::GraphDefault { .. } => SemanticEvent::GraphSettingsChanged,
    }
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
