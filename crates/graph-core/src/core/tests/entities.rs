//! Page and tag lifecycle, names, and graph identity.

use super::*;

#[test]
fn model_tag_owns_an_editable_outline() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let tag = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: tag.clone(),
                name: "Project".into(),
            },
        ),
        "t1",
    )
    .unwrap();

    let created = core
        .execute(
            envelope(
                "block",
                Command::InsertBlock {
                    owner: OutlineOwner::Tag { id: tag.clone() },
                    parent: None,
                    index: 0,
                    markdown: "Tag notes".into(),
                },
            ),
            "t2",
        )
        .unwrap();
    let block = created.result.created_block.unwrap();

    core.execute(
        envelope(
            "edit",
            Command::EditMarkdown {
                owner: OutlineOwner::Tag { id: tag.clone() },
                block_id: block,
                markdown: "Edited tag notes".into(),
            },
        ),
        "t3",
    )
    .unwrap();

    let undo = core.execute(envelope("undo", Command::Undo), "t4").unwrap();
    assert_eq!(
        undo.result.history_effect.unwrap().affected_outlines,
        [OutlineOwner::Tag { id: tag.clone() }]
    );
    assert_eq!(
        core.snapshot().unwrap().tags[0].blocks[0].markdown,
        "Tag notes"
    );
    core.execute(envelope("redo", Command::Redo), "t5").unwrap();

    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.tags[0].blocks[0].markdown, "Edited tag notes");
    assert!(snapshot.pages.is_empty());
}

#[test]
fn model_journal_ensure_is_deterministic_and_commands_are_idempotent() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let command = envelope(
        "journal",
        Command::EnsureJournal {
            date: LocalDate::new("2026-08-03").unwrap(),
        },
    );
    let first = core.execute(command.clone(), "t1").unwrap();
    let duplicate = core.execute(command, "t2").unwrap();
    assert_eq!(
        first.result.created_page,
        Some(PageId::journal(
            &graph(),
            &LocalDate::new("2026-08-03").unwrap()
        ))
    );
    assert_eq!(duplicate.semantic, SemanticEvent::CommandDeduplicated);
    assert_eq!(duplicate.result, first.result);
    assert!(duplicate.update.is_empty());
}

#[test]
fn entity_name_conflicts_are_typed_command_rejections() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let page_error = core.execute(
        envelope(
            "conflicting-page",
            Command::EnsurePage {
                page_id: PageId::new("other-page").unwrap(),
                title: " HOME ".into(),
            },
        ),
        "t2",
    );
    assert!(matches!(
        page_error,
        Err(CoreError::PageNameConflict { existing, .. }) if existing == page()
    ));

    let existing_tag = TagId::new("tag").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: existing_tag.clone(),
                name: "Project".into(),
            },
        ),
        "t3",
    )
    .unwrap();
    let tag_error = core.execute(
        envelope(
            "conflicting-tag",
            Command::EnsureTag {
                tag_id: TagId::new("other-tag").unwrap(),
                name: " project ".into(),
            },
        ),
        "t4",
    );
    assert!(matches!(
        tag_error,
        Err(CoreError::TagNameConflict { existing, .. }) if existing == existing_tag
    ));
}

#[test]
fn existing_ensure_commands_are_true_crdt_noops() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let tag_id = TagId::new("project").unwrap();
    let date = LocalDate::new("2026-08-03").unwrap();
    core.execute(
        envelope(
            "create-page",
            Command::EnsurePage {
                page_id: page(),
                title: "Home".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    core.execute(
        envelope(
            "create-tag",
            Command::EnsureTag {
                tag_id: tag_id.clone(),
                name: "Project".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    core.execute(
        envelope(
            "create-journal",
            Command::EnsureJournal { date: date.clone() },
        ),
        "t1",
    )
    .unwrap();
    let baseline = core.version_vector();

    for command in [
        envelope(
            "ensure-page-again",
            Command::EnsurePage {
                page_id: page(),
                title: "Home".into(),
            },
        ),
        envelope(
            "ensure-tag-again",
            Command::EnsureTag {
                tag_id,
                name: "Project".into(),
            },
        ),
        envelope("ensure-journal-again", Command::EnsureJournal { date }),
    ] {
        let execution = core.execute(command, "t2").unwrap();
        assert_ne!(execution.semantic, SemanticEvent::CommandDeduplicated);
        assert!(
            execution.update.is_empty(),
            "{} emitted {} update bytes",
            execution.semantic,
            execution.update.len()
        );
        assert_eq!(execution.changes, GraphChangeSet::default());
        assert_eq!(core.version_vector(), baseline);
    }
}

#[test]
fn page_roots_and_blocks_share_node_shape_and_tags_are_first_class() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "child");
    let tag = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: tag.clone(),
                name: "Project".into(),
            },
        ),
        "t2",
    )
    .unwrap();
    for (command_id, entity) in [
        ("tag-page", EntityId::Page { id: page() }),
        (
            "tag-block",
            EntityId::Block {
                owner: OutlineOwner::Page { id: page() },
                id: block.clone(),
            },
        ),
    ] {
        core.execute(
            envelope(
                command_id,
                Command::AddTag {
                    entity,
                    tag_id: tag.clone(),
                },
            ),
            "t3",
        )
        .unwrap();
    }

    let page_map = core.require_page(&page()).unwrap().map().clone();
    assert!(page_map.get("properties").is_none());
    assert!(page_map.get("defaults").is_some());
    let root = core.page_root(&page()).unwrap();
    for field in ["content", "properties", "tag_refs"] {
        assert!(root.get(field).is_some(), "page root lacks {field}");
    }
    let outline = core.outline(&OutlineOwner::Page { id: page() }).unwrap();
    let block_meta = outline.get_meta(tree_id(&block).unwrap()).unwrap();
    for field in ["content", "properties", "tag_refs"] {
        assert!(block_meta.get(field).is_some(), "block lacks {field}");
    }
    assert!(block_meta.get("markdown").is_none());
    assert!(crate::schema::entity::get(&core.doc, tag.as_str()).is_some());

    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.tags[0].id, tag);
    assert_eq!(snapshot.pages[0].tags.len(), 1);
    assert_eq!(snapshot.pages[0].blocks[0].tags.len(), 1);
    assert!(snapshot.pages[0].blocks[0].properties.iter().any(|entry| {
        entry.key.as_str() == "builtin.updated-at"
            && entry.values == [PropertyValue::String("t3".into())]
    }));
    assert!(
        snapshot.pages[0].blocks[0]
            .properties
            .iter()
            .all(|entry| entry.key.as_str() != "tag")
    );

    core.execute(
        envelope(
            "edit-timestamp",
            Command::EditMarkdown {
                owner: OutlineOwner::Page { id: page() },
                block_id: block,
                markdown: "updated child".into(),
            },
        ),
        "t4",
    )
    .unwrap();
    let snapshot = core.snapshot().unwrap();
    for properties in [
        &snapshot.pages[0].properties,
        &snapshot.pages[0].blocks[0].properties,
    ] {
        assert!(properties.iter().any(|entry| {
            entry.key.as_str() == "builtin.updated-at"
                && entry.values == [PropertyValue::String("t4".into())]
        }));
    }
}

#[test]
fn model_delete_tag_detaches_every_node_and_undo_restores_membership() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let live_page = page();
    let deleted_page = PageId::new("deleted-page").unwrap();
    ensure_regular_page(&mut core, "live-page", &live_page);
    ensure_regular_page(&mut core, "deleted-page", &deleted_page);
    let live_block = insert_root(&mut core, "live-block", &live_page, 0, "live");
    let nested_block = core
        .execute(
            envelope(
                "nested-block",
                Command::InsertBlock {
                    owner: OutlineOwner::Page {
                        id: live_page.clone(),
                    },
                    parent: Some(live_block.clone()),
                    index: 0,
                    markdown: "nested".into(),
                },
            ),
            "t2",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();
    let deleted_block = insert_root(&mut core, "deleted-block", &deleted_page, 0, "hidden");
    let tag = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: tag.clone(),
                name: "Project".into(),
            },
        ),
        "t3",
    )
    .unwrap();
    core.execute(
        envelope(
            "default",
            Command::SetProperty {
                owner: PropertyOwner::TagDefault {
                    tag_id: tag.clone(),
                },
                key: key("builtin.task-status"),
                value: PropertyValue::String("todo".into()),
            },
        ),
        "t4",
    )
    .unwrap();
    for (command_id, entity) in [
        (
            "tag-page",
            EntityId::Page {
                id: live_page.clone(),
            },
        ),
        (
            "tag-live-block",
            EntityId::Block {
                owner: OutlineOwner::Page {
                    id: live_page.clone(),
                },
                id: live_block.clone(),
            },
        ),
        (
            "tag-deleted-block",
            EntityId::Block {
                owner: OutlineOwner::Page {
                    id: deleted_page.clone(),
                },
                id: deleted_block.clone(),
            },
        ),
        (
            "tag-nested-block",
            EntityId::Block {
                owner: OutlineOwner::Page {
                    id: live_page.clone(),
                },
                id: nested_block.clone(),
            },
        ),
    ] {
        core.execute(
            envelope(
                command_id,
                Command::AddTag {
                    entity,
                    tag_id: tag.clone(),
                },
            ),
            "t5",
        )
        .unwrap();
    }
    core.execute(
        envelope(
            "hide-page",
            Command::DeletePage {
                page_id: deleted_page.clone(),
            },
        ),
        "t6",
    )
    .unwrap();

    core.execute(
        envelope(
            "delete-tag",
            Command::DeleteTag {
                tag_id: tag.clone(),
            },
        ),
        "t7",
    )
    .unwrap();

    let snapshot = core.snapshot().unwrap();
    assert!(snapshot.tags.is_empty());
    assert!(snapshot.pages[0].tags.is_empty());
    assert!(snapshot.pages[0].blocks[0].tags.is_empty());
    assert!(snapshot.pages[0].blocks[0].children[0].tags.is_empty());
    assert!(snapshot.pages[0].blocks[0].properties.iter().any(|entry| {
        entry.key.as_str() == "builtin.task-status"
            && entry.values == [PropertyValue::String("todo".into())]
    }));
    assert!(!node_has_tag(&core.page_root(&live_page).unwrap(), &tag));
    assert!(!node_has_tag(
        &core
            .outline(&OutlineOwner::Page {
                id: deleted_page.clone(),
            })
            .unwrap()
            .get_meta(tree_id(&deleted_block).unwrap())
            .unwrap(),
        &tag,
    ));

    let undo = core
        .execute(envelope("undo-delete-tag", Command::Undo), "t8")
        .unwrap();
    let effect = undo.result.history_effect.unwrap();
    assert_eq!(effect.scope, HistoryScope::Graph);
    assert_eq!(
        effect.affected_outlines,
        [
            OutlineOwner::Page {
                id: deleted_page.clone(),
            },
            OutlineOwner::Page {
                id: live_page.clone(),
            },
        ]
    );
    assert_eq!(effect.reveal, None);
    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.tags[0].id, tag);
    assert_eq!(
        snapshot.pages[0].tags.as_slice(),
        std::slice::from_ref(&tag)
    );
    assert_eq!(
        snapshot.pages[0].blocks[0].tags.as_slice(),
        std::slice::from_ref(&tag)
    );
    assert_eq!(
        snapshot.pages[0].blocks[0].children[0].tags.as_slice(),
        std::slice::from_ref(&tag)
    );
    assert!(node_has_tag(
        &core
            .outline(&OutlineOwner::Page {
                id: deleted_page.clone(),
            })
            .unwrap()
            .get_meta(tree_id(&deleted_block).unwrap())
            .unwrap(),
        &tag,
    ));

    core.execute(envelope("redo-delete-tag", Command::Redo), "t9")
        .unwrap();
    core.execute(
        envelope(
            "restore-tag",
            Command::RestoreTag {
                tag_id: tag.clone(),
            },
        ),
        "t10",
    )
    .unwrap();
    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.tags[0].id, tag);
    assert!(snapshot.pages[0].tags.is_empty());
    assert!(snapshot.pages[0].blocks[0].tags.is_empty());
    assert!(snapshot.pages[0].blocks[0].children[0].tags.is_empty());
    assert!(!node_has_tag(
        &core
            .outline(&OutlineOwner::Page {
                id: deleted_page.clone(),
            })
            .unwrap()
            .get_meta(tree_id(&deleted_block).unwrap())
            .unwrap(),
        &tag,
    ));
}

#[test]
fn lifecycle_metadata_is_uniform_for_persisted_entities() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "child");
    let tag = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: tag.clone(),
                name: "Project".into(),
            },
        ),
        "t3",
    )
    .unwrap();

    let snapshot = core.snapshot().unwrap();
    assert_eq!(
        property_string(&snapshot.pages[0].properties, "builtin.created-at"),
        Some("t1")
    );
    assert_eq!(
        property_string(&snapshot.pages[0].properties, "builtin.updated-at"),
        Some("t2")
    );
    assert_eq!(
        property_string(
            &snapshot.pages[0].blocks[0].properties,
            "builtin.created-at"
        ),
        Some("t2")
    );
    assert_eq!(
        property_string(
            &snapshot.pages[0].blocks[0].properties,
            "builtin.updated-at"
        ),
        Some("t2")
    );
    assert_eq!(snapshot.pages[0].blocks[0].id, block);
    assert_eq!(
        property_string(&snapshot.tags[0].properties, "builtin.created-at"),
        Some("t3")
    );
    assert_eq!(
        property_string(&snapshot.tags[0].properties, "builtin.updated-at"),
        Some("t3")
    );

    core.execute(
        envelope(
            "rename-tag",
            Command::RenameTag {
                tag_id: tag.clone(),
                name: "Work".into(),
            },
        ),
        "t4",
    )
    .unwrap();
    let snapshot = core.snapshot().unwrap();
    assert_eq!(
        property_string(&snapshot.tags[0].properties, "builtin.created-at"),
        Some("t3")
    );
    assert_eq!(
        property_string(&snapshot.tags[0].properties, "builtin.updated-at"),
        Some("t4")
    );

    core.execute(
        envelope(
            "delete-tag",
            Command::DeleteTag {
                tag_id: tag.clone(),
            },
        ),
        "t5",
    )
    .unwrap();
    let deleted_tag = decode_bag(&core.tag_bag(&tag, "properties").unwrap()).0;
    assert_eq!(
        property_string(&deleted_tag, "builtin.created-at"),
        Some("t3")
    );
    assert_eq!(
        property_string(&deleted_tag, "builtin.updated-at"),
        Some("t5")
    );
    assert_eq!(
        property_string(&deleted_tag, "builtin.deleted-at"),
        Some("t5")
    );

    core.execute(
        envelope(
            "restore-tag",
            Command::RestoreTag {
                tag_id: tag.clone(),
            },
        ),
        "t6",
    )
    .unwrap();
    let snapshot = core.snapshot().unwrap();
    let restored_tag = &snapshot.tags[0].properties;
    assert_eq!(
        property_string(restored_tag, "builtin.created-at"),
        Some("t3")
    );
    assert_eq!(
        property_string(restored_tag, "builtin.updated-at"),
        Some("t6")
    );
    assert_eq!(property_string(restored_tag, "builtin.deleted-at"), None);

    core.execute(
        envelope("delete-page", Command::DeletePage { page_id: page() }),
        "t7",
    )
    .unwrap();
    let deleted_page = decode_bag(&core.page_properties(&page()).unwrap()).0;
    assert_eq!(
        property_string(&deleted_page, "builtin.created-at"),
        Some("t1")
    );
    assert_eq!(
        property_string(&deleted_page, "builtin.updated-at"),
        Some("t7")
    );
    assert_eq!(
        property_string(&deleted_page, "builtin.deleted-at"),
        Some("t7")
    );

    core.execute(
        envelope("restore-page", Command::RestorePage { page_id: page() }),
        "t8",
    )
    .unwrap();
    let snapshot = core.page_snapshot(&page()).unwrap();
    let restored_page = &snapshot.properties;
    assert_eq!(
        property_string(restored_page, "builtin.created-at"),
        Some("t1")
    );
    assert_eq!(
        property_string(restored_page, "builtin.updated-at"),
        Some("t8")
    );
    assert_eq!(property_string(restored_page, "builtin.deleted-at"), None);
}

#[test]
fn clone_snapshot_gets_a_new_graph_identity_without_losing_graph_state() {
    let mut source = GraphCore::new(graph(), 1, "t0").unwrap();
    assert!(matches!(
        source.export_clone_snapshot(graph(), 99),
        Err(CoreError::CloneTargetMatchesSource)
    ));
    ensure_regular_page(&mut source, "page", &page());
    let block = insert_root(&mut source, "block", &page(), 0, "query");
    let old_iri = query::entity_iri(&graph(), "page", page().as_str())
        .unwrap()
        .as_str()
        .to_owned();
    source
        .execute(
            envelope(
                "query",
                Command::SetQuerySource {
                    owner: QueryOwner::Block {
                        owner: OutlineOwner::Page { id: page() },
                        id: block,
                    },
                    view_id: QueryViewId::new("all").unwrap(),
                    source: format!("SELECT ?page WHERE {{ BIND(<{old_iri}> AS ?page) }}"),
                },
            ),
            "t1",
        )
        .unwrap();
    source
        .execute(
            envelope(
                "default-query",
                Command::CreateDefaultQuery {
                    default_query_id: DefaultQueryId::new("dq-copy").unwrap(),
                    title: "Copy me".into(),
                    document: PropertyDocument::default_query(format!(
                        "SELECT ?page WHERE {{ BIND(<{old_iri}> AS ?page) }}"
                    )),
                },
            ),
            "t1",
        )
        .unwrap();
    let date = LocalDate::new("2026-08-21").unwrap();
    source
        .execute(
            envelope("journal", Command::EnsureJournal { date: date.clone() }),
            "t2",
        )
        .unwrap();
    let source_journal_id = PageId::journal(&graph(), &date);
    source
        .execute(
            envelope("delete", Command::DeletePage { page_id: page() }),
            "t3",
        )
        .unwrap();

    let target_id = GraphId::new("cloned-graph").unwrap();
    let bytes = source.export_clone_snapshot(target_id.clone(), 99).unwrap();
    let mut cloned = GraphCore::from_snapshot(target_id.clone(), 99, &bytes).unwrap();
    assert_eq!(cloned.graph_id(), &target_id);
    assert!(
        cloned.require_page(&page()).is_ok(),
        "soft-deleted page is retained"
    );
    assert!(cloned.require_page(&source_journal_id).is_ok());

    let result = cloned
        .execute(
            CommandEnvelope {
                graph_id: target_id.clone(),
                command_id: CommandId::new("same-journal").unwrap(),
                command: Command::EnsureJournal { date },
            },
            "t4",
        )
        .unwrap();
    assert!(result.update.is_empty(), "the copied journal day is reused");

    let page_map = cloned.require_page(&page()).unwrap();
    let outline = page_map.outline().unwrap();
    let copied_block = outline.nodes().into_iter().next().unwrap();
    let bag = outline
        .get_meta(copied_block)
        .unwrap()
        .get("properties")
        .and_then(as_map)
        .unwrap();
    let document = crate::schema::field::require_document(&bag, &key(QUERY_PROPERTY_KEY)).unwrap();
    let source = decode_query_document(&document).unwrap().views[0]
        .definition
        .source
        .clone();
    let new_iri = query::entity_iri(&target_id, "page", page().as_str())
        .unwrap()
        .as_str()
        .to_owned();
    assert!(source.contains(&new_iri));
    assert!(!source.contains(&old_iri));
    let default_source = &cloned.summary().unwrap().settings.default_queries[0]
        .document
        .views[0]
        .definition
        .source;
    assert!(default_source.contains(&new_iri));
    assert!(!default_source.contains(&old_iri));
}
