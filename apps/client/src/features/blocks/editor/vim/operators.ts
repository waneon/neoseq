// Operators: the pending state after `d`, `c`, `>` or `<`, and what completes it.

import { editEffect, editing, handled, surfaceEffect, type VimInterpretation } from "./effects";
import { commandCount, countDigit, type VimKey } from "./keys";
import { delegatedWordMotion, motionFor, motionRange } from "./motions";
import {
  caretOf,
  insertState,
  normalState,
  type VimOperator,
  type VimSnapshot,
  type VimState,
} from "./state";
import { wordObjectRange } from "./text-objects";

const OPERATOR_KEYS: Record<string, VimOperator> = {
  d: "delete",
  c: "change",
  ">": "indent",
  "<": "outdent",
};

/** The operator `key` starts in Normal mode and repeats to act linewise. */
export function operatorForKey(key: string): VimOperator | null {
  return OPERATOR_KEYS[key] ?? null;
}

type TextOperator = "delete" | "change";

function isTextOperator(operator: VimOperator | null): operator is TextOperator {
  return operator === "delete" || operator === "change";
}

/**
 * Apply a text operator to `from..to`. Delete stays in Normal and change
 * enters Insert, even over an empty range such as `c$` on an empty line. A
 * missing range means the motion or object failed, and the command aborts.
 */
export function applyTextOperator(
  operator: TextOperator,
  snapshot: VimSnapshot,
  range: { from: number; to: number } | null,
): VimInterpretation {
  if (!range) return handled(normalState());
  const changing = operator === "change";
  return editing(
    snapshot,
    changing ? insertState() : normalState(),
    range.to > range.from ? [editEffect(snapshot, range.from, range.to, "", changing)] : [],
  );
}

/** The range an operator takes over the motion `key`, or null when none applies. */
export function operatorMotionRange(
  snapshot: VimSnapshot,
  key: string,
  count: number,
  desiredColumn: number | null,
): { from: number; to: number } | null {
  const caret = caretOf(snapshot);
  const motion = motionFor(snapshot.value, caret, key, count, desiredColumn, "operator");
  if (!motion || motion.kind === "surface") return null;
  return motionRange(snapshot.value, caret, motion.position, motion.inclusive);
}

/** `dd`, `cc`, `>>` and `<<`: the operator applied to whole units. */
function linewise(operator: VimOperator, snapshot: VimSnapshot, count: number): VimInterpretation {
  switch (operator) {
    case "delete":
      return editing(snapshot, normalState(), [surfaceEffect({ type: "delete-unit", count })]);
    case "change":
      return editing(snapshot, insertState(), [
        editEffect(snapshot, 0, snapshot.value.length, "", true),
      ]);
    case "indent":
    case "outdent":
      return editing(snapshot, normalState(), [surfaceEffect({ type: operator, count })]);
  }
}

export function interpretOperator(
  state: VimState,
  snapshot: VimSnapshot,
  key: VimKey,
): VimInterpretation {
  const counted = countDigit(state, key);
  if (counted) return handled(counted);
  const { operator } = state;
  const count = commandCount(state);

  if (
    isTextOperator(operator) &&
    state.textObject === null &&
    (key.key === "i" || key.key === "a")
  ) {
    return handled({ ...state, textObject: key.key === "i" ? "inner" : "around" });
  }
  if (state.textObject !== null) {
    if (!isTextOperator(operator) || key.key !== "w") return handled(normalState());
    return applyTextOperator(
      operator,
      snapshot,
      wordObjectRange(snapshot.value, caretOf(snapshot), state.textObject, count),
    );
  }
  if (operator !== null && operatorForKey(key.key) === operator) {
    return linewise(operator, snapshot, count);
  }
  if (!isTextOperator(operator)) return handled(normalState());

  const delegated = delegatedWordMotion(snapshot, key.key, count, operator);
  if (delegated) {
    return editing(snapshot, operator === "change" ? insertState() : normalState(), [delegated]);
  }
  return applyTextOperator(
    operator,
    snapshot,
    operatorMotionRange(snapshot, key.key, count, state.desiredColumn),
  );
}
