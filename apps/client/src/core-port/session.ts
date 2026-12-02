// GraphSession owns one open graph on behalf of the UI. It composes the parts
// that each own one concern:
//
// - `Replica`: the replica's lifecycle, its lease, and who may write it.
// - `JobQueue`: the order in which work reaches the core.
// - `SnapshotPublisher`: the snapshot the core's answers publish.
// - `UnsavedLedger`: input kept across a page that goes away.
// - `ProvisionalBlocks`: ids of blocks queued commands will create.
//
// What remains here is the work those parts carry out together: running a
// command and publishing its outcome, importing what the sync agent receives,
// and replaying kept input.
//
// The UI never holds a mutable replica of pages/blocks/properties. It keeps
// immutable DTOs from the core: a graph summary plus page/tag outlines hydrated
// on demand and refreshed after commands that affect those owners.

import type {
  CommandResult,
  AuthoredQueryRequest,
  QueryResult,
  OpenGraphResponse,
} from "../generated/core-port";
import {
  CorePortFailure,
  requireRemotePort,
  toPortError,
  type SessionPort,
} from "../core-port/port";
import type { RemoteGraphConnection } from "./directory";
import { SyncAgent, type PeerPresence } from "../sync/SyncAgent";
import type { Command } from "./commands";
import { envelope } from "./commands";
import type { OutlineOwner } from "./snapshot";
import { findBlock, mergeSummary, outlineOwnerKey } from "./snapshot";
import { UnsavedLedger, type UnsavedEdit } from "./unsaved";
import { contentAtoms, contentEditCommand, sameContent } from "../content/content-buffer";
import { ProvisionalBlockMissing, ProvisionalBlocks } from "./provisional";
import { JobQueue, type Lane } from "./job-queue";
import { Replica } from "./replica";
import { SnapshotPublisher } from "./snapshot-publisher";
import { SessionStore, type SaveState, type SessionState } from "./session-state";
import { LOCAL_REPOSITORY_ID } from "../repositories/directory";
import { randomUUID } from "@/lib/crypto";

export type { SessionPort } from "../core-port/port";
export type { Publication, ReadonlyReason, SaveState, SessionState } from "./session-state";

const COMMAND_TIMEOUT_MS = 10_000;

/** An answer and the exact session state against which its request ran. */
export interface QueryFrame {
  readonly request: AuthoredQueryRequest;
  readonly result: QueryResult;
  readonly canonicalRevision: number;
}

export class GraphSession {
  private readonly sessionId = `neoseq-client:${tabId()}:${randomUUID()}`;
  private readonly provisional = new ProvisionalBlocks();
  private readonly store: SessionStore;
  private readonly jobs = new JobQueue();
  private readonly snapshots: SnapshotPublisher;
  private readonly unsaved: UnsavedLedger;
  private readonly replica: Replica;

  constructor(
    public readonly graphId: string,
    private readonly port: SessionPort,
    private readonly remote: RemoteGraphConnection | null = null,
    public readonly repositoryId: string = LOCAL_REPOSITORY_ID,
  ) {
    this.store = new SessionStore(remote !== null, () => this.provisional.announceSettled());
    this.snapshots = new SnapshotPublisher(port, this.store, () => this.replica.handle);
    this.unsaved = new UnsavedLedger(
      repositoryId,
      graphId,
      () => this.state.status === "ready" && this.state.readonlyReason === null,
    );
    this.replica = new Replica(repositoryId, graphId, port, remote, this.store, {
      serialize: (work) => this.enqueue(work),
      idle: () => this.jobs.idle(),
      opened: (opened, writer) => this.opened(opened, writer),
      ready: () => {
        void this.refreshCapabilities().catch(() => undefined);
        this.unsaved.attach();
      },
      reopened: () => this.snapshots.reopened(),
      writable: () => this.restoreUnsaved(),
      connect: (handle) => this.connect(handle),
      closing: () => this.unsaved.detach(),
    });
  }

  subscribe = (listener: () => void): (() => void) => this.store.subscribe(listener);

  getState = (): SessionState => this.store.state;

  open(): Promise<void> {
    return this.replica.open();
  }

  close(): Promise<void> {
    return this.replica.close();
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
      await this.snapshots.ensureCurrent();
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
    const handle = this.replica.handle;
    const capabilities = await this.port.storageCapabilities(handle);
    if (this.state.status === "ready" && this.replica.handle === handle) {
      this.store.patch({ capabilities });
    }
  }

  hydrateOutline(owner: OutlineOwner): Promise<void> {
    if (this.state.hydratedOutlines.has(outlineOwnerKey(owner))) return Promise.resolve();
    return this.enqueue(() => this.snapshots.hydrate(owner));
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
    return this.enqueue(() => this.snapshots.hydrateAll(missing));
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
        await this.snapshots.ensureCurrent();
        if (this.state.status !== "ready") throw notOpen();
        const canonicalRevision = this.state.canonicalRevision;
        const response = await this.port.query({
          graph_handle: this.replica.handle,
          query: request,
        });
        return { request, result: response.result, canonicalRevision };
      },
      "query",
      signal,
    );
  }

  /** Announces where this session's caret is; `null` withdraws it. */
  publishPresence(
    presence: Omit<PeerPresence, "session_id" | "principal" | "username" | "expires_at"> | null,
  ): void {
    void this.replica.sync?.publishPresence(presence);
  }

  /**
   * Registers input an editor holds before the graph accepts it. The source is
   * read synchronously when the page hides, so it must answer from memory.
   */
  preserveUnsaved(source: () => UnsavedEdit[]): () => void {
    return this.unsaved.add(source);
  }

  private get state(): SessionState {
    return this.store.state;
  }

  private enqueue<T>(work: () => Promise<T>, lane?: Lane, signal?: AbortSignal): Promise<T> {
    return this.jobs.run(work, lane, signal);
  }

  /** What a newly opened replica shows: its summary, and no sync while another tab writes. */
  private opened(opened: OpenGraphResponse, writer: boolean): Partial<SessionState> {
    return {
      snapshot: mergeSummary(opened.summary),
      ...(this.remote && !writer
        ? { sync: { kind: "local" as const }, live: "local" as const }
        : {}),
    };
  }

  private connect(handle: string): SyncAgent {
    return new SyncAgent(
      this.graphId,
      handle,
      this.sessionId,
      this.remote!,
      requireRemotePort(this.port),
      {
        applyRemote: (bytes, current) => this.applyRemote(bytes, current),
        replaceRemote: (checkpoint, historyEpoch, serverVersionVector, current) =>
          this.replaceRemote(checkpoint, historyEpoch, serverVersionVector, current),
        changed: (sync) => this.store.patch(sync),
      },
    );
  }

  /** Storage holds something new: the transport and any following tab should know. */
  private stored(): void {
    this.replica.sync?.wake();
    this.replica.announceSaved();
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
    await this.snapshots.ensureCurrent();
    if (this.state.status !== "ready") throw notOpen();
    if (this.state.readonlyReason) {
      throw new CorePortFailure({
        code: "read_only",
        message: "this graph is opened read-only in this tab",
        retryable: false,
      });
    }
    // A command rejected before it applies leaves canonical state and the
    // save state it started from untouched, so remember that state here.
    const stableSave = this.state.save;
    let applied: CommandResult | undefined;
    let appliedSave = stableSave;
    this.store.patch({ save: { kind: "saving" } });
    try {
      const response = await this.port.execute({
        graph_handle: this.replica.handle,
        command: envelope(this.graphId, command),
        timeout_ms: COMMAND_TIMEOUT_MS,
      });
      const result = response.result;
      const status = response.save_status;
      if (status.status === "unchanged") {
        this.store.patch({ save: stableSave });
        return result;
      }
      const save: SaveState =
        status.status === "saved_locally"
          ? { kind: "saved", sequence: status.local_sequence }
          : { kind: "unsaved", ...status.error };
      applied = result;
      appliedSave = save;
      if (creates) this.provisional.settle(creates, result.created_block);
      await this.snapshots.publish(response.changes, save, {
        origin: "local",
        commandId: result.command_id,
      });
      // Application and durability are independent outcomes. Structural hosts
      // must acknowledge created identities even while exact bytes await retry.
      // The editor adopts canonical identities at local completion. Transport
      // work must not leave its pending projection beside the published tree.
      if (status.status === "saved_locally") this.stored();
      return result;
    } catch (error) {
      if (error instanceof CorePortFailure && error.applied) throw error;
      this.store.patch({ save: appliedSave });
      throw new CorePortFailure(toPortError(error), applied);
    }
  }

  private async retryNow(): Promise<void> {
    if (this.state.status !== "ready" || this.state.save.kind !== "unsaved") return;
    this.store.patch({ save: { kind: "saving" } });
    let saved: SaveState | undefined;
    try {
      const receipt = await this.port.retryPending(this.replica.handle);
      saved = { kind: "saved", sequence: receipt.local_sequence };
      await this.snapshots.saved(saved);
      this.replica.sync?.wake();
    } catch (error) {
      const detail = toPortError(error);
      // A later read or transport failure cannot revoke a durable receipt.
      this.store.patch({ save: saved ?? { kind: "unsaved", ...detail } });
    }
  }

  // The sync agent's delegate. Remote changes run on the graph lane like commands.

  private applyRemote(bytes: number[] | ArrayBuffer, current = () => true): Promise<void> {
    return this.enqueue(async () => {
      if (!current() || this.replica.closing) return;
      const importRemote = this.port.importRemote;
      if (!importRemote) throw new Error("remote import is unavailable");
      const receipt = await importRemote.call(this.port, this.replica.handle, bytes);
      await this.snapshots.publish(receipt.changes, this.state.save, {
        origin: "remote",
        commandId: null,
      });
      this.replica.announceSaved();
    });
  }

  private replaceRemote(
    checkpoint: number[] | ArrayBuffer,
    historyEpoch: number,
    serverVersionVector: number[],
    current = () => true,
  ): Promise<void> {
    return this.enqueue(async () => {
      if (!current() || this.replica.closing) return;
      const replaceRemote = this.port.replaceRemote;
      if (!replaceRemote) throw new Error("remote history replacement is unavailable");
      await replaceRemote.call(
        this.port,
        this.replica.handle,
        checkpoint,
        historyEpoch,
        serverVersionVector,
      );
      await this.snapshots.replaced();
      this.replica.announceSaved();
      this.replica.acceptServerBase();
    });
  }

  /** Replays input a previous page kept, the first time this tab may write. */
  private restoreUnsaved(): void {
    const edits = this.unsaved.takeKept();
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
      this.unsaved.forgetKept();
    }).catch(() => undefined);
  }

  private async resumeContent(
    edit: Extract<UnsavedEdit, { kind: "content" }>,
  ): Promise<Command | null> {
    const { outline } = await this.port.readOutline({
      graph_handle: this.replica.handle,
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
}

function notOpen(): CorePortFailure {
  return new CorePortFailure({
    code: "graph_not_open",
    message: "graph is not open",
    retryable: false,
  });
}

const TAB_ID_KEY = "neoseq.tab-id.v1";

function tabId(): string {
  const existing = sessionStorage.getItem(TAB_ID_KEY);
  if (existing) return existing;
  const value = randomUUID();
  sessionStorage.setItem(TAB_ID_KEY, value);
  return value;
}
