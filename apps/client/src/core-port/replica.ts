// The replica a session has open, from opening to closed, and everything that
// decides whether this tab may change it.
//
// Each browser tab runs its own Worker over one storage, so exactly one tab
// holds a graph's writable lease and writes. A tab opened without it follows:
// every save the holder announces reloads its replica from storage, and once
// the holder lets go, the follower takes the lease over and writes.
//
//   opening ─┬─▶ writing ──────────────────▶ closing ─▶ closed
//            ├─▶ following ─▶ writing ──────▶ ▲
//            └─▶ failed ────────────────────▶ ┘
//
// Every phase may move to closing, and a follower that cannot reopen its
// replica fails. Closing waits for queued work, which still runs against the
// open replica, then releases what the phases held.

import type { OpenGraphResponse } from "../generated/core-port";
import { CORE_PORT_VERSION } from "../generated/core-port";
import { trackActivity } from "../lib/activity";
import type { SyncAgent } from "../sync/SyncAgent";
import { graphConnection, subscribeGraphDirectory, type RemoteGraphConnection } from "./directory";
import { acquireLease, type Lease } from "./lease";
import { requireRemotePort, toPortError, type SessionPort } from "./port";
import type { ReadonlyReason, SessionState, SessionStore } from "./session-state";

/** A following tab reloads once the holder's burst of saves pauses. */
const RELOAD_DEBOUNCE_MS = 250;

type Phase =
  | { kind: "opening" }
  /** Reads what the holder writes. `unfollow` stops listening and waiting for the lease. */
  | { kind: "following"; unfollow(): void }
  /** Holds the lease. `sync` is the transport of a remote graph. */
  | { kind: "writing"; sync: SyncAgent | null }
  | { kind: "failed" }
  | { kind: "closing" }
  | { kind: "closed" };

/** What the replica needs from the session it serves. */
export interface ReplicaHost {
  /** Runs work on the session's graph lane. */
  serialize(work: () => Promise<void>): Promise<void>;
  /** Settles once the session's queued work has run. */
  idle(): Promise<void>;
  /** What a newly opened replica shows besides its status and access. */
  opened(response: OpenGraphResponse, writer: boolean): Partial<SessionState>;
  /** Called once the opened graph is published as ready. */
  ready(): void;
  /** Republishes the graph after the replica was opened again from storage. */
  reopened(): Promise<void>;
  /** This tab may change the graph. Called again after each grant that keeps it so. */
  writable(): void;
  /** The transport of the remote graph this tab starts writing. */
  connect(handle: string): SyncAgent;
  /** Called as closing begins. */
  closing(): void;
}

/** What decides access besides the lease. */
interface AccessInputs {
  /** Whether the server grants this account read access only. */
  viewer: boolean;
  /** Whether the replica holds a Base the server accepted; a local graph always does. */
  serverBase: boolean;
}

export class Replica {
  private phase: Phase = { kind: "opening" };
  private lease: Lease | null = null;
  private access: AccessInputs = { viewer: false, serverBase: true };
  private currentHandle = "";
  private opening: Promise<void> | null = null;
  private closed: Promise<void> | null = null;
  private stopWatchingRole = () => {};
  private announcer: BroadcastChannel | null = null;

  constructor(
    private readonly repositoryId: string,
    private readonly graphId: string,
    private readonly port: SessionPort,
    private readonly remote: RemoteGraphConnection | null,
    private readonly store: SessionStore,
    private readonly host: ReplicaHost,
  ) {}

  /** The core's handle for the open replica; it changes when a follower reloads. */
  get handle(): string {
    return this.currentHandle;
  }

  /** The transport while this tab writes a remote graph. */
  get sync(): SyncAgent | null {
    return this.phase.kind === "writing" ? this.phase.sync : null;
  }

  /** Whether the session is closing, so work arriving now should not start. */
  get closing(): boolean {
    return this.phase.kind === "closing" || this.phase.kind === "closed";
  }

  open(): Promise<void> {
    this.opening ??= trackActivity(this.openNow());
    return this.opening;
  }

  close(): Promise<void> {
    this.closed ??= this.closeNow();
    return this.closed;
  }

  /** Tells a tab following this one that storage holds something new. */
  announceSaved(): void {
    this.announcer ??= savedChannel(this.repositoryId, this.graphId);
    this.announcer?.postMessage(null);
  }

  /** Records that the replica now holds a Base the server accepted. */
  acceptServerBase(): void {
    this.grant({ serverBase: true });
  }

  private async openNow(): Promise<void> {
    try {
      this.lease = await acquireLease(this.locator());
      if (!this.is("opening")) return;
      const opened = await this.openReplica();
      if (!this.is("opening")) return;
      const serverBase = await this.configureRemote();
      if (!this.is("opening")) return;
      this.access = { viewer: this.remoteReadonly(), serverBase };
      const writer = this.lease.mode === "exclusive";
      this.store.patch({
        status: "ready",
        readonlyReason: readonlyReasonFor(writer, this.access),
        capabilities: opened.capabilities ?? null,
        recovery: opened.recovery,
        ...this.host.opened(opened, writer),
      });
      // The server can change this account's role while the graph is open.
      if (this.remote) {
        this.stopWatchingRole = subscribeGraphDirectory(() =>
          this.grant({ viewer: this.remoteReadonly() }),
        );
      }
      this.host.ready();
      if (writer) this.write();
      else this.follow();
    } catch (error) {
      if (this.is("opening")) this.fail(error);
    }
  }

  private async closeNow(): Promise<void> {
    this.enter({ kind: "closing" });
    this.stopWatchingRole();
    this.host.closing();
    await this.opening?.catch(() => undefined);
    await this.host.idle();
    // Closing runs storage maintenance, which belongs to the lease holder alone.
    if (
      this.currentHandle &&
      this.lease?.mode === "exclusive" &&
      this.store.state.save.kind !== "unsaved"
    ) {
      try {
        await this.port.closeGraph({ graph_handle: this.currentHandle });
      } catch {
        // Closing is best-effort; recovery replays the update log on reopen.
      }
    }
    this.announcer?.close();
    this.lease?.release();
    this.lease = null;
    this.port.terminate?.();
    this.enter({ kind: "closed" });
    this.store.patch({ status: "closed" });
  }

  /** Starts writing: the lease holder alone writes storage, so only it syncs. */
  private write(): void {
    if (this.closing) return;
    const sync = this.remote ? this.host.connect(this.currentHandle) : null;
    this.enter({ kind: "writing", sync });
    sync?.start();
    this.grant({});
  }

  private follow(): void {
    const channel = savedChannel(this.repositoryId, this.graphId);
    const waiting = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    this.enter({
      kind: "following",
      unfollow: () => {
        channel?.close();
        clearTimeout(timer);
        waiting.abort();
      },
    });
    if (channel) {
      channel.onmessage = () => {
        clearTimeout(timer);
        timer = setTimeout(
          () => void this.host.serialize(() => this.reload()).catch(() => undefined),
          RELOAD_DEBOUNCE_MS,
        );
      };
    }
    acquireLease(this.locator(), { wait: true, signal: waiting.signal }).then(
      (lease) => {
        if (!this.is("following")) {
          lease.release();
          return;
        }
        void this.host.serialize(() => this.takeOver(lease)).catch(() => undefined);
      },
      () => undefined,
    );
  }

  private async reload(): Promise<void> {
    if (this.is("following")) await this.reopen();
  }

  private async takeOver(lease: Lease): Promise<void> {
    if (!this.is("following")) {
      lease.release();
      return;
    }
    this.lease?.release();
    this.lease = lease;
    if (!(await this.reopen())) return;
    let serverBase: boolean;
    try {
      serverBase = await this.configureRemote();
    } catch (error) {
      if (this.is("following")) this.fail(error);
      return;
    }
    // A session closing meanwhile releases the lease it now holds.
    if (!this.is("following")) return;
    this.access = { ...this.access, serverBase };
    this.write();
  }

  /**
   * Opens the replica again from what storage holds now. False when the
   * replica could not be opened, which fails a session that still follows.
   */
  private async reopen(): Promise<boolean> {
    let opened: OpenGraphResponse;
    try {
      await this.port.releaseGraph?.(this.currentHandle);
      opened = await this.openReplica();
    } catch (error) {
      if (this.is("following")) this.fail(error);
      return false;
    }
    // A failed read leaves the publisher stale; it recovers before the next command.
    await this.host.reopened().catch(() => undefined);
    this.store.patch({ recovery: opened.recovery });
    return true;
  }

  /** Gives up the replica and its lease, so another tab can write. */
  private fail(error: unknown): void {
    this.enter({ kind: "failed" });
    this.lease?.release();
    this.lease = null;
    this.store.patch({ status: "error", error: toPortError(error) });
  }

  private enter(next: Phase): void {
    const previous = this.phase;
    this.phase = next;
    if (previous.kind === "following") previous.unfollow();
    if (previous.kind === "writing") previous.sync?.stop();
  }

  private is(kind: Phase["kind"]): boolean {
    return this.phase.kind === kind;
  }

  /** Records a change in what decides access and publishes the result. */
  private grant(inputs: Partial<AccessInputs>): void {
    this.access = { ...this.access, ...inputs };
    if (this.closing) return;
    const writer = this.is("writing");
    const readonlyReason = readonlyReasonFor(writer, this.access);
    if (readonlyReason !== this.store.state.readonlyReason) this.store.patch({ readonlyReason });
    if (writer && readonlyReason === null) this.host.writable();
  }

  /** Whether the server grants this account read access only, as the directory now says. */
  private remoteReadonly(): boolean {
    if (!this.remote) return false;
    const current = graphConnection(this.repositoryId, this.graphId) ?? this.remote;
    return current.role === "viewer" || current.status === "read_only";
  }

  private locator() {
    return { repository_id: this.repositoryId, graph_id: this.graphId };
  }

  private async openReplica(): Promise<OpenGraphResponse> {
    const opened = await this.port.openGraph({
      contract_version: CORE_PORT_VERSION,
      locator: this.locator(),
      peer_id: randomPeerId(),
    });
    this.currentHandle = opened.graph_handle;
    return opened;
  }

  /** Whether the replica has a server-approved Base; a local graph always does. */
  private async configureRemote(): Promise<boolean> {
    if (!this.remote) return true;
    const port = requireRemotePort(this.port);
    await port.configureSync(this.currentHandle);
    // A local replica without a server-approved Base may contain an empty
    // bootstrap document. Keep it immutable until Welcome atomically
    // installs the authoritative checkpoint.
    return (await port.syncState(this.currentHandle)).has_server_base;
  }
}

/** The one place the read-only causes are ranked: the server's word about the
 * account, then this browser's lease, then a replica still waiting for its
 * first server Base. */
function readonlyReasonFor(writer: boolean, access: AccessInputs): ReadonlyReason | null {
  if (access.viewer) return "viewer";
  if (!writer) return "lease";
  return access.serverBase ? null : "awaiting_base";
}

function savedChannel(repositoryId: string, graphId: string): BroadcastChannel | null {
  return typeof BroadcastChannel === "function"
    ? new BroadcastChannel(`neoseq:graph-saved:${JSON.stringify([repositoryId, graphId])}`)
    : null;
}

function randomPeerId(): number {
  // A 53-bit bootstrap suggestion. The repository persists the first value for
  // this graph and ignores later runtime suggestions.
  const words = crypto.getRandomValues(new Uint32Array(2));
  return (words[0] & 0x1fffff) * 0x1_0000_0000 + words[1] || 1;
}
