// An in-memory GraphRepository with IndexedDbGraphRepository's semantics, so
// component tests run the production runtime without a browser database.
// Records are cloned on the way in and out, as IndexedDB's structured clone does.

import type { GraphLocatorDto, StorageCapabilitiesDto } from "../generated/core-port";
import { SCHEMA_VERSION } from "../generated/graph-schema";
import {
  StorageError,
  checksum,
  graphStorageKey,
  normalizeLocator,
  type CheckpointRecord,
  type GraphRepository,
  type GraphStorageStats,
  type MetadataRecord,
  type OutboxRecord,
  type QuarantineRecord,
  type RepositoryHooks,
  type ResolvedOutboxRecord,
  type SyncStateRecord,
  type UpdateRecord,
} from "./repository";

interface GraphRecords {
  metadata?: MetadataRecord;
  updates: Map<number, UpdateRecord>;
  checkpoints: Map<number, CheckpointRecord>;
  quarantine: Map<string, QuarantineRecord>;
  outbox: Map<string, OutboxRecord>;
  sync?: SyncStateRecord;
}

/** The durable records of one simulated browser profile. Repositories over the
 * same store behave like two tabs over one IndexedDB database. */
export class MemoryGraphStore {
  private readonly graphs = new Map<string, GraphRecords>();

  /** The records of one graph, created empty on first use. */
  records(graphId: string): GraphRecords {
    let records = this.graphs.get(graphId);
    if (!records) {
      records = {
        updates: new Map(),
        checkpoints: new Map(),
        quarantine: new Map(),
        outbox: new Map(),
      };
      this.graphs.set(graphId, records);
    }
    return records;
  }

  allRecords(): GraphRecords[] {
    return [...this.graphs.values()];
  }

  delete(graphId: string): void {
    this.graphs.delete(graphId);
  }
}

export class MemoryGraphRepository implements GraphRepository {
  constructor(
    readonly store = new MemoryGraphStore(),
    private readonly hooks?: RepositoryHooks,
  ) {}

  async openGraph(
    locator: GraphLocatorDto,
    now: string,
    suggestedReplicaId: number,
  ): Promise<MetadataRecord> {
    const normalizedLocator = normalizeLocator(locator);
    const records = this.store.records(graphStorageKey(normalizedLocator));
    if (records.metadata) {
      return {
        ...clone(records.metadata),
        locator: normalizeLocator(records.metadata.locator, normalizedLocator.graph_id),
      };
    }
    records.metadata = {
      graph_id: graphStorageKey(normalizedLocator),
      locator: normalizedLocator,
      replica_id: suggestedReplicaId,
      history_epoch: 0,
      schema_version: SCHEMA_VERSION,
      next_sequence: 1,
      compacted_through: 0,
      checkpoint_bytes: 0,
      tail_bytes: 0,
      tail_count: 0,
      created_at: now,
      updated_at: now,
    };
    return clone(records.metadata);
  }

  async allMetadata(): Promise<MetadataRecord[]> {
    return this.store
      .allRecords()
      .flatMap((records) => (records.metadata ? [clone(records.metadata)] : []))
      .map((value) => ({ ...value, locator: normalizeLocator(value.locator, value.graph_id) }))
      .sort((left, right) => left.created_at.localeCompare(right.created_at));
  }

  async metadata(graphId: string): Promise<MetadataRecord> {
    return clone(this.requireMetadata(graphId));
  }

  async appendUpdate(
    graphId: string,
    payload: ArrayBuffer,
    now: string,
    outbox?: { base_version_vector: ArrayBuffer },
  ): Promise<{ local_sequence: number; checksum: string }> {
    this.hooks?.before?.("append");
    const digest = await checksum(payload);
    const records = this.store.records(graphId);
    const existing = [...records.updates.values()].find((update) => update.checksum === digest);
    const localSequence = existing?.local_sequence ?? this.requireMetadata(graphId).next_sequence;
    if (!existing) {
      const metadata = this.requireMetadata(graphId);
      records.updates.set(localSequence, {
        graph_id: graphId,
        local_sequence: localSequence,
        checksum: digest,
        payload: payload.slice(0),
        created_at: now,
      });
      records.metadata = {
        ...metadata,
        next_sequence: localSequence + 1,
        tail_bytes: metadata.tail_bytes + payload.byteLength,
        tail_count: metadata.tail_count + 1,
        updated_at: now,
      };
    }
    if (outbox) {
      records.outbox.set(digest, {
        graph_id: graphId,
        message_id: digest,
        local_sequence: localSequence,
        base_version_vector: outbox.base_version_vector.slice(0),
        created_at: now,
      });
    }
    if (!existing) this.hooks?.after?.("append");
    return { local_sequence: localSequence, checksum: digest };
  }

  async normalizeOutbox(graphId: string): Promise<void> {
    const records = this.store.records(graphId);
    for (const [key, record] of [...records.outbox]) {
      const contentId = await checksum(this.outboxPayload(records, record));
      if (contentId === key) continue;
      records.outbox.delete(key);
      if (!records.outbox.has(contentId)) {
        records.outbox.set(contentId, { ...record, message_id: contentId });
      }
    }
  }

  async countPending(graphId: string): Promise<number> {
    return this.store.records(graphId).outbox.size;
  }

  async peekNext(graphId: string): Promise<ResolvedOutboxRecord | null> {
    return (await this.outbox(graphId, 1))[0] ?? null;
  }

  async outbox(graphId: string, limit?: number): Promise<ResolvedOutboxRecord[]> {
    const records = this.store.records(graphId);
    const ordered = [...records.outbox.values()]
      .sort(
        (left, right) =>
          left.local_sequence - right.local_sequence ||
          left.message_id.localeCompare(right.message_id),
      )
      .slice(0, limit);
    const resolved: ResolvedOutboxRecord[] = [];
    for (const record of ordered) {
      const payload = this.outboxPayload(records, record);
      if ((await checksum(payload)) !== record.message_id) {
        throw new StorageError(
          "storage_corrupt",
          "outbox content identity was not normalized before use",
          false,
        );
      }
      resolved.push(clone({ ...record, payload }));
    }
    return resolved;
  }

  async acknowledge(graphId: string, messageIds: readonly string[]): Promise<void> {
    const records = this.store.records(graphId);
    const fallbackThrough = [...records.checkpoints.values()].reduce(
      (minimum, checkpoint) => Math.min(minimum, checkpoint.local_sequence),
      records.metadata?.compacted_through ?? 0,
    );
    for (const messageId of messageIds) {
      const record = records.outbox.get(messageId);
      records.outbox.delete(messageId);
      if (!records.metadata || !record || record.local_sequence <= 0) continue;
      if (record.local_sequence > fallbackThrough) continue;
      const update = records.updates.get(record.local_sequence);
      records.updates.delete(record.local_sequence);
      if (update) {
        records.metadata = {
          ...records.metadata,
          tail_bytes: Math.max(0, records.metadata.tail_bytes - update.payload.byteLength),
          tail_count: Math.max(0, records.metadata.tail_count - 1),
        };
      }
    }
  }

  async syncState(graphId: string): Promise<SyncStateRecord> {
    return clone(this.store.records(graphId).sync ?? { graph_id: graphId });
  }

  async updatesAfter(graphId: string, sequence: number): Promise<UpdateRecord[]> {
    const values = [...this.store.records(graphId).updates.values()]
      .filter((update) => update.local_sequence > sequence)
      .sort((left, right) => left.local_sequence - right.local_sequence);
    this.hooks?.afterRecoveryRead?.("tail", values.length, totalBytes(values));
    return clone(values);
  }

  async checkpointsDescending(graphId: string): Promise<CheckpointRecord[]> {
    const values = [...this.store.records(graphId).checkpoints.values()].sort(
      (left, right) => right.local_sequence - left.local_sequence,
    );
    this.hooks?.afterRecoveryRead?.("checkpoint", values.length, totalBytes(values));
    return clone(values);
  }

  async installImportedGraph(
    locator: GraphLocatorDto,
    replicaId: number,
    schemaVersion: number,
    checkpoint: ArrayBuffer,
    now: string,
    historyEpoch = 0,
    serverBase = false,
  ): Promise<MetadataRecord> {
    const normalizedLocator = normalizeLocator(locator);
    const storageKey = graphStorageKey(normalizedLocator);
    const digest = await checksum(checkpoint);
    const records = this.store.records(storageKey);
    if (records.metadata) {
      throw new StorageError(
        "graph_already_exists",
        "the generated graph id already exists",
        false,
      );
    }
    records.metadata = {
      graph_id: storageKey,
      locator: normalizedLocator,
      replica_id: replicaId,
      history_epoch: historyEpoch,
      schema_version: schemaVersion,
      next_sequence: 1,
      compacted_through: 0,
      checkpoint_bytes: checkpoint.byteLength,
      tail_bytes: 0,
      tail_count: 0,
      created_at: now,
      updated_at: now,
    };
    records.checkpoints.set(0, {
      graph_id: storageKey,
      local_sequence: 0,
      schema_version: schemaVersion,
      checksum: digest,
      payload: checkpoint.slice(0),
      created_at: now,
    });
    if (serverBase) records.sync = { graph_id: storageKey, server_base: true };
    return clone(records.metadata);
  }

  async installCheckpoint(
    graphId: string,
    payload: ArrayBuffer,
    sequence: number,
    schemaVersion: number,
    now: string,
  ): Promise<string> {
    this.hooks?.before?.("checkpoint");
    const digest = await checksum(payload);
    const records = this.store.records(graphId);
    const metadata = this.requireMetadata(graphId);
    if (sequence < metadata.compacted_through || sequence >= metadata.next_sequence) {
      throw new StorageError(
        "storage_corrupt",
        "checkpoint sequence is outside the durable frontier",
        false,
      );
    }
    records.checkpoints.set(sequence, {
      graph_id: graphId,
      local_sequence: sequence,
      schema_version: schemaVersion,
      checksum: digest,
      payload: payload.slice(0),
      created_at: now,
    });
    const pinned = new Set(
      [...records.outbox.values()]
        .map((record) => record.local_sequence)
        .filter((value) => value > 0),
    );
    const retained = this.retainNewestCheckpoints(records);
    const fallbackThrough = retained.reduce(
      (minimum, record) => Math.min(minimum, record.local_sequence),
      sequence,
    );
    for (const update of [...records.updates.values()]) {
      if (update.local_sequence <= fallbackThrough && !pinned.has(update.local_sequence)) {
        records.updates.delete(update.local_sequence);
      }
    }
    const tail = [...records.updates.values()];
    records.metadata = {
      ...metadata,
      schema_version: schemaVersion,
      compacted_through: Math.max(metadata.compacted_through, sequence),
      checkpoint_bytes: totalBytes(retained),
      tail_bytes: totalBytes(tail),
      tail_count: tail.length,
      updated_at: now,
    };
    this.hooks?.after?.("checkpoint");
    return digest;
  }

  async repairCorruptTail(
    graphId: string,
    checkpoint: ArrayBuffer,
    validThrough: number,
    schemaVersion: number,
    quarantined: QuarantineRecord[],
    now: string,
  ): Promise<string> {
    const digest = await checksum(checkpoint);
    const records = this.store.records(graphId);
    const metadata = this.requireMetadata(graphId);
    for (const record of quarantined) {
      records.quarantine.set(record.export_handle, clone(record));
    }
    records.checkpoints.set(validThrough, {
      graph_id: graphId,
      local_sequence: validThrough,
      schema_version: schemaVersion,
      checksum: digest,
      payload: checkpoint.slice(0),
      created_at: now,
    });
    for (const update of [...records.updates.values()]) {
      if (update.local_sequence > validThrough) records.updates.delete(update.local_sequence);
    }
    const retained = this.retainNewestCheckpoints(records);
    const tail = [...records.updates.values()];
    records.metadata = {
      ...metadata,
      schema_version: schemaVersion,
      compacted_through: validThrough,
      checkpoint_bytes: totalBytes(retained),
      tail_bytes: totalBytes(tail),
      tail_count: tail.length,
      updated_at: now,
    };
    return digest;
  }

  async replaceHistory(
    graphId: string,
    checkpoint: ArrayBuffer,
    historyEpoch: number,
    baseVersionVector: ArrayBuffer,
    rebasedTail: ArrayBuffer,
    schemaVersion: number,
    now: string,
  ): Promise<number> {
    this.hooks?.before?.("checkpoint");
    const checkpointDigest = await checksum(checkpoint);
    const tailDigest = rebasedTail.byteLength > 0 ? await checksum(rebasedTail) : "";
    const records = this.store.records(graphId);
    const metadata = this.requireMetadata(graphId);
    const checkpointSequence = metadata.next_sequence - 1;
    records.checkpoints.clear();
    records.updates.clear();
    records.outbox.clear();
    records.checkpoints.set(checkpointSequence, {
      graph_id: graphId,
      local_sequence: checkpointSequence,
      schema_version: schemaVersion,
      checksum: checkpointDigest,
      payload: checkpoint.slice(0),
      created_at: now,
    });
    let nextSequence = metadata.next_sequence;
    if (rebasedTail.byteLength > 0) {
      records.updates.set(nextSequence, {
        graph_id: graphId,
        local_sequence: nextSequence,
        checksum: tailDigest,
        payload: rebasedTail.slice(0),
        created_at: now,
      });
      records.outbox.set(tailDigest, {
        graph_id: graphId,
        message_id: tailDigest,
        local_sequence: nextSequence,
        base_version_vector: baseVersionVector.slice(0),
        created_at: now,
      });
      nextSequence += 1;
    }
    records.metadata = {
      ...metadata,
      history_epoch: historyEpoch,
      schema_version: schemaVersion,
      next_sequence: nextSequence,
      compacted_through: checkpointSequence,
      checkpoint_bytes: checkpoint.byteLength,
      tail_bytes: rebasedTail.byteLength,
      tail_count: rebasedTail.byteLength > 0 ? 1 : 0,
      updated_at: now,
    };
    records.sync = { graph_id: graphId, server_base: true };
    this.hooks?.after?.("checkpoint");
    return checkpointSequence;
  }

  async quarantine(record: QuarantineRecord): Promise<void> {
    this.store.records(record.graph_id).quarantine.set(record.export_handle, clone(record));
  }

  async deleteLocal(graphId: string): Promise<void> {
    this.store.delete(graphId);
  }

  async capabilities(graphId: string): Promise<StorageCapabilitiesDto> {
    const records = this.store.records(graphId);
    const metadata = this.requireMetadata(graphId);
    const standaloneOutboxBytes = [...records.outbox.values()].reduce(
      (total, record) => total + (record.payload?.byteLength ?? 0),
      0,
    );
    return {
      durable: true,
      persisted: true,
      quota_bytes: 10_000_000,
      usage_bytes:
        metadata.checkpoint_bytes +
        metadata.tail_bytes +
        standaloneOutboxBytes +
        totalBytes([...records.quarantine.values()]),
    };
  }

  async storageStats(graphId: string): Promise<GraphStorageStats> {
    const records = this.store.records(graphId);
    const metadata = this.requireMetadata(graphId);
    const outbox = [...records.outbox.values()];
    return {
      checkpoint_bytes: totalBytes([...records.checkpoints.values()]),
      checkpoint_count: records.checkpoints.size,
      update_bytes: totalBytes([...records.updates.values()]),
      update_count: records.updates.size,
      outbox_bytes: outbox.reduce((total, record) => total + (record.payload?.byteLength ?? 0), 0),
      outbox_count: outbox.length,
      compacted_through: metadata.compacted_through,
    };
  }

  private requireMetadata(graphId: string): MetadataRecord {
    const metadata = this.store.records(graphId).metadata;
    if (!metadata) throw new StorageError("graph_not_open", "graph metadata not found", false);
    return metadata;
  }

  /** Keeps the current and prior Base; returns them, newest first. */
  private retainNewestCheckpoints(records: GraphRecords): CheckpointRecord[] {
    const ordered = [...records.checkpoints.values()].sort(
      (left, right) => right.local_sequence - left.local_sequence,
    );
    for (const stale of ordered.slice(2)) records.checkpoints.delete(stale.local_sequence);
    return ordered.slice(0, 2);
  }

  private outboxPayload(records: GraphRecords, record: OutboxRecord): ArrayBuffer {
    if (record.payload) return record.payload;
    const update = records.updates.get(record.local_sequence);
    if (!update) {
      throw new StorageError(
        "storage_corrupt",
        `outbox update ${record.local_sequence} is missing`,
        false,
      );
    }
    return update.payload;
  }
}

function totalBytes(records: ReadonlyArray<{ payload: ArrayBuffer }>): number {
  return records.reduce((total, record) => total + record.payload.byteLength, 0);
}

function clone<T>(value: T): T {
  return structuredClone(value);
}
