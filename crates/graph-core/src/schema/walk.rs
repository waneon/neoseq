//! Whole-graph visitors over the stored node layout, written once.

use super::{entity, keys::node, raw::child_map};
use domain::BlockId;
use loro::{LoroDoc, LoroMap, LoroTree, TreeID};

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
pub(crate) fn property_bags(doc: &LoroDoc) -> Vec<LoroMap> {
    let mut bags = Vec::new();
    for record in entity::records(doc) {
        bags.extend(record.properties());
        bags.extend(record.defaults());
        if let Some(outline) = record.outline() {
            bags.extend(
                block_metas(&outline)
                    .into_iter()
                    .filter_map(|(_, meta)| child_map(&meta, node::PROPERTIES)),
            );
        }
    }
    bags
}

/// The block identity of an outline node.
pub(crate) fn block_id(node: TreeID) -> BlockId {
    BlockId::new(node.to_string()).expect("Loro tree id")
}
