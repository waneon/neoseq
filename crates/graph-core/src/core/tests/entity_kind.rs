use super::*;
use domain::{CommandId, EntityKind};

fn run(core: &mut GraphCore, command: Command) -> CoreExecution {
    let id = format!("command-{:?}", core.doc.oplog_vv());
    core.execute(
        CommandEnvelope {
            graph_id: core.graph_id().clone(),
            command_id: CommandId::new(id).unwrap(),
            command,
        },
        "2026-09-28T00:00:00Z",
    )
    .unwrap()
}
fn new() -> GraphCore {
    GraphCore::new(GraphId::new("entities").unwrap(), 1, "2026-09-28T00:00:00Z").unwrap()
}
fn id(value: &str) -> PageId {
    PageId::new(value).unwrap()
}
fn tag(value: &str) -> TagId {
    TagId::new(value).unwrap()
}
fn page(core: &mut GraphCore, value: &str, title: &str) {
    run(
        core,
        Command::EnsurePage {
            page_id: id(value),
            title: title.into(),
        },
    );
}
fn convert(core: &mut GraphCore, value: &str, kind: EntityKind) -> CoreExecution {
    run(
        core,
        Command::SetEntityKind {
            id: id(value),
            kind,
        },
    )
}

#[test]
fn conversion_preserves_document_blocks_references_memberships_defaults_and_undo() {
    let mut core = new();
    page(&mut core, "env", "env");
    page(&mut core, "notes", "Notes");
    let block = run(
        &mut core,
        Command::InsertBlock {
            owner: OutlineOwner::Page { id: id("env") },
            parent: None,
            index: 0,
            markdown: "Environment notes".into(),
        },
    )
    .result
    .created_block
    .unwrap();
    let referent = run(
        &mut core,
        Command::InsertBlock {
            owner: OutlineOwner::Page { id: id("notes") },
            parent: None,
            index: 0,
            markdown: String::new(),
        },
    )
    .result
    .created_block
    .unwrap();
    run(
        &mut core,
        Command::SpliceBlockContent {
            owner: OutlineOwner::Page { id: id("notes") },
            block_id: referent.clone(),
            index: 0,
            delete: 0,
            insert: vec![InlineContent::PageReference { page_id: id("env") }],
        },
    );
    convert(&mut core, "env", EntityKind::Tag);
    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.tags[0].id.as_str(), "env");
    assert_eq!(snapshot.tags[0].blocks[0].id, block);
    assert_eq!(snapshot.pages[0].blocks[0].markdown, "[[env]]");
    let owner = PropertyOwner::TagDefault { tag_id: tag("env") };
    run(
        &mut core,
        Command::SetProperty {
            owner,
            key: key("user.context"),
            value: PropertyValue::String("shell".into()),
        },
    );
    let entity = EntityId::Block {
        owner: OutlineOwner::Page { id: id("notes") },
        id: referent,
    };
    run(
        &mut core,
        Command::AddTag {
            entity: entity.clone(),
            tag_id: tag("env"),
        },
    );
    convert(&mut core, "env", EntityKind::Page);
    let snapshot = core.snapshot().unwrap();
    assert!(snapshot.tags.is_empty());
    let notes = snapshot
        .pages
        .iter()
        .find(|page| page.id == id("notes"))
        .unwrap();
    assert_eq!(notes.blocks[0].tags, [tag("env")]);
    assert_eq!(
        notes.blocks[0]
            .properties
            .get("user.context")
            .unwrap()
            .values,
        [PropertyValue::String("shell".into())]
    );
    assert_eq!(
        snapshot
            .pages
            .iter()
            .find(|page| page.id == id("env"))
            .unwrap()
            .blocks[0]
            .id,
        block
    );
    assert!(
        core.view()
            .lower(&Command::AddTag {
                entity,
                tag_id: tag("env")
            })
            .is_err()
    );
    run(&mut core, Command::Undo);
    assert_eq!(
        core.snapshot().unwrap().tags[0]
            .defaults
            .get("user.context")
            .unwrap()
            .values,
        [PropertyValue::String("shell".into())]
    );
    run(&mut core, Command::Redo);
    assert!(core.snapshot().unwrap().tags.is_empty());
    convert(&mut core, "env", EntityKind::Tag);
    assert_eq!(core.snapshot().unwrap().tags[0].blocks[0].id, block);
    let reopened =
        GraphCore::from_snapshot(core.graph_id().clone(), 2, &core.export_snapshot().unwrap())
            .unwrap();
    assert_eq!(reopened.snapshot().unwrap(), core.snapshot().unwrap());
}

#[test]
fn names_are_shared_and_concurrent_cross_kind_collisions_are_preserved() {
    let mut left = new();
    let mut right =
        GraphCore::from_snapshot(left.graph_id().clone(), 2, &left.export_snapshot().unwrap())
            .unwrap();
    page(&mut left, "page", "  Env  ");
    assert!(
        left.view()
            .lower(&Command::EnsureTag {
                tag_id: tag("another"),
                name: "ENV".into()
            })
            .is_err()
    );
    run(
        &mut right,
        Command::EnsureTag {
            tag_id: tag("tag"),
            name: "env".into(),
        },
    );
    let update = left.export_updates_since(&right.version_vector()).unwrap();
    let other = right.export_updates_since(&left.version_vector()).unwrap();
    left.import_remote(&other).unwrap();
    right.import_remote(&update).unwrap();
    assert_eq!(left.snapshot().unwrap(), right.snapshot().unwrap());
    let snapshot = left.snapshot().unwrap();
    assert_eq!(snapshot.pages.len(), 1);
    assert_eq!(snapshot.tags.len(), 1);
    assert!(snapshot.conflicts.iter().any(|conflict| matches!(conflict, GraphConflict::DuplicateEntityName { canonical_name, .. } if canonical_name == "env")));
    run(
        &mut left,
        Command::RenameTag {
            tag_id: tag("tag"),
            name: "Environment".into(),
        },
    );
    assert!(left.snapshot().unwrap().conflicts.is_empty());
}

#[test]
fn conversion_merges_with_offline_edits_using_the_old_outline_owner() {
    let mut left = new();
    page(&mut left, "env", "env");
    let owner = OutlineOwner::Page { id: id("env") };
    let block = run(
        &mut left,
        Command::InsertBlock {
            owner: owner.clone(),
            parent: None,
            index: 0,
            markdown: "Before".into(),
        },
    )
    .result
    .created_block
    .unwrap();
    let mut right =
        GraphCore::from_snapshot(left.graph_id().clone(), 2, &left.export_snapshot().unwrap())
            .unwrap();
    let converted = convert(&mut left, "env", EntityKind::Tag);
    let edited = run(
        &mut right,
        Command::EditMarkdown {
            owner: owner.clone(),
            block_id: block.clone(),
            markdown: "Offline edit".into(),
        },
    );
    left.import_remote(&edited.update).unwrap();
    right.import_remote(&converted.update).unwrap();
    assert_eq!(left.snapshot().unwrap(), right.snapshot().unwrap());
    assert_eq!(
        left.snapshot().unwrap().tags[0].blocks[0].markdown,
        "Offline edit"
    );
    run(
        &mut right,
        Command::EditMarkdown {
            owner,
            block_id: block,
            markdown: "Still writable".into(),
        },
    );
    assert_eq!(
        right.snapshot().unwrap().tags[0].blocks[0].markdown,
        "Still writable"
    );
}

/// A graph holding one schema-7 tag in the legacy `tags` home, whose node
/// fields live on the record itself.
fn legacy_graph() -> GraphCore {
    let core = new();
    let record = core
        .doc
        .get_map("tags")
        .ensure_mergeable_map("legacy")
        .unwrap();
    record.insert("name", "Legacy").unwrap();
    record.ensure_mergeable_map("defaults").unwrap();
    initialize_lifecycle(&record.ensure_mergeable_map("properties").unwrap(), "t0").unwrap();
    record
        .ensure_mergeable_tree("outline")
        .unwrap()
        .enable_fractional_index(0);
    core.doc
        .get_map("meta")
        .insert("schema_version", 7_i64)
        .unwrap();
    core.doc.commit();
    GraphCore::from_snapshot(core.graph_id().clone(), 2, &core.export_snapshot().unwrap()).unwrap()
}

#[test]
fn legacy_tag_converts_in_place_without_recreating_its_tree() {
    let mut core = legacy_graph();
    let block = run(
        &mut core,
        Command::InsertBlock {
            owner: OutlineOwner::Tag { id: tag("legacy") },
            parent: None,
            index: 0,
            markdown: "Legacy text".into(),
        },
    )
    .result
    .created_block
    .unwrap();
    let container = core.tag_record(&tag("legacy")).unwrap().container_id();
    convert(&mut core, "legacy", EntityKind::Page);
    assert_eq!(
        core.page_record(&id("legacy")).unwrap().container_id(),
        container
    );
    assert_eq!(core.snapshot().unwrap().pages[0].blocks[0].id, block);
    core.finish_recovery().unwrap();
    convert(&mut core, "legacy", EntityKind::Tag);
    assert_eq!(
        core.snapshot().unwrap().tags[0].blocks[0].markdown,
        "Legacy text"
    );
}

#[test]
fn schema_8_title_reads_from_its_text_until_a_rename_moves_it_to_the_register() {
    let mut core = new();
    page(&mut core, "plan", "Plan");
    let record = core.page_record(&id("plan")).unwrap();
    // The shape a schema-8 writer left: the name only in the root text.
    record.map().delete("name").unwrap();
    record
        .node()
        .unwrap()
        .ensure_mergeable_text("content")
        .unwrap()
        .insert(0, "Old plan")
        .unwrap();
    core.doc
        .get_map("meta")
        .insert("schema_version", 8_i64)
        .unwrap();
    core.doc.commit();
    let mut core =
        GraphCore::from_snapshot(core.graph_id().clone(), 2, &core.export_snapshot().unwrap())
            .unwrap();
    assert_eq!(core.snapshot().unwrap().pages[0].title, "Old plan");

    run(
        &mut core,
        Command::RenamePage {
            page_id: id("plan"),
            title: "New plan".into(),
        },
    );
    let record = core.page_record(&id("plan")).unwrap();
    assert_eq!(record.name().as_deref(), Some("New plan"));
    let text = record
        .node()
        .unwrap()
        .ensure_mergeable_text("content")
        .unwrap();
    assert_eq!(text.to_string(), "");
    let reopened =
        GraphCore::from_snapshot(core.graph_id().clone(), 3, &core.export_snapshot().unwrap())
            .unwrap();
    assert_eq!(reopened.snapshot().unwrap().pages[0].title, "New plan");
    assert_eq!(reopened.snapshot().unwrap().schema_version, SCHEMA_VERSION);
}

#[test]
fn undo_takes_back_edits_but_never_the_journal_day_a_view_opened() {
    let mut core = new();
    page(&mut core, "plan", "Plan");
    let date = domain::LocalDate::new("2026-10-15").unwrap();
    run(&mut core, Command::EnsureJournal { date: date.clone() });
    run(&mut core, Command::Undo);
    let snapshot = core.snapshot().unwrap();
    assert!(snapshot.pages.iter().all(|page| page.id.as_str() != "plan"));
    assert!(snapshot.pages.iter().any(|page| {
        page.properties
            .iter()
            .any(|field| field.key.as_str() == "builtin.journal-date")
    }));
    // Nothing is left for undo: the journal day was never an edit.
    run(&mut core, Command::Undo);
    assert_eq!(core.snapshot().unwrap().pages.len(), 1);
}

#[test]
fn legacy_tag_converted_to_a_page_reads_and_edits_as_a_page() {
    let mut core = legacy_graph();
    convert(&mut core, "legacy", EntityKind::Page);
    page(&mut core, "notes", "Notes");
    run(
        &mut core,
        Command::EnsureTag {
            tag_id: tag("topic"),
            name: "Topic".into(),
        },
    );
    let referent = run(
        &mut core,
        Command::InsertBlock {
            owner: OutlineOwner::Page { id: id("notes") },
            parent: None,
            index: 0,
            markdown: String::new(),
        },
    )
    .result
    .created_block
    .unwrap();
    run(
        &mut core,
        Command::SpliceBlockContent {
            owner: OutlineOwner::Page { id: id("notes") },
            block_id: referent,
            index: 0,
            delete: 0,
            insert: vec![InlineContent::PageReference {
                page_id: id("legacy"),
            }],
        },
    );
    run(
        &mut core,
        Command::RenamePage {
            page_id: id("legacy"),
            title: "Renamed".into(),
        },
    );
    run(
        &mut core,
        Command::AddTag {
            entity: EntityId::Page { id: id("legacy") },
            tag_id: tag("topic"),
        },
    );
    run(
        &mut core,
        Command::SetProperty {
            owner: PropertyOwner::Page { id: id("legacy") },
            key: key("user.status"),
            value: PropertyValue::String("open".into()),
        },
    );

    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.tags.len(), 1, "only the new tag is a tag");
    let legacy = snapshot
        .pages
        .iter()
        .find(|page| page.id == id("legacy"))
        .unwrap();
    assert_eq!(legacy.title, "Renamed");
    assert_eq!(legacy.tags, [tag("topic")]);
    assert_eq!(
        legacy.properties.get("user.status").unwrap().values,
        [PropertyValue::String("open".into())]
    );
    assert_eq!(
        legacy.properties.get("builtin.page-kind").unwrap().values,
        [PropertyValue::String("regular".into())]
    );
    let notes = snapshot
        .pages
        .iter()
        .find(|page| page.id == id("notes"))
        .unwrap();
    assert_eq!(notes.blocks[0].markdown, "[[Renamed]]");

    run(
        &mut core,
        Command::DeletePage {
            page_id: id("legacy"),
        },
    );
    assert!(
        core.snapshot()
            .unwrap()
            .page_directory
            .iter()
            .any(|entry| entry.id == id("legacy") && entry.deleted)
    );
    run(
        &mut core,
        Command::RestorePage {
            page_id: id("legacy"),
        },
    );
    let reopened =
        GraphCore::from_snapshot(core.graph_id().clone(), 3, &core.export_snapshot().unwrap())
            .unwrap();
    assert_eq!(reopened.snapshot().unwrap(), core.snapshot().unwrap());
    assert!(
        reopened
            .snapshot()
            .unwrap()
            .pages
            .iter()
            .any(|page| page.id == id("legacy") && page.title == "Renamed")
    );
}

#[test]
fn a_record_layout_must_match_its_storage_home() {
    let core = legacy_graph();
    let room = crate::server::ServerGraph::from_checkpoint(
        core.graph_id().clone(),
        9,
        &core.export_snapshot().unwrap(),
    )
    .unwrap();
    let forge = |edit: &dyn Fn(&loro::LoroDoc)| {
        let doc = crate::schema::doc::fork(&core.doc).unwrap();
        doc.set_peer_id(77).unwrap();
        let before = doc.oplog_vv();
        edit(&doc);
        doc.commit();
        doc.export(loro::ExportMode::updates(&before)).unwrap()
    };
    // A page layout inside the legacy tag home: validation used to read the
    // record-level fields while projection read the root map.
    let rooted_tag = forge(&|doc| {
        let record = doc.get_map("tags").ensure_mergeable_map("legacy").unwrap();
        let root = record.ensure_mergeable_map("root").unwrap();
        root.ensure_mergeable_map("properties")
            .unwrap()
            .insert("user.bad", "not a field")
            .unwrap();
    });
    assert!(core.validate_remote(&rooted_tag).is_err());
    assert!(room.clone().admit_update(&rooted_tag).is_err());

    // The legacy layout outside the legacy tag home.
    let rootless_page = forge(&|doc| {
        let record = doc
            .get_map("entities")
            .ensure_mergeable_map("stray")
            .unwrap();
        record.insert("name", "Stray").unwrap();
        record.ensure_mergeable_map("defaults").unwrap();
        initialize_lifecycle(&record.ensure_mergeable_map("properties").unwrap(), "t0").unwrap();
        record.ensure_mergeable_tree("outline").unwrap();
    });
    assert!(core.validate_remote(&rootless_page).is_err());
    assert!(room.clone().admit_update(&rootless_page).is_err());
}
