//! When to checkpoint, and up to what point.

use super::memory::{MemoryStorage, storage_error};
use super::*;
use crate::runtime::{COMPACT_TAIL_BYTES, COMPACT_TAIL_UPDATES, StoredState, checkpoint_through};
use domain::CorePortErrorCode;

fn state(compacted_through: u64, tail_count: u64, tail_bytes: u64) -> StoredState {
    StoredState {
        compacted_through,
        tail_count,
        tail_bytes,
        history_epoch: 0,
    }
}

#[test]
fn a_checkpoint_is_due_from_the_stored_tail_counters_alone() {
    assert_eq!(checkpoint_through(&state(0, 127, 10), 127, false), None);
    assert_eq!(
        checkpoint_through(&state(0, COMPACT_TAIL_UPDATES, 10), 128, false),
        Some(128)
    );
    assert_eq!(
        checkpoint_through(&state(4, 1, COMPACT_TAIL_BYTES), 5, false),
        Some(5)
    );
    assert_eq!(checkpoint_through(&state(4, 1, 10), 5, true), Some(5));
    assert_eq!(
        checkpoint_through(&state(5, 300, 10), 5, true),
        None,
        "a Base never covers less than the current one"
    );
}

/// Rows retained for the fallback Base are not counted, so they never
/// trigger another compaction, and the Tail is never read back to decide.
#[test]
fn saves_compact_once_per_threshold_of_new_tail() {
    let graph = graph("maintenance-threshold");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    storage.store.borrow_mut().tail_reads = 0;
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    for number in 1..140 {
        execute(&mut runtime, &mut storage, rename(&graph, number));
    }
    let store = storage.store.borrow();
    assert_eq!(store.compacted_through, 128);
    assert_eq!(store.checkpoints.len(), 2);
    assert_eq!(
        store
            .updates
            .iter()
            .filter(|update| update.local_sequence > 128)
            .count(),
        12
    );
    assert_eq!(store.tail_reads, 0);
}

/// A second replica of the graph that closes after the writer moved on must
/// not install a Base claiming the writer's newer updates. Native used to
/// checkpoint through the log's end instead of what its document applied.
#[test]
fn a_stale_replica_checkpoints_only_what_its_document_applied() {
    let graph = graph("maintenance-stale-reader");
    let mut writer_storage = MemoryStorage::new();
    let mut writer = open(&mut writer_storage, &graph);
    execute(&mut writer, &mut writer_storage, ensure_page(&graph, 0));
    let mut reader_storage = writer_storage.clone();
    let mut reader = open(&mut reader_storage, &graph);
    execute(&mut writer, &mut writer_storage, ensure_page(&graph, 1));
    execute(&mut writer, &mut writer_storage, ensure_page(&graph, 2));

    reader.close(NOW).unwrap();
    finish(&mut reader, &mut reader_storage).unwrap();
    assert_eq!(
        reader_storage.store.borrow().compacted_through,
        1,
        "the reader's Base must cover only the update its document holds"
    );

    let (reopened, _) = open_with(&mut writer_storage, &graph, 3, 8).unwrap();
    assert_eq!(page_titles(&reopened), ["Page 0", "Page 1", "Page 2"]);
}

#[test]
fn a_failed_maintenance_read_does_not_reject_a_stored_command() {
    let graph = graph("maintenance-read-failure");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    storage.fail_next("state", storage_error(CorePortErrorCode::Internal, true));
    assert!(matches!(
        execute(&mut runtime, &mut storage, ensure_page(&graph, 0)),
        SaveStatusDto::SavedLocally { .. }
    ));
}

#[test]
fn a_failed_checkpoint_fails_close_until_a_retry_succeeds() {
    let graph = graph("maintenance-close");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    storage.fail_next(
        "checkpoint",
        storage_error(CorePortErrorCode::Internal, true),
    );
    runtime.close(NOW).unwrap();
    let error = finish(&mut runtime, &mut storage).unwrap_err();
    assert_eq!(error.port_error().code, CorePortErrorCode::Internal);
    runtime.close(NOW).unwrap();
    assert_eq!(
        finish(&mut runtime, &mut storage).unwrap(),
        Completion::Closed
    );
    assert_eq!(storage.store.borrow().compacted_through, 1);

    runtime.close(NOW).unwrap();
    finish(&mut runtime, &mut storage).unwrap();
    assert_eq!(
        storage.store.borrow().checkpoints.len(),
        2,
        "a close with nothing new to cover installs no Base"
    );
}
