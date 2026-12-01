// Vim's structural motions over the outline: Visual Line selection of whole
// blocks, and word motions and operators that cross block boundaries. The Vim
// grammar itself is a pure interpreter (`blocks/editor/vim/engine`); this hook
// carries out what it asks of the outline.

import { useCallback, type RefObject } from "react";
import type { Command } from "../../core-port/commands";
import type { GraphSession } from "../../core-port/session";
import type { OutlineOwner } from "../../core-port/snapshot";
import { isProvisional } from "../../core-port/provisional";
import { rowIndexOf, type OutlineRow } from "../../entities/outline";
import { useI18n } from "../../i18n";
import { useNotify } from "../notify/context";
import type { BlockActivationMethod } from "../blocks/editor/activation";
import { bufferSplices } from "../../content/content-buffer";
import type { InlineContentProjection } from "../../content/inline-content";
import {
  caretForVerticalEntry,
  normalCaretAfterEdit,
  wordEditsAcrossUnits,
  wordMotionAcrossUnits,
  type VimVisualLineCommand,
  type VimWordMotionCommand,
} from "../blocks/editor/vim/engine";
import type { VimSession } from "../blocks/editor/vim/session";
import type { OutlineDraftAction, OutlineDraftState } from "./draft-state";
import {
  coveredMask,
  edgeVisualLineIndex,
  selectableIds,
  selectionRoots,
  stepVisualLineIndex,
} from "./selection";
import { survivorAfter } from "./structure";
import type { BlockSelection, VisualLineRange } from "./use-block-selection";

export function useOutlineVim({
  session,
  owner,
  readonly,
  vim,
  rowsRef,
  selection,
  readDraft,
  readDraftState,
  dispatchDraft,
  flushNow,
  activateBlock,
  takeTreeFocus,
  revealNavigationTarget,
  publishSelection,
  closeCompletion,
  run,
}: {
  session: GraphSession;
  owner: OutlineOwner;
  readonly: boolean;
  vim: VimSession;
  rowsRef: RefObject<OutlineRow[]>;
  selection: BlockSelection;
  readDraft: (id: string) => InlineContentProjection | undefined;
  readDraftState: () => OutlineDraftState;
  dispatchDraft: (action: OutlineDraftAction) => void;
  flushNow: (id: string) => Promise<boolean>;
  activateBlock: (
    id: string | null,
    caret: number | undefined,
    inputMethod: BlockActivationMethod,
  ) => void;
  takeTreeFocus: () => void;
  revealNavigationTarget: (id: string | null) => void;
  publishSelection: (blockId: string, textarea: HTMLTextAreaElement) => void;
  closeCompletion: (kind: "slash" | "hash" | "page") => void;
  run: (command: Command, summary: string) => Promise<unknown>;
}) {
  const notify = useNotify();
  const { message } = useI18n();
  const { setSelected, selectedRef, setVisualLine, visualLineRef, anchorId, clearSelection } =
    selection;

  const visualCaret = useCallback(
    (range: VisualLineRange): number => {
      const allRows = rowsRef.current;
      const anchor = rowIndexOf(allRows, range.anchorId);
      const head = rowIndexOf(allRows, range.headId);
      const row = allRows[head];
      if (!row) return 0;
      const value = readDraft(row.block.id)?.markdown ?? row.block.markdown;
      if (head === anchor) return Math.min(range.returnCaret, value.length);
      return caretForVerticalEntry(value, head < anchor ? -1 : 1, range.returnColumn);
    },
    [readDraft, rowsRef],
  );

  const exitVisualLine = useCallback(
    (range: VisualLineRange) => {
      const caret = visualCaret(range);
      setVisualLine(null);
      anchorId.current = null;
      setSelected(new Set());
      return caret;
    },
    [anchorId, setSelected, setVisualLine, visualCaret],
  );

  const runVimVisualLine = useCallback(
    (command: VimVisualLineCommand, row?: OutlineRow, allRows: OutlineRow[] = rowsRef.current) => {
      if (command.action === "begin") {
        if (!row || readonly || isProvisional(row.block.id)) {
          vim.reset();
          return;
        }
        void flushNow(row.block.id);
        const anchor = rowIndexOf(allRows, row.block.id);
        if (anchor < 0) {
          vim.reset();
          return;
        }
        const head = stepVisualLineIndex(allRows, anchor, anchor, 1, command.count - 1);
        const range: VisualLineRange = {
          anchorId: row.block.id,
          headId: allRows[head].block.id,
          returnCaret: command.caret,
          returnColumn: command.column,
        };
        anchorId.current = range.anchorId;
        setVisualLine(range);
        setSelected(selectableIds(allRows, anchor, head));
        takeTreeFocus();
        revealNavigationTarget(range.headId);
        return;
      }

      const range = visualLineRef.current;
      if (!range) {
        vim.reset();
        return;
      }
      const anchor = rowIndexOf(allRows, range.anchorId);
      const head = rowIndexOf(allRows, range.headId);
      if (anchor < 0 || head < 0) {
        clearSelection();
        return;
      }

      if (command.action === "move" || command.action === "edge") {
        const target =
          command.action === "move"
            ? stepVisualLineIndex(allRows, anchor, head, command.direction, command.count)
            : edgeVisualLineIndex(allRows, anchor, command.edge);
        const next = { ...range, headId: allRows[target].block.id };
        setVisualLine(next);
        setSelected(selectableIds(allRows, anchor, target));
        revealNavigationTarget(next.headId);
        return;
      }
      if (command.action === "cancel") {
        activateBlock(range.headId, exitVisualLine(range), "keyboard");
        return;
      }

      const roots = selectionRoots(allRows, selectedRef.current);
      if (roots.length === 0) {
        activateBlock(range.headId, exitVisualLine(range), "keyboard");
        return;
      }
      const blockIds = roots.map((entry) => entry.block.id);
      if (command.action === "delete") {
        const mask = coveredMask(allRows, selectedRef.current);
        const fallback = survivorAfter(allRows, mask, mask.findIndex(Boolean));
        exitVisualLine(range);
        void run(
          { type: "delete_blocks", owner, block_ids: blockIds },
          message("failure.deleteBlocks", { count: roots.length }),
        ).then(() => activateBlock(fallback?.block.id ?? null, 0, "programmatic"));
        return;
      }
      activateBlock(range.headId, exitVisualLine(range), "keyboard");
      void run(
        {
          type: command.action === "indent" ? "indent_blocks" : "outdent_blocks",
          owner,
          block_ids: blockIds,
        },
        message(command.action === "indent" ? "failure.indentBlock" : "failure.outdentBlock"),
      );
    },
    [
      activateBlock,
      anchorId,
      clearSelection,
      flushNow,
      exitVisualLine,
      message,
      owner,
      readonly,
      revealNavigationTarget,
      rowsRef,
      run,
      selectedRef,
      setSelected,
      setVisualLine,
      takeTreeFocus,
      vim.reset,
      visualLineRef,
    ],
  );

  const runVimWordMotion = useCallback(
    (
      command: VimWordMotionCommand,
      row: OutlineRow,
      units: OutlineRow[],
      textarea: HTMLTextAreaElement,
    ) => {
      const current = units.findIndex((entry) => entry.block.id === row.block.id);
      if (current < 0) return;
      const values = units.map(
        (entry) => readDraft(entry.block.id)?.markdown ?? entry.block.markdown,
      );

      if (command.operator === null) {
        const target = wordMotionAcrossUnits(
          values,
          { unit: current, offset: command.caret },
          command.motion,
          command.count,
        );
        const targetRow = units[target.unit];
        if (!targetRow) return;
        if (targetRow.block.id === row.block.id) {
          textarea.setSelectionRange(target.offset, target.offset);
          publishSelection(row.block.id, textarea);
          return;
        }
        void flushNow(row.block.id);
        activateBlock(targetRow.block.id, target.offset, "keyboard");
        return;
      }

      if (readonly) return;
      const plan = wordEditsAcrossUnits(
        values,
        { unit: current, offset: command.caret },
        command.motion,
        command.count,
      );
      if (plan.edits.length === 0) {
        if (command.operator === "change") vim.reset();
        return;
      }

      const updates = plan.edits.flatMap((edit) => {
        const targetRow = units[edit.unit];
        if (!targetRow) return [];
        const value = values[edit.unit];
        return [{ row: targetRow, next: `${value.slice(0, edit.from)}${value.slice(edit.to)}` }];
      });
      if (updates.length === 0) return;

      for (const update of updates) void flushNow(update.row.block.id);
      for (const update of updates) {
        dispatchDraft({
          type: "edit",
          id: update.row.block.id,
          value: update.next,
          baselineIfAbsent: update.row.block.markdown,
          autoClosers: [],
        });
      }
      closeCompletion("slash");
      closeCompletion("hash");
      closeCompletion("page");

      const caretRow = units[plan.caret.unit];
      if (!caretRow) return;
      const caretValue =
        updates.find((update) => update.row.block.id === caretRow.block.id)?.next ??
        values[plan.caret.unit];
      const caret =
        command.operator === "change"
          ? Math.min(plan.caret.offset, caretValue.length)
          : normalCaretAfterEdit(caretValue, plan.caret.offset);
      const currentUpdate = updates.find((update) => update.row.block.id === row.block.id);
      if (caretRow.block.id === row.block.id) {
        if (currentUpdate) textarea.value = currentUpdate.next;
        textarea.setSelectionRange(caret, caret);
        publishSelection(row.block.id, textarea);
      } else {
        activateBlock(caretRow.block.id, caret, "keyboard");
      }

      const ids = updates.map((update) => update.row.block.id);
      const splices = updates.flatMap((update) => {
        const buffer = readDraftState().buffers.get(update.row.block.id);
        if (!buffer) return [];
        const result = bufferSplices(buffer, update.row.block.id);
        dispatchDraft({ type: "settle", id: update.row.block.id });
        return result;
      });
      if (splices.length === 0) return;
      void session
        .execute({ type: "splice_block_contents", owner, splices })
        .catch((error: unknown) => {
          dispatchDraft({ type: "clear", ids });
          notify.failure(message("failure.lastEdit"), error);
        });
    },
    [
      activateBlock,
      closeCompletion,
      dispatchDraft,
      flushNow,
      message,
      notify,
      owner,
      publishSelection,
      readDraft,
      readDraftState,
      readonly,
      session,
      vim.reset,
    ],
  );

  return { runVimVisualLine, runVimWordMotion };
}
