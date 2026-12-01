// Why connecting to a server failed, in the reader's terms.
//
// Three different things go wrong and each has its own remedy: a URL the
// browser cannot use, a server it cannot reach, or a password it rejected.

import { ServerUrlError } from "../../repositories/directory";
import { RemoteApiError } from "../../sync/api";

/** Thrown when a reconnect signs in as a different account than the one on file. */
export const ACCOUNT_CHANGED = "repository account changed";

export type ConnectFailure =
  | { kind: "url"; mixedContent: boolean }
  | { kind: "credentials" }
  | { kind: "unreachable"; host: string };

export function connectFailure(error: unknown, typedUrl: string, base: string): ConnectFailure {
  if (error instanceof ServerUrlError) {
    return { kind: "url", mixedContent: error.problem === "mixed-content" };
  }
  if (error instanceof RemoteApiError && (error.status === 401 || error.status === 403)) {
    return { kind: "credentials" };
  }
  if (error instanceof Error && error.message === ACCOUNT_CHANGED) return { kind: "credentials" };
  let host = typedUrl.trim();
  try {
    host = new URL(typedUrl, base).host;
  } catch {
    // The typed text is the best name we have for a server we never parsed.
  }
  return { kind: "unreachable", host };
}
