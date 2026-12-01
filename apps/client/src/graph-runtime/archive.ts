// Portable `.neoseq` copies enter as a brand-new graph: Rust decodes and clones
// the archived document, and the clone becomes the new graph's sequence-zero Base.

import { WasmGraphCore, decodeGraphArchive } from "../wasm/neoseq_core.js";
import type { GraphLocatorDto } from "../generated/core-port";
import { SCHEMA_VERSION } from "../generated/graph-schema";
import type { ImportedGraphArchive, PreparedGraphArchive } from "../core-worker";
import { isCorePortError } from "../core-port/wasm-failure";
import type { Clock } from "./clock";
import { archiveFailure, asUint8Array, failure, ownedBuffer } from "./errors";
import { StorageError, checksum, type GraphRepository } from "./repository";

export interface ArchiveSource {
  bytes: ArrayBuffer | Uint8Array;
  locator: GraphLocatorDto;
}

export interface ArchiveInstall {
  locator: GraphLocatorDto;
  replica_id: number;
  checkpoint: ArrayBuffer | Uint8Array;
  checkpoint_checksum: string;
  created_at: string;
  history_epoch: number;
  server_base: boolean;
}

/** Decodes an archive and clones its document under the target graph id. */
export async function prepareArchive(
  source: ArchiveSource,
  clock: Clock,
): Promise<PreparedGraphArchive> {
  try {
    const decoded = decodeGraphArchive(asUint8Array(source.bytes));
    try {
      const manifest = JSON.parse(decoded.manifestJson()) as {
        source: { graph_id: string; document_schema: number };
        suggested_name?: string;
      };
      const graphId = source.locator.graph_id;
      const replicaId = randomReplicaId();
      const archived = WasmGraphCore.fromArchiveSnapshot(
        manifest.source.graph_id,
        BigInt(replicaId),
        manifest.source.document_schema,
        decoded.snapshot(),
      );
      let checkpoint: ArrayBuffer;
      try {
        checkpoint = ownedBuffer(archived.exportCloneSnapshot(graphId, BigInt(replicaId)));
      } finally {
        archived.free();
      }
      // Validate the exact target bytes before making them durable. Opening the
      // imported graph should never be the first time its clone is interpreted.
      WasmGraphCore.fromSnapshot(graphId, BigInt(replicaId), new Uint8Array(checkpoint)).free();
      return {
        graph_id: graphId,
        suggested_name: manifest.suggested_name,
        created_at: clock.now(),
        replica_id: replicaId,
        schema_version: SCHEMA_VERSION,
        checkpoint,
        checkpoint_checksum: await checksum(checkpoint),
      };
    } finally {
      decoded.free();
    }
  } catch (error) {
    if (error instanceof StorageError || isCorePortError(error)) throw error;
    throw archiveFailure(error);
  }
}

/** Installs a prepared clone as a new graph in one transaction. */
export async function installArchive(
  install: ArchiveInstall,
  repository: GraphRepository,
): Promise<void> {
  const checkpoint = ownedBuffer(asUint8Array(install.checkpoint));
  if ((await checksum(checkpoint)) !== install.checkpoint_checksum) {
    throw failure("invalid_request", "prepared checkpoint checksum mismatch", false);
  }
  WasmGraphCore.fromSnapshot(
    install.locator.graph_id,
    BigInt(install.replica_id),
    new Uint8Array(checkpoint),
  ).free();
  await repository.installImportedGraph(
    install.locator,
    install.replica_id,
    SCHEMA_VERSION,
    checkpoint,
    install.created_at,
    install.history_epoch,
    install.server_base,
  );
}

export async function importArchive(
  source: ArchiveSource,
  repository: GraphRepository,
  clock: Clock,
): Promise<ImportedGraphArchive> {
  const prepared = await prepareArchive(source, clock);
  await installArchive(
    {
      locator: source.locator,
      replica_id: prepared.replica_id,
      checkpoint: prepared.checkpoint,
      checkpoint_checksum: prepared.checkpoint_checksum,
      created_at: prepared.created_at,
      history_epoch: 0,
      server_base: false,
    },
    repository,
  );
  return {
    graph_id: prepared.graph_id,
    suggested_name: prepared.suggested_name,
    created_at: prepared.created_at,
  };
}

function randomReplicaId(): number {
  const words = crypto.getRandomValues(new Uint32Array(2));
  return (words[0] & 0x1f_ffff) * 0x1_0000_0000 + words[1];
}
