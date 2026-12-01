// Pure arithmetic over the flattened outline: folding, the structural thread
// beside the caret, and where a structural command sends a block or the caret.

import type { Command } from "../../core-port/commands";
import type { OutlineOwner } from "../../core-port/snapshot";
import { rowIndexOf, type OutlineRow } from "../../entities/outline";

/** The collapsed set as it will be after toggling `id`. */
export function nextCollapsed(current: ReadonlySet<string>, id: string): Set<string> {
  const next = new Set(current);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

export interface AncestorPath {
  /** Row indices of the focused block's ancestors, outermost first. */
  indices: number[];
  /** Row index of the focused block; rows after it light nothing. */
  focused: number;
}

/** Walks back from the caret collecting each strictly shallower row. O(depth). */
export function ancestorPath(rows: OutlineRow[], focusedId: string | null): AncestorPath {
  if (!focusedId) return { indices: [], focused: -1 };
  const focused = rowIndexOf(rows, focusedId);
  if (focused < 0) return { indices: [], focused: -1 };
  const indices: number[] = [];
  let depth = rows[focused].depth;
  for (let index = focused - 1; index >= 0 && depth > 0; index -= 1) {
    if (rows[index].depth < depth) {
      indices.unshift(index);
      depth = rows[index].depth;
    }
  }
  return { indices, focused };
}

/**
 * How many leading thread levels this row shares with the focused block's path.
 * Every ancestor that begins before this row contributes one, which keeps the line
 * continuous across siblings that sit between an ancestor and the caret. The row's
 * own depth caps it, and rows after the caret light nothing.
 */
export function litFor(path: AncestorPath, index: number, depth: number): number {
  if (path.focused < 0 || index > path.focused) return 0;
  let levels = 0;
  while (levels < path.indices.length && path.indices[levels] < index) levels += 1;
  return Math.min(levels, depth);
}

/** Moves a block one place among its siblings; nothing past either end. */
export function siblingMove(
  rows: readonly OutlineRow[],
  row: OutlineRow,
  delta: number,
  owner: OutlineOwner,
): Command | null {
  const target = row.index + delta;
  if (target < 0 || target >= row.siblingCount) return null;
  const stationary = rows.filter(
    (candidate) => candidate.parentId === row.parentId && candidate.block.id !== row.block.id,
  );
  const after = target === 0 ? null : stationary[target - 1]?.block.id;
  if (after === undefined) return null;
  return { type: "move_blocks", block_ids: [row.block.id], owner, parent: row.parentId, after };
}

/**
 * Where the caret lands when the rows `removed` marks go away: the first row
 * after `from` that stays, or failing that the nearest one before it.
 */
export function survivorAfter(
  rows: readonly OutlineRow[],
  removed: readonly boolean[],
  from: number,
): OutlineRow | undefined {
  for (let index = from; index < rows.length; index += 1) if (!removed[index]) return rows[index];
  for (let index = from - 1; index >= 0; index -= 1) if (!removed[index]) return rows[index];
  return undefined;
}

/** The row above `blockId`, which takes the caret when a menu removes that block. */
export function rowAbove(rows: OutlineRow[], blockId: string): OutlineRow | undefined {
  return rows[rowIndexOf(rows, blockId) - 1];
}
