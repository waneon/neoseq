//! Command batches: preflight, live resolution, and atomic undo.

use super::*;

#[test]
fn batch_preflights_cross_owner_intent_and_undoes_it_once() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block_id = insert_root(&mut core, "block", &page(), 0, "tag me");
    let tag_id = TagId::new("project").unwrap();
    let owner = OutlineOwner::Page { id: page() };

    core.execute(
        envelope(
            "create-and-attach",
            Command::Batch {
                commands: vec![
                    Command::EnsureTag {
                        tag_id: tag_id.clone(),
                        name: "Project".into(),
                    },
                    Command::SetProperty {
                        owner: PropertyOwner::Tag {
                            tag_id: tag_id.clone(),
                        },
                        key: key("builtin.tag-order"),
                        value: PropertyValue::Number(7.0),
                    },
                    Command::AddTag {
                        entity: EntityId::Block {
                            owner: owner.clone(),
                            id: block_id.clone(),
                        },
                        tag_id: tag_id.clone(),
                    },
                ],
            },
        ),
        "t3",
    )
    .unwrap();

    let snapshot = core.snapshot().unwrap();
    assert_eq!(snapshot.tags.len(), 1);
    assert_eq!(snapshot.pages[0].blocks[0].tags, vec![tag_id.clone()]);

    core.execute(envelope("undo-batch", Command::Undo), "t4")
        .unwrap();
    let snapshot = core.snapshot().unwrap();
    assert!(snapshot.tags.is_empty());
    assert!(snapshot.pages[0].blocks[0].tags.is_empty());
}

#[test]
fn batch_resolves_generated_tree_ids_on_the_live_document() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let source = insert_root(&mut core, "source", &page(), 0, "source");
    let owner = OutlineOwner::Page { id: page() };

    let execution = core
        .execute(
            envelope(
                "insert-and-merge",
                Command::Batch {
                    commands: vec![
                        Command::InsertBlock {
                            owner: owner.clone(),
                            parent: None,
                            index: 0,
                            markdown: "target".into(),
                        },
                        Command::MergeBlockBackward {
                            owner,
                            block_id: source.clone(),
                            target: None,
                        },
                    ],
                },
            ),
            "t3",
        )
        .unwrap();

    let created = execution.result.created_block.unwrap();
    let outline = core.page_snapshot(&page()).unwrap();
    assert_eq!(outline.blocks.len(), 1);
    assert_eq!(outline.blocks[0].id, created);
    assert_eq!(outline.blocks[0].markdown, "targetsource");

    core.execute(envelope("undo-batch", Command::Undo), "t4")
        .unwrap();
    let outline = core.page_snapshot(&page()).unwrap();
    assert_eq!(outline.blocks.len(), 1);
    assert_eq!(outline.blocks[0].markdown, "source");
}

#[test]
fn rejected_batch_leaves_no_partial_entity() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let tag_id = TagId::new("project").unwrap();
    let before = core.frontier();

    let error = core
        .execute(
            envelope(
                "invalid-batch",
                Command::Batch {
                    commands: vec![
                        Command::EnsureTag {
                            tag_id: tag_id.clone(),
                            name: "Project".into(),
                        },
                        Command::SetProperty {
                            owner: PropertyOwner::Tag { tag_id },
                            key: key("builtin.created-at"),
                            value: PropertyValue::String("forged".into()),
                        },
                    ],
                },
            ),
            "t1",
        )
        .unwrap_err();

    assert!(matches!(error, CoreError::Property(_)));
    assert_eq!(core.frontier(), before);
    assert!(core.snapshot().unwrap().tags.is_empty());
}

#[test]
fn page_creation_and_reference_insertion_share_one_batch_boundary() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "home", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "See ");
    let target = PageId::new("new-page").unwrap();

    core.execute(
        envelope(
            "create-and-reference",
            Command::Batch {
                commands: vec![
                    Command::EnsurePage {
                        page_id: target.clone(),
                        title: "New page".into(),
                    },
                    Command::SpliceBlockContent {
                        owner: OutlineOwner::Page { id: page() },
                        block_id: block,
                        index: 4,
                        delete: 0,
                        insert: vec![InlineContent::PageReference {
                            page_id: target.clone(),
                        }],
                    },
                ],
            },
        ),
        "t1",
    )
    .unwrap();

    let referenced = core.page_snapshot(&page()).unwrap();
    assert_eq!(referenced.blocks[0].markdown, "See [[New page]]");
    assert_eq!(referenced.blocks[0].page_references[0].page_id, target);
    core.execute(envelope("undo-batch", Command::Undo), "t2")
        .unwrap();
    assert!(matches!(
        core.page_snapshot(&PageId::new("new-page").unwrap()),
        Err(CoreError::PageNotFound(_))
    ));
    assert_eq!(
        core.page_snapshot(&page()).unwrap().blocks[0].markdown,
        "See "
    );
}
