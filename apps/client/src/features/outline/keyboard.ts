// What a key means inside a block's textarea. Completion menus answer first,
// then code blocks and Vim, then the outline's own structure keys. Every
// structural meaning goes through the editor's verbs, so a key never
// changes the graph or the caret in a way a pointer gesture could not.

import type { KeyboardEvent } from "react";
import { caretOnEdgeLine } from "../../ui/textarea-caret";
import { elementAnchor } from "@/ui/anchored";
import { isProvisional } from "../../core-port/provisional";
import { rowIndexOf, type OutlineRow } from "../../entities/outline";
import { bindingMatches, type useShortcutBindings } from "../commands/shortcuts";
import { isTaskCycleKey } from "../tasks/commands";
import { replaceTextRange } from "../blocks/editor/scripted-text";
import { caretForVerticalEntry, type VimSurfaceCommand } from "../blocks/editor/vim/engine";
import { applyVimTextEffect, vimKeyFromEvent } from "../blocks/editor/vim/dom";
import { BLOCK_SURFACE_POLICY } from "../blocks/editor/surface-policy";
import {
  canonicalContentBoundary,
  splitInlineContentProjection,
} from "../blocks/editor/inline-content";
import {
  closeLine,
  indent,
  indentUnit,
  newline,
  outdentBackspace,
  type CodeEdit,
} from "../code/editing";
import { codeFence } from "../code/fence";
import { blockTextarea } from "./dom";
import type { EditorContext } from "./editor";

export function onBlockKeyDown(
  editor: EditorContext,
  row: OutlineRow,
  rows: OutlineRow[],
  event: KeyboardEvent<HTMLTextAreaElement>,
  bindings: ReturnType<typeof useShortcutBindings>,
) {
  // Never let structural commands interrupt an active IME composition.
  if (event.nativeEvent.isComposing || event.keyCode === 229) return;
  if (isTaskCycleKey(event)) {
    event.preventDefault();
    editor.cycleTask(row);
    return;
  }
  if (editor.slashRequest?.blockId === row.block.id) {
    if (event.key === "Escape") {
      event.preventDefault();
      editor.closeSlash();
      return;
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      editor.acceptSlash(row);
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      editor.setSlashActive(Math.min(editor.slashActive + 1, editor.slashResults.length - 1));
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      editor.setSlashActive(Math.max(editor.slashActive - 1, 0));
      return;
    }
    if (event.key === "Tab") {
      // ⇥ means "take the highlighted command", as it does in the palette; it
      // must not also restructure the outline underneath the open menu.
      event.preventDefault();
      editor.acceptSlash(row);
      return;
    }
  }
  if (editor.hashRequest?.blockId === row.block.id) {
    if (event.key === "Escape") {
      event.preventDefault();
      editor.closeHash();
      return;
    }
    if ((event.key === "Enter" && !event.shiftKey) || event.key === "Tab") {
      event.preventDefault();
      editor.acceptHash(row);
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      editor.setHashActive(Math.min(editor.hashActive + 1, editor.hashResults.length - 1));
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      editor.setHashActive(Math.max(editor.hashActive - 1, 0));
      return;
    }
  }
  if (editor.pageRequest?.blockId === row.block.id) {
    if (event.key === "Escape") {
      event.preventDefault();
      editor.closePage();
      return;
    }
    if ((event.key === "Enter" && !event.shiftKey) || event.key === "Tab") {
      event.preventDefault();
      editor.acceptPage(row);
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      editor.setPageActive(Math.min(editor.pageActive + 1, editor.pageResults.length - 1));
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      editor.setPageActive(Math.max(editor.pageActive - 1, 0));
      return;
    }
  }
  if (handleCodeKey(editor, row, rows, event)) return;
  if (editor.keymap === "vim" && handleOutlineVim(editor, row, rows, event)) return;
  const textarea = event.currentTarget;
  const id = row.block.id;

  // Tab indents, so the keyboard's way out of the outline is Escape, then Tab:
  // that Tab moves focus as it does everywhere else. Any other key cancels it.
  if (event.key === "Escape") {
    editor.tabLeaves.current = true;
    return;
  }
  if (event.key === "Tab" && editor.tabLeaves.current) {
    editor.tabLeaves.current = false;
    return;
  }
  editor.tabLeaves.current = false;

  // The platform convention for "menu for the thing I am on". Without it the
  // block's verbs would be pointer-only now that the row has no ⋯ button.
  if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
    event.preventDefault();
    const bullet =
      textarea
        .closest<HTMLElement>('[data-testid="outline-row"]')
        ?.querySelector<HTMLElement>('[data-testid="block-bullet"]') ?? null;
    const bulletAnchor = elementAnchor(bullet);
    editor.openMenu(
      id,
      bulletAnchor ? { ...bulletAnchor, owner: textarea } : elementAnchor(textarea),
    );
    return;
  }

  // Undo and redo read from the same editable binding table as the rest of the
  // application; inside this textarea they mean the *document*, because here the
  // text the user is typing is the document.
  const isUndo = bindingMatches(event, bindings.undo);
  const isRedo = bindingMatches(event, bindings.redo);
  if (isRedo || isUndo) {
    event.preventDefault();
    editor.runHistory(id, isRedo);
    return;
  }

  // ⌘A/^A widens with each press: first the text, then the block. In an empty
  // block there is no text to take, so the first press already selects the block.
  if (
    (event.metaKey || event.ctrlKey) &&
    !event.altKey &&
    !event.shiftKey &&
    event.key.toLowerCase() === "a"
  ) {
    const value = editor.draftOf(row);
    const wholeTextSelected =
      textarea.selectionStart === 0 && textarea.selectionEnd === value.length;
    if (value.length === 0 || wholeTextSelected) {
      event.preventDefault();
      editor.selectOnly(row);
    }
    return;
  }

  if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    if (editor.readonly) return;
    handleEnter(editor, row, textarea);
    return;
  }

  if (event.key === "Tab") {
    event.preventDefault();
    if (editor.readonly) return;
    if (event.shiftKey) editor.menu.outdent(row);
    else editor.menu.indent(row);
    return;
  }

  if (event.key === "Backspace") {
    if (textarea.selectionStart === 0 && textarea.selectionEnd === 0) {
      event.preventDefault();
      if (editor.readonly) return;
      if (row.index > 0) {
        editor.mergeBackward(row, rows, textarea, "keyboard");
      } else if (row.depth > 0) {
        editor.menu.outdent(row);
      }
      return;
    }
  }

  // Delete at the end joins the line below, exactly as Backspace at its start does.
  if (
    event.key === "Delete" &&
    textarea.selectionStart === textarea.value.length &&
    textarea.selectionEnd === textarea.value.length
  ) {
    const next = rows[rowIndexOf(rows, id) + 1];
    const nextText = next ? blockTextarea(next.block.id) : null;
    if (next && next.index > 0 && nextText) {
      event.preventDefault();
      if (!editor.readonly) editor.mergeBackward(next, rows, nextText, "keyboard");
      return;
    }
  }

  if ((event.key === "ArrowUp" || event.key === "ArrowDown") && event.altKey) {
    event.preventDefault();
    if (editor.readonly) return;
    editor.menu.move(row, event.key === "ArrowUp" ? -1 : 1);
    return;
  }

  // The standard tree idiom, which the outline never had: collapse/expand from
  // the text edges, then step to the parent or first child. Without it the
  // collapse affordance was reachable only by pointer, on a control that is
  // deliberately not a tab stop.
  if (event.key === "ArrowLeft" && textarea.selectionStart === 0 && textarea.selectionEnd === 0) {
    const position = rowIndexOf(rows, id);
    if (row.hasChildren && !row.collapsed) {
      event.preventDefault();
      editor.toggleCollapse(id);
      return;
    }
    if (row.depth > 0) {
      for (let index = position - 1; index >= 0; index -= 1) {
        if (rows[index].depth < row.depth) {
          event.preventDefault();
          editor.flushNow(id);
          editor.activateBlock(rows[index].block.id, undefined, "keyboard");
          return;
        }
      }
    }
    return;
  }

  if (event.key === "ArrowRight" && textarea.selectionStart === textarea.value.length) {
    if (row.hasChildren && row.collapsed) {
      event.preventDefault();
      editor.toggleCollapse(id);
      return;
    }
    if (row.hasChildren) {
      const position = rowIndexOf(rows, id);
      const child = rows[position + 1];
      if (child && child.depth > row.depth) {
        event.preventDefault();
        editor.flushNow(id);
        editor.activateBlock(child.block.id, 0, "keyboard");
      }
    }
    return;
  }

  if (event.key === "ArrowUp" || event.key === "ArrowDown") {
    // A wrapped paragraph's lines are lines: the arrows move through them
    // before they leave the block.
    const atFirstLine = caretOnEdgeLine(textarea, "first");
    const atLastLine = caretOnEdgeLine(textarea, "last");
    const position = rowIndexOf(rows, id);
    if (event.key === "ArrowUp" && atFirstLine && position > 0) {
      event.preventDefault();
      editor.flushNow(id);
      editor.activateBlock(rows[position - 1].block.id, undefined, "keyboard");
    } else if (event.key === "ArrowDown" && atLastLine && position < rows.length - 1) {
      event.preventDefault();
      editor.flushNow(id);
      editor.activateBlock(rows[position + 1].block.id, 0, "keyboard");
    }
  }
}

/**
 * Keys inside a code block mean what they mean in a code editor: Enter breaks
 * the line, Tab indents, and the fence lines are never reached. Shift+Enter
 * leaves the code for a new block, and the first and last lines step to the
 * neighbouring blocks as a line of writing does.
 */
function handleCodeKey(
  editor: EditorContext,
  row: OutlineRow,
  rows: OutlineRow[],
  event: KeyboardEvent<HTMLTextAreaElement>,
): boolean {
  if (editor.sourceId === row.block.id) return false;
  if (editor.keymap === "vim" && editor.vim.state.mode !== "insert") return false;
  const textarea = event.currentTarget;
  const value = textarea.value;
  const fence = codeFence(value);
  if (!fence) return false;
  const { selectionStart: start, selectionEnd: end } = textarea;
  const collapsed = start === end;
  const modified = event.metaKey || event.ctrlKey || event.altKey;
  const apply = (edit: CodeEdit) => {
    event.preventDefault();
    if (editor.readonly) return true;
    replaceTextRange(textarea, edit.insert, edit.from, edit.to, "end");
    textarea.setSelectionRange(edit.selectionStart, edit.selectionEnd);
    editor.onInput(row, textarea.value, textarea);
    return true;
  };

  const unit = indentUnit(fence.body);
  if (event.key === "Enter" && !modified) {
    if (!event.shiftKey) return apply(newline(value, start, end, unit));
    event.preventDefault();
    if (editor.readonly) return true;
    textarea.setSelectionRange(value.length, value.length);
    handleEnter(editor, row, textarea);
    return true;
  }
  if (event.key === "Tab" && !modified) {
    return apply(indent(value, start, end, unit, event.shiftKey));
  }
  if ((event.key === "}" || event.key === "]" || event.key === ")") && !modified && collapsed) {
    const closing = closeLine(value, start, event.key, unit);
    if (closing) return apply(closing);
  }
  if (
    (event.metaKey || event.ctrlKey) &&
    !event.altKey &&
    !event.shiftKey &&
    event.key.toLowerCase() === "a"
  ) {
    // The code first, then the block, as ⌘A widens in writing.
    event.preventDefault();
    if (start === fence.bodyStart && end === fence.bodyEnd) editor.selectOnly(row);
    else textarea.setSelectionRange(fence.bodyStart, fence.bodyEnd);
    return true;
  }
  if (event.key === "Backspace" && collapsed && start > fence.bodyStart && !modified) {
    const outdent = outdentBackspace(value, start, unit);
    if (outdent) return apply(outdent);
  }
  if (event.key === "Backspace" && collapsed && start === fence.bodyStart) {
    event.preventDefault();
    // An empty code block unwraps into an empty line of writing.
    if (fence.body === "" && !editor.readonly) {
      replaceTextRange(textarea, "", 0, value.length, "end");
      editor.onInput(row, "", textarea);
    }
    return true;
  }
  if (event.key === "Delete" && collapsed && start === fence.bodyEnd) {
    event.preventDefault();
    return true;
  }
  if (
    !event.shiftKey &&
    collapsed &&
    ((event.key === "ArrowLeft" && start === fence.bodyStart) ||
      (event.key === "ArrowRight" && start === fence.bodyEnd))
  ) {
    event.preventDefault();
    return true;
  }
  if ((event.key === "ArrowUp" || event.key === "ArrowDown") && !modified) {
    const up = event.key === "ArrowUp";
    const atEdge = up
      ? !value.slice(fence.bodyStart, start).includes("\n")
      : !value.slice(end, fence.bodyEnd).includes("\n");
    if (!atEdge) return false;
    event.preventDefault();
    if (event.shiftKey) {
      if (up) textarea.setSelectionRange(fence.bodyStart, end, "backward");
      else textarea.setSelectionRange(start, fence.bodyEnd, "forward");
      return true;
    }
    const target = rows[rowIndexOf(rows, row.block.id) + (up ? -1 : 1)];
    if (target) {
      editor.flushNow(row.block.id);
      editor.activateBlock(target.block.id, up ? undefined : 0, "keyboard");
    }
    return true;
  }
  return false;
}

function handleOutlineVim(
  editor: EditorContext,
  row: OutlineRow,
  rows: OutlineRow[],
  event: KeyboardEvent<HTMLTextAreaElement>,
): boolean {
  const textarea = event.currentTarget;
  const interpretation = editor.vim.interpret(
    {
      value: textarea.value,
      selectionStart: textarea.selectionStart,
      selectionEnd: textarea.selectionEnd,
      editable: !editor.readonly,
      supportsVisualLine:
        BLOCK_SURFACE_POLICY.outline.visualLine && !editor.readonly && !isProvisional(row.block.id),
      supportsCrossBlockWords: BLOCK_SURFACE_POLICY.outline.crossBlockWords,
    },
    vimKeyFromEvent(event),
  );
  if (!interpretation.handled) return false;
  event.preventDefault();

  for (const effect of interpretation.effects) {
    if (effect.kind === "surface") {
      runOutlineVimSurface(editor, row, rows, textarea, effect.command);
      continue;
    }
    applyVimTextEffect(textarea, effect, (value, element, edit) => {
      editor.onInput(row, value, element, edit);
      // Normal-mode edits are complete commands, never completion prefixes.
      editor.closeSlash();
      editor.closeHash();
      editor.closePage();
    });
    editor.publishSelection(row.block.id, textarea);
  }
  return true;
}

function runOutlineVimSurface(
  editor: EditorContext,
  row: OutlineRow,
  rows: OutlineRow[],
  textarea: HTMLTextAreaElement,
  command: VimSurfaceCommand,
): void {
  if (command.type === "visual-line") {
    editor.runVimVisualLine(command, row, rows);
    return;
  }
  if (command.type === "history") {
    editor.runHistory(row.block.id, command.redo);
    return;
  }
  if (command.type === "word-motion") {
    editor.runVimWordMotion(command, row, rows, textarea);
    return;
  }
  if (command.type === "focus") {
    const current = rowIndexOf(rows, row.block.id);
    const target =
      rows[Math.max(0, Math.min(rows.length - 1, current + command.direction * command.count))];
    if (!target || target.block.id === row.block.id) return;
    editor.flushNow(row.block.id);
    const value = editor.draftOf(target);
    editor.activateBlock(
      target.block.id,
      caretForVerticalEntry(value, command.direction, command.column),
      "keyboard",
    );
    return;
  }
  if (command.type === "focus-edge") {
    const target = command.edge === "first" ? rows[0] : rows[rows.length - 1];
    if (!target) return;
    editor.flushNow(row.block.id);
    const value = editor.draftOf(target);
    editor.activateBlock(
      target.block.id,
      command.edge === "first" ? 0 : caretForVerticalEntry(value, -1, value.length),
      "keyboard",
    );
    return;
  }
  if (editor.readonly) return;
  if (command.type === "open") {
    editor.flushNow(row.block.id);
    if (command.side === "after") editor.enqueuePendingInsert(row, "sibling", "keyboard");
    else {
      editor.enqueuePendingSplit(
        row,
        0,
        { markdown: "", pageReferences: [] },
        {
          markdown: editor.draftOf(row),
          pageReferences: editor.pageReferencesOf(row.block),
        },
        false,
        "keyboard",
      );
    }
    return;
  }
  if (command.type === "delete-unit") {
    editor.runVimStructure("delete", row, rows, command.count);
    return;
  }
  editor.runVimStructure(command.type, row, rows, command.count);
}

export function handleEnter(editor: EditorContext, row: OutlineRow, textarea: HTMLTextAreaElement) {
  const id = row.block.id;
  const draft = editor.draftOf(row);
  if (draft.length === 0) {
    // An empty block has nothing to split. Enter here means "next line": the
    // new block goes below and takes the caret, exactly as it would have had
    // there been text. (A split at index 0 would instead insert *above* and
    // strand the caret on the wrong row.)
    editor.enqueuePendingInsert(
      row,
      row.hasChildren && !row.collapsed ? "child" : "sibling",
      "keyboard",
    );
    return;
  }
  const caretUtf16 = textarea.selectionStart;
  const boundary = canonicalContentBoundary(draft, editor.pageReferencesOf(row.block), caretUtf16);
  const split = splitInlineContentProjection(draft, editor.pageReferencesOf(row.block), boundary);
  editor.flushNow(id);
  editor.enqueuePendingSplit(
    row,
    boundary.index,
    split.head,
    split.tail,
    row.hasChildren && !row.collapsed,
    "keyboard",
  );
  // Enter at the very start opens a line above; the caret stays at the start
  // of the text, which moved down with its block.
  if (boundary.index === 0) editor.activateBlock(id, 0, "keyboard");
}
