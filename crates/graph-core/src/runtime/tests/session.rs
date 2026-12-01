//! The applied-but-unstored write, the event ring and the disposable index.

use super::memory::{MemoryStorage, storage_error};
use super::*;
use crate::runtime::Effect;
use domain::{CorePortErrorCode, GraphChanges, GraphEventKind, OutlineOwner, SemanticEvent};
use query::{QueryRequest, QueryResult};

#[test]
fn semantic_events_keep_the_contracts_pascal_case_spelling() {
    for event in domain::SEMANTIC_EVENTS {
        assert_eq!(
            serde_json::to_string(event).unwrap(),
            format!("\"{}\"", event.as_str())
        );
    }
}

#[test]
fn events_follow_each_append_and_the_ring_is_bounded() {
    let graph = graph("runtime-events");
    let mut storage = MemoryStorage::new();
    let (mut runtime, _) = open_with(&mut storage, &graph, 1, 2).unwrap();
    for number in 0..3 {
        let status = execute(&mut runtime, &mut storage, ensure_page(&graph, number));
        assert!(matches!(
            status,
            SaveStatusDto::SavedLocally { local_sequence, .. } if local_sequence == number as u64 + 1
        ));
    }
    let overflow = runtime.subscribe(0);
    assert!(overflow.resync_required);
    assert_eq!(overflow.next_cursor, 6);
    let retained = runtime.subscribe(4);
    assert!(!retained.resync_required);
    assert!(matches!(
        retained.events[0].kind,
        GraphEventKind::Semantic {
            name: SemanticEvent::PageEnsured,
            ..
        }
    ));
    assert!(matches!(
        retained.events[1].kind,
        GraphEventKind::SavedLocally {
            local_sequence: 3,
            ..
        }
    ));
}

#[test]
fn a_command_that_changes_nothing_finishes_without_storage() {
    let graph = graph("runtime-unchanged");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    runtime.execute(ensure_page(&graph, 0), NOW).unwrap();
    assert_eq!(runtime.next_effect(), None);
    assert!(matches!(
        runtime.finish().unwrap(),
        Completion::Saved(SaveStatusDto::Unchanged)
    ));
}

#[test]
fn an_unstored_update_stays_pending_until_a_retry_stores_its_exact_bytes() {
    let graph = graph("runtime-pending");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    storage.fail_next(
        "append",
        storage_error(CorePortErrorCode::StorageFull, true),
    );

    let executed = runtime.execute(ensure_page(&graph, 1), NOW).unwrap();
    let Some(Effect::Append { update, .. }) = runtime.next_effect() else {
        panic!("a changed document asks for its update to be appended");
    };
    runtime.resume(super::super::perform(
        &mut storage,
        Effect::Append {
            update: update.clone(),
            created_at: NOW.to_owned(),
            outbox_base: None,
        },
    ));
    let Completion::Saved(SaveStatusDto::Unsaved { error }) = runtime.finish().unwrap() else {
        panic!("a failed append reports the command as applied but unsaved");
    };
    assert_eq!(error.code, CorePortErrorCode::StorageFull);
    assert!(error.retryable);
    let page = PageId::new("page-1").unwrap();
    assert_eq!(executed.result.created_page, Some(page.clone()));
    assert_eq!(
        executed.changes,
        GraphChanges::Refresh {
            outlines: Some(vec![OutlineOwner::Page { id: page.clone() }]),
            blocks: vec![],
            summary: true,
        }
    );
    assert_eq!(runtime.read_summary().unwrap().pages[0].id, page);
    assert!(runtime.is_dirty_unsaved());
    assert!(runtime.subscribe(0).events.is_empty());
    assert!(matches!(
        runtime.execute(ensure_page(&graph, 2), NOW),
        Err(RuntimeError::Dirty(_))
    ));
    assert!(matches!(
        runtime.query(page_exists("Page 1")),
        Err(RuntimeError::Dirty(_))
    ));
    assert!(matches!(runtime.close(NOW), Err(RuntimeError::Dirty(_))));

    storage.fail_next(
        "append",
        storage_error(CorePortErrorCode::StorageBusy, true),
    );
    runtime.retry_pending().unwrap();
    let Err(RuntimeError::Unsaved(error)) = finish(&mut runtime, &mut storage) else {
        panic!("a failed retry keeps the update pending");
    };
    assert_eq!(error.code, CorePortErrorCode::DirtyUnsaved);
    assert!(storage.store.borrow().updates.is_empty());

    runtime.retry_pending().unwrap();
    assert!(matches!(
        finish(&mut runtime, &mut storage).unwrap(),
        Completion::Saved(SaveStatusDto::SavedLocally {
            local_sequence: 1,
            ..
        })
    ));
    assert_eq!(storage.store.borrow().updates[0].bytes, update);
    assert!(!runtime.is_dirty_unsaved());
    let events = runtime.subscribe(0).events;
    assert_eq!(events.len(), 2);
    assert!(matches!(events[0].kind, GraphEventKind::Semantic { .. }));
    assert!(matches!(
        events[1].kind,
        GraphEventKind::SavedLocally { .. }
    ));

    runtime.retry_pending().unwrap();
    assert!(matches!(
        finish(&mut runtime, &mut storage).unwrap(),
        Completion::Saved(SaveStatusDto::Unchanged)
    ));
}

#[test]
fn an_operation_cannot_start_before_the_last_one_finished() {
    let graph = graph("runtime-protocol");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    runtime.execute(ensure_page(&graph, 1), NOW).unwrap();
    assert!(matches!(runtime.close(NOW), Err(RuntimeError::Protocol(_))));
    drain(&mut runtime, &mut storage);
    runtime.finish().unwrap();
    runtime.close(NOW).unwrap();
}

fn page_exists(title: &str) -> QueryRequest {
    QueryRequest {
        language: query::QUERY_LANGUAGE.into(),
        source: format!("ASK {{ ?page <{}content> {title:?} }}", query::NEO_NS),
        bindings: Default::default(),
        budget: Default::default(),
    }
}

#[test]
fn the_index_is_built_on_the_first_query_and_follows_later_edits() {
    let graph = graph("runtime-index");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    assert!(!runtime.query_index_ready());
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    assert!(!runtime.query_index_ready());
    assert!(matches!(
        runtime.query(page_exists("Page 0")).unwrap(),
        QueryResult::Ask { value: true, .. }
    ));
    assert!(runtime.query_index_ready());
    execute(&mut runtime, &mut storage, rename(&graph, 1));
    assert!(matches!(
        runtime.query(page_exists("Renamed 1")).unwrap(),
        QueryResult::Ask { value: true, .. }
    ));
}

#[test]
fn a_failed_index_update_cannot_erase_a_pending_local_write() {
    let graph = graph("runtime-index-local");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    runtime.query(page_exists("none")).unwrap();
    runtime.fail_next_index_update = true;
    storage.fail_next(
        "append",
        storage_error(CorePortErrorCode::StorageBusy, true),
    );

    let status = execute(&mut runtime, &mut storage, ensure_page(&graph, 1));
    assert!(matches!(status, SaveStatusDto::Unsaved { .. }));
    assert!(runtime.is_dirty_unsaved());
    assert!(!runtime.query_index_ready());

    runtime.retry_pending().unwrap();
    finish(&mut runtime, &mut storage).unwrap();
    assert!(matches!(
        runtime.query(page_exists("Page 1")).unwrap(),
        QueryResult::Ask { value: true, .. }
    ));
}

#[test]
fn a_failed_index_update_does_not_reject_a_stored_command() {
    let graph = graph("runtime-index-disposable");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    runtime.query(page_exists("none")).unwrap();
    runtime.fail_next_index_update = true;
    assert!(matches!(
        execute(&mut runtime, &mut storage, ensure_page(&graph, 1)),
        SaveStatusDto::SavedLocally { .. }
    ));
    assert!(!runtime.query_index_ready());
    assert!(matches!(
        runtime.query(page_exists("Page 1")).unwrap(),
        QueryResult::Ask { value: true, .. }
    ));
}

#[test]
fn a_failed_index_update_does_not_reject_a_stored_remote_update() {
    let graph = graph("runtime-index-remote");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    let update = remote_update(&runtime, ensure_page(&graph, 1));
    runtime.query(page_exists("none")).unwrap();
    runtime.fail_next_index_update = true;
    runtime.import_remote(update, NOW).unwrap();
    assert!(matches!(
        finish(&mut runtime, &mut storage).unwrap(),
        Completion::Imported { .. }
    ));
    assert!(!runtime.query_index_ready());
    assert!(matches!(
        runtime.query(page_exists("Page 1")).unwrap(),
        QueryResult::Ask { value: true, .. }
    ));
}
