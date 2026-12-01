// Opening a replica: select a Base, replay its Tail, and quarantine whatever
// cannot be trusted, so the runtime starts from the exact durable frontier.

import { WasmGraphCore } from "../wasm/neoseq_core.js";
import type { RecoveryDto } from "../generated/core-port";
import { SCHEMA_VERSION, supportsDocumentSchema } from "../generated/graph-schema";
import type { Clock } from "./clock";
import { failure, ownedBuffer } from "./errors";
import {
  validChecksum,
  type CheckpointRecord,
  type GraphRepository,
  type MetadataRecord,
  type QuarantineRecord,
} from "./repository";

export interface RecoveredReplica {
  core: WasmGraphCore;
  /** The last stored update the recovered core contains. */
  appliedThrough: number;
  report: RecoveryDto;
}

type RecoveryMetadata = Pick<MetadataRecord, "replica_id" | "schema_version">;

export async function recoverReplica(
  repository: GraphRepository,
  storageKey: string,
  graphId: string,
  metadata: RecoveryMetadata,
  clock: Clock,
): Promise<RecoveredReplica> {
  const checkpoints = await repository.checkpointsDescending(storageKey);
  const intact = await recoverIntact(
    repository,
    storageKey,
    graphId,
    metadata,
    checkpoints[0],
    clock,
  );
  if (intact) return intact;

  const quarantinedRecords: string[] = [];
  let selected:
    | {
        core: WasmGraphCore;
        payload: ArrayBuffer;
        sequence: number;
      }
    | undefined;
  for (const checkpoint of checkpoints) {
    let reason: string | undefined;
    if (!supportsDocumentSchema(checkpoint.schema_version))
      reason = `unsupported-checkpoint-schema:${checkpoint.schema_version}`;
    else if (!(await validChecksum(checkpoint.checksum, checkpoint.payload)))
      reason = "checkpoint-checksum-mismatch";
    else {
      try {
        selected = {
          core: WasmGraphCore.fromRecoverySnapshot(
            graphId,
            BigInt(metadata.replica_id),
            new Uint8Array(checkpoint.payload),
          ),
          payload: checkpoint.payload,
          sequence: checkpoint.local_sequence,
        };
        break;
      } catch (error) {
        reason = `invalid-checkpoint:${String(error)}`;
      }
    }
    const exportHandle = `checkpoint-${checkpoint.local_sequence}`;
    await repository.quarantine({
      ...checkpoint,
      export_handle: exportHandle,
      record_kind: "checkpoint",
      reason: reason ?? "invalid-checkpoint",
    });
    quarantinedRecords.push(exportHandle);
  }
  if (!selected && checkpoints.length > 0) {
    throw failure("storage_corrupt", "stored graph has checkpoints but none are valid", false);
  }
  if (!selected) {
    const core = new WasmGraphCore(graphId, BigInt(metadata.replica_id), clock.now());
    const snapshot = ownedBuffer(core.exportGcCheckpoint());
    await repository.installCheckpoint(storageKey, snapshot, 0, SCHEMA_VERSION, clock.now());
    selected = { core, payload: snapshot, sequence: 0 };
  }
  const base = selected;
  const checkpointSequence = base.sequence;
  const updates = await repository.updatesAfter(storageKey, checkpointSequence);
  const checksums = await Promise.all(
    updates.map((update) => validChecksum(update.checksum, update.payload)),
  );
  const createBase = () =>
    WasmGraphCore.fromRecoverySnapshot(
      graphId,
      BigInt(metadata.replica_id),
      new Uint8Array(base.payload),
    );

  let core = base.core;
  let replayedUpdates = 0;
  let validThrough = checkpointSequence;
  let corruptTail: QuarantineRecord[] = [];
  let fastPathComplete = false;
  if (checksums.every(Boolean)) {
    try {
      for (const update of updates) {
        core.stageRecoveryUpdate(new Uint8Array(update.payload));
      }
      core.finishRecovery();
      replayedUpdates = updates.length;
      validThrough = updates.at(-1)?.local_sequence ?? checkpointSequence;
      fastPathComplete = true;
    } catch {
      // The disposable fast-path document may now contain a partial Tail.
      // Recreate the selected Base and use the validating replay below to find
      // the exact durable frontier and quarantine the same suffix as before.
      core = createBase();
    }
  }

  if (!fastPathComplete) {
    let tailCorrupt = false;
    corruptTail = [];
    for (const [index, update] of updates.entries()) {
      let reason: string | undefined;
      if (tailCorrupt) reason = "after-corrupt-tail";
      else if (!checksums[index]) {
        reason = "update-checksum-mismatch";
        tailCorrupt = true;
      } else {
        try {
          core.importRecoveryUpdate(new Uint8Array(update.payload));
          replayedUpdates += 1;
          validThrough = update.local_sequence;
        } catch (error) {
          reason = `invalid-update:${String(error)}`;
          tailCorrupt = true;
        }
      }
      if (reason) {
        const exportHandle = `update-${update.local_sequence}`;
        corruptTail.push({
          ...update,
          export_handle: exportHandle,
          record_kind: "update",
          reason,
        } satisfies QuarantineRecord);
        quarantinedRecords.push(exportHandle);
      }
    }
    core.finishRecovery();
  }
  if (corruptTail.length > 0) {
    await repository.repairCorruptTail(
      storageKey,
      ownedBuffer(core.exportGcCheckpoint()),
      validThrough,
      SCHEMA_VERSION,
      corruptTail,
      clock.now(),
    );
  } else {
    await upgradeCheckpoint(repository, storageKey, metadata, core, validThrough, clock);
  }
  // Replayed same-replica Tail operations are durable graph state, not local
  // commands from this browser session. Start undo only after recovery reaches
  // its final frontier so Loro and the semantic history stacks share a boundary.
  core.resetLocalHistory();
  return {
    core,
    appliedThrough: validThrough,
    report: {
      checkpoint_sequence: checkpointSequence,
      replayed_updates: replayedUpdates,
      quarantined_records: quarantinedRecords,
    },
  };
}

/**
 * The common case: the newest checkpoint and its whole Tail are intact, so
 * the document is validated once, after the Tail is applied. Anything else
 * returns null and recovery validates record by record to find what to
 * quarantine.
 */
async function recoverIntact(
  repository: GraphRepository,
  storageKey: string,
  graphId: string,
  metadata: RecoveryMetadata,
  checkpoint: CheckpointRecord | undefined,
  clock: Clock,
): Promise<RecoveredReplica | null> {
  if (
    !checkpoint ||
    !supportsDocumentSchema(checkpoint.schema_version) ||
    !(await validChecksum(checkpoint.checksum, checkpoint.payload))
  ) {
    return null;
  }
  const updates = await repository.updatesAfter(storageKey, checkpoint.local_sequence);
  const checksums = await Promise.all(
    updates.map((update) => validChecksum(update.checksum, update.payload)),
  );
  if (!checksums.every(Boolean)) return null;
  let core: WasmGraphCore;
  try {
    core = WasmGraphCore.fromUnvalidatedSnapshot(
      graphId,
      BigInt(metadata.replica_id),
      new Uint8Array(checkpoint.payload),
    );
    for (const update of updates) core.stageRecoveryUpdate(new Uint8Array(update.payload));
    core.finishRecovery();
  } catch {
    return null;
  }
  const validThrough = updates.at(-1)?.local_sequence ?? checkpoint.local_sequence;
  await upgradeCheckpoint(repository, storageKey, metadata, core, validThrough, clock);
  core.resetLocalHistory();
  return {
    core,
    appliedThrough: validThrough,
    report: {
      checkpoint_sequence: checkpoint.local_sequence,
      replayed_updates: updates.length,
      quarantined_records: [],
    },
  };
}

/** Rewrites a checkpoint stored under an older document schema. */
async function upgradeCheckpoint(
  repository: GraphRepository,
  storageKey: string,
  metadata: RecoveryMetadata,
  core: WasmGraphCore,
  validThrough: number,
  clock: Clock,
) {
  if (metadata.schema_version >= SCHEMA_VERSION) return;
  await repository.installCheckpoint(
    storageKey,
    ownedBuffer(core.exportSnapshot()),
    validThrough,
    SCHEMA_VERSION,
    clock.now(),
  );
}
