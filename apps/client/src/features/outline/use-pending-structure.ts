// Structural edits the outline shows before the core has made them: a new
// block (insert or split) and a merge of two blocks. Each is recorded as a
// pending operation and queued in the graph session at once; the session
// serializes it ahead of everything addressed to the rows it affects.

import { useCallback, type RefObject } from "react";
import { flushSync } from "react-dom";
import type { GraphSession } from "../../core-port/session";
import { CorePortFailure } from "../../core-worker";
import type { Command, SplitPlacement } from "../../core-port/commands";
import { findOutline, type BlockSnapshot, type OutlineOwner } from "../../core-port/snapshot";
import { flattenOutline } from "../../entities/outline";
import { useI18n } from "../../i18n";
import { useNotify } from "../notify/context";
import { failureReason } from "../notify/errors";
import type { BlockActivationMethod } from "../blocks/editor/activation";
import { contentSessionsFor } from "../blocks/editor/content-session";
import type { InlineContentProjection } from "../blocks/editor/inline-content";
import {
  dependentCreations,
  type NewCreation,
  type OutlineDraftAction,
  type OutlineDraftState,
  type PendingCreation,
  type PendingMerge,
} from "./draft-state";
import type { InputMethod } from "./editor";

/** The reason a creation reports when the block it would follow is gone. */
const ANCHOR_GONE = "The block it would follow is gone.";

export function usePendingStructure({
  session,
  ownerRef,
  outlineRef,
  collapsedRef,
  readDraftState,
  readDraft,
  dispatchDraft,
  focusedRef,
  activateBlock,
  flushNow,
  cancelFlush,
}: {
  session: GraphSession;
  ownerRef: RefObject<OutlineOwner>;
  outlineRef: RefObject<{ blocks: BlockSnapshot[] }>;
  collapsedRef: RefObject<ReadonlySet<string>>;
  readDraftState: () => OutlineDraftState;
  readDraft: (id: string) => InlineContentProjection | undefined;
  dispatchDraft: (action: OutlineDraftAction) => void;
  focusedRef: RefObject<string | null>;
  activateBlock: (
    id: string | null,
    caret: number | undefined,
    inputMethod: BlockActivationMethod,
  ) => void;
  flushNow: (id: string) => Promise<boolean>;
  cancelFlush: (id: string) => void;
}) {
  const notify = useNotify();
  const { message } = useI18n();

  /**
   * Drops pending rows whose blocks will never exist, with every row placed
   * relative to them. Whatever the user typed into them goes with them, so this
   * is never allowed to happen quietly.
   */
  const abandonCreations = useCallback(
    (blockIds: readonly string[], reason: string) => {
      const operations = readDraftState().pendingOperations;
      const fallen = new Set(dependentCreations(operations, blockIds));
      const creations = operations.filter(
        (entry): entry is PendingCreation => entry.kind !== "merge" && fallen.has(entry.blockId),
      );
      if (creations.length === 0) return;
      const typed = creations.some(
        (entry) =>
          (readDraft(entry.blockId)?.markdown ?? entry.created.markdown) !== entry.created.markdown,
      );
      const fallback = creations.find((entry) => !fallen.has(entry.anchorId))?.anchorId ?? null;
      dispatchDraft({ type: "abandon", blockIds });
      const focused = focusedRef.current;
      if (focused && fallen.has(focused)) activateBlock(fallback, undefined, "programmatic");
      notify.show({
        tone: "danger",
        key: "pending-insert-abandoned",
        title: message("outline.newBlocksFailed", { count: creations.length }),
        detail: typed ? message("outline.pendingTypedLost", { reason }) : reason,
      });
    },
    [activateBlock, dispatchDraft, message, notify, readDraft, readDraftState],
  );

  /**
   * A structural command applied but its publication could not be read. The
   * created identity is real, so the pending projection stays until a later
   * publication can show it; a repeated read failure waits for the next one and
   * never falls into rejection handling.
   */
  const retainAppliedResult = useCallback(
    async (error: unknown) => {
      if (!(error instanceof CorePortFailure && error.applied)) throw error;
      notify.failure(message("failure.lastEdit"), error);
      await new Promise<void>((resolve) => {
        let revision = session.getState().canonicalRevision;
        let checking = false;
        let finished = false;
        let unsubscribe = () => {};
        const refresh = async () => {
          if (checking || finished) return;
          checking = true;
          try {
            await session.executePrepared(() => null);
            if (finished) return;
            finished = true;
            unsubscribe();
            resolve();
          } catch (readError: unknown) {
            if (!finished) notify.failure(message("failure.lastEdit"), readError);
          } finally {
            checking = false;
          }
        };
        const observe = () => {
          const current = session.getState();
          if (current.status === "closed") {
            finished = true;
            unsubscribe();
          } else if (current.canonicalRevision !== revision) {
            revision = current.canonicalRevision;
            void refresh();
          }
        };
        unsubscribe = session.subscribe(observe);
        observe();
        void refresh();
      });
      return error.applied;
    },
    [message, notify, session],
  );

  /**
   * Queues the command that creates a pending row's block. Its placement is
   * computed inside the session queue, against the snapshot every earlier job
   * published: a remote import or structural command queued ahead may move the
   * anchor, and an index from an older snapshot would place the new block on
   * the wrong side of it.
   */
  const submitCreation = useCallback(
    (operation: PendingCreation) => {
      const placement: SplitPlacement =
        operation.mode === "before"
          ? "before"
          : operation.mode === "child"
            ? "first_child"
            : "after";
      const command = (): Command | null => {
        const anchorId = session.blockId(operation.anchorId);
        if (!anchorId) return null;
        const current = findOutline(session.getState().snapshot, ownerRef.current);
        const anchor = flattenOutline(current ?? outlineRef.current, collapsedRef.current).find(
          (row) => row.block.id === anchorId,
        );
        if (!anchor) return null;
        if (operation.kind === "split") {
          return {
            type: "split_block",
            owner: ownerRef.current,
            block_id: anchorId,
            index: operation.splitIndex,
            placement,
          };
        }
        return {
          type: "insert_block",
          owner: ownerRef.current,
          parent: operation.mode === "child" ? anchorId : anchor.parentId,
          index:
            operation.mode === "before"
              ? anchor.index
              : operation.mode === "child"
                ? 0
                : anchor.index + 1,
          markdown: operation.created.markdown,
        };
      };
      void session
        .executePrepared(command, operation.blockId)
        .catch(retainAppliedResult)
        .then((result) => {
          if (!result) abandonCreations([operation.blockId], ANCHOR_GONE);
          else if (!result.created_block)
            abandonCreations([operation.blockId], message("outline.engineMissingId"));
        })
        .catch((error: unknown) =>
          abandonCreations([operation.blockId], failureReason(error, message)),
        );
    },
    [abandonCreations, collapsedRef, message, outlineRef, ownerRef, retainAppliedResult, session],
  );

  /** Shows and focuses a new block at once, then queues its creation. */
  const createBlock = useCallback(
    (operation: NewCreation, inputMethod: InputMethod) => {
      const created = { ...operation, blockId: session.reserveBlock() } as PendingCreation;
      // Enter must return with the new textarea already mounted and focused;
      // the following key may arrive in the next browser task with no delay.
      flushSync(() => {
        dispatchDraft({ type: "enqueue", operation: created });
        activateBlock(created.blockId, 0, inputMethod);
      });
      submitCreation(created);
    },
    [activateBlock, dispatchDraft, session, submitCreation],
  );

  /** Queues a merge whose combined row is already shown. */
  const submitMerge = useCallback(
    (operation: PendingMerge) => {
      // Either endpoint may have been created since; read its current name.
      const current = () =>
        readDraftState().pendingOperations.find(
          (entry): entry is PendingMerge => entry.kind === "merge" && entry.id === operation.id,
        ) ?? operation;
      void contentSessionsFor(session)
        .target(ownerRef.current, operation.targetId)
        .applyProjected({
          type: "merge_block_backward",
          owner: ownerRef.current,
          block_id: operation.sourceId,
          target: operation.targetId,
        })
        .catch(retainAppliedResult)
        .then(() => {
          const { targetId } = current();
          const typed = readDraft(targetId)?.markdown ?? operation.merged.markdown;
          const active = document.activeElement;
          const caret =
            active instanceof HTMLTextAreaElement ? active.selectionStart : operation.joinCaret;
          const wasFocused = focusedRef.current === targetId;
          flushSync(() => {
            dispatchDraft({ type: "complete-merge", id: operation.id });
            if (wasFocused) activateBlock(targetId, caret, "programmatic");
          });
          if (typed !== operation.merged.markdown) void flushNow(targetId);
        })
        .catch((error: unknown) => {
          const { targetId, sourceId } = current();
          cancelFlush(targetId);
          flushSync(() => {
            dispatchDraft({ type: "fail-merge", id: operation.id });
            activateBlock(sourceId, 0, "programmatic");
          });
          notify.failure(message("failure.mergeBlock"), error);
        });
    },
    [
      activateBlock,
      cancelFlush,
      dispatchDraft,
      flushNow,
      message,
      notify,
      ownerRef,
      readDraft,
      readDraftState,
      retainAppliedResult,
      session,
    ],
  );

  return { createBlock, submitMerge };
}
