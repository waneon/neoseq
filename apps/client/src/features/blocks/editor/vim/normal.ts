// Normal mode: motions, mode entries and single-key commands.

import {
  caretEffect,
  editEffect,
  editing,
  handled,
  surfaceEffect,
  type VimInterpretation,
} from "./effects";
import { commandCount, countDigit, type VimKey } from "./keys";
import { delegatedWordMotion, motionFor } from "./motions";
import { applyTextOperator, operatorForKey, operatorMotionRange } from "./operators";
import {
  caretOf,
  insertState,
  normalState,
  operatorPendingState,
  visualLineState,
  type VimSnapshot,
  type VimState,
} from "./state";
import { firstNonBlank, lineEnd, lineStart, nextBoundary } from "./text";

function enterInsert(snapshot: VimSnapshot, key: "i" | "a" | "I" | "A"): VimInterpretation {
  const { value } = snapshot;
  const position = caretOf(snapshot);
  const caret =
    key === "i"
      ? position
      : key === "a"
        ? Math.min(lineEnd(value, position), nextBoundary(value, position))
        : key === "I"
          ? firstNonBlank(value, position)
          : lineEnd(value, position);
  return editing(snapshot, insertState(), [caretEffect(caret)]);
}

export function interpretNormal(
  state: VimState,
  snapshot: VimSnapshot,
  key: VimKey,
): VimInterpretation {
  if (state.prefix === "g") {
    return key.key === "g"
      ? handled(normalState(), [surfaceEffect({ type: "focus-edge", edge: "first" })])
      : handled(normalState());
  }
  const counted = countDigit(state, key);
  if (counted) return handled(counted);

  const count = commandCount(state);
  const caret = caretOf(snapshot);
  if (key.key === "V") {
    if (!snapshot.supportsVisualLine) return handled(normalState());
    return handled(visualLineState(), [
      surfaceEffect({
        type: "visual-line",
        action: "begin",
        count,
        caret,
        column: caret - lineStart(snapshot.value, caret),
      }),
    ]);
  }
  if (key.key === "g") return handled({ ...state, prefix: "g" });
  if (key.key === "G") {
    return handled(normalState(), [surfaceEffect({ type: "focus-edge", edge: "last" })]);
  }
  const operator = operatorForKey(key.key);
  if (operator) return handled(operatorPendingState(operator, count));
  if (key.key === "i" || key.key === "a" || key.key === "I" || key.key === "A") {
    return enterInsert(snapshot, key.key);
  }
  if (key.key === "o" || key.key === "O") {
    return editing(snapshot, insertState(), [
      surfaceEffect({ type: "open", side: key.key === "o" ? "after" : "before" }),
    ]);
  }
  if (key.key === "u") {
    return editing(snapshot, normalState(), [surfaceEffect({ type: "history", redo: false })]);
  }
  if (key.key === "Tab") {
    return editing(snapshot, normalState(), [
      surfaceEffect({ type: key.shift ? "outdent" : "indent", count }),
    ]);
  }
  if (key.key === "x" || key.key === "Delete") {
    return applyTextOperator("delete", snapshot, operatorMotionRange(snapshot, "l", count, null));
  }
  if (key.key === "D" || key.key === "C") {
    const to = lineEnd(snapshot.value, caret);
    const changing = key.key === "C";
    return editing(
      snapshot,
      changing ? insertState() : normalState(),
      to > caret ? [editEffect(snapshot, caret, to, "", changing)] : [],
    );
  }

  const delegated = delegatedWordMotion(snapshot, key.key, count, null);
  if (delegated) return handled(normalState(), [delegated]);
  const motion = motionFor(snapshot.value, caret, key.key, count, state.desiredColumn, "normal");
  if (motion?.kind === "surface") {
    return handled(normalState(motion.desiredColumn), [surfaceEffect(motion.command)]);
  }
  if (motion) return handled(normalState(motion.desiredColumn), [caretEffect(motion.position)]);
  // Once Normal mode owns an unmodified key, it must not fall through and type
  // that key into the native textarea or trigger the standard outline grammar.
  return handled(normalState());
}
