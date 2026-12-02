// Word motions across adjacent text units, such as visible outline blocks.
//
// Units are joined by a structural newline so a word motion reads them as
// one stream; edits are then split back per unit and never touch a separator.

import { motionRange } from "./motions";
import { isInclusiveWordMotion, wordTarget, type VimWordMotion } from "./words";

export interface VimWordPosition {
  unit: number;
  offset: number;
}

export interface VimWordEdit {
  unit: number;
  from: number;
  to: number;
}

interface JoinedTextUnits {
  value: string;
  starts: number[];
}

function joinTextUnits(values: readonly string[]): JoinedTextUnits {
  const starts: number[] = [];
  let offset = 0;
  for (const value of values) {
    starts.push(offset);
    offset += value.length + 1;
  }
  return { value: values.join("\n"), starts };
}

function joinedOffset(
  values: readonly string[],
  joined: JoinedTextUnits,
  position: VimWordPosition,
): number {
  const unit = Math.max(0, Math.min(position.unit, values.length - 1));
  const local = Math.max(0, Math.min(position.offset, values[unit].length));
  return joined.starts[unit] + local;
}

function positionInUnits(
  values: readonly string[],
  starts: readonly number[],
  position: number,
): VimWordPosition {
  if (values.length === 0) return { unit: 0, offset: 0 };
  const last = values.length - 1;
  const clamped = Math.max(0, Math.min(position, starts[last] + values[last].length));
  let unit = starts.length - 1;
  while (unit > 0 && starts[unit] > clamped) unit -= 1;
  return {
    unit,
    offset: Math.min(values[unit].length, clamped - starts[unit]),
  };
}

/** A pure word motion over text units separated by structural newlines. */
export function wordMotionAcrossUnits(
  values: readonly string[],
  start: VimWordPosition,
  motion: VimWordMotion,
  count: number,
): VimWordPosition {
  if (values.length === 0) return start;
  const joined = joinTextUnits(values);
  const origin = joinedOffset(values, joined, start);
  const target = wordTarget(joined.value, origin, motion, Math.max(1, count));
  return positionInUnits(values, joined.starts, target);
}

/** Text spans removed by an operator; structural separators are never edits. */
export function wordEditsAcrossUnits(
  values: readonly string[],
  start: VimWordPosition,
  motion: VimWordMotion,
  count: number,
): { caret: VimWordPosition; edits: VimWordEdit[] } {
  if (values.length === 0) return { caret: start, edits: [] };
  const joined = joinTextUnits(values);
  const origin = joinedOffset(values, joined, start);
  const target = wordTarget(joined.value, origin, motion, Math.max(1, count));
  const { from, to } = motionRange(joined.value, origin, target, isInclusiveWordMotion(motion));
  const edits: VimWordEdit[] = [];
  values.forEach((value, index) => {
    const unitStart = joined.starts[index];
    const editFrom = Math.max(0, from - unitStart);
    const editTo = Math.min(value.length, to - unitStart);
    if (editTo > editFrom) edits.push({ unit: index, from: editFrom, to: editTo });
  });
  return { caret: positionInUnits(values, joined.starts, from), edits };
}
