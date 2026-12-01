//! Remote import order, outbox frames and Base replacement.

use super::memory::{MemoryStorage, storage_error};
use super::*;
use crate::runtime::Effect;
use domain::{CorePortErrorCode, EventSource, GraphEventKind};

/// Import order is validate, store, apply. TS already worked this way;
/// native applied first and held the bytes as a pending write.
#[test]
fn a_remote_update_is_stored_before_it_applies() {
    let graph = graph("sync-import-order");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    let update = remote_update(&runtime, ensure_page(&graph, 1));

    runtime.import_remote(update.clone(), NOW).unwrap();
    assert!(page_titles(&runtime).is_empty(), "applied before stored");
    let Some(Effect::Append {
        update: stored,
        outbox_base: None,
        ..
    }) = runtime.next_effect()
    else {
        panic!("a remote update is appended first, outside the outbox");
    };
    assert_eq!(stored, update);
    runtime.resume(super::super::perform(
        &mut storage,
        Effect::Append {
            update: stored,
            created_at: NOW.to_owned(),
            outbox_base: None,
        },
    ));
    drain(&mut runtime, &mut storage);
    let Completion::Imported { receipt, .. } = runtime.finish().unwrap() else {
        panic!("an import completes with its receipt");
    };
    assert_eq!(receipt.local_sequence, 1);
    assert_eq!(page_titles(&runtime), ["Page 1"]);
    let events = runtime.subscribe(0).events;
    assert_eq!(events[0].source, EventSource::Remote);
    assert_eq!(events[0].kind, GraphEventKind::RemoteImported);
    assert!(matches!(
        events[1].kind,
        GraphEventKind::SavedLocally { .. }
    ));
}

#[test]
fn an_unstored_remote_update_leaves_the_replica_unchanged() {
    let graph = graph("sync-import-unstored");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    let update = remote_update(&runtime, ensure_page(&graph, 1));
    storage.fail_next(
        "append",
        storage_error(CorePortErrorCode::StorageFull, true),
    );

    runtime.import_remote(update.clone(), NOW).unwrap();
    let error = finish(&mut runtime, &mut storage).unwrap_err();
    assert_eq!(error.port_error().code, CorePortErrorCode::StorageFull);
    assert!(page_titles(&runtime).is_empty());
    assert!(!runtime.is_dirty_unsaved());

    runtime.import_remote(update, NOW).unwrap();
    finish(&mut runtime, &mut storage).unwrap();
    let (reopened, _) = open_with(&mut storage, &graph, 2, 8).unwrap();
    assert_eq!(page_titles(&reopened), ["Page 1"]);
}

#[test]
fn an_invalid_remote_update_is_rejected_before_storage() {
    let graph = graph("sync-import-invalid");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    assert!(matches!(
        runtime.import_remote(vec![1, 2, 3], NOW),
        Err(RuntimeError::Core(_))
    ));
    assert_eq!(runtime.next_effect(), None);
    assert!(storage.store.borrow().updates.is_empty());
}

fn synced(graph: &GraphId) -> (GraphRuntime, MemoryStorage) {
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, graph);
    runtime.configure_sync();
    (runtime, storage)
}

#[test]
fn pending_updates_travel_in_one_frame_that_one_ack_retires() {
    let graph = graph("sync-frame");
    let (mut runtime, mut storage) = synced(&graph);
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    for number in 1..4 {
        execute(&mut runtime, &mut storage, rename(&graph, number));
    }
    let first = storage.store.borrow().outbox[0].0.clone();

    runtime.next_frame().unwrap();
    let Completion::Frame(Some(frame)) = finish(&mut runtime, &mut storage).unwrap() else {
        panic!("pending updates make a frame");
    };
    assert_ne!(frame.message_id, first, "pending updates were not batched");
    assert_eq!(frame.message_id, crate::checksum(&frame.bytes));

    execute(&mut runtime, &mut storage, rename(&graph, 4));
    runtime.acknowledge(&frame.message_id).unwrap();
    finish(&mut runtime, &mut storage).unwrap();
    assert_eq!(storage.store.borrow().outbox.len(), 1);
}

#[test]
fn a_single_pending_update_keeps_its_own_identity() {
    let graph = graph("sync-frame-single");
    let (mut runtime, mut storage) = synced(&graph);
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    runtime.next_frame().unwrap();
    let Completion::Frame(Some(frame)) = finish(&mut runtime, &mut storage).unwrap() else {
        panic!("a pending update makes a frame");
    };
    assert_eq!(frame.message_id, storage.store.borrow().outbox[0].0);
    runtime.acknowledge(&frame.message_id).unwrap();
    finish(&mut runtime, &mut storage).unwrap();
    runtime.next_frame().unwrap();
    assert_eq!(
        finish(&mut runtime, &mut storage).unwrap(),
        Completion::Frame(None)
    );
}

#[test]
fn a_synced_replica_keeps_history_in_its_bases() {
    let graph = graph("sync-history");
    let (mut runtime, mut storage) = synced(&graph);
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    runtime.close(NOW).unwrap();
    finish(&mut runtime, &mut storage).unwrap();
    let base = storage
        .store
        .borrow()
        .checkpoints
        .last()
        .unwrap()
        .bytes
        .clone();
    assert_eq!(base, runtime.core().export_snapshot().unwrap());
}

#[test]
fn bootstrap_adopts_a_server_base_once() {
    let graph = graph("sync-replace");
    let (mut runtime, mut storage) = synced(&graph);
    let mut server = GraphCore::new(graph.clone(), 77, NOW).unwrap();
    server.execute(ensure_page(&graph, 5), NOW).unwrap();
    let checkpoint = server.export_snapshot().unwrap();

    runtime
        .replace_history(checkpoint.clone(), 3, server.version_vector(), NOW)
        .unwrap();
    assert_eq!(
        finish(&mut runtime, &mut storage).unwrap(),
        Completion::Replaced
    );
    assert_eq!(page_titles(&runtime), ["Page 5"]);
    assert_eq!(storage.store.borrow().history_epoch, 3);
    assert_eq!(
        runtime.subscribe(0).events[0].kind,
        GraphEventKind::RemoteImported
    );

    runtime
        .replace_history(checkpoint, 4, server.version_vector(), NOW)
        .unwrap();
    let error = finish(&mut runtime, &mut storage).unwrap_err();
    assert_eq!(error.port_error().code, CorePortErrorCode::ResyncRequired);
    assert_eq!(storage.store.borrow().history_epoch, 3);
}
