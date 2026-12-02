// What the graph session needs from a CorePort adapter beyond the portable
// contract: how a failure is reported, and the receipts of durable writes and
// sync frames. The browser Worker and the test port both speak these.

import type {
  CommandResult,
  CorePort,
  CorePortError,
  StorageCapabilitiesDto,
} from "../generated/core-port";
import type { Message as SyncMessage } from "../generated/domain";
import type { SyncAgentPort } from "../sync/SyncAgent";
import type { GraphChanges } from "./snapshot";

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

/** A session port that can sync a remote graph. */
export type RemoteSessionPort = SessionPort &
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

export function requireRemotePort(port: SessionPort): RemoteSessionPort {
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
  return port as RemoteSessionPort;
}

export function toPortError(error: unknown): CorePortError {
  if (error instanceof CorePortFailure) return error.detail;
  return {
    code: "internal",
    message: error instanceof Error ? error.message : String(error),
    retryable: false,
  };
}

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
