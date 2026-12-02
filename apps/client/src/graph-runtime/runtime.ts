// One open graph in the browser. The Rust runtime owns the policy: the write
// applied but not yet stored, the event ring, recovery, checkpoints, outbox
// frames, remote import order and Base replacement. This class starts each
// operation, lets the executor perform the storage effects Rust asks for, and
// shapes the result for the CorePort. Every method assumes its caller runs it
// alone for this graph; see host.ts.

import { WasmGraphRuntime, WasmRecovery, encodeGraphArchive } from "../wasm/neoseq_core.js";
import { CORE_PORT_VERSION } from "../generated/core-port";
import type {
  CloseGraphResponse,
  CommandResult,
  ExecuteRequest,
  ExecuteResponse,
  OpenGraphRequest,
  OpenGraphResponse,
  QueryRequest,
  QueryResponse,
  ReadOutlineRequest,
  ReadOutlineResponse,
  ReadResponse,
  RecoveryDto,
  SaveStatusDto,
  StorageCapabilitiesDto,
  SubscribeRequest,
  SubscribeResponse,
} from "../generated/core-port";
import type { GraphChanges } from "../core-port/snapshot";
import type { OutboxFrame, RemoteReceipt, SavedReceipt, SyncState } from "../core-port/port";
import type { OutboxMessage } from "../core-worker";
import { normalizeWasmFailure } from "../core-port/wasm-failure";
import { randomUUID } from "@/lib/crypto";
import type { Clock } from "./clock";
import { archiveFailure, asUint8Array, failure, ownedBuffer } from "./errors";
import { drive } from "./executor";
import { graphStorageKey, type GraphRepository } from "./repository";

type Completion =
  | { kind: "saved"; save_status: SaveStatusDto }
  | { kind: "imported"; local_sequence: number; checksum: string; changes: GraphChanges }
  | { kind: "frame"; message_id: string | null }
  | { kind: "closed" | "acknowledged" | "replaced" };

export class GraphRuntime {
  private constructor(
    readonly graphId: string,
    readonly storageKey: string,
    readonly replicaId: number,
    private readonly runtime: WasmGraphRuntime,
    readonly repository: GraphRepository,
    private readonly clock: Clock,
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
    const recovery = new WasmRecovery(
      request.locator.graph_id,
      BigInt(metadata.replica_id),
      metadata.schema_version,
      clock.now(),
    );
    await drive(recovery, repository, storageKey);
    let report: RecoveryDto | undefined;
    try {
      report = JSON.parse(recovery.reportJson()) as RecoveryDto;
    } catch {
      // A failed recovery has no report; finish throws why.
    }
    const core = recovery.finish();
    await repository.normalizeOutbox(storageKey);
    const runtime = new GraphRuntime(
      request.locator.graph_id,
      storageKey,
      metadata.replica_id,
      core,
      repository,
      clock,
    );
    return {
      runtime,
      opened: { summary: runtime.summary(), recovery: report as RecoveryDto },
    };
  }

  /** The live Rust runtime. Exposed for test controls; callers must not drive it. */
  get core(): WasmGraphRuntime {
    return this.runtime;
  }

  /** Rejects work that must not run while an applied update is not durable. */
  requireClean(message: string): void {
    if (this.runtime.isDirty()) throw failure("dirty_unsaved", message, true);
  }

  async execute(request: ExecuteRequest): Promise<ExecuteResponse> {
    if (request.timeout_ms === 0)
      throw failure("command_timeout", "command deadline elapsed before dispatch", true);
    const executed = JSON.parse(
      this.runtime.executeJson(JSON.stringify(request.command), this.clock.now()),
    ) as { result: CommandResult; changes: GraphChanges };
    const completion = await this.complete();
    if (completion.kind !== "saved") throw unexpected(completion);
    return { ...executed, save_status: completion.save_status };
  }

  async retryPending(): Promise<SavedReceipt> {
    this.runtime.retryPending();
    const completion = await this.complete();
    if (completion.kind !== "saved") throw unexpected(completion);
    const status = completion.save_status;
    return status.status === "saved_locally"
      ? status
      : { status: "saved_locally", local_sequence: 0, checksum: "" };
  }

  read(): ReadResponse {
    return { summary: this.summary() };
  }

  readOutline(request: ReadOutlineRequest): ReadOutlineResponse {
    return {
      outline: JSON.parse(this.runtime.outlineSnapshotJson(JSON.stringify(request.owner))),
    };
  }

  query(request: QueryRequest): QueryResponse {
    try {
      return { result: JSON.parse(this.runtime.queryJson(JSON.stringify(request.query))) };
    } catch (error) {
      throw normalizeWasmFailure(error, "invalid_query");
    }
  }

  subscribe(request: SubscribeRequest): SubscribeResponse {
    return JSON.parse(this.runtime.subscribeJson(BigInt(request.after_cursor)));
  }

  /** Checkpoints and lets go of the runtime; refused while a write is pending. */
  async close(): Promise<CloseGraphResponse> {
    this.runtime.close(this.clock.now());
    await this.complete();
    this.runtime.free();
    return { closed: true };
  }

  /** Lets go without maintenance: a tab without the lease never writes storage. */
  release(): void {
    this.runtime.free();
  }

  exportArchive(suggestedName: string): ArrayBuffer {
    this.requireClean("save the pending update before exporting");
    try {
      return ownedBuffer(
        encodeGraphArchive(
          this.runtime.exportSnapshot(),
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
    this.runtime.configureSync();
  }

  async syncState(): Promise<SyncState> {
    const pending = await this.repository.countPending(this.storageKey);
    const metadata = await this.repository.metadata(this.storageKey);
    const sync = await this.repository.syncState(this.storageKey);
    return {
      version_vector: [...this.runtime.versionVector()],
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
    this.runtime.nextFrame();
    const completion = await this.complete();
    if (completion.kind !== "frame") throw unexpected(completion);
    if (!completion.message_id) return null;
    return { message_id: completion.message_id, frame: ownedBuffer(this.runtime.takeFrame()) };
  }

  async acknowledge(messageId: string): Promise<void> {
    this.runtime.acknowledge(messageId);
    await this.complete();
  }

  /** Validates, stores, then applies a server update. */
  async importRemote(payload: ArrayBuffer | Uint8Array): Promise<RemoteReceipt> {
    this.runtime.importRemote(asUint8Array(payload), this.clock.now());
    const completion = await this.complete();
    if (completion.kind !== "imported") throw unexpected(completion);
    return {
      status: "saved_locally",
      local_sequence: completion.local_sequence,
      checksum: completion.checksum,
      changes: completion.changes,
    };
  }

  /** Bootstrap only: adopts the server's checkpoint as this replica's Base. */
  async replaceHistory(
    checkpointBytes: ArrayBuffer | Uint8Array,
    historyEpoch: number,
    serverVersionVectorBytes: ArrayBuffer | Uint8Array,
  ): Promise<void> {
    this.runtime.replaceHistory(
      asUint8Array(checkpointBytes),
      BigInt(historyEpoch),
      asUint8Array(serverVersionVectorBytes),
      this.clock.now(),
    );
    await this.complete();
  }

  private summary(): OpenGraphResponse["summary"] {
    return JSON.parse(this.runtime.summaryJson());
  }

  /** Performs the effects of the operation just started and returns its result. */
  private async complete(): Promise<Completion> {
    await drive(this.runtime, this.repository, this.storageKey);
    return JSON.parse(this.runtime.finish()) as Completion;
  }
}

function unexpected(completion: Completion) {
  return failure("internal", `the runtime finished a ${completion.kind} operation`, false);
}
