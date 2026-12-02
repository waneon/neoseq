// Word text objects (`iw`, `aw`) and their counts.

import type { VimTextObjectModifier } from "./state";
import { wordRuns, type ClassifiedSpan } from "./words";

type Range = { from: number; to: number };

function runIndexAt(items: readonly ClassifiedSpan[], position: number): number {
  const containing = items.findIndex((item) => position >= item.start && position < item.end);
  if (containing >= 0) return containing;
  return position >= (items[items.length - 1]?.end ?? 0) ? items.length - 1 : 0;
}

function innerWordRange(
  items: readonly ClassifiedSpan[],
  index: number,
  count: number,
): Range | null {
  const end = index + count - 1;
  if (end >= items.length) return null;
  return { from: items[index].start, to: items[end].end };
}

function aroundWordRange(
  items: readonly ClassifiedSpan[],
  index: number,
  count: number,
): Range | null {
  if (items[index].kind === "space") {
    let end = index;
    let words = 0;
    while (end + 1 < items.length && words < count) {
      end += 1;
      if (items[end].kind !== "space") words += 1;
    }
    return words === count ? { from: items[index].start, to: items[end].end } : null;
  }

  let end = index;
  let words = 1;
  while (end + 1 < items.length && words < count) {
    end += 1;
    if (items[end].kind !== "space") words += 1;
  }
  if (words < count) return null;
  if (items[end + 1]?.kind === "space") {
    end += 1;
    return { from: items[index].start, to: items[end].end };
  }
  const start = items[index - 1]?.kind === "space" ? index - 1 : index;
  return { from: items[start].start, to: items[end].end };
}

/** The span `count` word objects cover from `position`, or null when there are too few. */
export function wordObjectRange(
  value: string,
  position: number,
  modifier: VimTextObjectModifier,
  count: number,
): Range | null {
  const items = wordRuns(value);
  if (items.length === 0) return null;
  const index = runIndexAt(items, Math.max(0, Math.min(position, value.length)));
  return modifier === "inner"
    ? innerWordRange(items, index, count)
    : aroundWordRange(items, index, count);
}
