//! How commands address records: one admission rule for kind and liveness,
//! and a read-only view for planning and reads.

use super::*;

fn graph_with_page_and_tag() -> GraphCore {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: topic(),
                name: "Topic".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    core
}

fn topic() -> TagId {
    TagId::new("topic").unwrap()
}

fn page_as_tag() -> TagId {
    TagId::new(page().as_str()).unwrap()
}

fn tag_as_page() -> PageId {
    PageId::new(topic().as_str()).unwrap()
}

fn attempt(core: &mut GraphCore, id: &str, command: Command) -> Result<CoreExecution, CoreError> {
    core.execute(envelope(id, command), "t2")
}

fn user_key() -> PropertyKey {
    key("user.note")
}

fn note() -> PropertyValue {
    PropertyValue::String("note".into())
}

#[test]
fn tag_commands_require_a_tag() {
    let mut core = graph_with_page_and_tag();
    // Each of these used to accept a page ID and write to the page, while
    // DeleteTag and AddTag rejected the same ID.
    for (id, command) in [
        (
            "rename",
            Command::RenameTag {
                tag_id: page_as_tag(),
                name: "Renamed".into(),
            },
        ),
        (
            "restore",
            Command::RestoreTag {
                tag_id: page_as_tag(),
            },
        ),
        (
            "property",
            Command::SetProperty {
                owner: PropertyOwner::Tag {
                    tag_id: page_as_tag(),
                },
                key: user_key(),
                value: note(),
            },
        ),
        (
            "default",
            Command::SetProperty {
                owner: PropertyOwner::TagDefault {
                    tag_id: page_as_tag(),
                },
                key: user_key(),
                value: note(),
            },
        ),
        (
            "delete",
            Command::DeleteTag {
                tag_id: page_as_tag(),
            },
        ),
        (
            "add",
            Command::AddTag {
                entity: EntityId::Page { id: page() },
                tag_id: page_as_tag(),
            },
        ),
    ] {
        assert!(
            matches!(
                attempt(&mut core, id, command),
                Err(CoreError::TagNotFound(_))
            ),
            "{id}"
        );
    }
    assert_eq!(core.snapshot().unwrap().pages[0].title, page().as_str());
}

#[test]
fn page_commands_require_a_page() {
    let mut core = graph_with_page_and_tag();
    // Deleting a tag through DeletePage used to skip the reference cleanup
    // DeleteTag performs.
    for (id, command) in [
        (
            "rename",
            Command::RenamePage {
                page_id: tag_as_page(),
                title: "Renamed".into(),
            },
        ),
        (
            "delete",
            Command::DeletePage {
                page_id: tag_as_page(),
            },
        ),
        (
            "restore",
            Command::RestorePage {
                page_id: tag_as_page(),
            },
        ),
        (
            "property",
            Command::SetProperty {
                owner: PropertyOwner::Page { id: tag_as_page() },
                key: user_key(),
                value: note(),
            },
        ),
        (
            "tagging",
            Command::AddTag {
                entity: EntityId::Page { id: tag_as_page() },
                tag_id: topic(),
            },
        ),
    ] {
        assert!(
            matches!(
                attempt(&mut core, id, command),
                Err(CoreError::PageNotFound(_))
            ),
            "{id}"
        );
    }
    assert_eq!(core.snapshot().unwrap().tags[0].name, "Topic");
}

#[test]
fn outline_owners_and_references_address_either_kind() {
    let mut core = graph_with_page_and_tag();
    // An outline keeps its identity across a conversion, so an owner written
    // under the other kind still reaches it.
    let block = attempt(
        &mut core,
        "insert",
        Command::InsertBlock {
            owner: OutlineOwner::Page { id: tag_as_page() },
            parent: None,
            index: 0,
            markdown: String::new(),
        },
    )
    .unwrap()
    .result
    .created_block
    .unwrap();
    attempt(
        &mut core,
        "reference",
        Command::SpliceBlockContent {
            owner: OutlineOwner::Tag { id: topic() },
            block_id: block,
            index: 0,
            delete: 0,
            insert: vec![InlineContent::PageReference {
                page_id: tag_as_page(),
            }],
        },
    )
    .unwrap();
    assert_eq!(
        core.snapshot().unwrap().tags[0].blocks[0].markdown,
        "[[Topic]]"
    );
}

#[test]
fn planning_and_reads_never_write() {
    let core = graph_with_page_and_tag();
    // A node without its properties map: an accessor that ensured the map
    // would create it on a read.
    core.page_record(&page())
        .unwrap()
        .require_node()
        .unwrap()
        .delete(node::PROPERTIES)
        .unwrap();
    core.doc.commit();
    let before = core.doc.oplog_vv();
    for command in [
        Command::SetEntityKind {
            id: page(),
            kind: EntityKind::Tag,
        },
        Command::InsertBlock {
            owner: OutlineOwner::Page { id: page() },
            parent: None,
            index: 0,
            markdown: "text".into(),
        },
        Command::AddTag {
            entity: EntityId::Page { id: page() },
            tag_id: topic(),
        },
    ] {
        let _ = core.prepare(&command);
        assert_eq!(core.doc.get_pending_txn_len(), 0, "{command:?}");
    }
    let _ = core.page_snapshot(&page());
    let _ = core.outline_snapshot(&OutlineOwner::Page { id: page() });
    let _ = core.snapshot();
    assert_eq!(core.doc.get_pending_txn_len(), 0);
    core.doc.commit();
    assert_eq!(core.doc.oplog_vv(), before);
}
