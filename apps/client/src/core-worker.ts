import type { Message as SyncMessage } from "./generated/domain";
import type {
  CloseGraphRequest,
  CloseGraphResponse,
  CorePort,
  CorePortError,
  ExecuteRequest,
  ExecuteResponse,
  GraphLocatorDto,
  OpenGraphRequest,
  OpenGraphResponse,
  QueryRequest,
  QueryResponse,
  ReadRequest,
  ReadResponse,
  ReadOutlineRequest,
  ReadOutlineResponse,
  SubscribeRequest,
  SubscribeResponse,
  StorageCapabilitiesDto,
} from "./generated/core-port";
import type { MetadataRecord } from "./persistence";
import { randomUUID } from "@/lib/crypto";
import {
  CorePortFailure,
  type OutboxFrame,
  type RemoteReceipt,
  type SavedReceipt,
  type SyncState,
} from "./core-port/port";

export type GraphMetadata = Pick<
  MetadataRecord,
  "graph_id" | "locator" | "schema_version" | "created_at" | "updated_at"
>;

export interface OutboxMessage {
  message_id: string;
  local_sequence: number;
  base_version_vector: number[];
  bytes: number[];
  history_epoch: number;
}

export interface ImportedGraphArchive {
  graph_id: string;
  suggested_name?: string | null;
  created_at: string;
}

export interface PreparedGraphArchive extends ImportedGraphArchive {
  replica_id: number;
  schema_version: number;
  checkpoint: ArrayBuffer;
  checkpoint_checksum: string;
}

export type WorkerOperation =
  | "open_graph"
  | "execute"
  | "read"
  | "read_outline"
  | "query"
  | "subscribe"
  | "close_graph"
  | "release_graph"
  | "retry_pending"
  | "list_graphs"
  | "delete_graph"
  | "export_archive"
  | "import_archive"
  | "prepare_archive"
  | "install_archive"
  | "storage_capabilities"
  | "sync_configure"
  | "sync_state"
  | "sync_next"
  | "sync_next_frame"
  | "sync_ack"
  | "sync_import"
  | "sync_replace"
  | "sync_encode"
  | "sync_decode"
  | "test_control";

interface WorkerResponse {
  id: number;
  ok: boolean;
  value?: unknown;
  error?: CorePortError;
}

interface PendingRequest {
  resolve(value: unknown): void;
  reject(error: unknown): void;
}

/**
 * The main thread's end of the graph Worker. Every request is answered once:
 * by the Worker's reply, by the Worker failing, or by `terminate`, so nothing
 * that waits on the Worker can wait forever.
 */
export class CoreWorker implements CorePort {
  private nextId = 1;
  private readonly pending = new Map<number, PendingRequest>();
  private readonly worker = new Worker(new URL("./graph-worker.ts", import.meta.url), {
    type: "module",
  });

  constructor() {
    this.worker.addEventListener("message", (event: MessageEvent<WorkerResponse>) => {
      const request = this.pending.get(event.data.id);
      if (!request) return;
      this.pending.delete(event.data.id);
      if (event.data.ok) request.resolve(event.data.value);
      else
        request.reject(
          new CorePortFailure(
            event.data.error ?? {
              code: "internal",
              message: "worker request failed",
              retryable: false,
            },
          ),
        );
    });
    this.worker.addEventListener("error", (event: ErrorEvent) => {
      this.rejectAll(new Error(event.message || "worker failed to initialize"));
    });
  }

  openGraph(request: OpenGraphRequest): Promise<OpenGraphResponse> {
    return this.request("open_graph", request);
  }

  execute(request: ExecuteRequest): Promise<ExecuteResponse> {
    return this.request("execute", request);
  }

  read(request: ReadRequest): Promise<ReadResponse> {
    return this.request("read", request);
  }

  readOutline(request: ReadOutlineRequest): Promise<ReadOutlineResponse> {
    return this.request("read_outline", request);
  }

  query(request: QueryRequest): Promise<QueryResponse> {
    return this.request("query", request);
  }

  subscribe(request: SubscribeRequest): Promise<SubscribeResponse> {
    return this.request("subscribe", request);
  }

  closeGraph(request: CloseGraphRequest): Promise<CloseGraphResponse> {
    return this.request("close_graph", request);
  }

  releaseGraph(graphHandle: string): Promise<void> {
    return this.request("release_graph", { graph_handle: graphHandle });
  }

  retryPending(graphHandle: string): Promise<SavedReceipt> {
    return this.request("retry_pending", { graph_handle: graphHandle });
  }

  listGraphs(): Promise<GraphMetadata[]> {
    return this.request("list_graphs", {});
  }

  deleteGraph(locator: GraphLocatorDto | string): Promise<void> {
    return this.request("delete_graph", {
      locator:
        typeof locator === "string" ? { repository_id: "local", graph_id: locator } : locator,
    });
  }

  exportArchive(graphHandle: string, suggestedName: string): Promise<ArrayBuffer> {
    return this.request("export_archive", {
      graph_handle: graphHandle,
      suggested_name: suggestedName,
    });
  }

  importArchive(
    bytes: ArrayBuffer,
    locator: GraphLocatorDto = {
      repository_id: "local",
      graph_id: `g-${randomUUID()}`,
    },
  ): Promise<ImportedGraphArchive> {
    return this.request("import_archive", { bytes, locator }, [bytes]);
  }

  prepareArchive(bytes: ArrayBuffer, locator: GraphLocatorDto): Promise<PreparedGraphArchive> {
    return this.request("prepare_archive", { bytes, locator }, [bytes]);
  }

  installArchive(
    prepared: PreparedGraphArchive,
    locator: GraphLocatorDto,
    historyEpoch: number,
    serverBase: boolean,
  ): Promise<void> {
    return this.request(
      "install_archive",
      {
        locator,
        replica_id: prepared.replica_id,
        checkpoint: prepared.checkpoint,
        checkpoint_checksum: prepared.checkpoint_checksum,
        created_at: prepared.created_at,
        history_epoch: historyEpoch,
        server_base: serverBase,
      },
      [prepared.checkpoint],
    );
  }

  storageCapabilities(graphHandle: string): Promise<StorageCapabilitiesDto> {
    return this.request("storage_capabilities", { graph_handle: graphHandle });
  }

  configureSync(graphHandle: string): Promise<void> {
    return this.request("sync_configure", { graph_handle: graphHandle });
  }

  syncState(graphHandle: string): Promise<SyncState> {
    return this.request("sync_state", { graph_handle: graphHandle });
  }

  nextOutbox(graphHandle: string): Promise<OutboxMessage | null> {
    return this.request("sync_next", { graph_handle: graphHandle });
  }

  acknowledgeOutbox(graphHandle: string, messageId: string): Promise<void> {
    return this.request("sync_ack", { graph_handle: graphHandle, message_id: messageId });
  }

  importRemote(graphHandle: string, bytes: number[] | ArrayBuffer): Promise<RemoteReceipt> {
    return this.request(
      "sync_import",
      { graph_handle: graphHandle, bytes },
      bytes instanceof ArrayBuffer ? [bytes] : [],
    );
  }

  replaceRemote(
    graphHandle: string,
    checkpoint: number[] | ArrayBuffer,
    historyEpoch: number,
    serverVersionVector: number[],
  ): Promise<void> {
    return this.request(
      "sync_replace",
      {
        graph_handle: graphHandle,
        checkpoint,
        history_epoch: historyEpoch,
        server_version_vector: serverVersionVector,
      },
      checkpoint instanceof ArrayBuffer ? [checkpoint] : [],
    );
  }

  nextSyncFrame(graphHandle: string): Promise<OutboxFrame | null> {
    return this.request("sync_next_frame", { graph_handle: graphHandle });
  }

  encodeSyncMessage(message: SyncMessage): Promise<ArrayBuffer> {
    return this.request("sync_encode", message);
  }

  decodeSyncMessage(frame: ArrayBuffer): Promise<SyncMessage> {
    return this.request("sync_decode", { frame });
  }

  terminate(): void {
    this.worker.terminate();
    this.rejectAll(
      new CorePortFailure({ code: "graph_not_open", message: "graph is closed", retryable: false }),
    );
  }

  private rejectAll(error: unknown): void {
    const requests = [...this.pending.values()];
    this.pending.clear();
    for (const request of requests) request.reject(error);
  }

  protected request<T>(
    operation: WorkerOperation,
    payload: unknown,
    transfer: Transferable[] = [],
  ): Promise<T> {
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
      this.worker.postMessage({ id, operation, payload }, transfer);
    });
  }
}
