//! Where a Loro event's target lies in the document schema, decided once for
//! the validation scope of an import and for projection change tracking.
//!
//! An event path lists the containers from a root down to the target, each
//! with its index in its parent: a home map, then a record, then a record
//! field; under the outline field, a block's metadata map, then its content.

use super::keys::{node, record, root};
use loro::{ContainerID, Index, TreeID};

/// The schema location of an event target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Location<'a> {
    Meta,
    Settings,
    /// A home map itself: records were added, replaced or removed.
    Home(&'static str),
    Record {
        home: &'static str,
        id: &'a str,
        /// The record container the path passes through.
        container: &'a ContainerID,
        within: Within<'a>,
    },
    /// A path this schema has no unit for.
    Unclassified,
}

/// Where inside a record an event target lies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Within<'a> {
    /// The record map itself: its registers and child slots.
    Record,
    /// Anything below a record-level field other than the outline.
    Field(&'a str),
    /// The outline tree itself: blocks created, moved or deleted.
    Outline,
    /// Inside one block's metadata.
    Block(TreeID),
    /// The content text of one block.
    BlockContent(TreeID),
    /// Below the outline, but not inside a block.
    OutlineOther,
}

fn key(path: &[(ContainerID, Index)], depth: usize) -> Option<&str> {
    match path.get(depth) {
        Some((_, Index::Key(key))) => Some(key.as_ref()),
        _ => None,
    }
}

/// Classifies an event path.
pub(crate) fn locate(path: &[(ContainerID, Index)]) -> Location<'_> {
    let Some(first) = key(path, 0) else {
        return Location::Unclassified;
    };
    if first == root::META {
        return Location::Meta;
    }
    if first == root::GRAPH_SETTINGS {
        return Location::Settings;
    }
    let Some(home) = root::HOMES.into_iter().find(|home| *home == first) else {
        return Location::Unclassified;
    };
    let (Some(id), Some((container, _))) = (key(path, 1), path.get(1)) else {
        return if path.len() == 1 {
            Location::Home(home)
        } else {
            Location::Unclassified
        };
    };
    let within = match (key(path, 2), path.get(3)) {
        (None, _) if path.len() == 2 => Within::Record,
        (None, _) => return Location::Unclassified,
        (Some(record::OUTLINE), None) => Within::Outline,
        (Some(record::OUTLINE), Some((_, Index::Node(block)))) if ends_in_content(path) => {
            Within::BlockContent(*block)
        }
        (Some(record::OUTLINE), Some((_, Index::Node(block)))) => Within::Block(*block),
        (Some(record::OUTLINE), Some(_)) => Within::OutlineOther,
        (Some(field), _) => Within::Field(field),
    };
    Location::Record {
        home,
        id,
        container,
        within,
    }
}

/// Whether the target is a node's content text below a block.
fn ends_in_content(path: &[(ContainerID, Index)]) -> bool {
    path.len() > 4
        && matches!(path.last(), Some((_, Index::Key(key))) if key.as_ref() == node::CONTENT)
}

/// Whether any container on the path sits under this key.
pub(crate) fn passes_key(path: &[(ContainerID, Index)], wanted: &str) -> bool {
    path.iter()
        .any(|(_, index)| matches!(index, Index::Key(key) if key.as_ref() == wanted))
}
