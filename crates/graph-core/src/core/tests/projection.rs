//! Projection and publication of the canonical document.

use super::*;

#[test]
fn only_changes_outside_outlines_refresh_the_summary() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "create-page", &page());
    let first = insert_root(&mut core, "first", &page(), 0, "first");
    let owner = OutlineOwner::Page { id: page() };
    let summary_refreshed = |core: &mut GraphCore, id: &str, command: Command| {
        let execution = core.execute(envelope(id, command), "t3").unwrap();
        match core.publication(&execution) {
            GraphChanges::Refresh { summary, .. } => summary,
            GraphChanges::Content { .. } => panic!("expected a refresh"),
        }
    };

    for (id, command) in [
        (
            "split",
            Command::SplitBlock {
                owner: owner.clone(),
                block_id: first.clone(),
                index: 2,
                placement: SplitPlacement::After,
            },
        ),
        (
            "indent",
            Command::InsertBlock {
                owner: owner.clone(),
                parent: Some(first.clone()),
                index: 0,
                markdown: "child".into(),
            },
        ),
    ] {
        assert!(!summary_refreshed(&mut core, id, command), "{id}");
    }
    assert!(summary_refreshed(
        &mut core,
        "rename",
        Command::RenamePage {
            page_id: page(),
            title: "Renamed".into(),
        },
    ));
    assert!(summary_refreshed(
        &mut core,
        "page-property",
        Command::SetProperty {
            owner: PropertyOwner::Page { id: page() },
            key: PropertyKey::new("user.area").unwrap(),
            value: PropertyValue::String("lab".into()),
        },
    ));
}

#[test]
fn projection_changes_track_local_and_remote_page_edits() {
    let mut left = GraphCore::new(graph(), 1, "t0").unwrap();
    let created = left
        .execute(
            envelope(
                "page",
                Command::EnsurePage {
                    page_id: page(),
                    title: "Home".into(),
                },
            ),
            "t1",
        )
        .unwrap();
    assert_eq!(created.changes.pages(), Some(&BTreeSet::from([page()])));
    assert!(!created.changes.is_rebuild());

    let block = insert_root(&mut left, "block", &page(), 0, "before");
    let baseline = left.export_snapshot().unwrap();
    let mut right = GraphCore::from_snapshot(graph(), 2, &baseline).unwrap();
    let edited = left
        .execute(
            envelope(
                "edit",
                Command::EditMarkdown {
                    owner: OutlineOwner::Page { id: page() },
                    block_id: block,
                    markdown: "after".into(),
                },
            ),
            "t2",
        )
        .unwrap();
    assert_eq!(edited.changes.pages(), Some(&BTreeSet::from([page()])));
    assert!(edited.changes.tags().is_some_and(BTreeSet::is_empty));
    assert!(!edited.changes.is_rebuild());

    let remote = right.import_remote_with_changes(&edited.update).unwrap();
    assert_eq!(remote.pages(), edited.changes.pages());
    assert_eq!(remote.tags(), edited.changes.tags());
    // A merge can push text over its limit, which only the summary reports.
    assert!(remote.changes_summary());
    let delta = right.index_delta(&remote).unwrap().unwrap();
    assert_eq!(delta.changes().count(), 1);
    assert!(matches!(
        delta.changes().next(),
        Some(IndexChange::Upsert(IndexUnit::Page(page)))
            if page.blocks[0].markdown == "after"
    ));
}

#[test]
fn streaming_index_units_match_a_complete_snapshot_build() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    insert_root(&mut core, "block", &page(), 0, "streamed");
    let frontier = core.frontier();
    let streamed = query::GraphIndex::from_units(
        core.graph_id().clone(),
        frontier.clone(),
        core.index_units().unwrap(),
    )
    .unwrap();
    let rebuilt = query::GraphIndex::new_at(&core.snapshot().unwrap(), frontier).unwrap();
    assert_eq!(streamed.semantic_triples(), rebuilt.semantic_triples());
    assert_eq!(streamed.triple_count(), rebuilt.triple_count());
}

#[test]
fn projection_changes_track_tags_separately() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let tag_id = TagId::new("project").unwrap();
    let created = core
        .execute(
            envelope(
                "tag",
                Command::EnsureTag {
                    tag_id: tag_id.clone(),
                    name: "Project".into(),
                },
            ),
            "t1",
        )
        .unwrap();
    assert_eq!(
        created.changes.tags(),
        Some(&BTreeSet::from([tag_id.clone()]))
    );
    assert!(created.changes.pages().is_some_and(BTreeSet::is_empty));
    let delta = core.index_delta(&created.changes).unwrap().unwrap();
    assert_eq!(delta.changes().count(), 1);
    assert!(matches!(
        delta.changes().next(),
        Some(IndexChange::Upsert(IndexUnit::Tag(tag))) if tag.id == tag_id
    ));

    ensure_regular_page(&mut core, "page", &page());
    let block_id = insert_root(&mut core, "block", &page(), 0, "tagged");
    let tagged = core
        .execute(
            envelope(
                "add-tag",
                Command::AddTag {
                    entity: EntityId::Block {
                        owner: OutlineOwner::Page { id: page() },
                        id: block_id,
                    },
                    tag_id: tag_id.clone(),
                },
            ),
            "t2",
        )
        .unwrap();
    assert_eq!(tagged.changes.pages(), Some(&BTreeSet::from([page()])));
    assert!(tagged.changes.tags().is_some_and(BTreeSet::is_empty));

    let deleted = core
        .execute(
            envelope(
                "delete-tag",
                Command::DeleteTag {
                    tag_id: tag_id.clone(),
                },
            ),
            "t3",
        )
        .unwrap();
    assert_eq!(deleted.changes.pages(), Some(&BTreeSet::from([page()])));
    assert_eq!(
        deleted.changes.tags(),
        Some(&BTreeSet::from([tag_id.clone()]))
    );
    let delta = core.index_delta(&deleted.changes).unwrap().unwrap();
    let page_id = page();
    assert_eq!(delta.changes().count(), 2);
    assert!(delta.changes().any(|change| matches!(
        change,
        IndexChange::Upsert(IndexUnit::Page(page)) if page.id == page_id
    )));
    assert!(delta.changes().any(|change| {
        matches!(change, IndexChange::Remove(IndexUnitId::Tag(id)) if id == &tag_id)
    }));
}

#[test]
fn summary_omits_blocks_and_page_reads_are_owner_scoped() {
    let first_page = page();
    let second_page = PageId::new("second").unwrap();
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page-1", &first_page);
    ensure_regular_page(&mut core, "page-2", &second_page);
    let first_block = insert_root(&mut core, "block-1", &first_page, 0, "first");
    insert_root(&mut core, "block-2", &second_page, 0, "second");

    let summary = core.summary().unwrap();
    assert_eq!(summary.pages.len(), 2);
    let first = core.page_snapshot(&first_page).unwrap();
    assert_eq!(first.blocks.len(), 1);
    assert_eq!(first.blocks[0].markdown, "first");

    let error = core
        .execute(
            envelope(
                "wrong-owner",
                Command::EditMarkdown {
                    owner: OutlineOwner::Page { id: second_page },
                    block_id: first_block,
                    markdown: "not allowed".into(),
                },
            ),
            "t3",
        )
        .unwrap_err();
    assert!(matches!(error, CoreError::BlockNotFound(_)));
}

#[test]
fn model_page_restore_and_invalid_projection_quarantine() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    core.execute(
        envelope(
            "page",
            Command::EnsurePage {
                page_id: page(),
                title: "Home".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    core.execute(
        envelope("delete", Command::DeletePage { page_id: page() }),
        "t2",
    )
    .unwrap();
    assert!(core.snapshot().unwrap().pages.is_empty());
    core.execute(
        envelope("restore", Command::RestorePage { page_id: page() }),
        "t3",
    )
    .unwrap();
    let root = core
        .execute(
            envelope(
                "root",
                Command::InsertBlock {
                    owner: OutlineOwner::Page { id: page() },
                    parent: None,
                    index: 0,
                    markdown: String::new(),
                },
            ),
            "t4",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();
    let child = core
        .execute(
            envelope(
                "child",
                Command::InsertBlock {
                    owner: OutlineOwner::Page { id: page() },
                    parent: Some(root),
                    index: 0,
                    markdown: String::new(),
                },
            ),
            "t5",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();
    let corrupt_bag = core
        .block_bag(&OutlineOwner::Page { id: page() }, &child)
        .unwrap();
    let corrupt_field = field::ensure(
        &corrupt_bag,
        &key("builtin.page-kind"),
        PropertyType::String,
        Cardinality::Single,
    )
    .unwrap();
    corrupt_field
        .insert(
            crate::schema::keys::field::SINGLE,
            serde_json::to_string(&PropertyValue::Page(page())).unwrap(),
        )
        .unwrap();
    core.doc.commit();

    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.pages.len(), 1);
    assert!(
        snapshot.pages[0].blocks[0].children[0]
            .properties
            .iter()
            .all(|entry| entry.key.as_str() != "builtin.page-kind")
    );
    assert!(!snapshot.quarantined.is_empty());
}

#[test]
fn a_query_document_from_a_newer_core_projects_as_unsupported() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    core.execute(
        envelope(
            "query",
            Command::SetQuerySource {
                owner: QueryOwner::Page { id: page() },
                view_id: QueryViewId::new("all").unwrap(),
                source: "SELECT ?item WHERE {}".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    let document = field::require_document(
        &core.page_properties(&page()).unwrap(),
        &key(QUERY_PROPERTY_KEY),
    )
    .unwrap();
    document
        .insert(crate::schema::keys::query_doc::SCHEMA, "future.query")
        .unwrap();
    document
        .insert(crate::schema::keys::query_doc::VERSION, 99)
        .unwrap();
    core.doc.commit();

    let snapshot = core.snapshot().unwrap();
    assert!(
        snapshot.quarantined.is_empty(),
        "{:?}",
        snapshot.quarantined
    );
    let query = snapshot.pages[0]
        .properties
        .get(QUERY_PROPERTY_KEY)
        .expect("the page keeps its query");
    assert_eq!(
        query.values,
        [PropertyValue::UnsupportedDocument(PropertyDocumentHeader {
            schema: "future.query".into(),
            version: 99,
        })]
    );
}
