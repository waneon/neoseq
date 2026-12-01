// What the graph session needs from a CorePort adapter beyond the portable
// contract: how a failure is reported, and the receipts of durable writes and
// sync frames. The browser Worker and the test port both speak these.

import type { CommandResult, CorePortError } from "../generated/core-port";
import type { GraphChanges } from "./snapshot";

/**
 * A CorePort operation that failed. `applied` is set when a command changed the
 * graph before a later step (saving, reading its publication) failed, so the
 * caller can keep what the command created.
 */
export class CorePortFailure extends Error {
  constructor(
    public readonly detail: CorePortError,
    public readonly applied?: CommandResult,
  ) {
    super(detail.message);
  }
}

export interface SavedReceipt {
  status: "saved_locally";
  local_sequence: number;
  checksum: string;
}

export interface RemoteReceipt extends SavedReceipt {
  changes: GraphChanges;
}

export interface SyncState {
  version_vector: number[];
  pending: number;
  replica_id: number;
  history_epoch: number;
  has_server_base: boolean;
}

export interface OutboxFrame {
  message_id: string;
  frame: ArrayBuffer;
}
