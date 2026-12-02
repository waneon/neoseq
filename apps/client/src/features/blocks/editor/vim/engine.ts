// A small, surface-neutral Vim grammar for Neoseq block text.
//
// The engine knows strings, insertion offsets, modes, counts and operators. It
// does not know React, textarea DOM, outline trees or query rows. Structural
// commands leave as intents so each editing surface can preserve its own rules.
//
// This module is the public entry: it routes a key to the mode that owns it.
// state.ts holds modes and transitions, keys.ts key classes and counts,
// text.ts graphemes, lines and caret rules, words.ts and motions.ts motions,
// units.ts word motions across text units, operators.ts and text-objects.ts
// operators, visual-line.ts Visual Line, and effects.ts what is emitted.

import { caretEffect, editing, handled, passed, surfaceEffect } from "./effects";
import type { VimInterpretation } from "./effects";
import { isEscape, isRedo, passesThrough, type VimKey } from "./keys";
import { interpretNormal } from "./normal";
import { interpretOperator } from "./operators";
import { caretOf, normalState, type VimSnapshot, type VimState } from "./state";
import { stepLeft } from "./text";
import { interpretVisualLine } from "./visual-line";

export type {
  VimEffect,
  VimInterpretation,
  VimSurfaceCommand,
  VimVisualLineCommand,
  VimWordMotionCommand,
} from "./effects";
export type { VimKey } from "./keys";
export {
  initialVimState,
  type VimMode,
  type VimOperator,
  type VimSnapshot,
  type VimState,
  type VimTextObjectModifier,
} from "./state";
export { caretForVerticalEntry, normalCaretAfterEdit } from "./text";
export {
  wordEditsAcrossUnits,
  wordMotionAcrossUnits,
  type VimWordEdit,
  type VimWordPosition,
} from "./units";
export type { VimWordMotion } from "./words";

export function interpretVimKey(
  state: VimState,
  snapshot: VimSnapshot,
  key: VimKey,
): VimInterpretation {
  if (state.mode === "insert") {
    if (!isEscape(key)) return passed(state);
    return handled(normalState(), [caretEffect(stepLeft(snapshot.value, caretOf(snapshot)))]);
  }
  if (state.mode === "visual-line") return interpretVisualLine(state, key);
  if (isEscape(key)) return handled(normalState());
  if (isRedo(key)) {
    return editing(snapshot, normalState(), [surfaceEffect({ type: "history", redo: true })]);
  }
  if (passesThrough(key)) return passed(state);
  if (state.mode === "operator-pending") return interpretOperator(state, snapshot, key);
  return interpretNormal(state, snapshot, key);
}
