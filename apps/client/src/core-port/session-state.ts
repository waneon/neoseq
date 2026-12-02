// The immutable state a GraphSession shows the UI, and the one cell that holds
// it. Every part of the session writes through `patch`, so React sees one
// object per change (useSyncExternalStore).

import type { CorePortError, RecoveryDto, StorageCapabilitiesDto } from "../generated/core-port";
import type { LiveState, PeerPresence, RemoteSyncState } from "../sync/SyncAgent";
import type { GraphChanges, GraphSnapshot } from "./snapshot";
import { EMPTY_SNAPSHOT } from "./snapshot";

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

export class SessionStore {
  private current: SessionState;
  private readonly listeners = new Set<() => void>();

  /** `published` runs inside every notification that carries a new snapshot,
   * before any listener sees it. */
  constructor(
    remote: boolean,
    private readonly published: () => void,
  ) {
    this.current = {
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

  get state(): SessionState {
    return this.current;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  patch(partial: Partial<SessionState>): void {
    this.current = { ...this.current, ...partial };
    if (partial.snapshot) this.published();
    for (const listener of this.listeners) listener();
  }
}
