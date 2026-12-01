import type { Message as SyncMessage } from "../generated/domain";
import { decodeSyncMessageJson, encodeSyncMessageJson } from "../wasm/neoseq_core.js";
import { asUint8Array, ownedBuffer } from "./errors";

/** Sync frames are encoded and decoded once, by Rust. */
export function encodeSyncMessage(message: SyncMessage): ArrayBuffer {
  return ownedBuffer(encodeSyncMessageJson(JSON.stringify(message)));
}

export function decodeSyncMessage(frame: ArrayBuffer | Uint8Array): SyncMessage {
  return JSON.parse(decodeSyncMessageJson(asUint8Array(frame))) as SyncMessage;
}
