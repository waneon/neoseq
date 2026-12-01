import type { Message as SyncMessage } from "../generated/domain";
// GraphSession owns one open graph on behalf of the UI. It serializes
// commands, reconciles state through the CorePort event/read path, and
// exposes an immutable state object for React (useSyncExternalStore).
//
// The UI never holds a mutable replica of pages/blocks/properties. It keeps
// immutable DTOs from the core: a graph summary plus page/tag outlines hydrated
// on demand and refreshed after commands that affect those owners.

import type {
  CorePort,
  CorePortError,
  CommandResult,
  AuthoredQueryRequest,
  QueryResult,
  RecoveryDto,
  StorageCapabilitiesDto,
} from "../generated/core-port";
import { CORE_PORT_VERSION } from "../generated/core-port";
import { trackActivity } from "../lib/activity";
import {
  CorePortFailure,
  type OutboxFrame,
  type SavedReceipt,
  type RemoteReceipt,
  type SyncState,
} from "../core-port/port";
import { graphConnection, subscribeGraphDirectory, type RemoteGraphConnection } from "./directory";
import {
  SyncAgent,
  type LiveState,
  type PeerPresence,
  type RemoteSyncState,
  type SyncAgentPort,
} from "../sync/SyncAgent";
import type { Command } from "./commands";
import { envelope } from "./commands";
import type { GraphChanges, GraphSnapshot, OutlineOwner } from "./snapshot";
import { EMPTY_SNAPSHOT, findBlock, mergeOutline, mergeSummary, outlineOwnerKey } from "./snapshot";
import { applyContentUpdates } from "./content-patch";
import { forgetUnsaved, keepUnsaved, readUnsaved, type UnsavedEdit } from "./unsaved";
import { contentAtoms, contentEditCommand, sameContent } from "../content/content-buffer";
import { acquireLease, type Lease, type LeaseMode } from "./lease";
import { ProvisionalBlockMissing, ProvisionalBlocks } from "./provisional";
import { LOCAL_REPOSITORY_ID } from "../repositories/directory";
import { randomUUID } from "@/lib/crypto";

const COMMAND_TIMEOUT_MS = 10_000;
/** A following tab reloads once the holder's burst of saves pauses. */
const RELOAD_DEBOUNCE_MS = 250;

function savedChannel(repositoryId: string, graphId: string): BroadcastChannel | null {
  return typeof BroadcastChannel === "function"
    ? new BroadcastChannel(`neoseq:graph-saved:${JSON.stringify([repositoryId, graphId])}`)
    : null;
}

export type SaveState =
  | { kind: "saved"; sequence: number }
  | { kind: "saving" }
  | { kind: "unsaved"; code: CorePortError["code"]; message: string; retryable: boolean };

/** Why a ready graph refuses commands. `lease`: another tab of this browser
 * holds the writable lease. `viewer`: the server grants this account read
 * access only. `awaiting_base`: the replica has no server-accepted Base yet
 * and becomes writable once Welcome installs one. */
export type ReadonlyReason = "lease" | "viewer" | "awaiting_base";

export interface SessionState {
  status: "opening" | "ready" | "error" | "closed";
  /** Why this tab may not change the graph; null when it may. */
  readonlyReason: ReadonlyReason | null;
  snapshot: GraphSnapshot;
  save: SaveState;
  capabilities: StorageCapabilitiesDto | null;
  recovery: RecoveryDto | null;
  error: CorePortError | null;
  /** Increments on every authoritative summary or outline refresh. */
  revision: number;
  /** Increments only when canonical graph data may have changed. */
  canonicalRevision: number;
  /** The last canonical publication; hydration and status updates do not replace it. */
  publication: Publication | null;
  hydratedOutlines: ReadonlySet<string>;
  sync: RemoteSyncState;
  live: LiveState;
  presence: ReadonlyMap<string, PeerPresence>;
}

/**
 * One canonical change as the core described it. `changes` is null when the
 * client cannot relate it to the state it last saw (a missed event or a full
 * re-read), so editors must diff instead of following mappings.
 */
export interface Publication {
  origin: "local" | "remote";
  commandId: string | null;
  changes: GraphChanges | null;
}

/** An answer and the exact session state against which its request ran. */
export interface QueryFrame {
  readonly request: AuthoredQueryRequest;
  readonly result: QueryResult;
  readonly canonicalRevision: number;
}

export interface SessionPort extends CorePort {
  retryPending(graphHandle: string): Promise<SavedReceipt>;
  /** Drops a handle without storage maintenance. */
  releaseGraph?(graphHandle: string): Promise<void>;
  storageCapabilities?(graphHandle: string): Promise<StorageCapabilitiesDto>;
  configureSync?(graphHandle: string): Promise<void>;
  syncState?(graphHandle: string): Promise<SyncState>;
  nextSyncFrame?(graphHandle: string): Promise<OutboxFrame | null>;
  acknowledgeOutbox?(graphHandle: string, messageId: string): Promise<void>;
  importRemote?(graphHandle: string, bytes: number[] | ArrayBuffer): Promise<RemoteReceipt>;
  replaceRemote?(
    graphHandle: string,
    checkpoint: number[] | ArrayBuffer,
    historyEpoch: number,
    serverVersionVector: number[],
  ): Promise<void>;
  encodeSyncMessage?(message: SyncMessage): Promise<ArrayBuffer>;
  decodeSyncMessage?(frame: ArrayBuffer): Promise<SyncMessage>;
  terminate?(): void;
}

type Lane = "graph" | "query";
type Job = () => Promise<void>;

function abortReason(signal: AbortSignal): unknown {
  return signal.reason ?? new DOMException("The operation was aborted.", "AbortError");
}

type ReconcileScope =
  | { kind: "summary" }
  /** `summary` is false when the core reports that only these outlines changed. */
  | { kind: "outlines"; owners: readonly OutlineOwner[]; summary: boolean }
  | { kind: "all-hydrated-outlines" };

export class GraphSession {
  private state: SessionState;
  private handle = "";
  private cursor = 0;
  private needsReconcile = false;
  private lease: Lease | null = null;
  /** Everything that decides whether this tab may change the graph. */
  private access: AccessInputs = { lease: "readonly", viewer: false, serverBase: true };
  private opening: Promise<void> | null = null;
  private closing: Promise<void> | null = null;
  private closeRequested = false;
  /** Graph work runs before queries; each lane is first in, first out. */
  private readonly lanes: Record<Lane, Job[]> = { graph: [], query: [] };
  private queue: Promise<void> = Promise.resolve();
  private draining = false;
  private listeners = new Set<() => void>();
  private syncAgent: SyncAgent | null = null;
  private readonly sessionId = `neoseq-client:${tabId()}:${randomUUID()}`;
  private readonly provisional = new ProvisionalBlocks();
  /** Reservations whose blocks the next published snapshot first contains. */
  private unannounced: string[] = [];
  private readonly unsavedSources = new Set<() => UnsavedEdit[]>();
  private unsavedKept = false;
  private unsavedRestored = false;
  private stopFollowing = () => {};
  private stopWatchingRole = () => {};
  private savedAnnouncer: BroadcastChannel | null = null;

  constructor(
    public readonly graphId: string,
    private readonly port: SessionPort,
    private readonly remote: RemoteGraphConnection | null = null,
    public readonly repositoryId: string = LOCAL_REPOSITORY_ID,
  ) {
    this.state = {
      status: "opening",
      readonlyReason: null,
      snapshot: EMPTY_SNAPSHOT,
      save: { kind: "saved", sequence: 0 },
      capabilities: null,
      recovery: null,
      error: null,
      revision: 0,
      canonicalRevision: 0,
      publication: null,
      hydratedOutlines: new Set(),
      sync: remote ? { kind: "pending", count: 0 } : { kind: "local" },
      live: remote ? "connecting" : "local",
      presence: new Map(),
    };
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getState = (): SessionState => this.state;

  open(): Promise<void> {
    if (!this.opening) this.opening = trackActivity(this.openNow());
    return this.opening;
  }

  private async openNow(): Promise<void> {
    try {
      this.lease = await acquireLease(this.locator());
      if (this.closeRequested) return;
      const opened = await this.openReplica();
      if (this.closeRequested) return;
      this.access = {
        lease: this.lease.mode,
        viewer: this.remoteReadonly(),
        serverBase: await this.configureRemote(),
      };
      this.patch({
        status: "ready",
        readonlyReason: readonlyReasonFor(this.access),
        snapshot: mergeSummary(opened.summary),
        capabilities: opened.capabilities ?? null,
        recovery: opened.recovery,
        ...(this.remote && this.lease.mode === "readonly"
          ? { sync: { kind: "local" as const }, live: "local" as const }
          : {}),
      });
      void this.refreshCapabilities().catch(() => undefined);
      // The server can change this account's role while the graph is open.
      if (this.remote) {
        this.stopWatchingRole = subscribeGraphDirectory(() =>
          this.grant({ viewer: this.remoteReadonly() }),
        );
      }
      window.addEventListener("pagehide", this.keepUnsavedNow);
      document.addEventListener("visibilitychange", this.visibilityChanged);
      if (this.lease.mode === "exclusive") this.startWriting();
      else this.followWriter();
    } catch (error) {
      if (!this.closeRequested) {
        this.lease?.release();
        this.lease = null;
        this.patch({ status: "error", error: toPortError(error) });
      }
    }
  }

  private locator() {
    return { repository_id: this.repositoryId, graph_id: this.graphId };
  }

  /** Whether this tab holds the lease, and with it the right to write storage. */
  private get writesStorage(): boolean {
    return this.lease?.mode === "exclusive";
  }

  /** Records a change in what decides access and publishes the result. */
  private grant(inputs: Partial<AccessInputs>): void {
    this.access = { ...this.access, ...inputs };
    const readonlyReason = readonlyReasonFor(this.access);
    if (readonlyReason !== this.state.readonlyReason) this.patch({ readonlyReason });
  }

  /** Whether the server grants this account read access only, as the directory now says. */
  private remoteReadonly(): boolean {
    if (!this.remote) return false;
    const current = graphConnection(this.repositoryId, this.graphId) ?? this.remote;
    return current.role === "viewer" || current.status === "read_only";
  }

  private async openReplica() {
    const opened = await this.port.openGraph({
      contract_version: CORE_PORT_VERSION,
      locator: this.locator(),
      peer_id: randomPeerId(),
    });
    this.handle = opened.graph_handle;
    this.cursor = 0;
    return opened;
  }

  /** Whether the replica has a server-approved Base; a local graph always does. */
  private async configureRemote(): Promise<boolean> {
    if (!this.remote) return true;
    const syncPort = requireSyncPort(this.port);
    await syncPort.configureSync(this.handle);
    // A local replica without a server-approved Base may contain an empty
    // bootstrap document. Keep it immutable until Welcome atomically
    // installs the authoritative checkpoint.
    return (await syncPort.syncState(this.handle)).has_server_base;
  }

  /** The lease holder alone writes storage, so only it replays kept input and syncs. */
  private startWriting(): void {
    this.restoreUnsaved();
    if (!this.remote) return;
    this.syncAgent = new SyncAgent(
      this.graphId,
      this.handle,
      this.sessionId,
      this.remote,
      requireSyncPort(this.port),
      {
        applyRemote: (bytes, current) => this.applyRemote(bytes, current),
        replaceRemote: (checkpoint, historyEpoch, serverVersionVector, current) =>
          this.replaceRemote(checkpoint, historyEpoch, serverVersionVector, current),
        changed: (sync) => this.patch(sync),
      },
    );
    this.syncAgent.start();
  }

  /**
   * A tab without the lease reads what the holder writes: each save the holder
   * announces reloads this replica from storage, and once the holder lets go
   * this tab takes the lease and becomes the writer.
   */
  private followWriter(): void {
    const channel = savedChannel(this.repositoryId, this.graphId);
    let timer: ReturnType<typeof setTimeout> | undefined;
    if (channel) {
      channel.onmessage = () => {
        clearTimeout(timer);
        timer = setTimeout(
          () => void this.enqueue(() => this.reloadNow()).catch(() => undefined),
          RELOAD_DEBOUNCE_MS,
        );
      };
    }
    const waiting = new AbortController();
    this.stopFollowing = () => {
      channel?.close();
      clearTimeout(timer);
      waiting.abort();
    };
    acquireLease(this.locator(), { wait: true, signal: waiting.signal }).then(
      (lease) => {
        if (waiting.signal.aborted || this.closeRequested) {
          lease.release();
          return;
        }
        this.stopFollowing();
        void this.enqueue(() => this.takeOverNow(lease)).catch(() => undefined);
      },
      () => undefined,
    );
  }

  private async reloadNow(): Promise<void> {
    if (this.closeRequested || this.state.status !== "ready") return;
    await this.port.releaseGraph?.(this.handle);
    const opened = await this.openReplica();
    await this.reconcile(this.state.save, { kind: "all-hydrated-outlines" }, true);
    this.patch({ recovery: opened.recovery });
  }

  private async takeOverNow(lease: Lease): Promise<void> {
    if (this.closeRequested) {
      lease.release();
      return;
    }
    this.lease?.release();
    this.lease = lease;
    await this.reloadNow();
    this.grant({ lease: lease.mode, serverBase: await this.configureRemote() });
    this.startWriting();
  }

  /** Tells a tab following this one that storage holds something new. */
  private announceSaved(): void {
    this.savedAnnouncer ??= savedChannel(this.repositoryId, this.graphId);
    this.savedAnnouncer?.postMessage(null);
  }

  /**
   * Executes a domain command. Commands are serialized; the returned promise
   * resolves after the authoritative summary/outline state has been reconciled.
   * `creates` names the provisional id the block this command creates answers to.
   */
  execute(command: Command, creates?: string): Promise<CommandResult> {
    return this.enqueue(() => this.executeNow(command, creates));
  }

  /** Lowers an ephemeral edit only after earlier canonical changes are published. */
  executePrepared(prepare: () => Command | null, creates?: string): Promise<CommandResult | null> {
    return this.enqueue(async () => {
      await this.ensureCurrent();
      let command: Command | null;
      try {
        command = prepare();
      } catch (error) {
        if (creates) this.provisional.settle(creates, null);
        throw error;
      }
      if (command) return this.executeNow(command, creates);
      if (creates) this.provisional.settle(creates, null);
      return null;
    });
  }

  /**
   * Reserves an id for a block a command queued after this call will create.
   * Commands may name it at once; each is sent with the created id in its place.
   */
  reserveBlock(): string {
    return this.provisional.reserve();
  }

  /** The created id behind a provisional one, `undefined` while it is pending,
   * `null` when creation failed. Any other id is returned unchanged. */
  blockId(id: string): string | null | undefined {
    return this.provisional.peek(id);
  }

  /** Settles with the created id behind a provisional one, or null on failure. */
  whenBlockCreated(id: string): Promise<string | null> {
    return this.provisional.whenSettled(id);
  }

  /** The reservation a created block answers to, so views can keep its identity. */
  reservationOf(blockId: string): string | undefined {
    return this.provisional.reservationOf(blockId);
  }

  /**
   * Called inside the notification that first publishes a reserved block, so a
   * view can move its own state to the created id in the same render.
   */
  onBlockCreated(listener: (reservation: string, created: string) => void): () => void {
    return this.provisional.onCreated(listener);
  }

  async refreshCapabilities(): Promise<void> {
    if (this.state.status !== "ready" || !this.port.storageCapabilities) return;
    const handle = this.handle;
    const capabilities = await this.port.storageCapabilities(handle);
    if (this.state.status === "ready" && this.handle === handle) {
      this.patch({ capabilities });
    }
  }

  hydrateOutline(owner: OutlineOwner): Promise<void> {
    if (this.state.hydratedOutlines.has(outlineOwnerKey(owner))) return Promise.resolve();
    return this.enqueue(() => this.hydrateOutlineNow(owner));
  }

  hydratePage(pageId: string): Promise<void> {
    return this.hydrateOutline({ kind: "page", id: pageId });
  }

  /**
   * Hydrates several canonical outlines as one session read. Query entity views use
   * this to resolve a set of block references without publishing one partial UI
   * snapshot per owner. Each unique outline is read once and the immutable
   * client snapshot is replaced once at the end.
   */
  hydrateOutlines(owners: readonly OutlineOwner[]): Promise<void> {
    const unique = new Map(owners.map((owner) => [outlineOwnerKey(owner), owner]));
    const missing = [...unique.values()].filter(
      (owner) => !this.state.hydratedOutlines.has(outlineOwnerKey(owner)),
    );
    if (missing.length === 0) return Promise.resolve();
    return this.enqueue(() => this.hydrateOutlinesNow(missing));
  }

  hydratePages(pageIds: readonly string[]): Promise<void> {
    return this.hydrateOutlines(pageIds.map((id) => ({ kind: "page", id })));
  }

  /** Retries the pending durable write after a storage failure. */
  retry(): Promise<void> {
    return this.enqueue(() => this.retryNow());
  }

  /**
   * Executes against the published derived index after prior mutations settle.
   * Queries wait behind graph work queued before they start, and one aborted
   * before it starts never reaches the core.
   */
  query(query: AuthoredQueryRequest, signal?: AbortSignal): Promise<QueryResult> {
    return this.queryFrame(query, signal).then((frame) => frame.result);
  }

  queryFrame(query: AuthoredQueryRequest, signal?: AbortSignal): Promise<QueryFrame> {
    const request = structuredClone(query);
    return this.enqueue(
      async () => {
        await this.ensureCurrent();
        if (this.state.status !== "ready") {
          throw new CorePortFailure({
            code: "graph_not_open",
            message: "graph is not open",
            retryable: false,
          });
        }
        const canonicalRevision = this.state.canonicalRevision;
        const response = await this.port.query({ graph_handle: this.handle, query: request });
        return { request, result: response.result, canonicalRevision };
      },
      "query",
      signal,
    );
  }

  /**
   * Runs work one item at a time: queued graph work first, then queries. The
   * work counts as application activity until it settles; failures do not
   * stall the queue. Work aborted while it waits is dropped.
   */
  private enqueue<T>(
    work: () => Promise<T>,
    lane: Lane = "graph",
    signal?: AbortSignal,
  ): Promise<T> {
    if (signal?.aborted) return Promise.reject(abortReason(signal));
    const run = new Promise<T>((resolve, reject) => {
      const jobs = this.lanes[lane];
      const drop = () => {
        const index = jobs.indexOf(job);
        if (index < 0) return;
        jobs.splice(index, 1);
        reject(abortReason(signal!));
      };
      const job: Job = () => {
        signal?.removeEventListener("abort", drop);
        return work().then(resolve, reject);
      };
      jobs.push(job);
      signal?.addEventListener("abort", drop, { once: true });
    });
    this.drain();
    return trackActivity(run);
  }

  private drain(): void {
    if (this.draining) return;
    this.draining = true;
    this.queue = (async () => {
      for (;;) {
        const job = this.lanes.graph.shift() ?? this.lanes.query.shift();
        if (!job) break;
        await job();
      }
      this.draining = false;
    })();
  }

  close(): Promise<void> {
    if (!this.closing) this.closing = this.closeNow();
    return this.closing;
  }

  private async closeNow(): Promise<void> {
    this.closeRequested = true;
    this.stopFollowing();
    this.stopWatchingRole();
    this.savedAnnouncer?.close();
    window.removeEventListener("pagehide", this.keepUnsavedNow);
    document.removeEventListener("visibilitychange", this.visibilityChanged);
    this.syncAgent?.stop();
    this.syncAgent = null;
    await this.opening?.catch(() => undefined);
    await this.queue.catch(() => undefined);
    // Closing runs storage maintenance, which belongs to the lease holder alone.
    if (this.handle && this.state.save.kind !== "unsaved" && this.writesStorage) {
      try {
        await this.port.closeGraph({ graph_handle: this.handle });
      } catch {
        // Closing is best-effort; recovery replays the update log on reopen.
      }
    }
    this.lease?.release();
    this.lease = null;
    this.port.terminate?.();
    this.patch({ status: "closed" });
  }

  /** Announces where this session's caret is; `null` withdraws it. */
  publishPresence(
    presence: Omit<PeerPresence, "session_id" | "principal" | "username" | "expires_at"> | null,
  ): void {
    void this.syncAgent?.publishPresence(presence);
  }

  private async executeNow(command: Command, creates?: string): Promise<CommandResult> {
    try {
      return await this.sendCommand(this.resolveProvisional(command), creates);
    } finally {
      // A command that never applied created nothing.
      if (creates && this.provisional.peek(creates) === undefined) {
        this.provisional.settle(creates, null);
      }
    }
  }

  private resolveProvisional(command: Command): Command {
    try {
      return this.provisional.resolveCommand(command);
    } catch (error) {
      if (!(error instanceof ProvisionalBlockMissing)) throw error;
      throw new CorePortFailure({
        code: "target_missing",
        message: error.message,
        retryable: false,
      });
    }
  }

  private async sendCommand(command: Command, creates?: string): Promise<CommandResult> {
    await this.ensureCurrent();
    if (this.state.status !== "ready") {
      const error = new CorePortFailure({
        code: "graph_not_open",
        message: "graph is not open",
        retryable: false,
      });
      throw error;
    }
    if (this.state.readonlyReason) {
      const error = new CorePortFailure({
        code: "read_only",
        message: "this graph is opened read-only in this tab",
        retryable: false,
      });
      throw error;
    }
    // A command rejected before it applies leaves canonical state and the
    // save state it started from untouched, so remember that state here.
    const stableSave = this.state.save;
    let applied: CommandResult | undefined;
    let appliedSave = stableSave;
    this.patch({ save: { kind: "saving" } });
    try {
      const response = await this.port.execute({
        graph_handle: this.handle,
        command: envelope(this.graphId, command),
        timeout_ms: COMMAND_TIMEOUT_MS,
      });
      const result = response.result;
      const status = response.save_status;
      if (status.status === "unchanged") {
        this.patch({ save: stableSave });
        return result;
      }
      const save: SaveState =
        status.status === "saved_locally"
          ? { kind: "saved", sequence: status.local_sequence }
          : { kind: "unsaved", ...status.error };
      applied = result;
      appliedSave = save;
      if (creates) {
        this.provisional.settle(creates, result.created_block);
        this.unannounced.push(creates);
      }
      await this.publishChanges(response.changes, save, {
        origin: "local",
        commandId: result.command_id,
      });
      // Application and durability are independent outcomes. Structural hosts
      // must acknowledge created identities even while exact bytes await retry.
      // The editor adopts canonical identities at local completion. Transport
      // work must not leave its pending projection beside the published tree.
      if (status.status === "saved_locally") {
        this.syncAgent?.wake();
        this.announceSaved();
      }
      return result;
    } catch (error) {
      if (error instanceof CorePortFailure && error.applied) throw error;
      this.patch({ save: appliedSave });
      throw new CorePortFailure(toPortError(error), applied);
    }
  }

  private async publishChanges(
    changes: GraphChanges,
    save: SaveState,
    publication: Omit<Publication, "changes">,
  ): Promise<void> {
    const continuous = await this.consumeEvents(publication.origin);
    if (changes.kind === "content" && continuous) {
      this.patch({
        snapshot: applyContentUpdates(this.state.snapshot, changes.blocks),
        save,
        revision: this.state.revision + 1,
        canonicalRevision: this.state.canonicalRevision + 1,
        publication: { ...publication, changes },
      });
      return;
    }
    const scope: ReconcileScope =
      changes.kind === "refresh" && changes.outlines !== null
        ? { kind: "outlines", owners: changes.outlines, summary: changes.summary }
        : { kind: "all-hydrated-outlines" };
    // A missed event invalidates the mapping from the client's old baseline.
    await this.reconcile(save, scope, true, {
      ...publication,
      changes: continuous ? changes : null,
    });
  }

  private async retryNow(): Promise<void> {
    if (this.state.status !== "ready" || this.state.save.kind !== "unsaved") return;
    this.patch({ save: { kind: "saving" } });
    let saved: SaveState | undefined;
    try {
      const receipt = await this.port.retryPending(this.handle);
      saved = { kind: "saved", sequence: receipt.local_sequence };
      await this.reconcile(saved);
      this.syncAgent?.wake();
    } catch (error) {
      const detail = toPortError(error);
      // A later read or transport failure cannot revoke a durable receipt.
      this.patch({ save: saved ?? { kind: "unsaved", ...detail } });
    }
  }

  private async ensureCurrent(): Promise<void> {
    if (this.needsReconcile) {
      await this.reconcile(this.state.save, { kind: "all-hydrated-outlines" }, true);
    }
  }

  private applyRemote(bytes: number[] | ArrayBuffer, current = () => true): Promise<void> {
    return this.enqueue(async () => {
      if (!current() || this.closeRequested) return;
      const importRemote = this.port.importRemote;
      if (!importRemote) throw new Error("remote import is unavailable");
      const receipt = await importRemote.call(this.port, this.handle, bytes);
      await this.publishChanges(receipt.changes, this.state.save, {
        origin: "remote",
        commandId: null,
      });
      this.announceSaved();
    });
  }

  private replaceRemote(
    checkpoint: number[] | ArrayBuffer,
    historyEpoch: number,
    serverVersionVector: number[],
    current = () => true,
  ): Promise<void> {
    return this.enqueue(async () => {
      if (!current() || this.closeRequested) return;
      const replaceRemote = this.port.replaceRemote;
      if (!replaceRemote) throw new Error("remote history replacement is unavailable");
      await replaceRemote.call(
        this.port,
        this.handle,
        checkpoint,
        historyEpoch,
        serverVersionVector,
      );
      await this.reconcile(this.state.save, { kind: "all-hydrated-outlines" }, true, {
        origin: "remote",
        commandId: null,
        changes: null,
      });
      this.grant({ serverBase: true });
      this.announceSaved();
      this.restoreUnsaved();
    });
  }

  /**
   * Registers input an editor holds before the graph accepts it. The source is
   * read synchronously when the page hides, so it must answer from memory.
   */
  preserveUnsaved(source: () => UnsavedEdit[]): () => void {
    this.unsavedSources.add(source);
    return () => this.unsavedSources.delete(source);
  }

  private keepUnsavedNow = (): void => {
    if (this.state.status !== "ready" || this.state.readonlyReason) return;
    const edits = [...this.unsavedSources].flatMap((source) => source());
    keepUnsaved(this.repositoryId, this.graphId, edits);
    this.unsavedKept = edits.length > 0;
  };

  // A page that comes back owns its input again; its editors keep saving it.
  private visibilityChanged = (): void => {
    if (document.visibilityState === "hidden") this.keepUnsavedNow();
    else if (this.unsavedKept) {
      forgetUnsaved(this.repositoryId, this.graphId);
      this.unsavedKept = false;
    }
  };

  /** Replays input a previous page kept, once this tab may write. */
  private restoreUnsaved(): void {
    if (this.unsavedRestored || this.state.readonlyReason) return;
    this.unsavedRestored = true;
    const edits = readUnsaved(this.repositoryId, this.graphId);
    if (edits.length === 0) return;
    void this.enqueue(async () => {
      for (const edit of edits) {
        try {
          const command = edit.kind === "command" ? edit.command : await this.resumeContent(edit);
          if (command) await this.executeNow(command);
        } catch (error) {
          console.warn("an edit kept from a closed page was not restored", error);
        }
      }
      forgetUnsaved(this.repositoryId, this.graphId);
    }).catch(() => undefined);
  }

  private async resumeContent(
    edit: Extract<UnsavedEdit, { kind: "content" }>,
  ): Promise<Command | null> {
    const { outline } = await this.port.readOutline({
      graph_handle: this.handle,
      owner: edit.owner,
    });
    const block = findBlock(outline, edit.block_id);
    if (!block) return null;
    const current = contentAtoms(block.content);
    const known = edit.bases.some((base) => sameContent(contentAtoms(base), current));
    return known
      ? contentEditCommand(edit.owner, edit.block_id, block.content, edit.content)
      : null;
  }

  private async hydrateOutlineNow(owner: OutlineOwner): Promise<void> {
    const key = outlineOwnerKey(owner);
    if (this.state.status !== "ready" || this.state.hydratedOutlines.has(key)) return;
    const response = await this.port.readOutline({ graph_handle: this.handle, owner });
    const hydratedOutlines = new Set(this.state.hydratedOutlines);
    hydratedOutlines.add(key);
    this.patch({
      snapshot: mergeOutline(this.state.snapshot, response.outline),
      hydratedOutlines,
      revision: this.state.revision + 1,
    });
  }

  private async hydrateOutlinesNow(owners: readonly OutlineOwner[]): Promise<void> {
    if (this.state.status !== "ready") return;
    const missing = owners.filter(
      (owner) =>
        outlineExists(this.state.snapshot, owner) &&
        !this.state.hydratedOutlines.has(outlineOwnerKey(owner)),
    );
    if (missing.length === 0) return;

    // Reads do not depend on each other: send them together rather than paying
    // a worker round trip per owner.
    const responses = await Promise.all(
      missing.map((owner) => this.port.readOutline({ graph_handle: this.handle, owner })),
    );
    let snapshot = this.state.snapshot;
    for (const response of responses) snapshot = mergeOutline(snapshot, response.outline);
    const hydratedOutlines = new Set(this.state.hydratedOutlines);
    for (const owner of missing) hydratedOutlines.add(outlineOwnerKey(owner));
    this.patch({ snapshot, hydratedOutlines, revision: this.state.revision + 1 });
  }

  /** Drains events, refreshes graph metadata, then rehydrates the command's impact scope. */
  private async reconcile(
    save: SaveState,
    scope: ReconcileScope = { kind: "summary" },
    canonicalChanged = false,
    publication: Publication | null = null,
  ): Promise<void> {
    if (this.needsReconcile) {
      scope = { kind: "all-hydrated-outlines" };
      canonicalChanged = true;
      publication = publication && { ...publication, changes: null };
    }
    this.needsReconcile = true;
    try {
      const batch = await this.port.subscribe({
        graph_handle: this.handle,
        after_cursor: this.cursor,
      });
      this.cursor = batch.next_cursor;
    } catch {
      // A failed event poll falls through to the authoritative re-read below.
    }
    let snapshot =
      scope.kind === "outlines" && !scope.summary
        ? this.state.snapshot
        : mergeSummary(
            (await this.port.read({ graph_handle: this.handle })).summary,
            this.state.snapshot,
          );
    const ownersToRead =
      scope.kind === "all-hydrated-outlines"
        ? [...this.state.hydratedOutlines].map((key) => parseOutlineKey(key, snapshot))
        : scope.kind === "outlines"
          ? scope.owners.filter((owner) => this.state.hydratedOutlines.has(outlineOwnerKey(owner)))
          : [];
    for (const owner of ownersToRead) {
      if (!outlineExists(snapshot, owner)) continue;
      const response = await this.port.readOutline({ graph_handle: this.handle, owner });
      snapshot = mergeOutline(snapshot, response.outline);
    }
    const hydratedOutlines = new Set(
      [...this.state.hydratedOutlines].filter((key) =>
        outlineExists(snapshot, parseOutlineKey(key, snapshot)),
      ),
    );
    for (const owner of ownersToRead) {
      if (outlineExists(snapshot, owner)) hydratedOutlines.add(outlineOwnerKey(owner));
    }
    this.needsReconcile = false;
    this.patch({
      snapshot,
      hydratedOutlines,
      save,
      revision: this.state.revision + 1,
      canonicalRevision: canonicalChanged
        ? this.state.canonicalRevision + 1
        : this.state.canonicalRevision,
      publication: canonicalChanged ? publication : this.state.publication,
    });
  }

  /**
   * Advances the event cursor over the publication being made. False when the
   * events since the last publication include anything this one does not
   * account for (a reported gap, or a change from the other origin), so its
   * mappings no longer start from the client's state.
   */
  private async consumeEvents(origin: Publication["origin"]): Promise<boolean> {
    try {
      const batch = await this.port.subscribe({
        graph_handle: this.handle,
        after_cursor: this.cursor,
      });
      if (batch.resync_required || batch.events.some((event) => event.source !== origin)) {
        return false;
      }
      this.cursor = batch.next_cursor;
      return true;
    } catch {
      return false;
    }
  }

  private patch(partial: Partial<SessionState>): void {
    this.state = { ...this.state, ...partial };
    // A created block is announced in the very notification that first shows
    // it, so no observer sees the block without knowing what it replaced.
    if (partial.snapshot && this.unannounced.length) {
      for (const id of this.unannounced.splice(0)) this.provisional.announce(id);
    }
    for (const listener of this.listeners) listener();
  }
}

function parseOutlineKey(key: string, snapshot: GraphSnapshot): OutlineOwner {
  const separator = key.indexOf(":");
  const kind = key.slice(0, separator);
  const id = key.slice(separator + 1);
  if (kind !== "document" || !id) {
    throw new Error(`invalid outline key: ${key}`);
  }
  return { kind: snapshot.tags.some((tag) => tag.id === id) ? "tag" : "page", id };
}

function outlineExists(snapshot: GraphSnapshot, owner: OutlineOwner): boolean {
  return (
    snapshot.pages.some((page) => page.id === owner.id) ||
    snapshot.tags.some((tag) => tag.id === owner.id)
  );
}

function randomPeerId(): number {
  // A 53-bit bootstrap suggestion. The repository persists the first value for
  // this graph and ignores later runtime suggestions.
  const words = crypto.getRandomValues(new Uint32Array(2));
  return (words[0] & 0x1fffff) * 0x1_0000_0000 + words[1] || 1;
}

const TAB_ID_KEY = "neoseq.tab-id.v1";

function tabId(): string {
  const existing = sessionStorage.getItem(TAB_ID_KEY);
  if (existing) return existing;
  const value = randomUUID();
  sessionStorage.setItem(TAB_ID_KEY, value);
  return value;
}

interface AccessInputs {
  /** Whether this tab holds the graph's writable lease in this browser. */
  lease: LeaseMode;
  /** Whether the server grants this account read access only. */
  viewer: boolean;
  /** Whether the replica holds a Base the server accepted; a local graph always does. */
  serverBase: boolean;
}

/** The one place the three read-only causes are ranked: the server's word
 * about the account, then this browser's lease, then a replica still waiting
 * for its first server Base. */
function readonlyReasonFor(access: AccessInputs): ReadonlyReason | null {
  if (access.viewer) return "viewer";
  if (access.lease === "readonly") return "lease";
  return access.serverBase ? null : "awaiting_base";
}

type RequiredSyncPort = SessionPort &
  SyncAgentPort & {
    configureSync(graphHandle: string): Promise<void>;
    importRemote(graphHandle: string, bytes: number[] | ArrayBuffer): Promise<RemoteReceipt>;
    replaceRemote(
      graphHandle: string,
      checkpoint: number[] | ArrayBuffer,
      historyEpoch: number,
      serverVersionVector: number[],
    ): Promise<void>;
  };

function requireSyncPort(port: SessionPort): RequiredSyncPort {
  const methods = [
    "configureSync",
    "syncState",
    "nextSyncFrame",
    "acknowledgeOutbox",
    "importRemote",
    "replaceRemote",
    "encodeSyncMessage",
    "decodeSyncMessage",
  ] as const;
  for (const method of methods) {
    if (typeof port[method] !== "function") {
      throw new Error(`remote graph requires ${method}`);
    }
  }
  return port as RequiredSyncPort;
}

function toPortError(error: unknown): CorePortError {
  if (error instanceof CorePortFailure) return error.detail;
  return {
    code: "internal",
    message: error instanceof Error ? error.message : String(error),
    retryable: false,
  };
}
