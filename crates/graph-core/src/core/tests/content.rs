//! Block text, inline page references, and content mappings.

use super::*;

#[test]
fn page_reference_identity_survives_rename_and_rich_text_split() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "home", &page());
    let target_page = PageId::new("roadmap").unwrap();
    ensure_regular_page(&mut core, "roadmap", &target_page);
    let block = insert_root(&mut core, "block", &page(), 0, "See ");

    core.execute(
        envelope(
            "reference",
            Command::SpliceBlockContent {
                owner: OutlineOwner::Page { id: page() },
                block_id: block.clone(),
                index: 4,
                delete: 0,
                insert: vec![
                    InlineContent::PageReference {
                        page_id: target_page.clone(),
                    },
                    InlineContent::Markdown { value: "!".into() },
                ],
            },
        ),
        "t3",
    )
    .unwrap();
    let referenced = core.page_snapshot(&page()).unwrap();
    assert_eq!(referenced.blocks[0].markdown, "See [[roadmap]]!");
    assert_eq!(
        referenced.blocks[0].page_references,
        [PageReferenceSpan {
            start: 4,
            end: 15,
            index: 4,
            page_id: target_page.clone(),
        }]
    );

    let renamed = core
        .execute(
            envelope(
                "rename-target",
                Command::RenamePage {
                    page_id: target_page.clone(),
                    title: "Plan".into(),
                },
            ),
            "t4",
        )
        .unwrap();
    assert!(renamed.changes.is_rebuild());
    let projected = core.page_snapshot(&page()).unwrap();
    assert_eq!(projected.blocks[0].markdown, "See [[Plan]]!");
    assert_eq!(projected.blocks[0].page_references[0].page_id, target_page);
    assert_eq!(projected.blocks[0].page_references[0].end, 12);

    core.execute(
        envelope(
            "split-after-reference",
            Command::SplitBlock {
                owner: OutlineOwner::Page { id: page() },
                block_id: block.clone(),
                index: 5,
                placement: SplitPlacement::After,
            },
        ),
        "t5",
    )
    .unwrap();
    let split = core.page_snapshot(&page()).unwrap();
    assert_eq!(split.blocks[0].markdown, "See [[Plan]]");
    assert_eq!(split.blocks[0].page_references.len(), 1);
    assert_eq!(split.blocks[1].markdown, "!");
    assert!(split.blocks[1].page_references.is_empty());
}

#[test]
fn journal_reference_uses_its_semantic_date_as_the_shared_title() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "home", &page());
    let journal = core
        .execute(
            envelope(
                "journal",
                Command::EnsureJournal {
                    date: LocalDate::new("2026-08-27").unwrap(),
                },
            ),
            "t1",
        )
        .unwrap()
        .result
        .created_page
        .unwrap();
    let block = insert_root(&mut core, "block", &page(), 0, "On ");
    core.execute(
        envelope(
            "journal-reference",
            Command::SpliceBlockContent {
                owner: OutlineOwner::Page { id: page() },
                block_id: block,
                index: 3,
                delete: 0,
                insert: vec![InlineContent::PageReference {
                    page_id: journal.clone(),
                }],
            },
        ),
        "t2",
    )
    .unwrap();

    assert_eq!(
        core.page_snapshot(&page()).unwrap().blocks[0].markdown,
        "On [[2026-08-27]]"
    );
    let snapshot = core.snapshot().unwrap();
    assert_eq!(
        snapshot
            .page_directory
            .iter()
            .find(|entry| entry.id == journal)
            .unwrap()
            .title,
        "2026-08-27"
    );
}

#[test]
fn same_block_splices_preserve_disjoint_scalar_mappings_locally_remotely_and_on_undo() {
    fn map_position(mut position: usize, changes: &[ContentRangeChange]) -> usize {
        for change in changes {
            if position > change.index + change.delete {
                position = position + change.insert - change.delete;
            } else if position >= change.index {
                position = change.index + change.insert;
            }
        }
        position
    }
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "🙂ab--CD");
    let baseline = core.page_snapshot(&page()).unwrap();
    let mut remote =
        GraphCore::from_snapshot(graph(), 2, &core.export_snapshot().unwrap()).unwrap();
    let execution = core
        .execute(
            envelope(
                "two-splices",
                Command::SpliceBlockContents {
                    owner: OutlineOwner::Page { id: page() },
                    splices: vec![
                        BlockContentSplice {
                            block_id: block.clone(),
                            index: 1,
                            delete: 2,
                            insert: vec![InlineContent::Markdown { value: "X".into() }],
                        },
                        BlockContentSplice {
                            block_id: block.clone(),
                            index: 4,
                            delete: 2,
                            insert: vec![InlineContent::Markdown {
                                value: "YZ🙂".into(),
                            }],
                        },
                    ],
                },
            ),
            "t3",
        )
        .unwrap();
    let GraphChanges::Content { blocks } = core.publication(&execution) else {
        panic!("content publication expected")
    };
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].block_id, block);
    assert_eq!(blocks[0].markdown, "🙂X--YZ🙂");
    assert_eq!(
        blocks[0].content,
        vec![InlineContent::Markdown {
            value: "🙂X--YZ🙂".into()
        }]
    );
    // The caret between the unchanged dashes must survive. A flattened
    // replacement of the surrounding text would instead move it to the end.
    assert_eq!(map_position(4, &blocks[0].mapping), 3);
    assert_eq!(map_position(7, &blocks[0].mapping), 7);
    let (_, remote_publication) = remote
        .import_remote_with_publication(&execution.update)
        .unwrap();
    let GraphChanges::Refresh {
        blocks: remote_blocks,
        ..
    } = remote_publication
    else {
        panic!("remote publication expected")
    };
    assert_eq!(remote_blocks.len(), 1);
    assert_eq!(remote_blocks[0].content, blocks[0].content);
    assert_eq!(map_position(4, &remote_blocks[0].mapping), 3);
    assert_eq!(
        remote.page_snapshot(&page()).unwrap(),
        core.page_snapshot(&page()).unwrap()
    );

    let undo = core
        .execute(envelope("undo-two-splices", Command::Undo), "t4")
        .unwrap();
    let GraphChanges::Refresh {
        blocks: undo_blocks,
        ..
    } = core.publication(&undo)
    else {
        panic!("undo publication expected")
    };
    assert_eq!(undo_blocks.len(), 1);
    assert_eq!(map_position(3, &undo_blocks[0].mapping), 4);
    assert_eq!(undo_blocks[0].markdown, "🙂ab--CD");
    assert_eq!(core.page_snapshot(&page()).unwrap(), baseline);
    let (_, remote_undo) = remote.import_remote_with_publication(&undo.update).unwrap();
    let GraphChanges::Refresh {
        blocks: undo_blocks,
        ..
    } = remote_undo
    else {
        panic!("remote undo publication expected")
    };
    assert_eq!(map_position(3, &undo_blocks[0].mapping), 4);
    assert_eq!(remote.page_snapshot(&page()).unwrap(), baseline);
}

#[test]
fn invalid_later_same_block_splice_rejects_the_complete_transition() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "abcdef");
    let baseline = core.page_snapshot(&page()).unwrap();
    let frontier = core.frontier();
    let rejected = core.execute(
        envelope(
            "invalid-later-splice",
            Command::SpliceBlockContents {
                owner: OutlineOwner::Page { id: page() },
                splices: vec![
                    BlockContentSplice {
                        block_id: block.clone(),
                        index: 0,
                        delete: 4,
                        insert: vec![InlineContent::Markdown { value: "X".into() }],
                    },
                    // This was a valid range in the original string, but not in
                    // the three-scalar content produced by the first splice.
                    BlockContentSplice {
                        block_id: block,
                        index: 4,
                        delete: 1,
                        insert: vec![InlineContent::Markdown { value: "!".into() }],
                    },
                ],
            },
        ),
        "t3",
    );
    assert!(rejected.is_err());
    assert_eq!(core.frontier(), frontier);
    assert_eq!(core.page_snapshot(&page()).unwrap(), baseline);
}

#[test]
fn plural_markdown_splice_preserves_blocks_and_undoes_once() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let first = insert_root(&mut core, "first", &page(), 0, "one tail");
    let second = insert_root(&mut core, "second", &page(), 1, "next words");

    core.execute(
        envelope(
            "splice-many",
            Command::SpliceMarkdowns {
                owner: OutlineOwner::Page { id: page() },
                splices: vec![
                    MarkdownSplice {
                        block_id: first.clone(),
                        index: 4,
                        delete: 4,
                        insert: String::new(),
                    },
                    MarkdownSplice {
                        block_id: second.clone(),
                        index: 0,
                        delete: 5,
                        insert: String::new(),
                    },
                ],
            },
        ),
        "t3",
    )
    .unwrap();
    let changed = core.page_snapshot(&page()).unwrap();
    assert_eq!(changed.blocks.len(), 2);
    assert_eq!(changed.blocks[0].id, first);
    assert_eq!(changed.blocks[0].markdown, "one ");
    assert_eq!(changed.blocks[1].id, second);
    assert_eq!(changed.blocks[1].markdown, "words");

    core.execute(envelope("undo-splice-many", Command::Undo), "t4")
        .unwrap();
    let restored = core.page_snapshot(&page()).unwrap();
    assert_eq!(restored.blocks.len(), 2);
    assert_eq!(restored.blocks[0].markdown, "one tail");
    assert_eq!(restored.blocks[1].markdown, "next words");
}

#[test]
fn plural_inline_splice_preserves_unicode_references_and_undoes_once() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "home", &page());
    let referenced_page = PageId::new("roadmap").unwrap();
    ensure_regular_page(&mut core, "roadmap", &referenced_page);
    let first = insert_root(&mut core, "first", &page(), 0, "한글 tail");
    let second = insert_root(&mut core, "second", &page(), 1, "next");

    core.execute(
        envelope(
            "splice-inline-many",
            Command::SpliceBlockContents {
                owner: OutlineOwner::Page { id: page() },
                splices: vec![
                    BlockContentSplice {
                        block_id: first.clone(),
                        index: 3,
                        delete: 4,
                        insert: vec![InlineContent::PageReference {
                            page_id: referenced_page.clone(),
                        }],
                    },
                    BlockContentSplice {
                        block_id: second.clone(),
                        index: 0,
                        delete: 4,
                        insert: vec![InlineContent::Markdown {
                            value: "done".into(),
                        }],
                    },
                ],
            },
        ),
        "t3",
    )
    .unwrap();

    let changed = core.page_snapshot(&page()).unwrap();
    assert_eq!(changed.blocks[0].markdown, "한글 [[roadmap]]");
    assert_eq!(changed.blocks[0].page_references.len(), 1);
    assert_eq!(changed.blocks[0].page_references[0].index, 3);
    assert_eq!(
        changed.blocks[0].page_references[0].page_id,
        referenced_page
    );
    assert_eq!(changed.blocks[1].markdown, "done");

    core.execute(envelope("undo-inline-many", Command::Undo), "t4")
        .unwrap();
    let restored = core.page_snapshot(&page()).unwrap();
    assert_eq!(restored.blocks[0].id, first);
    assert_eq!(restored.blocks[0].markdown, "한글 tail");
    assert!(restored.blocks[0].page_references.is_empty());
    assert_eq!(restored.blocks[1].id, second);
    assert_eq!(restored.blocks[1].markdown, "next");
}
