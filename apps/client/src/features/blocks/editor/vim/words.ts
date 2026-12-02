// Word classes and the `w`, `b` and `e` motions over one string.

import { graphemes } from "./text";

export type VimWordMotion = "w" | "b" | "e";

export function isWordMotion(key: string): key is VimWordMotion {
  return key === "w" || key === "b" || key === "e";
}

/** Whether an operator over this motion also takes the grapheme it lands on. */
export function isInclusiveWordMotion(motion: VimWordMotion): boolean {
  return motion === "e";
}

export type WordClass = "space" | "word" | "punctuation";

function wordClass(grapheme: string): WordClass {
  if (/^\s+$/u.test(grapheme)) return "space";
  if (/^[\p{L}\p{N}\p{M}_]+$/u.test(grapheme)) return "word";
  return "punctuation";
}

export interface ClassifiedSpan {
  start: number;
  end: number;
  kind: WordClass;
}

function classified(value: string): ClassifiedSpan[] {
  return graphemes(value).map(({ start, end, text }) => ({ start, end, kind: wordClass(text) }));
}

/** Maximal spans of graphemes sharing one word class. */
export function wordRuns(value: string): ClassifiedSpan[] {
  const runs: ClassifiedSpan[] = [];
  for (const item of classified(value)) {
    const prior = runs[runs.length - 1];
    if (prior?.kind === item.kind) {
      prior.end = item.end;
    } else {
      runs.push({ ...item });
    }
  }
  return runs;
}

function indexAt(items: readonly ClassifiedSpan[], position: number): number {
  const containing = items.findIndex((item) => position >= item.start && position < item.end);
  if (containing >= 0) return containing;
  return items.findIndex((item) => item.start >= position);
}

function wordForward(value: string, position: number, count: number): number {
  const items = classified(value);
  let index = indexAt(items, position);
  if (index < 0) return value.length;
  for (let step = 0; step < count; step += 1) {
    const current = items[index]?.kind;
    while (index < items.length && items[index].kind === current) index += 1;
    while (index < items.length && items[index].kind === "space") index += 1;
    if (index >= items.length) return value.length;
  }
  return items[index]?.start ?? value.length;
}

function wordBackward(value: string, position: number, count: number): number {
  const items = classified(value);
  let index = items.findIndex((item) => item.start >= position);
  index = (index < 0 ? items.length : index) - 1;
  for (let step = 0; step < count && index >= 0; step += 1) {
    while (index >= 0 && items[index].kind === "space") index -= 1;
    const current = items[index]?.kind;
    while (index > 0 && items[index - 1].kind === current) index -= 1;
    if (step < count - 1) index -= 1;
  }
  return index >= 0 ? items[index].start : 0;
}

function wordEnd(value: string, position: number, count: number): number {
  const items = classified(value);
  let index = indexAt(items, position);
  if (index < 0) return Math.max(0, value.length - 1);
  for (let step = 0; step < count; step += 1) {
    let crossedSpace = false;
    while (index < items.length && items[index].kind === "space") {
      crossedSpace = true;
      index += 1;
    }
    if (
      !crossedSpace &&
      index < items.length &&
      items[index].kind !== "space" &&
      items[index + 1]?.kind !== items[index].kind
    ) {
      index += 1;
      while (index < items.length && items[index].kind === "space") index += 1;
    }
    if (index >= items.length) return items[items.length - 1]?.start ?? 0;
    const current = items[index]?.kind;
    while (index + 1 < items.length && items[index + 1].kind === current) index += 1;
    if (step < count - 1) index += 1;
  }
  return items[Math.min(index, items.length - 1)]?.start ?? value.length;
}

/** Where a word motion repeated `count` times lands from `position`. */
export function wordTarget(
  value: string,
  position: number,
  motion: VimWordMotion,
  count: number,
): number {
  if (motion === "w") return wordForward(value, position, count);
  if (motion === "b") return wordBackward(value, position, count);
  return wordEnd(value, position, count);
}
