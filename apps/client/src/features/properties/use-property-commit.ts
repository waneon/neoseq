// How the property picker's writes reach the graph.
//
// One write is in flight at a time. A completion-token edit that opened the
// picker (`commandPrefix`) rides along with the first write, so the token and
// the property land as one change; closing without a write still sends the
// token edit on its own.

import { useRef, useState } from "react";
import type { Command } from "../../core-port/commands";
import { useI18n } from "../../i18n";
import type { AsyncRequestState } from "../../lib/async";
import { useNotify } from "../notify/context";
import { useSession } from "../shell/session-context";

export interface PropertyCommit {
  request: AsyncRequestState;
  /** A write is in flight; nothing else may start or dismiss the picker. */
  committing: boolean;
  /** The same, readable synchronously from an event handler. */
  isSubmitting(): boolean;
  /** Sends `command`, with the pending prefix if any. `true` once it is applied. */
  run(command: Command): Promise<boolean>;
  /** Shows a validation failure without writing. */
  fail(message: string): void;
  /** Clears a shown failure. */
  reset(): void;
  /** A write another control sends itself, carrying the pending prefix. */
  withPrefix(command: Command): Command | Command[];
  /** That control's write landed, prefix and all. */
  prefixSent(): void;
  /** Closes the picker, sending a prefix no write carried. */
  close(): void;
}

export function usePropertyCommit({
  commandPrefix,
  onClose,
}: {
  commandPrefix?: Command;
  onClose: () => void;
}): PropertyCommit {
  const session = useSession();
  const notify = useNotify();
  const { message } = useI18n();
  const [request, setRequest] = useState<AsyncRequestState>({ status: "idle" });
  const submitting = useRef(false);
  const prefixPending = useRef(commandPrefix);

  const run = async (command: Command): Promise<boolean> => {
    if (submitting.current) return false;
    submitting.current = true;
    setRequest({ status: "busy" });
    try {
      const prefix = prefixPending.current;
      await session.execute(prefix ? { type: "batch", commands: [prefix, command] } : command);
      prefixPending.current = undefined;
      setRequest({ status: "idle" });
      return true;
    } catch (cause) {
      notify.failure(message("failure.setProperty"), cause);
      setRequest({ status: "failed", message: message("failure.setProperty") });
      return false;
    } finally {
      submitting.current = false;
    }
  };

  const close = () => {
    // The prefix already belongs to the pending batch. Dismissal cannot submit
    // it again or discard this editor's error/retry surface before it resolves.
    if (submitting.current) return;
    const prefix = prefixPending.current;
    prefixPending.current = undefined;
    if (prefix) {
      void session.execute(prefix).catch((cause: unknown) => {
        notify.failure(message("failure.lastEdit"), cause);
      });
    }
    onClose();
  };

  return {
    request,
    committing: request.status === "busy",
    isSubmitting: () => submitting.current,
    run,
    fail: (failure) => setRequest({ status: "failed", message: failure }),
    reset: () => setRequest({ status: "idle" }),
    withPrefix: (command) => (prefixPending.current ? [prefixPending.current, command] : command),
    prefixSent: () => {
      prefixPending.current = undefined;
    },
    close,
  };
}
