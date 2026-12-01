//! Page headers, directory entries and page snapshots.

use super::*;
use crate::{
    command::{Address, Liveness},
    core::{CoreError, GraphCore},
    policy,
    schema::{
        entity::{self, EntityRecord},
        keys::{builtin, node},
        raw::child_map,
    },
};
use domain::{
    EntityKind, OutlineOwner, PageDirectoryEntry, PageId, PageSnapshot, PropertyOwner,
    PropertyTarget, PropertyValue, validate_property_target,
};
use loro::LoroDoc;

impl GraphCore {
    pub fn page_snapshot(&self, page_id: &PageId) -> Result<PageSnapshot, CoreError> {
        let page = self.view().require_live_document(page_id)?;
        let mut quarantined = Vec::new();
        let mut snapshot = page_metadata(&page, &self.doc, &mut quarantined)
            .ok_or_else(|| CoreError::PageDeleted(page_id.clone()))?;
        snapshot.blocks = self
            .outline_snapshot(&OutlineOwner::Page {
                id: page_id.clone(),
            })?
            .blocks;
        Ok(snapshot)
    }

    pub(crate) fn projection_page_snapshot(
        &self,
        page_id: &PageId,
    ) -> Result<Option<PageSnapshot>, CoreError> {
        let page = self
            .view()
            .require(page_id.as_str(), Address::PageAlias, Liveness::Any)?;
        let mut quarantined = Vec::new();
        let Some(mut snapshot) = page_metadata(&page, &self.doc, &mut quarantined) else {
            return Ok(None);
        };
        let Some(outline) = page.outline() else {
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
}

pub(crate) struct ProjectedPageHeader {
    pub(crate) directory: PageDirectoryEntry,
    pub(crate) snapshot: Option<PageSnapshot>,
}

pub(crate) fn project_page_header(
    page: &EntityRecord,
    doc: &LoroDoc,
    diagnostics: &mut ProjectionDiagnostics,
) -> Option<ProjectedPageHeader> {
    let page_id = &page.page_id();
    let title = page.name().unwrap_or_default();
    if page.kind() == EntityKind::Tag {
        let deleted = page
            .properties()
            .is_some_and(|bag| policy::is_deleted(&bag));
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
    let root = page.node();
    let (mut properties, mut issues) =
        project_node_bag(root.as_ref(), Some(&property_owner), diagnostics);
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
    let deleted = root.as_ref().is_some_and(|node| {
        child_map(node, node::PROPERTIES).is_some_and(|bag| policy::is_deleted(&bag))
    });
    let journal_date = properties
        .get(builtin::JOURNAL_DATE)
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
    let snapshot = if deleted {
        None
    } else {
        Some(PageSnapshot {
            id: page_id.clone(),
            title,
            properties,
            tags: decode_tag_refs(
                &root.unwrap_or_else(|| page.map().clone()),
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

pub(crate) fn page_metadata(
    page: &EntityRecord,
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Option<PageSnapshot> {
    let mut diagnostics = ProjectionDiagnostics::default();
    let snapshot =
        project_page_header(page, doc, &mut diagnostics).and_then(|header| header.snapshot);
    quarantined.append(&mut diagnostics.quarantined);
    snapshot
}

/// The directory title of one referenced page, read from that page alone.
pub(crate) fn page_title(doc: &LoroDoc, page_id: &PageId) -> Option<String> {
    let page = entity::get(doc, page_id.as_str())?;
    project_page_header(&page, doc, &mut ProjectionDiagnostics::default())
        .map(|header| header.directory.title)
}
