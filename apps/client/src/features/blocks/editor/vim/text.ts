// Graphemes, lines and the places a caret may rest within them.

function graphemeBoundaries(value: string): number[] {
  const starts: number[] = [0];
  if (typeof Intl.Segmenter === "function") {
    const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
    for (const segment of segmenter.segment(value)) {
      if (segment.index > 0) starts.push(segment.index);
    }
  } else {
    let offset = 0;
    for (const point of value) {
      offset += point.length;
      if (offset < value.length) starts.push(offset);
    }
  }
  if (starts[starts.length - 1] !== value.length) starts.push(value.length);
  return starts;
}

export interface Grapheme {
  start: number;
  end: number;
  text: string;
}

export function graphemes(value: string): Grapheme[] {
  const boundaries = graphemeBoundaries(value);
  const items: Grapheme[] = [];
  for (let index = 0; index < boundaries.length - 1; index += 1) {
    const start = boundaries[index];
    const end = boundaries[index + 1];
    items.push({ start, end, text: value.slice(start, end) });
  }
  return items;
}

export function previousBoundary(value: string, position: number): number {
  const clamped = Math.max(0, Math.min(position, value.length));
  const boundaries = graphemeBoundaries(value);
  for (let index = boundaries.length - 1; index >= 0; index -= 1) {
    if (boundaries[index] < clamped) return boundaries[index];
  }
  return 0;
}

export function nextBoundary(value: string, position: number): number {
  const clamped = Math.max(0, Math.min(position, value.length));
  for (const boundary of graphemeBoundaries(value)) {
    if (boundary > clamped) return boundary;
  }
  return value.length;
}

export function lineStart(value: string, position: number): number {
  return value.lastIndexOf("\n", Math.max(0, position - 1)) + 1;
}

export function lineEnd(value: string, position: number): number {
  const newline = value.indexOf("\n", Math.max(0, position));
  return newline < 0 ? value.length : newline;
}

export function lineStarts(value: string): number[] {
  const starts = [0];
  for (let index = 0; index < value.length; index += 1) {
    if (value[index] === "\n") starts.push(index + 1);
  }
  return starts;
}

export function lineIndexAt(starts: readonly number[], position: number): number {
  let line = 0;
  while (line + 1 < starts.length && starts[line + 1] <= position) line += 1;
  return line;
}

export function firstNonBlank(value: string, position: number): number {
  const start = lineStart(value, position);
  const end = lineEnd(value, position);
  let cursor = start;
  while (cursor < end) {
    const next = nextBoundary(value, cursor);
    if (!/^\s$/u.test(value.slice(cursor, next))) return cursor;
    cursor = next;
  }
  return start;
}

/**
 * How far right a caret may rest on its line. A Normal caret sits on a
 * grapheme, so it stops on the last one; an Insert caret, and the far end of
 * an operator's range, may sit after it at the line end.
 */
export type CaretReach = "last-grapheme" | "line-end";

export function lastCaret(value: string, position: number, reach: CaretReach): number {
  const start = lineStart(value, position);
  const end = lineEnd(value, position);
  if (reach === "line-end") return end;
  return end > start ? previousBoundary(value, end) : start;
}

/** One grapheme left, never leaving the line. */
export function stepLeft(value: string, position: number): number {
  return Math.max(lineStart(value, position), previousBoundary(value, position));
}

/** One grapheme right, never past the caret's reach on the line. */
export function stepRight(value: string, position: number, reach: CaretReach): number {
  return Math.min(lastCaret(value, position, reach), nextBoundary(value, position));
}

/**
 * The Normal caret nearest `position`: on its line, and on a grapheme unless
 * the line is empty. Every Normal caret the engine places passes through here.
 */
export function normalCaret(value: string, position: number): number {
  const clamped = Math.max(0, Math.min(position, value.length));
  return Math.min(clamped, lastCaret(value, clamped, "last-grapheme"));
}

/** The Normal caret at `column` of the line starting at `start`. */
export function caretAtColumn(value: string, start: number, column: number): number {
  return normalCaret(value, Math.min(start + column, lineEnd(value, start)));
}

export function caretForVerticalEntry(value: string, direction: -1 | 1, column: number): number {
  const start = direction > 0 ? 0 : lineStart(value, value.length);
  return caretAtColumn(value, start, column);
}

/** Where a Normal caret rests after an edit left it at `position`. */
export function normalCaretAfterEdit(value: string, position: number): number {
  return normalCaret(value, position);
}
