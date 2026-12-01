//! Block structure edits: insert, split, merge, move, indent, delete.

use super::*;

#[test]
fn page_local_outlines_isolate_root_indices() {
    let first_page = page();
    let second_page = PageId::new("second").unwrap();

    let mut insert_core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut insert_core, "insert-page-1", &first_page);
    ensure_regular_page(&mut insert_core, "insert-page-2", &second_page);
    insert_root(&mut insert_core, "second-1", &second_page, 0, "second 1");
    insert_root(&mut insert_core, "first-1", &first_page, 0, "first 1");
    insert_root(&mut insert_core, "first-2", &first_page, 1, "first 2");
    insert_root(&mut insert_core, "second-2", &second_page, 1, "second 2");

    let snapshot = insert_core.snapshot().unwrap();
    let second = snapshot
        .pages
        .iter()
        .find(|candidate| candidate.id == second_page)
        .unwrap();
    assert_eq!(
        second
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["second 1", "second 2"]
    );

    let mut move_core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut move_core, "move-page-1", &first_page);
    ensure_regular_page(&mut move_core, "move-page-2", &second_page);
    let moving = insert_root(&mut move_core, "move-second-1", &second_page, 0, "second 1");
    let second = insert_root(&mut move_core, "move-second-2", &second_page, 1, "second 2");
    insert_root(&mut move_core, "move-first-1", &first_page, 0, "first 1");
    insert_root(&mut move_core, "move-first-2", &first_page, 1, "first 2");
    move_core
        .execute(
            envelope(
                "move-second-1-after-second-2",
                Command::MoveBlocks {
                    block_ids: vec![moving],
                    owner: OutlineOwner::Page {
                        id: second_page.clone(),
                    },
                    parent: None,
                    after: Some(second),
                },
            ),
            "t3",
        )
        .unwrap();

    let snapshot = move_core.snapshot().unwrap();
    let second = snapshot
        .pages
        .iter()
        .find(|candidate| candidate.id == second_page)
        .unwrap();
    assert_eq!(
        second
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["second 2", "second 1"]
    );
}

#[test]
fn leading_split_preserves_block_identity_metadata_and_subtree_in_one_undo() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let target = insert_root(&mut core, "target", &page(), 0, "asdf");
    core.execute(
        envelope(
            "property",
            Command::SetProperty {
                owner: PropertyOwner::Block {
                    owner: OutlineOwner::Page { id: page() },
                    id: target.clone(),
                },
                key: key("builtin.task-status"),
                value: PropertyValue::String("doing".into()),
            },
        ),
        "t3",
    )
    .unwrap();
    let project = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "ensure-tag",
            Command::EnsureTag {
                tag_id: project.clone(),
                name: "Project".into(),
            },
        ),
        "t4",
    )
    .unwrap();
    core.execute(
        envelope(
            "add-tag",
            Command::AddTag {
                entity: EntityId::Block {
                    owner: OutlineOwner::Page { id: page() },
                    id: target.clone(),
                },
                tag_id: project.clone(),
            },
        ),
        "t5",
    )
    .unwrap();
    core.execute(
        envelope(
            "child",
            Command::InsertBlock {
                owner: OutlineOwner::Page { id: page() },
                parent: Some(target.clone()),
                index: 0,
                markdown: "child".into(),
            },
        ),
        "t6",
    )
    .unwrap();

    core.execute(
        envelope(
            "split-leading",
            Command::SplitBlock {
                owner: OutlineOwner::Page { id: page() },
                block_id: target.clone(),
                index: 0,
                placement: SplitPlacement::Before,
            },
        ),
        "t7",
    )
    .unwrap();
    let split = core.page_snapshot(&page()).unwrap();
    assert_eq!(split.blocks.len(), 2);
    assert_eq!(split.blocks[0].markdown, "");
    assert_eq!(split.blocks[1].id, target);
    assert_eq!(split.blocks[1].markdown, "asdf");
    assert_eq!(split.blocks[1].children[0].markdown, "child");
    assert_eq!(split.blocks[1].tags, [project]);
    assert!(split.blocks[1].properties.iter().any(|entry| {
        entry.key.as_str() == "builtin.task-status"
            && entry.values == [PropertyValue::String("doing".into())]
    }));

    core.execute(envelope("undo-split", Command::Undo), "t8")
        .unwrap();
    let restored = core.page_snapshot(&page()).unwrap();
    assert_eq!(restored.blocks.len(), 1);
    assert_eq!(restored.blocks[0].id, target);
    assert_eq!(restored.blocks[0].markdown, "asdf");
    assert_eq!(restored.blocks[0].children[0].markdown, "child");

    core.execute(envelope("redo-split", Command::Redo), "t9")
        .unwrap();
    let redone = core.page_snapshot(&page()).unwrap();
    assert_eq!(redone.blocks.len(), 2);
    assert_eq!(redone.blocks[1].id, target);
}

#[test]
fn middle_split_uses_unicode_points_and_undoes_as_one_command() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let target = insert_root(&mut core, "target", &page(), 0, "한글tail");

    core.execute(
        envelope(
            "split-middle",
            Command::SplitBlock {
                owner: OutlineOwner::Page { id: page() },
                block_id: target.clone(),
                index: 2,
                placement: SplitPlacement::After,
            },
        ),
        "t3",
    )
    .unwrap();
    let split = core.page_snapshot(&page()).unwrap();
    assert_eq!(
        split
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["한글", "tail"]
    );

    core.execute(envelope("undo-split", Command::Undo), "t4")
        .unwrap();
    let restored = core.page_snapshot(&page()).unwrap();
    assert_eq!(restored.blocks.len(), 1);
    assert_eq!(restored.blocks[0].id, target);
    assert_eq!(restored.blocks[0].markdown, "한글tail");
}

#[test]
fn backward_merge_preserves_rich_text_moves_children_and_undoes_once() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "home", &page());
    let referenced_page = PageId::new("roadmap").unwrap();
    ensure_regular_page(&mut core, "roadmap", &referenced_page);
    let target = insert_root(&mut core, "target", &page(), 0, "head ");
    let source = insert_root(&mut core, "source", &page(), 1, "tail");
    core.execute(
        envelope(
            "reference",
            Command::SpliceBlockContent {
                owner: OutlineOwner::Page { id: page() },
                block_id: source.clone(),
                index: 4,
                delete: 0,
                insert: vec![InlineContent::PageReference {
                    page_id: referenced_page.clone(),
                }],
            },
        ),
        "t3",
    )
    .unwrap();
    core.execute(
        envelope(
            "target-child",
            Command::InsertBlock {
                owner: OutlineOwner::Page { id: page() },
                parent: Some(target.clone()),
                index: 0,
                markdown: "before".into(),
            },
        ),
        "t4",
    )
    .unwrap();
    core.execute(
        envelope(
            "source-child-one",
            Command::InsertBlock {
                owner: OutlineOwner::Page { id: page() },
                parent: Some(source.clone()),
                index: 0,
                markdown: "after one".into(),
            },
        ),
        "t5",
    )
    .unwrap();
    core.execute(
        envelope(
            "source-child-two",
            Command::InsertBlock {
                owner: OutlineOwner::Page { id: page() },
                parent: Some(source.clone()),
                index: 1,
                markdown: "after two".into(),
            },
        ),
        "t5",
    )
    .unwrap();

    core.execute(
        envelope(
            "merge",
            Command::MergeBlockBackward {
                owner: OutlineOwner::Page { id: page() },
                block_id: source.clone(),
                target: None,
            },
        ),
        "t6",
    )
    .unwrap();
    let merged = core.page_snapshot(&page()).unwrap();
    assert_eq!(merged.blocks.len(), 1);
    assert_eq!(merged.blocks[0].id, target);
    assert_eq!(merged.blocks[0].markdown, "head tail[[roadmap]]");
    assert_eq!(
        merged.blocks[0].page_references,
        [PageReferenceSpan {
            start: 9,
            end: 20,
            index: 9,
            page_id: referenced_page,
        }]
    );
    assert_eq!(
        merged.blocks[0]
            .children
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        ["before", "after one", "after two"]
    );

    core.execute(envelope("undo-merge", Command::Undo), "t7")
        .unwrap();
    let restored = core.page_snapshot(&page()).unwrap();
    assert_eq!(
        restored
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        ["head ", "tail[[roadmap]]"]
    );
    assert_eq!(restored.blocks[0].children[0].markdown, "before");
    assert_eq!(
        restored.blocks[1]
            .children
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        ["after one", "after two"]
    );

    core.execute(envelope("redo-merge", Command::Redo), "t8")
        .unwrap();
    assert_eq!(core.page_snapshot(&page()).unwrap().blocks.len(), 1);
}

#[test]
fn backward_merge_rejects_the_first_sibling() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let first = insert_root(&mut core, "first", &page(), 0, "first");

    let error = core
        .execute(
            envelope(
                "merge-first",
                Command::MergeBlockBackward {
                    owner: OutlineOwner::Page { id: page() },
                    block_id: first,
                    target: None,
                },
            ),
            "t3",
        )
        .unwrap_err();
    assert!(matches!(error, CoreError::InvalidHierarchy(_)));
    assert_eq!(core.page_snapshot(&page()).unwrap().blocks.len(), 1);
}

#[test]
fn plural_delete_is_one_undo_group_and_normalizes_descendants() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let subtree = insert_root(&mut core, "subtree", &page(), 0, "subtree");
    let child = core
        .execute(
            envelope(
                "child",
                Command::InsertBlock {
                    owner: OutlineOwner::Page { id: page() },
                    parent: Some(subtree.clone()),
                    index: 0,
                    markdown: "child".into(),
                },
            ),
            "t3",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();
    let sibling = insert_root(&mut core, "sibling", &page(), 1, "sibling");

    core.execute(
        envelope(
            "delete-many",
            Command::DeleteBlocks {
                owner: OutlineOwner::Page { id: page() },
                block_ids: vec![child, sibling, subtree],
            },
        ),
        "t4",
    )
    .unwrap();
    assert!(core.page_snapshot(&page()).unwrap().blocks.is_empty());

    core.execute(envelope("undo-many", Command::Undo), "t5")
        .unwrap();
    let restored = core.page_snapshot(&page()).unwrap();
    assert_eq!(
        restored
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["subtree", "sibling"]
    );
    assert_eq!(restored.blocks[0].children[0].markdown, "child");

    core.execute(envelope("redo-many", Command::Redo), "t6")
        .unwrap();
    assert!(core.page_snapshot(&page()).unwrap().blocks.is_empty());
}

#[test]
fn outline_insert_preserves_depth_replaces_an_empty_target_and_undoes_once() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let empty = insert_root(&mut core, "empty", &page(), 0, "");

    core.execute(
        envelope(
            "paste-outline",
            Command::InsertOutline {
                owner: OutlineOwner::Page { id: page() },
                parent: None,
                index: 0,
                replace: Some(empty),
                items: vec![
                    domain::OutlineItem {
                        depth: 0,
                        markdown: "one".into(),
                    },
                    domain::OutlineItem {
                        depth: 1,
                        markdown: "two".into(),
                    },
                    domain::OutlineItem {
                        depth: 1,
                        markdown: "three".into(),
                    },
                    domain::OutlineItem {
                        depth: 0,
                        markdown: "four".into(),
                    },
                ],
            },
        ),
        "t3",
    )
    .unwrap();

    let pasted = core.page_snapshot(&page()).unwrap();
    assert_eq!(
        pasted
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["one", "four"]
    );
    assert_eq!(
        pasted.blocks[0]
            .children
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["two", "three"]
    );

    core.execute(envelope("undo-paste", Command::Undo), "t4")
        .unwrap();
    let restored = core.page_snapshot(&page()).unwrap();
    assert_eq!(restored.blocks.len(), 1);
    assert_eq!(restored.blocks[0].markdown, "");
    assert!(restored.blocks[0].children.is_empty());
}

#[test]
fn plural_move_keeps_middle_run_contiguous_and_undoes_once() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let first = insert_root(&mut core, "first", &page(), 0, "first");
    let second = insert_root(&mut core, "second", &page(), 1, "second");
    let third = insert_root(&mut core, "third", &page(), 2, "third");
    insert_root(&mut core, "fourth", &page(), 3, "fourth");
    insert_root(&mut core, "fifth", &page(), 4, "fifth");
    let sixth = insert_root(&mut core, "sixth", &page(), 5, "sixth");
    insert_root(&mut core, "seventh", &page(), 6, "seventh");
    insert_root(&mut core, "eighth", &page(), 7, "eighth");
    insert_root(&mut core, "ninth", &page(), 8, "ninth");

    core.execute(
        envelope(
            "move-many",
            Command::MoveBlocks {
                owner: OutlineOwner::Page { id: page() },
                block_ids: vec![first, second, third],
                parent: None,
                after: Some(sixth),
            },
        ),
        "t3",
    )
    .unwrap();
    assert_eq!(
        core.page_snapshot(&page())
            .unwrap()
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec![
            "fourth", "fifth", "sixth", "first", "second", "third", "seventh", "eighth", "ninth"
        ]
    );

    core.execute(envelope("undo-move-many", Command::Undo), "t4")
        .unwrap();
    assert_eq!(
        core.page_snapshot(&page())
            .unwrap()
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec![
            "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth"
        ]
    );
}

#[test]
fn plural_indent_and_outdent_are_preflighted_undo_groups() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let parent = insert_root(&mut core, "parent", &page(), 0, "parent");
    let first = insert_root(&mut core, "first", &page(), 1, "first");
    let second = insert_root(&mut core, "second", &page(), 2, "second");

    let before_rejection = core.page_snapshot(&page()).unwrap();
    let rejected = core.execute(
        envelope(
            "invalid-indent-many",
            Command::IndentBlocks {
                owner: OutlineOwner::Page { id: page() },
                block_ids: vec![parent.clone(), first.clone()],
            },
        ),
        "t3",
    );
    assert!(matches!(rejected, Err(CoreError::FirstSiblingIndent)));
    assert_eq!(core.page_snapshot(&page()).unwrap(), before_rejection);

    let rejected = core.execute(
        envelope(
            "invalid-outdent-root",
            Command::OutdentBlocks {
                owner: OutlineOwner::Page { id: page() },
                block_ids: vec![first.clone()],
            },
        ),
        "t3",
    );
    assert!(matches!(rejected, Err(CoreError::RootBlockOutdent)));
    assert_eq!(core.page_snapshot(&page()).unwrap(), before_rejection);

    core.execute(
        envelope(
            "indent-many",
            Command::IndentBlocks {
                owner: OutlineOwner::Page { id: page() },
                block_ids: vec![first.clone(), second.clone()],
            },
        ),
        "t3",
    )
    .unwrap();
    let nested = core.page_snapshot(&page()).unwrap();
    assert_eq!(nested.blocks.len(), 1);
    assert_eq!(nested.blocks[0].id, parent);
    assert_eq!(
        nested.blocks[0]
            .children
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["first", "second"]
    );

    core.execute(envelope("undo-indent-many", Command::Undo), "t4")
        .unwrap();
    assert_eq!(core.page_snapshot(&page()).unwrap().blocks.len(), 3);
    core.execute(envelope("redo-indent-many", Command::Redo), "t5")
        .unwrap();

    core.execute(
        envelope(
            "outdent-many",
            Command::OutdentBlocks {
                owner: OutlineOwner::Page { id: page() },
                block_ids: vec![first, second],
            },
        ),
        "t6",
    )
    .unwrap();
    assert_eq!(
        core.page_snapshot(&page())
            .unwrap()
            .blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>(),
        vec!["parent", "first", "second"]
    );
    core.execute(envelope("undo-outdent-many", Command::Undo), "t7")
        .unwrap();
    assert_eq!(
        core.page_snapshot(&page()).unwrap().blocks[0]
            .children
            .len(),
        2
    );
}

#[test]
fn outdent_carries_following_siblings_as_children() {
    fn shape(blocks: &[BlockSnapshot]) -> String {
        blocks
            .iter()
            .map(|block| {
                if block.children.is_empty() {
                    block.markdown.clone()
                } else {
                    format!("{}({})", block.markdown, shape(&block.children))
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    }
    let owner = OutlineOwner::Page { id: page() };
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let ids = ["a", "b", "x", "c", "d"]
        .into_iter()
        .enumerate()
        .map(|(index, text)| insert_root(&mut core, text, &page(), index, text))
        .collect::<Vec<_>>();
    let [_, b, x, c, d] = ids.as_slice() else {
        unreachable!()
    };
    for (id, block_ids) in [
        (
            "indent-run",
            vec![b.clone(), x.clone(), c.clone(), d.clone()],
        ),
        ("indent-x", vec![x.clone()]),
    ] {
        core.execute(
            envelope(
                id,
                Command::IndentBlocks {
                    owner: owner.clone(),
                    block_ids,
                },
            ),
            "t2",
        )
        .unwrap();
    }
    let nested = core.page_snapshot(&page()).unwrap();
    assert_eq!(shape(&nested.blocks), "a(b(x),c,d)");

    // The siblings after the outdented block follow its own children.
    core.execute(
        envelope(
            "outdent-b",
            Command::OutdentBlocks {
                owner: owner.clone(),
                block_ids: vec![b.clone()],
            },
        ),
        "t3",
    )
    .unwrap();
    assert_eq!(
        shape(&core.page_snapshot(&page()).unwrap().blocks),
        "a,b(x,c,d)"
    );
    core.execute(envelope("undo-outdent-b", Command::Undo), "t4")
        .unwrap();
    assert_eq!(core.page_snapshot(&page()).unwrap(), nested);

    // A selected block is outdented itself, never adopted by an earlier one.
    core.execute(
        envelope(
            "outdent-b-d",
            Command::OutdentBlocks {
                owner,
                block_ids: vec![b.clone(), d.clone()],
            },
        ),
        "t5",
    )
    .unwrap();
    assert_eq!(
        shape(&core.page_snapshot(&page()).unwrap().blocks),
        "a,b(x,c),d"
    );
}

#[test]
fn merge_backward_joins_the_line_above_on_the_last_child_chain() {
    fn shape(blocks: &[BlockSnapshot]) -> String {
        blocks
            .iter()
            .map(|block| {
                if block.children.is_empty() {
                    block.markdown.clone()
                } else {
                    format!("{}({})", block.markdown, shape(&block.children))
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    }
    let owner = OutlineOwner::Page { id: page() };
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let ids = ["a", "b", "c", "e", "f"]
        .into_iter()
        .enumerate()
        .map(|(index, text)| insert_root(&mut core, text, &page(), index, text))
        .collect::<Vec<_>>();
    let [_, b, c, e, f] = ids.as_slice() else {
        unreachable!()
    };
    for (id, block_ids) in [
        ("indent-children", vec![b.clone(), c.clone()]),
        ("indent-f", vec![f.clone()]),
    ] {
        core.execute(
            envelope(
                id,
                Command::IndentBlocks {
                    owner: owner.clone(),
                    block_ids,
                },
            ),
            "t2",
        )
        .unwrap();
    }
    let before = core.page_snapshot(&page()).unwrap();
    assert_eq!(shape(&before.blocks), "a(b,c),e(f)");

    // Only the previous sibling or its last-child chain is the line above.
    let rejected = core.execute(
        envelope(
            "merge-into-b",
            Command::MergeBlockBackward {
                owner: owner.clone(),
                block_id: e.clone(),
                target: Some(b.clone()),
            },
        ),
        "t3",
    );
    assert!(matches!(rejected, Err(CoreError::InvalidHierarchy(_))));
    assert_eq!(core.page_snapshot(&page()).unwrap(), before);

    core.execute(
        envelope(
            "merge-into-c",
            Command::MergeBlockBackward {
                owner,
                block_id: e.clone(),
                target: Some(c.clone()),
            },
        ),
        "t4",
    )
    .unwrap();
    assert_eq!(
        shape(&core.page_snapshot(&page()).unwrap().blocks),
        "a(b,ce(f))"
    );
    // Undo restores the source as a new tree node with the same content.
    core.execute(envelope("undo-merge", Command::Undo), "t5")
        .unwrap();
    assert_eq!(
        shape(&core.page_snapshot(&page()).unwrap().blocks),
        "a(b,c),e(f)"
    );
}
