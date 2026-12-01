// The storage boundary of the browser graph runtime. IndexedDB implements it in
// production; component tests run the same runtime over an in-memory copy.

import type {
  CorePortErrorCode,
  GraphLocatorDto,
  StorageCapabilitiesDto,
} from "../generated/core-port";
import { sha256Hex } from "@/lib/crypto";

const LOCAL_REPOSITORY_ID = "local";

/** IndexedDB v1 used the canonical graph id as every store's partition key.
 * Local records keep that key for continuity; remote replicas use a
 * repository-qualified partition without changing the persisted store shape. */
export function graphStorageKey(locator: GraphLocatorDto): string {
  const repositoryId = locator.repository_id || LOCAL_REPOSITORY_ID;
  return repositoryId === LOCAL_REPOSITORY_ID
    ? locator.graph_id
    : `repository:${JSON.stringify([repositoryId, locator.graph_id])}`;
}

export function normalizeLocator(
  locator: Partial<GraphLocatorDto> | undefined,
  fallbackGraphId = "",
): GraphLocatorDto {
  return {
    repository_id: locator?.repository_id || LOCAL_REPOSITORY_ID,
    graph_id: locator?.graph_id ?? fallbackGraphId,
  };
}

export interface MetadataRecord {
  graph_id: string;
  locator: GraphLocatorDto;
  /** Stable Loro peer identity for this browser replica. */
  replica_id: number;
  /** Server-coordinated history generation. Local-only graphs remain at zero. */
  history_epoch: number;
  schema_version: number;
  next_sequence: number;
  compacted_through: number;
  checkpoint_bytes: number;
  /** Bytes and count of the Tail newer than the current Base. Rows kept only
   * for the prior Base's fallback generation are not counted, so they never
   * trigger another compaction. */
  tail_bytes: number;
  tail_count: number;
  created_at: string;
  updated_at: string;
}

export interface UpdateRecord {
  graph_id: string;
  local_sequence: number;
  checksum: string;
  payload: ArrayBuffer;
  created_at: string;
}

export interface CheckpointRecord extends UpdateRecord {
  schema_version: number;
}

export interface QuarantineRecord extends UpdateRecord {
  export_handle: string;
  record_kind: "update" | "checkpoint";
  reason: string;
}

export interface OutboxRecord {
  graph_id: string;
  /** Lowercase SHA-256 of the referenced update payload. */
  message_id: string;
  local_sequence: number;
  base_version_vector: ArrayBuffer;
  /** Retained only for pre-v3 bootstrap records; current entries reference updates. */
  payload?: ArrayBuffer;
  created_at: string;
}

export interface ResolvedOutboxRecord extends OutboxRecord {
  payload: ArrayBuffer;
}

export interface SyncStateRecord {
  graph_id: string;
  server_base?: boolean;
  /** Retained only to recognize pre-v3 browser data during replacement sync. */
  initialized?: boolean;
}

export interface GraphStorageStats {
  checkpoint_bytes: number;
  checkpoint_count: number;
  update_bytes: number;
  update_count: number;
  outbox_bytes: number;
  outbox_count: number;
  compacted_through: number;
}

export interface RecoveryReadStats {
  checkpoint_records: number;
  checkpoint_bytes: number;
  tail_records: number;
  tail_bytes: number;
}

/** Fault and observation points every repository honors. */
export interface RepositoryHooks {
  before?(operation: "append" | "checkpoint"): void;
  after?(operation: "append" | "checkpoint"): void;
  afterRecoveryRead?(kind: "checkpoint" | "tail", records: number, bytes: number): void;
}

export class StorageError extends Error {
  constructor(
    public readonly code: CorePortErrorCode,
    message: string,
    public readonly retryable: boolean,
  ) {
    super(message);
  }
}

/**
 * Durable records of every graph in one browser profile, addressed by storage
 * key. Each method is one atomic transaction.
 */
export interface GraphRepository {
  /** Returns the graph's metadata, creating it with the suggested replica id. */
  openGraph(
    locator: GraphLocatorDto,
    now: string,
    suggestedReplicaId: number,
  ): Promise<MetadataRecord>;
  allMetadata(): Promise<MetadataRecord[]>;
  metadata(graphId: string): Promise<MetadataRecord>;
  /** Appends exact bytes once; retrying the same bytes returns the prior receipt. */
  appendUpdate(
    graphId: string,
    payload: ArrayBuffer,
    now: string,
    outbox?: { base_version_vector: ArrayBuffer },
  ): Promise<{ local_sequence: number; checksum: string }>;
  /** Rewrites legacy outbox keys to content identities before sync reads them. */
  normalizeOutbox(graphId: string): Promise<void>;
  countPending(graphId: string): Promise<number>;
  peekNext(graphId: string): Promise<ResolvedOutboxRecord | null>;
  /** The oldest `limit` pending updates, in local order. */
  outbox(graphId: string, limit?: number): Promise<ResolvedOutboxRecord[]>;
  acknowledge(graphId: string, messageIds: readonly string[]): Promise<void>;
  syncState(graphId: string): Promise<SyncStateRecord>;
  updatesAfter(graphId: string, sequence: number): Promise<UpdateRecord[]>;
  checkpointsDescending(graphId: string): Promise<CheckpointRecord[]>;
  installImportedGraph(
    locator: GraphLocatorDto,
    replicaId: number,
    schemaVersion: number,
    checkpoint: ArrayBuffer,
    now: string,
    historyEpoch?: number,
    serverBase?: boolean,
  ): Promise<MetadataRecord>;
  /** Installs a Base through `sequence`, keeps it and the prior Base, and
   * reclaims the Tail generation no retained Base needs. */
  installCheckpoint(
    graphId: string,
    payload: ArrayBuffer,
    sequence: number,
    schemaVersion: number,
    now: string,
  ): Promise<string>;
  /** Publishes the last valid frontier and quarantines the corrupt suffix. */
  repairCorruptTail(
    graphId: string,
    checkpoint: ArrayBuffer,
    validThrough: number,
    schemaVersion: number,
    records: QuarantineRecord[],
    now: string,
  ): Promise<string>;
  /** Adopts a server-owned history epoch; returns the new Base's sequence. */
  replaceHistory(
    graphId: string,
    checkpoint: ArrayBuffer,
    historyEpoch: number,
    baseVersionVector: ArrayBuffer,
    rebasedTail: ArrayBuffer,
    schemaVersion: number,
    now: string,
  ): Promise<number>;
  quarantine(record: QuarantineRecord): Promise<void>;
  deleteLocal(graphId: string): Promise<void>;
  capabilities(graphId: string): Promise<StorageCapabilitiesDto>;
  storageStats(graphId: string): Promise<GraphStorageStats>;
}

export function checksum(payload: ArrayBuffer): Promise<string> {
  return sha256Hex(payload);
}

export async function validChecksum(expected: string, payload: ArrayBuffer): Promise<boolean> {
  return (await checksum(payload)) === expected;
}
