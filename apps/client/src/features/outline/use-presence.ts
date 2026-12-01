// The caret this outline announces to collaborators.

import { useCallback, useEffect, useRef } from "react";
import type { GraphSession } from "../../core-port/session";
import type { OutlineOwner } from "../../core-port/snapshot";
import type { PeerPresence } from "../../sync/SyncAgent";

/** How long caret moves coalesce before one presence frame goes out. */
const PRESENCE_PUBLISH_MS = 150;

type CaretPresence = Omit<PeerPresence, "session_id" | "principal" | "expires_at">;

/**
 * Returns the function that announces a caret move. A caret that leaves the
 * writing surface, or an outline that unmounts, withdraws the announcement at
 * once rather than leaving it on the last block until it expires.
 */
export function useCaretPresence(
  session: GraphSession,
  owner: OutlineOwner,
  focusedId: string | null,
): (blockId: string, textarea: HTMLTextAreaElement) => void {
  const timer = useRef<number | null>(null);
  const draft = useRef<CaretPresence | null>(null);

  const publish = useCallback(
    (blockId: string, textarea: HTMLTextAreaElement) => {
      // A block still being created has no id a peer could find.
      const id = session.blockId(blockId);
      if (!id) return;
      // Coalesced: `select` fires for every keystroke and caret move, and each
      // publish is a worker round-trip plus a socket frame.
      draft.current = {
        owner,
        block_id: id,
        anchor: textarea.selectionStart,
        head: textarea.selectionEnd,
      };
      if (timer.current !== null) return;
      timer.current = window.setTimeout(() => {
        timer.current = null;
        if (draft.current) session.publishPresence(draft.current);
      }, PRESENCE_PUBLISH_MS);
    },
    [owner, session],
  );

  useEffect(() => {
    if (focusedId !== null) return;
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    if (draft.current) session.publishPresence(null);
    draft.current = null;
  }, [focusedId, session]);

  useEffect(
    () => () => {
      if (timer.current !== null) clearTimeout(timer.current);
      // Only the outline whose caret was announced takes it back.
      if (draft.current) session.publishPresence(null);
    },
    [session],
  );

  return publish;
}
