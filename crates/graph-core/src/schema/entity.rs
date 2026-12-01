//! One document record model for pages and tags.
//!
//! A record has a layout and a kind, each decided here and nowhere else:
//!
//! - The layout says where the record's node fields (title text, properties,
//!   tag references) live. A record with a `root` key keeps them in that map;
//!   a schema-7 tag has none and keeps them on the record itself.
//! - The kind says whether the record is a page or a tag. The kind register
//!   decides; a record without one takes the kind its layout was written for.
//!
//! Legacy storage homes are immutable: reading them in place preserves Loro
//! tree and container IDs and offline history. One identity therefore never
//! appears in two homes, and lookup is kind-independent so old routes,
//! references and in-flight commands keep their identity across a conversion.

use super::{
    keys::{node, record, root},
    raw::{as_map, as_string, child_map, child_text, child_tree},
};
use crate::core::CoreError;
use domain::{EntityKind, OutlineOwner, PageId, TagId};
use loro::{ContainerID, ContainerTrait, LoroDoc, LoroMap, LoroText, LoroTree, ValueOrContainer};

/// Where a record's node fields live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// Node fields live in the record's `root` map.
    Page,
    /// Node fields live on the record itself (schema-7 tags).
    LegacyTag,
}

/// What the kind register holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KindRegister {
    Absent,
    Valid(EntityKind),
    Invalid,
}

/// Why a home entry is not a usable record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordIssue {
    InvalidId,
    NotMap,
}

impl RecordIssue {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidId => "invalid-id",
            Self::NotMap => "not-map",
        }
    }
}

/// One page or tag record in its storage home.
#[derive(Debug, Clone)]
pub(crate) struct EntityRecord {
    id: PageId,
    map: LoroMap,
}

impl EntityRecord {
    pub(crate) fn decode(raw_id: &str, value: ValueOrContainer) -> Result<Self, RecordIssue> {
        let id = PageId::new(raw_id).map_err(|_| RecordIssue::InvalidId)?;
        let map = as_map(value).ok_or(RecordIssue::NotMap)?;
        Ok(Self { id, map })
    }

    pub(crate) fn id(&self) -> &str {
        self.id.as_str()
    }

    pub(crate) fn page_id(&self) -> PageId {
        self.id.clone()
    }

    pub(crate) fn tag_id(&self) -> TagId {
        TagId::new(self.id.as_str()).expect("page and tag IDs share one validation")
    }

    pub(crate) fn map(&self) -> &LoroMap {
        &self.map
    }

    pub(crate) fn container_id(&self) -> ContainerID {
        self.map.id()
    }

    pub(crate) fn layout(&self) -> Layout {
        if self.map.get(record::ROOT).is_some() {
            Layout::Page
        } else {
            Layout::LegacyTag
        }
    }

    pub(crate) fn kind_register(&self) -> KindRegister {
        match self.map.get(record::KIND).map(as_string) {
            None => KindRegister::Absent,
            Some(Some(value)) if value == record::KIND_PAGE => {
                KindRegister::Valid(EntityKind::Page)
            }
            Some(Some(value)) if value == record::KIND_TAG => KindRegister::Valid(EntityKind::Tag),
            Some(_) => KindRegister::Invalid,
        }
    }

    pub(crate) fn kind(&self) -> EntityKind {
        match self.kind_register() {
            KindRegister::Valid(kind) => kind,
            KindRegister::Absent | KindRegister::Invalid => match self.layout() {
                Layout::Page => EntityKind::Page,
                Layout::LegacyTag => EntityKind::Tag,
            },
        }
    }

    pub(crate) fn set_kind(&self, kind: EntityKind) -> Result<(), CoreError> {
        self.map.insert(
            record::KIND,
            match kind {
                EntityKind::Page => record::KIND_PAGE,
                EntityKind::Tag => record::KIND_TAG,
            },
        )?;
        Ok(())
    }

    pub(crate) fn owner(&self) -> OutlineOwner {
        match self.kind() {
            EntityKind::Page => OutlineOwner::Page { id: self.page_id() },
            EntityKind::Tag => OutlineOwner::Tag { id: self.tag_id() },
        }
    }

    /// The map that holds the node fields, if the layout's map exists.
    pub(crate) fn node(&self) -> Option<LoroMap> {
        match self.layout() {
            Layout::Page => child_map(&self.map, record::ROOT),
            Layout::LegacyTag => Some(self.map.clone()),
        }
    }

    pub(crate) fn properties(&self) -> Option<LoroMap> {
        self.node()
            .and_then(|node| child_map(&node, node::PROPERTIES))
    }

    pub(crate) fn defaults(&self) -> Option<LoroMap> {
        child_map(&self.map, record::DEFAULTS)
    }

    pub(crate) fn outline(&self) -> Option<LoroTree> {
        child_tree(&self.map, record::OUTLINE)
    }

    /// The outline, ready for fractional-index moves.
    pub(crate) fn require_outline(&self) -> Result<LoroTree, CoreError> {
        let outline = self.outline().ok_or_else(|| {
            CoreError::InvalidHierarchy("owner outline is missing or invalid".to_owned())
        })?;
        outline.enable_fractional_index(0);
        Ok(outline)
    }

    /// The map holding the node fields.
    pub(crate) fn require_node(&self) -> Result<LoroMap, CoreError> {
        self.node()
            .ok_or_else(|| CoreError::InvalidHierarchy("document node is missing".to_owned()))
    }

    /// The schema-8 title text of a page-layout record.
    pub(crate) fn title_text(&self) -> Option<LoroText> {
        match self.layout() {
            Layout::Page => self
                .node()
                .and_then(|node| child_text(&node, node::CONTENT)),
            Layout::LegacyTag => None,
        }
    }

    /// A document's name is one last-writer-wins register (schema 9; schema-7
    /// tags already stored theirs so). A schema-8 document that has not been
    /// renamed since still holds its name as the root text.
    pub(crate) fn name(&self) -> Option<String> {
        match self.map.get(record::NAME) {
            Some(value) => as_string(value),
            None => self.title_text().map(|text| text.to_string()),
        }
    }

    /// Concurrent renames resolve to one of the names, never a merge of both.
    /// The legacy root text is emptied so the register stays the only home.
    pub(crate) fn set_name(&self, name: &str) -> Result<(), CoreError> {
        self.map.insert(record::NAME, name)?;
        if let Some(text) = self.title_text()
            && text.len_unicode() > 0
        {
            text.delete(0, text.len_unicode())?;
        }
        Ok(())
    }
}

/// The record with this identity in any home.
pub(crate) fn get(doc: &LoroDoc, id: &str) -> Option<EntityRecord> {
    root::HOMES.into_iter().find_map(|home| {
        let value = doc.get_map(home).get(id)?;
        EntityRecord::decode(id, value).ok()
    })
}

/// Whether any home holds an entry under this identity.
pub(crate) fn contains(doc: &LoroDoc, id: &str) -> bool {
    root::HOMES
        .into_iter()
        .any(|home| doc.get_map(home).get(id).is_some())
}

/// Every home entry, decoded, in home order.
pub(crate) fn entries(doc: &LoroDoc) -> Vec<(String, Result<EntityRecord, RecordIssue>)> {
    let mut entries = Vec::new();
    for home in root::HOMES {
        doc.get_map(home).for_each(|raw_id, value| {
            entries.push((raw_id.to_owned(), EntityRecord::decode(raw_id, value)));
        });
    }
    entries
}

/// Every usable record, in home order.
pub(crate) fn records(doc: &LoroDoc) -> Vec<EntityRecord> {
    entries(doc)
        .into_iter()
        .filter_map(|(_, record)| record.ok())
        .collect()
}

/// Every usable record of one kind, in home order.
pub(crate) fn records_of(doc: &LoroDoc, kind: EntityKind) -> Vec<EntityRecord> {
    records(doc)
        .into_iter()
        .filter(|record| record.kind() == kind)
        .collect()
}
