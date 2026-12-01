// The Worker end of CorePort: message dispatch over the graph runtime. Graph
// behavior lives in graph-runtime/; this file only decodes requests, picks
// transferables, and wires IndexedDB, the clock, and test-only controls.

import type { Message as SyncMessage } from "./generated/domain";
import init, { WasmGraphCore } from "./wasm/neoseq_core.js";
import type {
  CloseGraphRequest,
  ExecuteRequest,
  GraphLocatorDto,
  OpenGraphRequest,
  QueryRequest,
  ReadOutlineRequest,
  SubscribeRequest,
} from "./generated/core-port";
import { IndexedDbGraphRepository } from "./persistence";
import { TestIndexedDbGraphRepository, type FaultPoint } from "./testing/test-persistence";
import { steppedClock, wallClock } from "./graph-runtime/clock";
import { decodeSyncMessage, encodeSyncMessage } from "./graph-runtime/codec";
import { asUint8Array, failure, normalizeError } from "./graph-runtime/errors";
import { GraphRuntimeHost } from "./graph-runtime/host";
import type { ArchiveInstall, ArchiveSource } from "./graph-runtime/archive";

interface Message {
  id: number;
  operation: string;
  payload: unknown;
}

interface GraphPayload {
  graph_handle: string;
}

const testMode = import.meta.env.MODE === "test";
const clock = testMode ? steppedClock() : wallClock;
const host = new GraphRuntimeHost({ repository: createRepository, clock });

let wasmReady: Promise<unknown> | undefined;

/** Wasm initializes only when an operation needs the core, so graph listing
 * and deletion do not pay its startup cost. */
function ensureWasm(): Promise<unknown> {
  wasmReady ??= init();
  return wasmReady;
}

self.onmessage = async (event: MessageEvent<Message>) => {
  const { id, operation, payload } = event.data;
  try {
    const value = await dispatch(operation, payload);
    self.postMessage({ id, ok: true, value }, { transfer: transferables(operation, value) });
  } catch (error) {
    self.postMessage({ id, ok: false, error: normalizeError(error) });
  }
};

async function dispatch(operation: string, payload: unknown): Promise<unknown> {
  const handle = (payload as GraphPayload | undefined)?.graph_handle ?? "";
  switch (operation) {
    case "open_graph":
      await ensureWasm();
      return host.open(payload as OpenGraphRequest);
    case "execute":
      await ensureWasm();
      return host.run(handle, (runtime) => runtime.execute(payload as ExecuteRequest));
    case "read":
      await ensureWasm();
      return host.run(handle, (runtime) => runtime.read());
    case "read_outline":
      await ensureWasm();
      return host.run(handle, (runtime) => runtime.readOutline(payload as ReadOutlineRequest));
    case "query":
      await ensureWasm();
      return host.run(handle, (runtime) => runtime.query(payload as QueryRequest));
    case "subscribe":
      await ensureWasm();
      return host.run(handle, (runtime) => runtime.subscribe(payload as SubscribeRequest));
    case "close_graph":
      await ensureWasm();
      return host.close((payload as CloseGraphRequest).graph_handle);
    case "release_graph":
      await host.release(handle);
      return null;
    case "retry_pending":
      await ensureWasm();
      return host.run(handle, (runtime) => runtime.retryPending());
    case "list_graphs":
      return host.listGraphs();
    case "delete_graph":
      await host.deleteGraph((payload as { locator: GraphLocatorDto }).locator);
      return { deleted: true };
    case "export_archive":
      await ensureWasm();
      return host.run(handle, (runtime) =>
        runtime.exportArchive((payload as { suggested_name: string }).suggested_name),
      );
    case "import_archive":
      await ensureWasm();
      return host.importArchive(payload as ArchiveSource);
    case "prepare_archive":
      await ensureWasm();
      return host.prepareArchive(payload as ArchiveSource);
    case "install_archive":
      await ensureWasm();
      await host.installArchive(payload as ArchiveInstall);
      return null;
    case "storage_capabilities":
      return host.run(handle, (runtime) => runtime.capabilities());
    case "sync_configure":
      await host.run(handle, (runtime) => runtime.configureSync());
      return null;
    case "sync_state":
      return host.run(handle, (runtime) => runtime.syncState());
    case "sync_next":
      return host.run(handle, (runtime) => runtime.nextOutbox());
    case "sync_next_frame":
      return host.run(handle, (runtime) => runtime.nextSyncFrame());
    case "sync_ack":
      await host.run(handle, (runtime) =>
        runtime.acknowledge((payload as { message_id: string }).message_id),
      );
      return null;
    case "sync_import":
      return host.run(handle, (runtime) =>
        runtime.importRemote((payload as { bytes: ArrayBuffer | Uint8Array }).bytes),
      );
    case "sync_replace": {
      const replace = payload as {
        checkpoint: ArrayBuffer | Uint8Array;
        history_epoch: number;
        server_version_vector: ArrayBuffer | Uint8Array;
      };
      await host.run(handle, (runtime) =>
        runtime.replaceHistory(
          replace.checkpoint,
          replace.history_epoch,
          replace.server_version_vector,
        ),
      );
      return null;
    }
    case "sync_encode":
      await ensureWasm();
      return encodeSyncMessage(payload as SyncMessage);
    case "sync_decode":
      await ensureWasm();
      return decodeSyncMessage((payload as { frame: ArrayBuffer | Uint8Array }).frame);
    case "test_control":
      if (testMode) {
        await ensureWasm();
        return testControl(payload as Record<string, unknown>);
      }
      break;
  }
  throw failure("invalid_request", `unknown operation: ${operation}`, false);
}

/** Binary results move to the main thread instead of being copied. */
function transferables(operation: string, value: unknown): Transferable[] {
  if (value instanceof ArrayBuffer) return [value];
  if (typeof value !== "object" || value === null) return [];
  if (operation === "prepare_archive" && "checkpoint" in value) {
    return value.checkpoint instanceof ArrayBuffer ? [value.checkpoint] : [];
  }
  if (operation === "sync_next_frame" && "frame" in value) {
    return value.frame instanceof ArrayBuffer ? [value.frame] : [];
  }
  return [];
}

async function testControl(payload: Record<string, unknown>): Promise<unknown> {
  const repository = createRepository() as TestIndexedDbGraphRepository;
  const handle = String(payload.graph_handle);
  switch (payload.action) {
    case "inject":
      return host.run(handle, (runtime) => {
        (runtime.repository as TestIndexedDbGraphRepository).injectOnce(
          payload.fault as FaultPoint,
        );
        return null;
      });
    case "corrupt_update":
      await repository.corruptUpdate(String(payload.graph_id), Number(payload.sequence));
      return null;
    case "swap_outbox_keys":
      await repository.swapOutboxKeys(
        String(payload.graph_id),
        String(payload.first_id),
        String(payload.second_id),
      );
      return null;
    case "quarantine_count":
      return repository.quarantineCount(String(payload.graph_id));
    case "export_quarantine":
      return repository.exportQuarantine(String(payload.graph_id), String(payload.export_handle));
    case "storage_stats":
      return repository.storageStats(String(payload.graph_id));
    case "recovery_read_stats":
      return host.run(handle, (runtime) =>
        runtime.repository instanceof TestIndexedDbGraphRepository
          ? runtime.repository.recoveryReadStats()
          : null,
      );
    case "replica_id":
      return (await repository.metadata(String(payload.graph_id))).replica_id;
    case "gc_checkpoint":
      return host.run(handle, (runtime) => ({
        checkpoint: [...runtime.core.exportGcCheckpoint()],
        version_vector: [...runtime.core.versionVector()],
      }));
    case "query_index_ready":
      return host.run(handle, (runtime) => runtime.core.queryIndexReady());
    case "fixture_update": {
      const core = WasmGraphCore.fromSnapshot(
        String(payload.graph_id),
        BigInt(Number(payload.peer_id)),
        asUint8Array(payload.checkpoint as ArrayBuffer | Uint8Array | number[]),
      );
      try {
        core.executeJson(JSON.stringify(payload.command), clock.now());
        return [...core.takeUpdate()];
      } finally {
        core.free();
      }
    }
    case "set_schema":
      await repository.setSchemaVersion(String(payload.graph_id), Number(payload.schema_version));
      return null;
  }
  throw failure("invalid_request", "unknown test control action", false);
}

function createRepository(): IndexedDbGraphRepository {
  return testMode ? new TestIndexedDbGraphRepository() : new IndexedDbGraphRepository();
}
