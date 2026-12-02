// What the outline's structural verbs do: new lines and splits, joining a
// line to the one above, indent and outdent, moves and deletes for one block
// or a selection, and their Vim counterparts. Each sends one command per user
// gesture; the core owns ordering, validation and the undo group.

import { useRef, type RefObject } from "react";
import { flushSync } from "react-dom";
import type { Command } from "../../core-port/commands";
import { isProvisional } from "../../core-port/provisional";
import type { GraphSession } from "../../core-port/session";
import {
  findBlock,
  type BlockSnapshot,
  type OutlineOwner,
  type PageReferenceSpan,
} from "../../core-port/snapshot";
import { rowIndexOf, type OutlineRow } from "../../entities/outline";
import { useI18n } from "../../i18n";
import { isTouch } from "@/ui/input-modality";
import { useNotify } from "../notify/context";
import type { BlockActivationMethod } from "../blocks/editor/activation";
import { bufferIsClean } from "../../content/content-buffer";
import { contentSessionsFor } from "../../content/content-session";
import { joinInlineContentProjections, planInlineEdit } from "../../content/inline-content";
import type {
  NewCreation,
  OutlineDraftAction,
  OutlineDraftState,
  PendingMerge,
} from "./draft-state";
import { EMPTY_PROJECTION, type EditorContext, type InputMethod } from "./editor";
import { coveredMask, selectionRoots } from "./selection";
import { nextCollapsed, rowAbove, siblingMove, survivorAfter } from "./structure";
import type { BlockSelection } from "./use-block-selection";

export function useStructureVerbs({
  session,
  owner,
  ownerRef,
  readonly,
  outlineRef,
  rowsRef,
  collapsedRef,
  setCollapsed,
  selection,
  readDraftState,
  dispatchDraft,
  draftOf,
  pageReferencesOf,
  flushNow,
  cancelFlush,
  run,
  activateBlock,
  createBlock,
  submitMerge,
}: {
  session: GraphSession;
  owner: OutlineOwner;
  ownerRef: RefObject<OutlineOwner>;
  readonly: boolean;
  outlineRef: RefObject<{ blocks: BlockSnapshot[] }>;
  rowsRef: RefObject<OutlineRow[]>;
  collapsedRef: RefObject<ReadonlySet<string>>;
  setCollapsed: (update: (current: ReadonlySet<string>) => ReadonlySet<string>) => void;
  selection: BlockSelection;
  readDraftState: () => OutlineDraftState;
  dispatchDraft: (action: OutlineDraftAction) => void;
  draftOf: (row: OutlineRow) => string;
  pageReferencesOf: (block: BlockSnapshot) => readonly PageReferenceSpan[];
  flushNow: (id: string) => Promise<boolean>;
  cancelFlush: (id: string) => void;
  run: (command: Command, summary: string) => Promise<unknown>;
  activateBlock: (
    id: string | null,
    caret: number | undefined,
    inputMethod: BlockActivationMethod,
  ) => void;
  createBlock: (operation: NewCreation, inputMethod: InputMethod) => void;
  submitMerge: (operation: PendingMerge) => void;
}) {
  const notify = useNotify();
  const { message } = useI18n();
  const { selectedRef, clearSelection } = selection;
  const mergeSequence = useRef(0);
  const preparingMerge = useRef(false);

  const indent = (row: OutlineRow) => {
    void flushNow(row.block.id);
    // The block becomes the last child of the sibling above it. A collapsed
    // sibling opens, so the block and its caret stay where the reader is.
    const siblings = row.parentId
      ? (findBlock(outlineRef.current, row.parentId)?.children ?? [])
      : outlineRef.current.blocks;
    const parent = siblings[row.index - 1]?.id;
    if (parent && collapsedRef.current.has(parent)) {
      setCollapsed((current) => nextCollapsed(current, parent));
    }
    void run(
      { type: "indent_blocks", owner, block_ids: [row.block.id] },
      message("failure.indentBlock"),
    );
  };
  const outdent = (row: OutlineRow) => {
    void flushNow(row.block.id);
    void run(
      { type: "outdent_blocks", owner, block_ids: [row.block.id] },
      message("failure.outdentBlock"),
    );
  };
  /** One user gesture over a selection crosses the core boundary as one command. */
  const restructureSelection = (type: "indent_blocks" | "outdent_blocks") => {
    const roots = selectionRoots(rowsRef.current, selectedRef.current);
    if (roots.length === 0) return;
    void run(
      { type, owner, block_ids: roots.map((root) => root.block.id) },
      message(type === "indent_blocks" ? "failure.indentBlock" : "failure.outdentBlock"),
    );
  };

  const enqueuePendingInsert: EditorContext["enqueuePendingInsert"] = (row, mode, inputMethod) => {
    createBlock(
      { kind: "insert", anchorId: row.block.id, mode, created: EMPTY_PROJECTION },
      inputMethod,
    );
  };
  const enqueuePendingSplit: EditorContext["enqueuePendingSplit"] = (
    row,
    index,
    head,
    tail,
    asChild,
    inputMethod,
  ) => {
    const leading = index === 0;
    createBlock(
      {
        kind: "split",
        anchorId: row.block.id,
        mode: leading ? "before" : asChild ? "child" : "sibling",
        splitIndex: index,
        source: leading ? tail : head,
        created: leading ? head : tail,
      },
      inputMethod,
    );
  };
  const mergeBackward: EditorContext["mergeBackward"] = (row, allRows, textarea, inputMethod) => {
    if (preparingMerge.current) return;
    const pending = isProvisional(row.block.id);
    if (readDraftState().pendingOperations.length > 0 && !pending) return;
    // The line above: the previous sibling, or its last shown descendant.
    const target = row.index > 0 ? allRows[rowIndexOf(allRows, row.block.id) - 1] : undefined;
    if (!target || (!pending && isProvisional(target.block.id))) return;
    // A block still being created saves its input behind its creation, which
    // is already ahead of the merge in the queue.
    const dirty = [target.block.id, row.block.id].filter((id) => {
      const buffer = readDraftState().buffers.get(id);
      return !isProvisional(id) && buffer && !bufferIsClean(buffer);
    });
    if (dirty.length) {
      // Establish both authored sources before installing the merged source.
      // Queue-time lowering must still see each endpoint's original pieces.
      preparingMerge.current = true;
      void Promise.all(
        dirty.map((id) => {
          cancelFlush(id);
          return contentSessionsFor(session).target(ownerRef.current, id).submit();
        }),
      )
        .then(() => {
          preparingMerge.current = false;
          const current = rowsRef.current.find((entry) => entry.block.id === row.block.id);
          if (current) mergeBackward(current, rowsRef.current, textarea, inputMethod);
        })
        .catch((error: unknown) => {
          preparingMerge.current = false;
          notify.failure(message("failure.mergeBlock"), error);
        });
      return;
    }
    const targetContent = {
      markdown: draftOf(target),
      pageReferences: pageReferencesOf(target.block),
    };
    const projectedSource = draftOf(row);
    const projectedReferences = pageReferencesOf(row.block);
    const liveSource = textarea.value;
    const liveReferences =
      liveSource === projectedSource
        ? projectedReferences
        : (planInlineEdit(row.block.id, projectedSource, projectedReferences, liveSource)
            ?.references ?? projectedReferences);
    void flushNow(target.block.id);
    void flushNow(row.block.id);
    mergeSequence.current += 1;
    const operation: PendingMerge = {
      kind: "merge",
      id: `merge-${mergeSequence.current}`,
      sourceId: row.block.id,
      targetId: target.block.id,
      merged: joinInlineContentProjections(targetContent, {
        markdown: liveSource,
        pageReferences: liveReferences,
      }),
      joinCaret: targetContent.markdown.length,
    };
    flushSync(() => {
      dispatchDraft({ type: "enqueue", operation });
      activateBlock(target.block.id, targetContent.markdown.length, inputMethod);
    });
    submitMerge(operation);
  };
  const runVimStructure: EditorContext["runVimStructure"] = (kind, row, allRows, count) => {
    if (readonly) return;
    void flushNow(row.block.id);
    const start = rowIndexOf(allRows, row.block.id);
    if (start < 0) return;
    const ids = new Set(
      allRows
        .slice(start, Math.min(allRows.length, start + Math.max(1, count)))
        .map((entry) => entry.block.id),
    );
    const blockIds = selectionRoots(allRows, ids).map((entry) => entry.block.id);
    if (blockIds.length === 0) return;
    if (kind === "delete") {
      const fallback = survivorAfter(allRows, coveredMask(allRows, new Set(blockIds)), start);
      void run(
        { type: "delete_blocks", owner, block_ids: blockIds },
        message("failure.deleteBlocks", { count: blockIds.length }),
      ).then(() => activateBlock(fallback?.block.id ?? null, 0, "programmatic"));
      return;
    }
    void run(
      {
        type: kind === "indent" ? "indent_blocks" : "outdent_blocks",
        owner,
        block_ids: blockIds,
      },
      message(kind === "indent" ? "failure.indentBlock" : "failure.outdentBlock"),
    );
  };

  const insertRootBlock: EditorContext["insertRootBlock"] = (index, inputMethod) => {
    void session
      .execute({ type: "insert_block", owner, parent: null, index, markdown: "" })
      .then((result) => {
        if (result.created_block) activateBlock(result.created_block, 0, inputMethod);
      })
      .catch((error: unknown) => notify.failure(message("failure.addBlock"), error));
  };

  const menu: Omit<EditorContext["menu"], "copySelection"> = {
    addChild: (row) => {
      void flushNow(row.block.id);
      if (collapsedRef.current.has(row.block.id)) {
        setCollapsed((current) => nextCollapsed(current, row.block.id));
      }
      enqueuePendingInsert(row, "child", "context_menu");
    },
    indent,
    outdent,
    move: (row, delta) => {
      void flushNow(row.block.id);
      const command = siblingMove(rowsRef.current, row, delta, owner);
      if (command)
        void run(command, message(delta < 0 ? "failure.moveBlockUp" : "failure.moveBlockDown"));
    },
    remove: (row, allRows) => {
      const previous = rowAbove(allRows, row.block.id)?.block.id ?? null;
      void run(
        { type: "delete_blocks", owner, block_ids: [row.block.id] },
        message("failure.deleteBlock"),
      ).then(() => {
        // On touch, entering the row above would raise the keyboard unasked.
        if (!isTouch()) activateBlock(previous, undefined, "programmatic");
      });
    },
    indentSelection: () => restructureSelection("indent_blocks"),
    outdentSelection: () => restructureSelection("outdent_blocks"),
    moveSelection: (delta) => {
      const roots = selectionRoots(rowsRef.current, selectedRef.current);
      const parentId = roots[0]?.parentId ?? null;
      if (roots.length === 0 || roots.some((root) => root.parentId !== parentId)) return;
      const siblings = parentId
        ? (findBlock(outlineRef.current, parentId)?.children ?? [])
        : outlineRef.current.blocks;
      const first = roots[0].index;
      const last = roots[roots.length - 1].index;
      // Only an unbroken run moves as one; a scattered one has no single place.
      if (last - first + 1 !== roots.length) return;
      if (delta < 0 ? first === 0 : last === siblings.length - 1) return;
      const after = delta < 0 ? (siblings[first - 2]?.id ?? null) : siblings[last + 1].id;
      void run(
        {
          type: "move_blocks",
          block_ids: roots.map((root) => root.block.id),
          owner,
          parent: parentId,
          after,
        },
        message("failure.moveBlocks", { count: roots.length }),
      );
    },
    removeSelection: () => {
      const roots = selectionRoots(rowsRef.current, selectedRef.current);
      if (roots.length === 0) return;
      const fallback = rowAbove(rowsRef.current, roots[0].block.id)?.block.id ?? null;
      clearSelection();
      void run(
        { type: "delete_blocks", owner, block_ids: roots.map((root) => root.block.id) },
        message("failure.deleteBlocks", { count: roots.length }),
      ).then(() => activateBlock(fallback, undefined, "programmatic"));
    },
  };

  return {
    editor: {
      enqueuePendingInsert,
      enqueuePendingSplit,
      mergeBackward,
      runVimStructure,
      insertRootBlock,
    },
    menu,
  };
}
