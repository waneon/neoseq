mod maintenance;
mod memory;
mod recovery;
mod session;
mod sync;

use super::{Completion, GraphRuntime, Machine, Recovery, RuntimeError, StoredReplica, run};
use crate::{GraphCore, RecoveryReport};
use domain::{Command, CommandEnvelope, CommandId, GraphId, PageId, SaveStatusDto};
use memory::MemoryStorage;

const NOW: &str = "2026-12-01T00:00:00Z";

fn graph(name: &str) -> GraphId {
    GraphId::new(name).unwrap()
}

fn open_with(
    storage: &mut MemoryStorage,
    graph: &GraphId,
    replica_id: u64,
    event_capacity: usize,
) -> Result<(GraphRuntime, RecoveryReport), RuntimeError> {
    let schema_version = storage.store.borrow().schema_version;
    let mut recovery = Recovery::start(
        graph.clone(),
        StoredReplica {
            replica_id,
            schema_version,
        },
        NOW,
    )?;
    run(&mut recovery, storage);
    recovery.finish(event_capacity)
}

fn open(storage: &mut MemoryStorage, graph: &GraphId) -> GraphRuntime {
    open_with(storage, graph, 1, 64).unwrap().0
}

fn ensure_page(graph: &GraphId, number: usize) -> CommandEnvelope {
    CommandEnvelope {
        graph_id: graph.clone(),
        command_id: CommandId::new(format!("command-{number}")).unwrap(),
        command: Command::EnsurePage {
            page_id: PageId::new(format!("page-{number}")).unwrap(),
            title: format!("Page {number}"),
        },
    }
}

fn rename(graph: &GraphId, number: usize) -> CommandEnvelope {
    CommandEnvelope {
        graph_id: graph.clone(),
        command_id: CommandId::new(format!("rename-{number}")).unwrap(),
        command: Command::RenamePage {
            page_id: PageId::new("page-0").unwrap(),
            title: format!("Renamed {number}"),
        },
    }
}

/// Runs a command to completion and returns its durability.
fn execute(
    runtime: &mut GraphRuntime,
    storage: &mut MemoryStorage,
    command: CommandEnvelope,
) -> SaveStatusDto {
    runtime.execute(command, NOW).unwrap();
    run(runtime, storage);
    match runtime.finish().unwrap() {
        Completion::Saved(status) => status,
        other => panic!("a command completes as saved, not {other:?}"),
    }
}

fn finish(
    runtime: &mut GraphRuntime,
    storage: &mut MemoryStorage,
) -> Result<Completion, RuntimeError> {
    run(runtime, storage);
    runtime.finish()
}

fn page_titles(runtime: &GraphRuntime) -> Vec<String> {
    let mut titles: Vec<_> = runtime
        .read_summary()
        .unwrap()
        .pages
        .into_iter()
        .map(|page| page.title)
        .collect();
    titles.sort();
    titles
}

/// An update made by another replica on top of `runtime`'s current state.
fn remote_update(runtime: &GraphRuntime, command: CommandEnvelope) -> Vec<u8> {
    let snapshot = runtime.core().export_snapshot().unwrap();
    let mut peer =
        GraphCore::from_snapshot(runtime.core().graph_id().clone(), 99, &snapshot).unwrap();
    peer.execute(command, NOW).unwrap().update
}

fn drain(machine: &mut impl Machine, storage: &mut MemoryStorage) {
    run(machine, storage);
}
