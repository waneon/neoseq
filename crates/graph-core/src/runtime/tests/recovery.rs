//! Recovery from Base and Tail, with quarantine.

use super::memory::MemoryStorage;
use super::*;
use crate::SCHEMA_VERSION;
use domain::{Command, CorePortErrorCode};

fn written(graph: &GraphId, pages: usize) -> MemoryStorage {
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, graph);
    for number in 0..pages {
        execute(&mut runtime, &mut storage, ensure_page(graph, number));
    }
    storage
}

#[test]
fn a_new_replica_stores_its_first_base_at_sequence_zero() {
    let graph = graph("recovery-new");
    let mut storage = MemoryStorage::new();
    let (_, report) = open_with(&mut storage, &graph, 1, 8).unwrap();
    assert_eq!(report.checkpoint_sequence, 0);
    let store = storage.store.borrow();
    assert_eq!(store.checkpoints.len(), 1);
    assert_eq!(store.checkpoints[0].local_sequence, 0);
}

#[test]
fn an_intact_base_and_tail_replay_and_start_a_fresh_undo_session() {
    let graph = graph("recovery-intact");
    let mut storage = written(&graph, 2);
    let (mut runtime, report) = open_with(&mut storage, &graph, 2, 8).unwrap();
    assert_eq!(report.checkpoint_sequence, 0);
    assert_eq!(report.replayed_updates, 2);
    assert!(report.quarantined_records.is_empty());
    assert_eq!(page_titles(&runtime), ["Page 0", "Page 1"]);

    let undo = CommandEnvelope {
        graph_id: graph.clone(),
        command_id: CommandId::new("undo").unwrap(),
        command: Command::Undo,
    };
    assert_eq!(
        execute(&mut runtime, &mut storage, undo),
        SaveStatusDto::Unchanged
    );
}

#[test]
fn a_corrupt_update_and_everything_after_it_are_quarantined_and_repaired() {
    let graph = graph("recovery-corrupt-tail");
    let mut storage = written(&graph, 3);
    storage.store.borrow_mut().updates[1].bytes[0] ^= 0xff;

    let (mut runtime, report) = open_with(&mut storage, &graph, 2, 8).unwrap();
    assert_eq!(report.replayed_updates, 1);
    assert_eq!(report.quarantined_records, ["update-2", "update-3"]);
    assert_eq!(page_titles(&runtime), ["Page 0"]);
    {
        let store = storage.store.borrow();
        assert_eq!(store.quarantined[0].reason, "update-checksum-mismatch");
        assert_eq!(store.quarantined[1].reason, "after-corrupt-tail");
        assert_eq!(store.compacted_through, 1);
        assert!(
            store
                .updates
                .iter()
                .all(|update| update.local_sequence <= 1)
        );
    }

    execute(&mut runtime, &mut storage, ensure_page(&graph, 9));
    let (reopened, report) = open_with(&mut storage, &graph, 3, 8).unwrap();
    assert!(report.quarantined_records.is_empty());
    assert_eq!(page_titles(&reopened), ["Page 0", "Page 9"]);
}

#[test]
fn an_unreadable_newest_base_is_quarantined_and_the_fallback_base_replays() {
    let graph = graph("recovery-fallback");
    let mut storage = MemoryStorage::new();
    let mut runtime = open(&mut storage, &graph);
    execute(&mut runtime, &mut storage, ensure_page(&graph, 0));
    runtime.close(NOW).unwrap();
    finish(&mut runtime, &mut storage).unwrap();
    storage.store.borrow_mut().checkpoints[1].bytes[0] ^= 0xff;

    let (runtime, report) = open_with(&mut storage, &graph, 2, 8).unwrap();
    assert_eq!(report.quarantined_records, ["checkpoint-1"]);
    assert_eq!(report.checkpoint_sequence, 0);
    assert_eq!(report.replayed_updates, 1);
    assert_eq!(page_titles(&runtime), ["Page 0"]);
}

#[test]
fn bases_that_are_all_unreadable_refuse_to_open_as_corrupt() {
    let graph = graph("recovery-no-base");
    let mut storage = written(&graph, 1);
    storage.store.borrow_mut().checkpoints[0].bytes[0] ^= 0xff;
    let error = open_with(&mut storage, &graph, 2, 8).err().unwrap();
    assert!(matches!(error, RuntimeError::NoValidCheckpoint));
    assert_eq!(error.port_error().code, CorePortErrorCode::StorageCorrupt);
}

#[test]
fn a_newer_stored_schema_refuses_to_open() {
    let graph = graph("recovery-schema");
    let mut storage = written(&graph, 1);
    storage.store.borrow_mut().schema_version = SCHEMA_VERSION + 1;
    let error = open_with(&mut storage, &graph, 2, 8).err().unwrap();
    assert_eq!(
        error.port_error().code,
        CorePortErrorCode::UnsupportedSchema
    );
}

#[test]
fn an_intact_newest_base_reads_its_tail_once() {
    let graph = graph("recovery-reads");
    let mut storage = written(&graph, 2);
    storage.store.borrow_mut().tail_reads = 0;
    open_with(&mut storage, &graph, 2, 8).unwrap();
    assert_eq!(storage.store.borrow().tail_reads, 2);
}

/// Native recovery used to store the upgraded Base through the log's end.
/// It covers what recovery applied, so a corrupt suffix it skipped is never
/// claimed by a Base.
#[test]
fn an_upgraded_base_covers_what_recovery_applied() {
    let graph = graph("recovery-upgrade");
    let mut storage = written(&graph, 2);
    {
        let mut store = storage.store.borrow_mut();
        store.schema_version = SCHEMA_VERSION - 1;
        store.next_sequence = 5;
    }
    let (_, report) = open_with(&mut storage, &graph, 2, 8).unwrap();
    assert_eq!(report.replayed_updates, 2);
    let store = storage.store.borrow();
    assert_eq!(store.schema_version, SCHEMA_VERSION);
    assert_eq!(
        store.checkpoints.last().unwrap().local_sequence,
        2,
        "the upgraded Base must cover exactly the replayed Tail"
    );
}
