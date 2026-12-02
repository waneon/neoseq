//! Where an operation writes: the records, outlines, bags, and texts a plan
//! names, created on demand when their container is mergeable.

use super::*;
use crate::schema::{
    entity::EntityRecord,
    keys::{node, record},
};
use domain::{EntityId, PropertyOwner};
use loro::{LoroText, LoroTree};

impl GraphCore {
    /// The record a plan names. Planning already admitted it, so lookups here
    /// address a document identity of either kind.
    pub(crate) fn page_record(&self, id: &PageId) -> Result<EntityRecord, CoreError> {
        self.view()
            .require(id.as_str(), Address::PageAlias, Liveness::Any)
    }

    pub(crate) fn tag_record(&self, id: &TagId) -> Result<EntityRecord, CoreError> {
        self.view()
            .require(id.as_str(), Address::TagAlias, Liveness::Any)
    }

    pub(crate) fn outline(&self, owner: &OutlineOwner) -> Result<LoroTree, CoreError> {
        self.view().outline(owner)
    }

    pub(crate) fn page_root(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        self.page_record(page_id)?.require_node()
    }

    pub(crate) fn page_properties(&self, page_id: &PageId) -> Result<LoroMap, CoreError> {
        Ok(self
            .page_root(page_id)?
            .ensure_mergeable_map(node::PROPERTIES)?)
    }

    /// A tag's own properties live on its node; its other bags, such as the
    /// defaults it gives what it tags, live on its record.
    pub(crate) fn tag_bag(&self, tag_id: &TagId, name: &str) -> Result<LoroMap, CoreError> {
        let record = self.tag_record(tag_id)?;
        let container = if name == node::PROPERTIES {
            record.require_node()?
        } else {
            record.map().clone()
        };
        Ok(container.ensure_mergeable_map(name)?)
    }

    fn block_meta(&self, owner: &OutlineOwner, block_id: &BlockId) -> Result<LoroMap, CoreError> {
        let outline = self.outline(owner)?;
        Ok(outline.get_meta(require_block_in(&outline, block_id)?)?)
    }

    pub(crate) fn block_bag(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroMap, CoreError> {
        Ok(self
            .block_meta(owner, block_id)?
            .ensure_mergeable_map(node::PROPERTIES)?)
    }

    pub(crate) fn block_text(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
    ) -> Result<LoroText, CoreError> {
        Ok(self
            .block_meta(owner, block_id)?
            .ensure_mergeable_text(node::CONTENT)?)
    }

    /// The tag references on an entity's node.
    pub(crate) fn entity_tags(&self, entity: &EntityId) -> Result<LoroMap, CoreError> {
        let meta = match entity {
            EntityId::Page { id } => self.page_root(id)?,
            EntityId::Block { owner, id } => self.block_meta(owner, id)?,
        };
        Ok(meta.ensure_mergeable_map(node::TAG_REFS)?)
    }

    pub(crate) fn property_owner_bag(&self, owner: &PropertyOwner) -> Result<LoroMap, CoreError> {
        match owner {
            PropertyOwner::Page { id } => self.page_properties(id),
            PropertyOwner::Block { owner, id } => self.block_bag(owner, id),
            PropertyOwner::Tag { tag_id } => self.tag_bag(tag_id, node::PROPERTIES),
            PropertyOwner::TagDefault { tag_id } => self.tag_bag(tag_id, record::DEFAULTS),
        }
    }
}
