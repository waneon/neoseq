//! Tags on pages and blocks: membership, and the references a deleted tag
//! leaves behind.

use super::*;
use domain::EntityId;

impl GraphCore {
    pub(super) fn apply_tag(&self, operation: &PrimitiveOp) -> Result<bool, CoreError> {
        match operation {
            PrimitiveOp::RemoveTagReference { target, tag_id } => {
                let entity = match target {
                    TagReferenceTarget::PageRoot(page_id) => EntityId::Page {
                        id: page_id.clone(),
                    },
                    TagReferenceTarget::Block { owner, block_id } => EntityId::Block {
                        owner: owner.clone(),
                        id: block_id.clone(),
                    },
                };
                self.entity_tags(&entity)?.delete(tag_id.as_str())?;
            }
            PrimitiveOp::SetTagMembership {
                entity,
                tag_id,
                present,
            } => {
                let tags = self.entity_tags(entity)?;
                if *present {
                    tags.insert(tag_id.as_str(), true)?;
                } else {
                    tags.delete(tag_id.as_str())?;
                }
            }
            _ => unreachable!("not a tag operation"),
        }
        Ok(true)
    }
}
