// One open graph: its core, the write it has applied but not yet stored, the
// event ring a session subscribes to, maintenance, and the sync outbox. Every
// method assumes its caller runs it alone for this graph; see host.ts.

import { WasmGraphCore, encodeGraphArchive } from "../wasm/neoseq_core.js";
import { CORE_PORT_VERSION } from "../generated/core-port";
import type {
  CloseGraphResponse,
  CommandResult,
  ExecuteRequest,
  ExecuteResponse,
  GraphEvent,
  GraphEventKind,
  OpenGraphRequest,
  OpenGraphResponse,
  QueryRequest,
  QueryResponse,
  ReadOutlineRequest,
  ReadOutlineResponse,
  ReadResponse,
  SemanticEvent,
  StorageCapabilitiesDto,
  SubscribeRequest,
  SubscribeResponse,
} from "../generated/core-port";
import { SCHEMA_VERSION, supportsDocumentSchema } from "../generated/graph-schema";
import type { GraphChanges } from "../core-port/snapshot";
import type { OutboxFrame, RemoteReceipt, SavedReceipt, SyncState } from "../core-port/port";
import type { OutboxMessage } from "../core-worker";
import { normalizeWasmFailure } from "../core-port/wasm-failure";
import { randomUUID } from "@/lib/crypto";
import type { Clock } from "./clock";
import { encodeSyncMessage } from "./codec";
import { archiveFailure, asUint8Array, failure, normalizeError, ownedBuffer } from "./errors";
import { recoverReplica } from "./recovery";
import {
  checksum,
  graphStorageKey,
  type GraphRepository,
  type ResolvedOutboxRecord,
} from "./repository";

const COMPACT_TAIL_UPDATES = 128;
const COMPACT_TAIL_BYTES = 512 * 1024;
const EVENT_CAPACITY = 64;

// Pending updates travel together, up to half the server's default
// max_update_bytes and its tail compaction cadence.
const FRAME_UPDATE_BYTES = 256 * 1024;
const FRAME_UPDATES = 256;

interface PendingWrite {
  payload: ArrayBuffer;
  semantic: SemanticEvent;
  commandId: string;
  createdAt: string;
  baseVersionVector: ArrayBuffer;
}

export class GraphRuntime {
  private events: GraphEvent[] = [];
  private nextCursor = 1;
  private pending?: PendingWrite;
  private remote = false;
  /** Outbox records the frame in flight carries; its Ack retires them all. */
  private frame?: { message_id: string; covers: string[] };

  private constructor(
    readonly graphId: string,
    readonly storageKey: string,
    readonly replicaId: number,
    private currentCore: WasmGraphCore,
    readonly repository: GraphRepository,
    private readonly clock: Clock,
    /** The last stored update this core contains. A checkpoint covers no more,
     * however far another tab's writes have advanced the log. */
    private appliedThrough: number,
  ) {}

  /** Opens or creates the replica and recovers it from its Base and Tail. */
  static async open(
    request: OpenGraphRequest,
    repository: GraphRepository,
    clock: Clock,
  ): Promise<{ runtime: GraphRuntime; opened: Pick<OpenGraphResponse, "summary" | "recovery"> }> {
    if (request.contract_version !== CORE_PORT_VERSION) {
      throw failure("unsupported_contract", "unsupported CorePort contract version", false);
    }
    const storageKey = graphStorageKey(request.locator);
    const metadata = await repository.openGraph(request.locator, clock.now(), request.peer_id);
    if (!supportsDocumentSchema(metadata.schema_version)) {
      throw failure(
        "unsupported_schema",
        `unsupported schema version ${metadata.schema_version}`,
        false,
      );
    }
    const recovered = await recoverReplica(
      repository,
      storageKey,
      request.locator.graph_id,
      metadata,
      clock,
    );
    await repository.normalizeOutbox(storageKey);
    const runtime = new GraphRuntime(
      request.locator.graph_id,
      storageKey,
      metadata.replica_id,
      recovered.core,
      repository,
      clock,
      recovered.appliedThrough,
    );
    return { runtime, opened: { summary: runtime.summary(), recovery: recovered.report } };
  }

  /** The live document. Exposed for test controls; callers must not mutate it. */
  get core(): WasmGraphCore {
    return this.currentCore;
  }

  /** Rejects work that must not run while an applied update is not durable. */
  requireClean(message: string): void {
    if (this.pending) throw failure("dirty_unsaved", message, true);
  }

  async execute(request: ExecuteRequest): Promise<ExecuteResponse> {
    if (request.timeout_ms === 0)
      throw failure("command_timeout", "command deadline elapsed before dispatch", true);
    this.requireClean("retry pending update before another mutation");
    const baseVersionVector = ownedBuffer(this.core.versionVector());
    const raw = this.core.executeJson(JSON.stringify(request.command), this.clock.now());
    const execution = JSON.parse(raw) as {
      result: CommandResult;
      changes: GraphChanges;
      semantic: SemanticEvent;
    };
    const update = ownedBuffer(this.core.takeUpdate());
    if (update.byteLength === 0) {
      return {
        result: execution.result,
        changes: execution.changes,
        save_status: { status: "unchanged" },
      };
    }
    this.pending = {
      payload: update,
      semantic: execution.semantic,
      commandId: request.command.command_id,
      createdAt: this.clock.now(),
      baseVersionVector,
    };
    try {
      const receipt = await this.persistPending();
      return {
        result: execution.result,
        changes: execution.changes,
        save_status: { status: "saved_locally", ...receipt },
      };
    } catch (error) {
      const detail = normalizeError(error);
      return {
        result: execution.result,
        changes: execution.changes,
        save_status: {
          status: "unsaved",
          error: {
            ...detail,
            code: detail.code === "storage_full" ? "storage_full" : "dirty_unsaved",
          },
        },
      };
    }
  }

  async retryPending(): Promise<SavedReceipt> {
    const receipt = await this.persistPending();
    return { status: "saved_locally", ...receipt };
  }

  read(): ReadResponse {
    return { summary: this.summary() };
  }

  readOutline(request: ReadOutlineRequest): ReadOutlineResponse {
    return {
      outline: JSON.parse(this.core.outlineSnapshotJson(JSON.stringify(request.owner))),
    };
  }

  query(request: QueryRequest): QueryResponse {
    this.requireClean("retry pending update before querying");
    try {
      return { result: JSON.parse(this.core.queryJson(JSON.stringify(request.query))) };
    } catch (error) {
      throw normalizeWasmFailure(error, "invalid_query");
    }
  }

  subscribe(request: SubscribeRequest): SubscribeResponse {
    const latest = this.nextCursor - 1;
    const oldest = this.events[0]?.cursor ?? this.nextCursor;
    if (request.after_cursor + 1 < oldest) {
      return { events: [], next_cursor: latest, resync_required: true };
    }
    return {
      events: this.events.filter((record) => record.cursor > request.after_cursor),
      next_cursor: latest,
      resync_required: false,
    };
  }

  /** Runs maintenance and lets go of the core; refused while a write is pending. */
  async close(): Promise<CloseGraphResponse> {
    this.requireClean("close rejected while an update is not durable");
    await this.maybeCompact(true);
    this.core.free();
    return { closed: true };
  }

  /** Lets go without maintenance: a tab without the lease never writes storage. */
  release(): void {
    this.core.free();
  }

  exportArchive(suggestedName: string): ArrayBuffer {
    this.requireClean("save the pending update before exporting");
    try {
      return ownedBuffer(
        encodeGraphArchive(
          this.core.exportSnapshot(),
          this.graphId,
          `archive-${randomUUID()}`,
          this.clock.now(),
          suggestedName,
        ),
      );
    } catch (error) {
      throw archiveFailure(error);
    }
  }

  capabilities(): Promise<StorageCapabilitiesDto> {
    return this.repository.capabilities(this.storageKey);
  }

  /** From now on each local update also enters the outbox. */
  configureSync(): void {
    this.remote = true;
  }

  async syncState(): Promise<SyncState> {
    const pending = await this.repository.countPending(this.storageKey);
    const metadata = await this.repository.metadata(this.storageKey);
    const sync = await this.repository.syncState(this.storageKey);
    return {
      version_vector: [...this.core.versionVector()],
      pending,
      replica_id: this.replicaId,
      history_epoch: metadata.history_epoch,
      has_server_base: sync.server_base === true,
    };
  }

  async nextOutbox(): Promise<OutboxMessage | null> {
    const next = await this.repository.peekNext(this.storageKey);
    if (!next) return null;
    const metadata = await this.repository.metadata(this.storageKey);
    return {
      message_id: next.message_id,
      local_sequence: next.local_sequence,
      base_version_vector: [...new Uint8Array(next.base_version_vector)],
      bytes: [...new Uint8Array(next.payload)],
      history_epoch: metadata.history_epoch,
    };
  }

  /** Encodes the oldest pending updates as one Update frame. */
  async nextSyncFrame(): Promise<OutboxFrame | null> {
    const pending = await this.repository.outbox(this.storageKey, FRAME_UPDATES);
    const [first] = pending;
    if (!first) return null;
    let bytes = first.payload.byteLength;
    let records = 1;
    while (records < pending.length) {
      bytes += pending[records].payload.byteLength;
      if (bytes > FRAME_UPDATE_BYTES) break;
      records++;
    }
    const carried = pending.slice(0, records);
    const merged = records > 1 ? this.mergeUpdates(carried) : undefined;
    const update = merged ? ownedBuffer(merged) : first.payload;
    const covered = merged ? carried : [first];
    const message_id = merged ? await checksum(update) : first.message_id;
    this.frame = { message_id, covers: covered.map((record) => record.message_id) };
    const metadata = await this.repository.metadata(this.storageKey);
    const frame = encodeSyncMessage({
      Update: {
        message_id,
        base_version_vector: [...new Uint8Array(first.base_version_vector)],
        bytes: [...new Uint8Array(update)],
        history_epoch: metadata.history_epoch,
      },
    });
    return { message_id, frame };
  }

  async acknowledge(messageId: string): Promise<void> {
    const frame = this.frame?.message_id === messageId ? this.frame : undefined;
    await this.repository.acknowledge(this.storageKey, frame?.covers ?? [messageId]);
    if (frame && this.frame === frame) this.frame = undefined;
  }

  /** Stores a server update, then applies it: the log is never behind memory. */
  async importRemote(payload: ArrayBuffer | Uint8Array): Promise<RemoteReceipt> {
    this.requireClean("save the local update before importing remote state");
    const bytes = asUint8Array(payload);
    this.core.validateUpdate(bytes);
    const receipt = await this.repository.appendUpdate(
      this.storageKey,
      ownedBuffer(bytes),
      this.clock.now(),
    );
    const changes = JSON.parse(this.core.importUpdate(bytes)) as GraphChanges;
    this.appliedThrough = Math.max(this.appliedThrough, receipt.local_sequence);
    this.push("remote", { type: "remote_imported" });
    this.push("remote", { type: "saved_locally", ...receipt });
    try {
      await this.maybeCompact();
    } catch {
      // Import is already durable; checkpoint maintenance can retry later.
    }
    return { status: "saved_locally", ...receipt, changes };
  }

  /** Bootstrap only: adopts the server's checkpoint as this replica's Base. */
  async replaceHistory(
    checkpointBytes: ArrayBuffer | Uint8Array,
    historyEpoch: number,
    serverVersionVectorBytes: ArrayBuffer | Uint8Array,
  ): Promise<void> {
    this.requireClean("save the local update before replacing history");
    // Only bootstrap may replace the replica. A based document owns offline
    // operations, undo and UI drafts that cannot be reconstructed across GC.
    const sync = await this.repository.syncState(this.storageKey);
    if (sync.server_base || (await this.repository.countPending(this.storageKey)) > 0) {
      throw failure("resync_required", "server history changed; local replica is preserved", false);
    }
    const checkpoint = ownedBuffer(asUint8Array(checkpointBytes));
    const serverVersionVector = ownedBuffer(asUint8Array(serverVersionVectorBytes));
    const candidate = WasmGraphCore.fromSnapshot(
      this.graphId,
      BigInt(this.replicaId),
      new Uint8Array(checkpoint),
    );
    candidate.resetLocalHistory();
    try {
      this.appliedThrough = await this.repository.replaceHistory(
        this.storageKey,
        checkpoint,
        historyEpoch,
        serverVersionVector,
        new ArrayBuffer(0),
        SCHEMA_VERSION,
        this.clock.now(),
      );
    } catch (error) {
      candidate.free();
      throw error;
    }
    this.currentCore.free();
    this.currentCore = candidate;
    this.push("remote", { type: "remote_imported" });
  }

  private summary(): OpenGraphResponse["summary"] {
    return JSON.parse(this.core.summaryJson());
  }

  private async persistPending(): Promise<{ local_sequence: number; checksum: string }> {
    const pending = this.pending;
    if (!pending) return { local_sequence: 0, checksum: "" };
    const receipt = await this.repository.appendUpdate(
      this.storageKey,
      pending.payload,
      pending.createdAt,
      this.remote ? { base_version_vector: pending.baseVersionVector } : undefined,
    );
    this.push("local", {
      type: "semantic",
      name: pending.semantic,
      command_id: pending.commandId,
    });
    this.push("local", { type: "saved_locally", ...receipt });
    this.pending = undefined;
    this.appliedThrough = Math.max(this.appliedThrough, receipt.local_sequence);
    try {
      await this.maybeCompact();
    } catch {
      // The update is already durable. Maintenance is retried on the next
      // threshold or clean close and must not turn a saved command into an
      // ambiguous dirty write.
    }
    return receipt;
  }

  private async maybeCompact(force = false): Promise<void> {
    if (this.pending) return;
    const metadata = await this.repository.metadata(this.storageKey);
    const uncompacted = await this.repository.updatesAfter(
      this.storageKey,
      metadata.compacted_through,
    );
    const uncompactedBytes = uncompacted.reduce(
      (total, record) => total + record.payload.byteLength,
      0,
    );
    if (
      !force &&
      uncompacted.length < COMPACT_TAIL_UPDATES &&
      uncompactedBytes < COMPACT_TAIL_BYTES
    ) {
      return;
    }
    const through = this.appliedThrough;
    if (through <= metadata.compacted_through) return;
    const checkpoint = ownedBuffer(
      this.remote ? this.core.exportSnapshot() : this.core.exportGcCheckpoint(),
    );
    // Validate the exact bytes before the atomic pointer swap. Recovery never
    // has to discover that a maintenance checkpoint was malformed.
    WasmGraphCore.fromSnapshot(
      this.graphId,
      BigInt(this.replicaId),
      new Uint8Array(checkpoint),
    ).free();
    await this.repository.installCheckpoint(
      this.storageKey,
      checkpoint,
      through,
      SCHEMA_VERSION,
      this.clock.now(),
    );
  }

  private mergeUpdates(records: ResolvedOutboxRecord[]): Uint8Array | undefined {
    const payloads = new Uint8Array(records.reduce((sum, r) => sum + r.payload.byteLength, 0));
    let offset = 0;
    for (const record of records) {
      payloads.set(new Uint8Array(record.payload), offset);
      offset += record.payload.byteLength;
    }
    const lengths = Uint32Array.from(records, (record) => record.payload.byteLength);
    return this.core.mergeUpdates(payloads, lengths);
  }

  private push(source: GraphEvent["source"], kind: GraphEventKind): void {
    this.events.push({ cursor: this.nextCursor++, source, kind });
    while (this.events.length > EVENT_CAPACITY) this.events.shift();
  }
}
