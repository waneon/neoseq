import { useCallback } from "react";
import { oneCommand, type Command } from "../../core-port/commands";
import { useNotify } from "../notify/context";
import { useSession } from "../shell/session-context";

/**
 * Sends one directory gesture as one graph change, and reports a rejection under
 * `failure`. Filing and ordering are one visible gesture even when several
 * tag-owned fields move, so the core preflights and commits them as one state.
 */
export function useTagCommands(): (commands: Command[], failure: string) => void {
  const session = useSession();
  const notify = useNotify();
  return useCallback(
    (commands, failure) => {
      if (commands.length === 0) return;
      void session
        .execute(oneCommand(commands))
        .catch((cause: unknown) => notify.failure(failure, cause));
    },
    [notify, session],
  );
}
