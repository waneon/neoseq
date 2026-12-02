// What the interpreter emits: text effects the textarea applies, and surface
// commands the hosting editor adapts under its own structural rules.

import { normalState, type VimSnapshot, type VimState } from "./state";
import { normalCaretAfterEdit } from "./text";
import type { VimWordMotion } from "./words";

export interface VimWordMotionCommand {
  type: "word-motion";
  motion: VimWordMotion;
  count: number;
  caret: number;
  operator: "delete" | "change" | null;
}

export type VimVisualLineCommand =
  | {
      type: "visual-line";
      action: "begin";
      count: number;
      caret: number;
      column: number;
    }
  | { type: "visual-line"; action: "move"; direction: -1 | 1; count: number }
  | { type: "visual-line"; action: "edge"; edge: "first" | "last" }
  | { type: "visual-line"; action: "cancel" }
  | {
      type: "visual-line";
      action: "delete" | "indent" | "outdent";
    };

export type VimSurfaceCommand =
  | { type: "focus"; direction: -1 | 1; count: number; column: number }
  | { type: "focus-edge"; edge: "first" | "last" }
  | VimWordMotionCommand
  | { type: "open"; side: "before" | "after" }
  | { type: "delete-unit"; count: number }
  | { type: "indent"; count: number }
  | { type: "outdent"; count: number }
  | { type: "history"; redo: boolean }
  | VimVisualLineCommand;

export type VimEffect =
  | { kind: "selection"; start: number; end: number }
  | {
      kind: "edit";
      from: number;
      to: number;
      insert: string;
      selectionStart: number;
      selectionEnd: number;
    }
  | { kind: "surface"; command: VimSurfaceCommand };

export interface VimInterpretation {
  handled: boolean;
  state: VimState;
  effects: VimEffect[];
}

export function handled(state: VimState, effects: VimEffect[] = []): VimInterpretation {
  return { handled: true, state, effects };
}

export function passed(state: VimState): VimInterpretation {
  return { handled: false, state, effects: [] };
}

/**
 * A command that edits or enters Insert. On a read-only surface it settles
 * in Normal mode with no effects instead.
 */
export function editing(
  snapshot: VimSnapshot,
  state: VimState,
  effects: VimEffect[] = [],
): VimInterpretation {
  return snapshot.editable ? handled(state, effects) : handled(normalState());
}

export function caretEffect(caret: number): VimEffect {
  return { kind: "selection", start: caret, end: caret };
}

export function surfaceEffect(command: VimSurfaceCommand): VimEffect {
  return { kind: "surface", command };
}

/** Replace `from..to` with `insert`, leaving a caret valid for the mode entered. */
export function editEffect(
  snapshot: VimSnapshot,
  from: number,
  to: number,
  insert: string,
  insertMode: boolean,
): VimEffect {
  const next = `${snapshot.value.slice(0, from)}${insert}${snapshot.value.slice(to)}`;
  const position = from + insert.length;
  const caret = insertMode ? position : normalCaretAfterEdit(next, position);
  return {
    kind: "edit",
    from,
    to,
    insert,
    selectionStart: caret,
    selectionEnd: caret,
  };
}
