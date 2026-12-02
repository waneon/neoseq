// Performs the storage effects the Rust runtime asks for. Rust decides what to
// store and when; this file only maps each effect onto one repository call
// and reports the outcome back.

import type { WasmEffect } from "../wasm/neoseq_core.js";
import { SCHEMA_VERSION } from "../generated/graph-schema";
import { normalizeError, ownedBuffer } from "./errors";
import type { GraphRepository, QuarantineRecord } from "./repository";

/** A Rust machine that asks for effects: an opening recovery or a runtime. */
export interface EffectMachine {
  nextEffect(): WasmEffect | undefined;
  resume(kind: string, json: string, payloads: Uint8Array, lengths: Uint32Array): void;
}

interface Answer {
  kind: string;
  json?: unknown;
  payloads?: ArrayBuffer[];
}

/** Answers every effect until the machine's operation has finished. */
export async function drive(
  machine: EffectMachine,
  repository: GraphRepository,
  storageKey: string,
): Promise<void> {
  for (let effect = machine.nextEffect(); effect; effect = machine.nextEffect()) {
    let answer: Answer;
    try {
      answer = await perform(effect, repository, storageKey);
    } catch (error) {
      answer = { kind: "failed", json: normalizeError(error) };
    } finally {
      effect.free();
    }
    const payloads = answer.payloads ?? [];
    const joined = new Uint8Array(payloads.reduce((sum, part) => sum + part.byteLength, 0));
    let offset = 0;
    for (const part of payloads) {
      joined.set(new Uint8Array(part), offset);
      offset += part.byteLength;
    }
    machine.resume(
      answer.kind,
      JSON.stringify(answer.json ?? null),
      joined,
      Uint32Array.from(payloads, (part) => part.byteLength),
    );
  }
}

interface RecordMeta {
  export_handle: string;
  record_kind: "update" | "checkpoint";
  local_sequence: number;
  checksum: string;
  reason: string;
  created_at: string;
}

async function perform(
  effect: WasmEffect,
  repository: GraphRepository,
  key: string,
): Promise<Answer> {
  const kind = effect.kind();
  const meta = JSON.parse(effect.json());
  switch (kind) {
    case "read_checkpoints": {
      const records = await repository.checkpointsDescending(key);
      return {
        kind: "checkpoints",
        json: records.map(({ local_sequence, checksum, created_at, schema_version }) => ({
          local_sequence,
          checksum,
          created_at,
          schema_version,
        })),
        payloads: records.map((record) => record.payload),
      };
    }
    case "read_tail": {
      const records = await repository.updatesAfter(key, meta.after);
      return {
        kind: "tail",
        json: records.map(({ local_sequence, checksum, created_at }) => ({
          local_sequence,
          checksum,
          created_at,
        })),
        payloads: records.map((record) => record.payload),
      };
    }
    case "quarantine":
      await repository.quarantine(quarantined(key, meta, ownedBuffer(effect.bytes())));
      return { kind: "done" };
    case "repair_tail": {
      const payloads = effect.payloads();
      let offset = 0;
      const records = (meta.records as RecordMeta[]).map((record, index) => {
        const length = effect.lengths()[index];
        const bytes = ownedBuffer(payloads.subarray(offset, offset + length));
        offset += length;
        return quarantined(key, record, bytes);
      });
      await repository.repairCorruptTail(
        key,
        ownedBuffer(effect.bytes()),
        meta.valid_through,
        SCHEMA_VERSION,
        records,
        meta.created_at,
      );
      return { kind: "done" };
    }
    case "install_checkpoint":
      await repository.installCheckpoint(
        key,
        ownedBuffer(effect.bytes()),
        meta.through,
        SCHEMA_VERSION,
        meta.created_at,
      );
      return { kind: "done" };
    case "append": {
      const receipt = await repository.appendUpdate(
        key,
        ownedBuffer(effect.bytes()),
        meta.created_at,
        meta.outbox ? { base_version_vector: ownedBuffer(effect.base()) } : undefined,
      );
      return { kind: "appended", json: receipt };
    }
    case "read_state": {
      const metadata = await repository.metadata(key);
      return {
        kind: "state",
        json: {
          compacted_through: metadata.compacted_through,
          tail_count: metadata.tail_count,
          tail_bytes: metadata.tail_bytes,
          history_epoch: metadata.history_epoch,
        },
      };
    }
    case "read_outbox": {
      const records = await repository.outbox(key, meta.limit);
      return {
        kind: "outbox",
        json: records.map((record) => ({
          message_id: record.message_id,
          base_version_vector: [...new Uint8Array(record.base_version_vector)],
        })),
        payloads: records.map((record) => record.payload),
      };
    }
    case "acknowledge":
      await repository.acknowledge(key, meta.message_ids);
      return { kind: "done" };
    case "read_sync_state": {
      const sync = await repository.syncState(key);
      const pending = await repository.countPending(key);
      return { kind: "sync_state", json: { server_base: sync.server_base === true, pending } };
    }
    case "replace_history": {
      const through = await repository.replaceHistory(
        key,
        ownedBuffer(effect.bytes()),
        meta.history_epoch,
        ownedBuffer(effect.base()),
        new ArrayBuffer(0),
        SCHEMA_VERSION,
        meta.created_at,
      );
      return { kind: "replaced", json: through };
    }
  }
  throw new Error(`unknown runtime effect: ${kind}`);
}

function quarantined(key: string, meta: RecordMeta, payload: ArrayBuffer): QuarantineRecord {
  return { graph_id: key, ...meta, payload };
}
