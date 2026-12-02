//! The primitive operations a transition carries, and the owned plans and
//! targets they name. Nothing here reads or writes a document.

use super::super::*;
use crate::schema::query_doc::ViewPresentation;
use domain::{
    BlockId, Cardinality, DefaultQueryId, EntityId, LocalDate, OutlineFragmentItem, OutlineItem,
    OutlineOwner, PageId, PropertyDocument, PropertyField, PropertyKey, PropertyOwner,
    PropertyType, PropertyValue, QueryDefinition, QueryOwner, QueryPlan, QueryViewId, TagId,
};
use loro::TextDelta;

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

/// An outline row the shared insertion path can create.
pub(crate) trait InsertableOutlineItem {
    fn depth(&self) -> usize;
    fn markdown(&self) -> &str;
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
