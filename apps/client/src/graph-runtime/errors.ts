import type { CorePortError } from "../generated/core-port";
import { isCorePortError, normalizeWasmFailure } from "../core-port/wasm-failure";
import { StorageError } from "./repository";

export function failure(
  code: CorePortError["code"],
  message: string,
  retryable: boolean,
): CorePortError {
  return { code, message, retryable };
}

/** The CorePort error a runtime failure crosses the adapter boundary as. */
export function normalizeError(error: unknown): CorePortError {
  if (error instanceof StorageError)
    return { code: error.code, message: error.message, retryable: error.retryable };
  if (isCorePortError(error)) return error;
  return normalizeWasmFailure(error, "internal");
}

export function archiveFailure(error: unknown): CorePortError {
  return normalizeWasmFailure(error, "invalid_archive");
}

export function ownedBuffer(value: Uint8Array): ArrayBuffer {
  return value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength) as ArrayBuffer;
}

export function asUint8Array(value: ArrayBuffer | Uint8Array | number[]): Uint8Array {
  return value instanceof Uint8Array ? value : new Uint8Array(value);
}
