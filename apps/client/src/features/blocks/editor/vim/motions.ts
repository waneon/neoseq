// Motions over one text value, and the range an operator takes over them.

import { surfaceEffect, type VimEffect, type VimSurfaceCommand } from "./effects";
import { motionKey } from "./keys";
import { caretOf, type VimSnapshot } from "./state";
import {
  caretAtColumn,
  firstNonBlank,
  lastCaret,
  lineEnd,
  lineIndexAt,
  lineStart,
  lineStarts,
  nextBoundary,
  stepLeft,
  stepRight,
} from "./text";
import { isInclusiveWordMotion, isWordMotion, wordTarget } from "./words";

export interface TextMotion {
  kind: "text";
  position: number;
  inclusive: boolean;
  desiredColumn: number | null;
}

/** A vertical motion that runs out of lines and continues in the host. */
export interface SurfaceMotion {
  kind: "surface";
  command: Extract<VimSurfaceCommand, { type: "focus" }>;
  desiredColumn: number;
}

export type Motion = TextMotion | SurfaceMotion;

function to(position: number, inclusive = false): TextMotion {
  return { kind: "text", position, inclusive, desiredColumn: null };
}

function verticalMotion(
  value: string,
  position: number,
  direction: -1 | 1,
  count: number,
  desiredColumn: number | null,
): Motion {
  const starts = lineStarts(value);
  const currentLine = lineIndexAt(starts, position);
  const column = desiredColumn ?? position - starts[currentLine];
  const targetLine = currentLine + direction * count;
  if (targetLine >= 0 && targetLine < starts.length) {
    return {
      kind: "text",
      position: caretAtColumn(value, starts[targetLine], column),
      inclusive: false,
      desiredColumn: column,
    };
  }
  const remaining = targetLine < 0 ? targetLine : targetLine - (starts.length - 1);
  return {
    kind: "surface",
    command: {
      type: "focus",
      direction,
      count: Math.max(1, Math.abs(remaining)),
      column,
    },
    desiredColumn: column,
  };
}

/** The motion `key` names from `position`, or null when it names none. */
export function motionFor(
  value: string,
  position: number,
  key: string,
  count: number,
  desiredColumn: number | null,
): Motion | null {
  const mapped = motionKey(key);
  if (mapped === "j" || mapped === "k") {
    return verticalMotion(value, position, mapped === "j" ? 1 : -1, count, desiredColumn);
  }
  if (mapped === "h" || mapped === "l") {
    let cursor = position;
    for (let step = 0; step < count; step += 1) {
      cursor = mapped === "h" ? stepLeft(value, cursor) : stepRight(value, cursor, "last-grapheme");
    }
    return to(cursor);
  }
  if (mapped === "0") return to(lineStart(value, position));
  if (mapped === "^") return to(firstNonBlank(value, position));
  if (mapped === "$") {
    let cursor = position;
    for (let step = 1; step < count; step += 1) {
      const end = lineEnd(value, cursor);
      if (end >= value.length) break;
      cursor = end + 1;
    }
    return to(lastCaret(value, cursor, "last-grapheme"), true);
  }
  if (isWordMotion(mapped)) {
    return to(wordTarget(value, position, mapped, count), isInclusiveWordMotion(mapped));
  }
  return null;
}

/** The text an operator takes between `origin` and a motion's target. */
export function motionRange(
  value: string,
  origin: number,
  target: number,
  inclusive: boolean,
): { from: number; to: number } {
  if (target >= origin) {
    return { from: origin, to: inclusive ? nextBoundary(value, target) : target };
  }
  return { from: target, to: origin };
}

/**
 * A word motion the host carries across text units, when it supports that.
 * Normal mode and operators delegate through here alike.
 */
export function delegatedWordMotion(
  snapshot: VimSnapshot,
  key: string,
  count: number,
  operator: "delete" | "change" | null,
): VimEffect | null {
  if (!snapshot.supportsCrossBlockWords || !isWordMotion(key)) return null;
  return surfaceEffect({
    type: "word-motion",
    motion: key,
    count,
    caret: caretOf(snapshot),
    operator,
  });
}
