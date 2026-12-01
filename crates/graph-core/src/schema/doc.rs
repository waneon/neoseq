//! Creating, opening and forking the canonical Loro document.
//!
//! Loro keeps text-style and tree configuration outside the encoded document,
//! and a fork receives a fresh random peer. Every document handle therefore
//! passes through [`configure`], so a replica, a validation candidate and a
//! batch rehearsal all observe the same behavior.

use super::{
    keys::{inline, meta, record, root, settings},
    raw::{as_map, child_tree},
};
use crate::core::CoreError;
use domain::{GraphId, SCHEMA_VERSION};
use loro::{ExpandType, LoroDoc, StyleConfig, StyleConfigMap};

/// Version of the `graph_settings` map layout.
pub(crate) const GRAPH_SETTINGS_SCHEMA_VERSION: u32 = 1;

/// A new graph document with its metadata and empty settings committed.
pub(crate) fn create(graph_id: &GraphId, peer_id: u64, now: &str) -> Result<LoroDoc, CoreError> {
    let doc = LoroDoc::new();
    configure(&doc, peer_id)?;
    let meta = doc.get_map(root::META);
    meta.insert(meta::GRAPH_ID, graph_id.as_str())?;
    meta.insert(meta::SCHEMA_VERSION, i64::from(SCHEMA_VERSION))?;
    let settings = doc.get_map(root::GRAPH_SETTINGS);
    settings.insert(
        settings::SCHEMA_VERSION,
        i64::from(GRAPH_SETTINGS_SCHEMA_VERSION),
    )?;
    let _ = settings.ensure_mergeable_map(settings::DEFAULT_QUERIES)?;
    let _ = doc.get_map(root::ENTITIES);
    doc.set_next_commit_origin("system:init");
    doc.set_next_commit_message(&format!("initialize graph at {now}"));
    doc.commit();
    Ok(doc)
}

/// Opens an encoded snapshot as the given replica. It does not validate.
pub(crate) fn open(snapshot: &[u8], peer_id: u64) -> Result<LoroDoc, CoreError> {
    let doc = LoroDoc::from_snapshot(snapshot)?;
    configure(&doc, peer_id)?;
    Ok(doc)
}

/// A deep, independent copy that keeps the source's replica identity. Its
/// operations must never be exported alongside the source's.
pub(crate) fn fork(doc: &LoroDoc) -> Result<LoroDoc, CoreError> {
    let fork = doc.fork();
    configure(&fork, doc.peer_id())?;
    Ok(fork)
}

/// The one configuration sequence every document handle receives.
fn configure(doc: &LoroDoc, peer_id: u64) -> Result<(), CoreError> {
    let mut styles = StyleConfigMap::default_rich_text_config();
    styles.insert(
        inline::PAGE_REFERENCE_MARK.into(),
        StyleConfig::new().expand(ExpandType::None),
    );
    doc.config_text_style(styles);
    doc.set_peer_id(peer_id)?;
    enable_outlines(doc);
    Ok(())
}

/// Outline moves use fractional indexes. The setting is local to a handle, so
/// it is applied to every outline the document holds now; outlines that
/// arrive later are enabled when they are first written.
pub(crate) fn enable_outlines(doc: &LoroDoc) {
    let mut outlines = Vec::new();
    crate::entities::all(doc).for_each(|_, value| {
        if let Some(outline) = as_map(value).and_then(|record| child_tree(&record, record::OUTLINE))
        {
            outlines.push(outline);
        }
    });
    for outline in outlines {
        outline.enable_fractional_index(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loro::{LoroValue, TextDelta};

    /// Types after the leading page reference and reports whether the
    /// reference mark absorbed the typed text.
    fn reference_expands(doc: &LoroDoc) -> bool {
        let text = doc.get_text("content");
        text.insert(1, "x").unwrap();
        text.to_delta().iter().any(|segment| {
            matches!(segment, TextDelta::Insert { insert, attributes: Some(attributes) }
            if insert.contains('x')
                && matches!(
                    attributes.get(inline::PAGE_REFERENCE_MARK),
                    Some(LoroValue::String(_))
                ))
        })
    }

    fn outline_enabled(doc: &LoroDoc) -> bool {
        child_tree(
            &as_map(doc.get_map(root::ENTITIES).get("page").unwrap()).unwrap(),
            record::OUTLINE,
        )
        .unwrap()
        .is_fractional_index_enabled()
    }

    #[test]
    fn forks_keep_the_replica_and_its_configuration() {
        let doc = create(&GraphId::new("doc-test").unwrap(), 7, "t0").unwrap();
        let text = doc.get_text("content");
        text.insert(0, &inline::PAGE_REFERENCE_ATOM.to_string())
            .unwrap();
        text.mark(0..1, inline::PAGE_REFERENCE_MARK, "page")
            .unwrap();
        let page = doc
            .get_map(root::ENTITIES)
            .ensure_mergeable_map("page")
            .unwrap();
        page.ensure_mergeable_tree(record::OUTLINE).unwrap();
        doc.commit();

        let configured = fork(&doc).unwrap();
        assert_eq!(configured.peer_id(), 7);
        assert!(outline_enabled(&configured));
        assert!(!reference_expands(&configured));
    }
}
