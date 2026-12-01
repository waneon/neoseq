//! Whole-graph visitors over the stored node layout, written once.

use super::{
    entity::{self, EntityRecord},
    keys::node,
    raw::child_map,
};
use domain::{BlockId, OutlineOwner, PropertyOwner};
use loro::{LoroDoc, LoroMap, LoroTree, TreeID};

/// One property bag with the owner it belongs to.
pub(crate) struct OwnedBag {
    pub(crate) owner: PropertyOwner,
    pub(crate) bag: LoroMap,
}

/// The property owner of a record's own node.
pub(crate) fn node_owner(record: &EntityRecord) -> PropertyOwner {
    match record.owner() {
        OutlineOwner::Page { id } => PropertyOwner::Page { id },
        OutlineOwner::Tag { id } => PropertyOwner::Tag { tag_id: id },
    }
}

/// Every outline block of one record that still has metadata, deleted ones
/// included, with its metadata map.
pub(crate) fn block_metas(outline: &LoroTree) -> Vec<(TreeID, LoroMap)> {
    outline
        .nodes()
        .into_iter()
        .filter_map(|node| Some((node, outline.get_meta(node).ok()?)))
        .collect()
}

/// Every stored property bag: each record's node properties, its defaults
/// (kept across a conversion, so read for pages too), and each block's
/// properties.
pub(crate) fn property_bags(doc: &LoroDoc) -> Vec<OwnedBag> {
    let mut bags = Vec::new();
    for record in entity::records(doc) {
        if let Some(bag) = record.properties() {
            bags.push(OwnedBag {
                owner: node_owner(&record),
                bag,
            });
        }
        if let Some(bag) = record.defaults() {
            bags.push(OwnedBag {
                owner: PropertyOwner::TagDefault {
                    tag_id: record.tag_id(),
                },
                bag,
            });
        }
        if let Some(outline) = record.outline() {
            let owner = record.owner();
            for (node, meta) in block_metas(&outline) {
                if let Some(bag) = child_map(&meta, node::PROPERTIES) {
                    bags.push(OwnedBag {
                        owner: PropertyOwner::Block {
                            owner: owner.clone(),
                            id: block_id(node),
                        },
                        bag,
                    });
                }
            }
        }
    }
    bags
}

pub(crate) fn block_id(node: TreeID) -> BlockId {
    BlockId::new(node.to_string()).expect("Loro tree id")
}
