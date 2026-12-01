//! The read-only view a command is planned against.
//!
//! Planning decides everything a command may be rejected for and resolves
//! every structural read before the transaction starts. It reads the document
//! only through this view, whose accessors never create a container, so
//! preparing a command (or a batch rehearsal, or a read API call) cannot
//! leave operations behind.

use crate::{
    core::CoreError,
    policy,
    project::decode_query_document,
    schema::{
        entity::{self, EntityRecord},
        field,
        keys::{node, settings},
        query_doc,
        raw::{child_map, child_text},
        walk::block_id,
    },
};
use domain::{
    BlockId, DefaultQueryId, EntityId, EntityKind, GraphId, LocalDate, OutlineOwner, PageId,
    PropertyDocument, PropertyKey, PropertyOwner, PropertyTarget, QUERY_PROPERTY_KEY, QueryOwner,
    TagId,
};
use loro::{LoroDoc, LoroMap, LoroText, LoroTree, LoroValue, TreeID, ValueOrContainer};

/// How a command addresses the record it targets. Commands about a page or a
/// tag require that kind; outline owners and references address a document
/// identity, which keeps its outline and references across a conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Address {
    Page,
    Tag,
    /// Either kind, reported as a page when missing.
    PageAlias,
    /// Either kind, reported as a tag when missing.
    TagAlias,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Liveness {
    Any,
    Live,
}

/// A read-only view of the canonical document.
#[derive(Clone, Copy)]
pub(crate) struct ReadView<'a> {
    pub(crate) doc: &'a LoroDoc,
    pub(crate) graph_id: &'a GraphId,
}

impl<'a> ReadView<'a> {
    pub(crate) fn new(doc: &'a LoroDoc, graph_id: &'a GraphId) -> Self {
        Self { doc, graph_id }
    }

    /// The one admission rule for the record a command targets.
    pub(crate) fn require(
        &self,
        id: &str,
        address: Address,
        liveness: Liveness,
    ) -> Result<EntityRecord, CoreError> {
        let as_tag = matches!(address, Address::Tag | Address::TagAlias);
        let missing = || {
            if as_tag {
                CoreError::TagNotFound(TagId::new(id).expect("valid entity ID"))
            } else {
                CoreError::PageNotFound(PageId::new(id).expect("valid entity ID"))
            }
        };
        let record = entity::get(self.doc, id).ok_or_else(missing)?;
        let kind_matches = match address {
            Address::Page => record.kind() == EntityKind::Page,
            Address::Tag => record.kind() == EntityKind::Tag,
            Address::PageAlias | Address::TagAlias => true,
        };
        if !kind_matches {
            return Err(missing());
        }
        if liveness == Liveness::Live
            && record
                .properties()
                .is_some_and(|properties| policy::is_deleted(&properties))
        {
            return Err(if as_tag {
                CoreError::TagDeleted(record.tag_id())
            } else {
                CoreError::PageDeleted(record.page_id())
            });
        }
        Ok(record)
    }

    pub(crate) fn require_page(&self, id: &PageId) -> Result<EntityRecord, CoreError> {
        self.require(id.as_str(), Address::Page, Liveness::Any)
    }

    pub(crate) fn require_tag(&self, id: &TagId) -> Result<EntityRecord, CoreError> {
        self.require(id.as_str(), Address::Tag, Liveness::Any)
    }

    pub(crate) fn require_live_tag(&self, id: &TagId) -> Result<EntityRecord, CoreError> {
        self.require(id.as_str(), Address::Tag, Liveness::Live)
    }

    /// A live document of either kind: a conversion source or a reference
    /// target.
    pub(crate) fn require_live_document(&self, id: &PageId) -> Result<EntityRecord, CoreError> {
        self.require(id.as_str(), Address::PageAlias, Liveness::Live)
    }

    /// The record owning an outline, of either kind.
    pub(crate) fn require_outline_owner(
        &self,
        owner: &OutlineOwner,
        liveness: Liveness,
    ) -> Result<EntityRecord, CoreError> {
        match owner {
            OutlineOwner::Page { id } => self.require(id.as_str(), Address::PageAlias, liveness),
            OutlineOwner::Tag { id } => self.require(id.as_str(), Address::TagAlias, liveness),
        }
    }

    pub(crate) fn outline(&self, owner: &OutlineOwner) -> Result<LoroTree, CoreError> {
        self.require_outline_owner(owner, Liveness::Any)?
            .require_outline()
    }

    pub(crate) fn require_block(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<TreeID, CoreError> {
        require_block_in(&self.outline(owner)?, block_id)
    }

    pub(crate) fn block_meta(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroMap, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline.get_meta(require_block_in(&outline, block_id)?)?)
    }

    pub(crate) fn block_text(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroText, CoreError> {
        child_text(&self.block_meta(owner, block_id)?, node::CONTENT)
            .ok_or_else(|| CoreError::InvalidDocument("block content is missing".to_owned()))
    }

    /// Whether the target of a property owner exists, by the admission rule.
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

    /// The stored bag of a property owner, if it has one.
    pub(crate) fn property_bag(&self, owner: &PropertyOwner) -> Result<Option<LoroMap>, CoreError> {
        Ok(match owner {
            PropertyOwner::Page { id } => self.require_page(id)?.properties(),
            PropertyOwner::Block { owner, id } => {
                child_map(&self.block_meta(owner, id)?, node::PROPERTIES)
            }
            PropertyOwner::Tag { tag_id } => self.require_tag(tag_id)?.properties(),
            PropertyOwner::TagDefault { tag_id } => self.require_tag(tag_id)?.defaults(),
        })
    }

    pub(crate) fn require_default_query(&self, id: &DefaultQueryId) -> Result<LoroMap, CoreError> {
        query_doc::require_default_queries(self.doc)?;
        query_doc::default_query(self.doc, id)
            .ok_or_else(|| CoreError::InvalidCommand(format!("default query does not exist: {id}")))
    }

    pub(crate) fn validate_query_owner(&self, owner: &QueryOwner) -> Result<(), CoreError> {
        if let QueryOwner::GraphDefault { default_query_id } = owner {
            self.require_default_query(default_query_id)?;
            return Ok(());
        }
        let owner = property_owner_from_query_owner(owner)
            .expect("non-graph query owner has a property owner");
        self.validate_property_owner(&owner)?;
        domain::validate_property_write(&query_key(), property_owner_target(&owner))?;
        Ok(())
    }

    /// The stored query document of an owner.
    pub(crate) fn stored_query_document(&self, owner: &QueryOwner) -> Result<LoroMap, CoreError> {
        match owner {
            QueryOwner::GraphDefault { default_query_id } => {
                let entry = self.require_default_query(default_query_id)?;
                child_map(&entry, settings::ENTRY_DOCUMENT).ok_or_else(|| {
                    CoreError::InvalidDocument("default query document is missing".to_owned())
                })
            }
            _ => {
                let property = property_owner_from_query_owner(owner)
                    .expect("non-graph query owner has a property owner");
                match self.property_bag(&property)? {
                    Some(bag) => field::require_document(&bag, &query_key()),
                    None => Err(domain::PropertyError::InvalidDocument(
                        "query document is missing".to_owned(),
                    )
                    .into()),
                }
            }
        }
    }

    pub(crate) fn query_document(&self, owner: &QueryOwner) -> Result<PropertyDocument, CoreError> {
        let document = self.stored_query_document(owner)?;
        decode_query_document(&document).map_err(CoreError::InvalidDocument)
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
        let present = self
            .property_bag(&property)?
            .is_some_and(|bag| field::contains(&bag, &query_key()));
        if !present {
            return Ok(None);
        }
        self.query_document(owner).map(Some)
    }

    /// Normal graph creation uses the deterministic graph/date ID. A portable
    /// copy keeps stable entity IDs, so it may contain a journal created under
    /// the source graph ID. Resolve the semantic journal date first to avoid
    /// creating a duplicate day after import.
    pub(crate) fn journal_page_id(&self, date: &LocalDate) -> PageId {
        let mut matches = entity::records(self.doc)
            .into_iter()
            .filter(|record| {
                record.properties().is_some_and(|properties| {
                    policy::is_journal(record.kind(), &properties)
                        && policy::journal_date(&properties).as_ref() == Some(date)
                })
            })
            .map(|record| record.page_id())
            .collect::<Vec<_>>();
        matches.sort();
        matches
            .into_iter()
            .next()
            .unwrap_or_else(|| PageId::journal(self.graph_id, date))
    }

    /// Whether an entity a history entry names is still there to reveal.
    pub(crate) fn entity_is_live(&self, entity: &EntityId) -> bool {
        match entity {
            EntityId::Page { id } => self.require_live_document(id).is_ok(),
            EntityId::Block { owner, id } => {
                self.require_outline_owner(owner, Liveness::Live).is_ok()
                    && self.require_block(owner, id).is_ok()
            }
        }
    }

    /// Every node that references a tag, in owner order.
    pub(crate) fn tagged_nodes(
        &self,
        tag_id: &TagId,
    ) -> Result<Vec<TagReferenceTarget>, CoreError> {
        let mut owners = entity::records(self.doc)
            .into_iter()
            .map(|record| (record.owner(), record))
            .collect::<Vec<_>>();
        owners.sort_by(|left, right| left.0.cmp(&right.0));

        let mut targets = Vec::new();
        for (owner, record) in owners {
            let root_tagged = record
                .node()
                .is_some_and(|node| node_has_tag(&node, tag_id));
            let outline = match record.outline() {
                Some(outline) => outline,
                None if record
                    .map()
                    .get(crate::schema::keys::record::OUTLINE)
                    .is_some() =>
                {
                    return Err(CoreError::InvalidDocument(
                        "owner outline is invalid".into(),
                    ));
                }
                None if matches!(owner, OutlineOwner::Tag { .. }) => continue,
                None => {
                    return Err(CoreError::InvalidDocument(
                        "owner outline is missing".into(),
                    ));
                }
            };
            if root_tagged {
                targets.push(TagReferenceTarget::PageRoot(record.page_id()));
            }
            let mut blocks = Vec::new();
            for node in outline.roots() {
                collect_tagged_blocks(&outline, node, tag_id, &mut blocks)?;
            }
            targets.extend(
                blocks
                    .into_iter()
                    .map(|block_id| TagReferenceTarget::Block {
                        owner: owner.clone(),
                        block_id,
                    }),
            );
        }
        Ok(targets)
    }
}

/// A node that references a tag.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TagReferenceTarget {
    PageRoot(PageId),
    Block {
        owner: OutlineOwner,
        block_id: BlockId,
    },
}

pub(crate) fn node_has_tag(node: &LoroMap, tag_id: &TagId) -> bool {
    child_map(node, node::TAG_REFS)
        .and_then(|refs| refs.get(tag_id.as_str()))
        .is_some_and(|value| matches!(value, ValueOrContainer::Value(LoroValue::Bool(true))))
}

pub(crate) fn collect_tagged_blocks(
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

/// A live block of an outline.
pub(crate) fn require_block_in(
    outline: &LoroTree,
    block_id: &BlockId,
) -> Result<TreeID, CoreError> {
    let tree = tree_id(block_id).map_err(|_| CoreError::BlockNotFound(block_id.clone()))?;
    if !outline.contains(tree) || outline.is_node_deleted(&tree)? {
        return Err(CoreError::BlockNotFound(block_id.clone()));
    }
    Ok(tree)
}

pub(crate) fn tree_id(value: &BlockId) -> Result<TreeID, CoreError> {
    TreeID::try_from(value.as_str()).map_err(CoreError::Loro)
}

pub(crate) fn query_key() -> PropertyKey {
    PropertyKey::new(QUERY_PROPERTY_KEY).expect("static key")
}

pub(crate) fn property_owner_target(owner: &PropertyOwner) -> PropertyTarget {
    match owner {
        PropertyOwner::Page { .. } => PropertyTarget::Page,
        PropertyOwner::Block { .. } => PropertyTarget::Block,
        PropertyOwner::Tag { .. } => PropertyTarget::TagMetadata,
        PropertyOwner::TagDefault { .. } => PropertyTarget::TagDefault,
    }
}

pub(crate) fn property_owner_from_query_owner(owner: &QueryOwner) -> Option<PropertyOwner> {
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
