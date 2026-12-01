//! Local history, remote imports, and recovery boundaries.

use super::*;

#[test]
fn model_history_effect_tracks_cross_page_targets_and_delete_fallbacks() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let first_page = PageId::new("first").unwrap();
    let second_page = PageId::new("second").unwrap();
    ensure_regular_page(&mut core, "first-page", &first_page);
    ensure_regular_page(&mut core, "second-page", &second_page);
    let previous = insert_root(&mut core, "previous", &first_page, 0, "previous");
    let deleted = insert_root(&mut core, "deleted", &first_page, 1, "deleted");
    let second = insert_root(&mut core, "second-block", &second_page, 0, "second");

    core.execute(
        envelope(
            "edit-second",
            Command::EditMarkdown {
                owner: OutlineOwner::Page {
                    id: second_page.clone(),
                },
                block_id: second.clone(),
                markdown: "changed".into(),
            },
        ),
        "t3",
    )
    .unwrap();
    let undo = core
        .execute(envelope("undo-edit", Command::Undo), "t4")
        .unwrap();
    assert_eq!(
        undo.result.history_effect.unwrap().reveal,
        Some(EntityId::Block {
            owner: OutlineOwner::Page {
                id: second_page.clone()
            },
            id: second,
        })
    );

    core.execute(
        envelope(
            "delete-block",
            Command::DeleteBlocks {
                owner: OutlineOwner::Page {
                    id: first_page.clone(),
                },
                block_ids: vec![deleted.clone()],
            },
        ),
        "t5",
    )
    .unwrap();
    let undo = core
        .execute(envelope("undo-delete", Command::Undo), "t6")
        .unwrap();
    let restored = core.page_snapshot(&first_page).unwrap().blocks[1].clone();
    assert_eq!(restored.markdown, "deleted");
    assert_eq!(
        undo.result.history_effect.unwrap().reveal,
        Some(EntityId::Block {
            owner: OutlineOwner::Page {
                id: first_page.clone()
            },
            id: restored.id,
        })
    );
    let redo = core
        .execute(envelope("redo-delete", Command::Redo), "t7")
        .unwrap();
    assert_eq!(
        redo.result.history_effect.unwrap().reveal,
        Some(EntityId::Block {
            owner: OutlineOwner::Page {
                id: first_page.clone()
            },
            id: previous,
        })
    );

    insert_root(&mut core, "insert-for-redo", &first_page, 1, "created");
    core.execute(envelope("undo-insert", Command::Undo), "t8")
        .unwrap();
    let redo = core
        .execute(envelope("redo-insert", Command::Redo), "t9")
        .unwrap();
    let recreated = core.page_snapshot(&first_page).unwrap().blocks[1].clone();
    assert_eq!(recreated.markdown, "created");
    assert_eq!(
        redo.result.history_effect.unwrap().reveal,
        Some(EntityId::Block {
            owner: OutlineOwner::Page { id: first_page },
            id: recreated.id,
        })
    );
}

#[test]
fn model_local_undo_does_not_remove_imported_remote_change() {
    let mut left = GraphCore::new(graph(), 1, "t0").unwrap();
    left.execute(
        envelope(
            "p",
            Command::EnsurePage {
                page_id: page(),
                title: "Home".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    let base = left.export_snapshot().unwrap();
    let mut right = GraphCore::from_snapshot(graph(), 2, &base).unwrap();
    let remote_page = PageId::new("remote").unwrap();
    let remote = right
        .execute(
            envelope(
                "remote",
                Command::EnsurePage {
                    page_id: remote_page.clone(),
                    title: "Remote".into(),
                },
            ),
            "t2",
        )
        .unwrap()
        .update;
    left.execute(
        envelope(
            "local",
            Command::RenamePage {
                page_id: page(),
                title: "Local".into(),
            },
        ),
        "t3",
    )
    .unwrap();
    left.import_remote(&remote).unwrap();
    left.execute(envelope("undo", Command::Undo), "t4").unwrap();
    let snapshot = left.snapshot().unwrap();
    assert!(snapshot.pages.iter().any(|item| item.id == remote_page));
    let home = snapshot
        .pages
        .iter()
        .find(|item| item.id == page())
        .unwrap();
    assert_eq!(home.title, "Home");
}

#[test]
fn recovery_history_boundary_excludes_replayed_same_peer_tail() {
    let mut writer = GraphCore::new(graph(), 1, "t0").unwrap();
    let base = writer.export_gc_checkpoint().unwrap();
    let tail = writer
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
        .unwrap()
        .update;

    let mut recovered = GraphCore::from_snapshot(graph(), 1, &base).unwrap();
    recovered.import_remote(&tail).unwrap();
    recovered.reset_local_history();

    let old_session = recovered
        .execute(envelope("old-session-undo", Command::Undo), "t2")
        .unwrap();
    assert!(old_session.update.is_empty());
    assert_eq!(recovered.summary().unwrap().pages[0].title, "Home");

    recovered
        .execute(
            envelope(
                "new-session-rename",
                Command::RenamePage {
                    page_id: page(),
                    title: "Current".into(),
                },
            ),
            "t3",
        )
        .unwrap();
    let current_session = recovered
        .execute(envelope("new-session-undo", Command::Undo), "t4")
        .unwrap();
    assert!(!current_session.update.is_empty());
    assert_eq!(recovered.summary().unwrap().pages[0].title, "Home");
}

#[test]
fn history_metadata_mismatch_discards_unpaired_loro_history() {
    let mut recovered = GraphCore::new(graph(), 1, "t0").unwrap();
    recovered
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
    recovered.undo_history.clear();
    let frontier = recovered.doc.oplog_vv();
    assert!(matches!(
        recovered.execute(envelope("unpaired-undo", Command::Undo), "t2"),
        Err(CoreError::HistoryMetadataMismatch)
    ));
    assert_eq!(recovered.doc.oplog_vv(), frontier);

    recovered
        .execute(
            envelope(
                "new-session-rename",
                Command::RenamePage {
                    page_id: page(),
                    title: "Current".into(),
                },
            ),
            "t3",
        )
        .unwrap();
    assert!(
        !recovered
            .execute(envelope("new-session-undo", Command::Undo), "t4")
            .unwrap()
            .update
            .is_empty()
    );
    let exhausted = recovered
        .execute(envelope("exhausted-undo", Command::Undo), "t5")
        .unwrap();
    assert!(exhausted.update.is_empty());
    assert_eq!(recovered.summary().unwrap().pages[0].title, "Home");
}

#[test]
fn merged_updates_carry_exactly_their_operations() {
    let mut writer = GraphCore::new(graph(), 1, "t0").unwrap();
    let base = writer.export_snapshot().unwrap();
    let mut run =
        |id: &str, command: Command| writer.execute(envelope(id, command), id).unwrap().update;
    let first = run(
        "page",
        Command::EnsurePage {
            page_id: page(),
            title: "Home".into(),
        },
    );
    let second = run(
        "rename",
        Command::RenamePage {
            page_id: page(),
            title: "Renamed".into(),
        },
    );
    let third = run(
        "rename-again",
        Command::RenamePage {
            page_id: page(),
            title: "Unsent".into(),
        },
    );

    let merged = writer
        .merge_updates([first.as_slice(), second.as_slice()])
        .unwrap()
        .unwrap();
    let mut recipient = GraphCore::from_snapshot(graph(), 2, &base).unwrap();
    recipient.import_remote(&merged).unwrap();
    assert_eq!(recipient.summary().unwrap().pages[0].title, "Renamed");
    recipient.import_remote(&third).unwrap();
    assert_eq!(recipient.summary().unwrap().pages[0].title, "Unsent");

    let trimmed =
        GraphCore::from_snapshot(graph(), 1, &writer.export_gc_checkpoint().unwrap()).unwrap();
    assert_eq!(trimmed.merge_updates([first.as_slice()]).unwrap(), None);
}

#[test]
fn incomplete_remote_update_is_rejected_without_entering_pending_state() {
    let mut writer = GraphCore::new(graph(), 1, "t0").unwrap();
    let base = writer.export_snapshot().unwrap();
    let first = writer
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
        .unwrap()
        .update;
    let second = writer
        .execute(
            envelope(
                "rename",
                Command::RenamePage {
                    page_id: page(),
                    title: "Renamed".into(),
                },
            ),
            "t2",
        )
        .unwrap()
        .update;

    let mut recipient = GraphCore::from_snapshot(graph(), 2, &base).unwrap();
    assert!(matches!(
        recipient.import_remote(&second),
        Err(CoreError::MissingDependencies)
    ));
    assert!(recipient.summary().unwrap().pages.is_empty());

    recipient.import_remote(&first).unwrap();
    recipient.import_remote(&second).unwrap();
    assert_eq!(recipient.summary().unwrap().pages[0].title, "Renamed");
}

#[test]
fn history_operation_preserves_concurrent_name_conflicts_as_data() {
    let other_page = PageId::new("other").unwrap();
    let mut left = GraphCore::new(graph(), 1, "t0").unwrap();
    left.execute(
        envelope(
            "home",
            Command::EnsurePage {
                page_id: page(),
                title: "Alpha".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    left.execute(
        envelope(
            "other",
            Command::EnsurePage {
                page_id: other_page.clone(),
                title: "Beta".into(),
            },
        ),
        "t2",
    )
    .unwrap();
    let base = left.export_snapshot().unwrap();
    let mut right = GraphCore::from_snapshot(graph(), 2, &base).unwrap();

    let local_rename = left
        .execute(
            envelope(
                "local-rename",
                Command::RenamePage {
                    page_id: page(),
                    title: "Gamma".into(),
                },
            ),
            "t3",
        )
        .unwrap()
        .update;
    right.import_remote(&local_rename).unwrap();
    let remote_rename = right
        .execute(
            CommandEnvelope {
                graph_id: graph(),
                command_id: CommandId::new("remote-rename").unwrap(),
                command: Command::RenamePage {
                    page_id: other_page,
                    title: "Alpha".into(),
                },
            },
            "t4",
        )
        .unwrap()
        .update;
    left.import_remote(&remote_rename).unwrap();

    let undone = left
        .execute(envelope("conflicting-undo", Command::Undo), "t5")
        .unwrap();
    assert!(!undone.update.is_empty());
    let snapshot = left.summary().unwrap();
    assert_eq!(
        snapshot
            .pages
            .iter()
            .filter(|item| item.title == "Alpha")
            .count(),
        2
    );
    assert_eq!(
        snapshot.conflicts,
        vec![GraphConflict::DuplicateEntityName {
            canonical_name: "alpha".into(),
            entity_ids: vec![page(), PageId::new("other").unwrap()],
        }]
    );

    left.execute(envelope("resolve-conflict-redo", Command::Redo), "t6")
        .unwrap();
    let resolved = left.summary().unwrap();
    assert!(resolved.conflicts.is_empty());
    assert!(resolved.pages.iter().any(|item| item.title == "Gamma"));
}
