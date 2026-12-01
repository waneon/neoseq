// When typed text in the outline reaches the graph. Input waits for a short
// pause, but never longer than a bound, so continuous typing still reaches the
// graph and peers. Leaving the outline, hiding the page, and releasing input a
// completion menu held all save at once.

import { useCallback, useEffect, useRef, type RefObject } from "react";
import type { GraphSession } from "../../core-port/session";
import type { OutlineOwner } from "../../core-port/snapshot";
import { useLatest } from "../../lib/react";
import { bufferCommand } from "../blocks/editor/content-buffer";
import { contentSessionsFor } from "../blocks/editor/content-session";
import type { OutlineDraftState } from "./draft-state";

const FLUSH_DEBOUNCE_MS = 400;
/** Continuous typing still reaches the graph, and peers, this often. */
const FLUSH_MAX_WAIT_MS = 2000;

export interface DraftSaving {
  /** Saves a block's waiting input now; false when it could not be saved. */
  flushNow(id: string): Promise<boolean>;
  /** Saves a block's input once typing pauses. */
  scheduleFlush(id: string): void;
  /** Holds a block's input back, for a composition or an open completion. */
  cancelFlush(id: string): void;
}

export function useDraftSaving({
  session,
  ownerRef,
  readDraftState,
  composing,
  heldBlock,
  onFailure,
}: {
  session: GraphSession;
  ownerRef: RefObject<OutlineOwner>;
  readDraftState: () => OutlineDraftState;
  composing: RefObject<boolean>;
  /** The block an open completion holds input for; releasing it saves. */
  heldBlock: string | null;
  onFailure: (error: unknown) => void;
}): DraftSaving {
  const mounted = useRef(true);
  /** Each block's debounce timer and when its unsaved input began waiting. */
  const timers = useRef(new Map<string, { timer: ReturnType<typeof setTimeout>; since: number }>());
  const failure = useLatest(onFailure);

  const cancelFlush = useCallback((id: string) => {
    const scheduled = timers.current.get(id);
    if (scheduled) clearTimeout(scheduled.timer);
    timers.current.delete(id);
  }, []);

  const flush = useCallback(
    async (id: string): Promise<boolean> => {
      const owner = ownerRef.current;
      // The target follows a reserved block to its created id, so input
      // scheduled before the block existed still finds its draft.
      const target = contentSessionsFor(session).target(owner, id);
      const blockId = target.blockId;
      const state = readDraftState();
      // A merge's target saves once the canonical merge establishes its baseline.
      if (
        state.pendingOperations.some(
          (entry) => entry.kind === "merge" && entry.targetId === blockId,
        )
      )
        return false;
      const buffer = state.buffers.get(blockId);
      if (!buffer) return true;
      if (!bufferCommand(buffer, owner, blockId) && !target.hasPendingActions) return true;
      try {
        await target.submit();
        return true;
      } catch (error) {
        if (mounted.current) failure.current(error);
        return false;
      }
    },
    [failure, ownerRef, readDraftState, session],
  );

  const flushNow = useCallback(
    (id: string) => {
      cancelFlush(id);
      return flush(id);
    },
    [cancelFlush, flush],
  );

  const scheduleFlush = useCallback(
    (id: string) => {
      const since = timers.current.get(id)?.since ?? Date.now();
      cancelFlush(id);
      const delay = Math.min(FLUSH_DEBOUNCE_MS, since + FLUSH_MAX_WAIT_MS - Date.now());
      const timer = setTimeout(
        () => {
          timers.current.delete(id);
          void flush(id);
        },
        Math.max(0, delay),
      );
      timers.current.set(id, { timer, since });
    },
    [cancelFlush, flush],
  );

  const flushAll = useLatest(() => {
    for (const { timer } of timers.current.values()) clearTimeout(timer);
    timers.current.clear();
    for (const id of readDraftState().buffers.keys()) void flush(id);
  });

  // Leaving the route must not throw away input: a debounced keystroke, or one
  // held while a completion menu was open. The command still runs, while the
  // unmounted editor no longer reports through a surface that is gone.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      flushAll.current();
    };
  }, [flushAll]);

  // A hidden page may never come back: a closed tab or a discarded mobile app.
  useEffect(() => {
    const save = () => {
      if (document.visibilityState === "hidden" && !composing.current) flushAll.current();
    };
    document.addEventListener("visibilitychange", save);
    return () => document.removeEventListener("visibilitychange", save);
  }, [composing, flushAll]);

  // Typing into an open completion holds its input, so accepting a choice
  // commits the text and the choice as one edit. A menu that closes without a
  // choice releases that input to the ordinary save.
  const held = useRef<string | null>(null);
  useEffect(() => {
    const previous = held.current;
    held.current = heldBlock;
    if (previous && previous !== heldBlock) scheduleFlush(previous);
  }, [heldBlock, scheduleFlush]);

  return { flushNow, scheduleFlush, cancelFlush };
}
