// Structural selection over the flattened outline: which rows a drag covers,
// which of them are the roots of the moved subtrees, and where a drop lands.
//
// All of it is pure and index-based, which is what makes it safe next to the
// virtualizer. A rect-intersection marquee would only ever see the handful of
// rows currently mounted; a *range* between the row the drag started on and the
// row it is over now covers everything in between whether it is mounted or not.

import type { OutlineRow } from "../../entities/outline";
import { isProvisional } from "../../core-port/provisional";

/**
 * The rows whose subtrees move. A row nested inside another selected row is a
 * passenger, not a root: moving the ancestor already carries it, and issuing a
 * second move for the child would tear it out of the subtree it just travelled
 * with.
 */
export function selectionRoots(
  rows: readonly OutlineRow[],
  selected: ReadonlySet<string>,
): OutlineRow[] {
  const roots: OutlineRow[] = [];
  let inside = -1;
  for (const row of rows) {
    if (inside >= 0 && row.depth <= inside) inside = -1;
    if (inside >= 0) continue;
    if (selected.has(row.block.id)) {
      roots.push(row);
      inside = row.depth;
    }
  }
  return roots;
}

/** Every row covered by the selection, roots and passengers alike. */
export function selectionSize(rows: readonly OutlineRow[], selected: ReadonlySet<string>): number {
  return coveredMask(rows, selected).reduce((total, covered) => total + (covered ? 1 : 0), 0);
}

/** `true` at every row that is a selected root or lives inside one. */
export function coveredMask(rows: readonly OutlineRow[], ids: ReadonlySet<string>): boolean[] {
  const mask = rows.map(() => false);
  let inside = -1;
  rows.forEach((row, index) => {
    if (inside >= 0 && row.depth <= inside) inside = -1;
    if (inside >= 0) {
      mask[index] = true;
      return;
    }
    if (ids.has(row.block.id)) {
      mask[index] = true;
      inside = row.depth;
    }
  });
  return mask;
}

/**
 * The concrete block identities covered by a structural selection *now*.
 *
 * Keep this result as selection state rather than recomputing it after every
 * document revision. A selected ancestor may stop being an ancestor after
 * undo, redo, or a remote move; the blocks the user saw selected must not
 * silently change with that later hierarchy.
 */
export function coveredIds(rows: readonly OutlineRow[], ids: ReadonlySet<string>): Set<string> {
  const mask = coveredMask(rows, ids);
  return new Set(rows.filter((_row, index) => mask[index]).map((row) => row.block.id));
}

/** The ids in the inclusive row range `[from, to]`, in either drag direction. */
export function idsInRange(rows: readonly OutlineRow[], from: number, to: number): Set<string> {
  const start = Math.max(0, Math.min(from, to));
  const end = Math.min(rows.length - 1, Math.max(from, to));
  const ids = new Set<string>();
  for (let index = start; index <= end; index += 1) ids.add(rows[index].block.id);
  return ids;
}

export interface DropTarget {
  parentId: string | null;
  /**
   * The child of `parentId` the group lands *after*, or `null` for the head of
   * the list. An anchor rather than an index, because an index is only true of
   * one moment: the core reads a move's index against the siblings that exist at
   * the time it runs, and the other movers are still among them.
   */
  afterId: string | null;
  depth: number;
  /** The gap the indicator sits in: 0 is above the first row, `rows.length` below the last. */
  gap: number;
}

/**
 * Where a drop at `gap`, nudged towards `desiredDepth` by the pointer's
 * horizontal position, actually lands.
 *
 * The legal depth range is the outliner rule: a row may sit at most one level
 * deeper than the row above it, and never shallower than the row below it — any
 * other depth would either orphan the row below or invent a level with no
 * parent. Rows inside a moving subtree are invisible to all of this, because
 * they are travelling with it.
 */
export function dropTarget(
  rows: readonly OutlineRow[],
  moving: ReadonlySet<string>,
  gap: number,
  desiredDepth: number,
): DropTarget | null {
  const mask = coveredMask(rows, moving);
  const clampedGap = Math.max(0, Math.min(rows.length, gap));

  let beforeIndex = clampedGap - 1;
  while (beforeIndex >= 0 && mask[beforeIndex]) beforeIndex -= 1;
  let afterIndex = clampedGap;
  while (afterIndex < rows.length && mask[afterIndex]) afterIndex += 1;

  const before = beforeIndex >= 0 ? rows[beforeIndex] : null;
  const after = afterIndex < rows.length ? rows[afterIndex] : null;

  // A collapsed row keeps its children; dropping "one level deeper" than it
  // would hide the dropped block, so it is not offered.
  const maxDepth = before ? (before.collapsed ? before.depth : before.depth + 1) : 0;
  const minDepth = after ? after.depth : 0;
  if (minDepth > maxDepth) return null;
  const depth = Math.max(minDepth, Math.min(maxDepth, desiredDepth));

  if (depth === 0) {
    return {
      parentId: null,
      afterId: lastSibling(rows, mask, 0, 0, beforeIndex),
      depth,
      gap: clampedGap,
    };
  }

  // The parent is the nearest row above the gap that sits one level shallower.
  let parentIndex = beforeIndex;
  while (parentIndex >= 0 && rows[parentIndex].depth !== depth - 1) parentIndex -= 1;
  if (parentIndex < 0) return null;
  return {
    parentId: rows[parentIndex].block.id,
    afterId: lastSibling(rows, mask, depth, parentIndex + 1, beforeIndex),
    depth,
    gap: clampedGap,
  };
}

/** The last row at `depth` in `[from, to]` that is not travelling with the drag. */
function lastSibling(
  rows: readonly OutlineRow[],
  mask: readonly boolean[],
  depth: number,
  from: number,
  to: number,
): string | null {
  for (let cursor = to; cursor >= from; cursor -= 1) {
    if (rows[cursor].depth === depth && !mask[cursor]) return rows[cursor].block.id;
  }
  return null;
}

export function sameIds(left: ReadonlySet<string>, right: ReadonlySet<string>): boolean {
  if (left.size !== right.size) return false;
  for (const id of left) if (!right.has(id)) return false;
  return true;
}

/** Block ids in the inclusive row range, without rows whose block is still being created. */
export function selectableIds(rows: readonly OutlineRow[], from: number, to: number): Set<string> {
  const ids = coveredIds(rows, idsInRange(rows, from, to));
  for (const id of [...ids]) {
    if (isProvisional(id)) ids.delete(id);
  }
  return ids;
}

/**
 * Moves between visually distinct structural selections. Descendants already
 * covered by a selected ancestor are passengers, not extra Vim line units.
 */
export function stepVisualLineIndex(
  rows: readonly OutlineRow[],
  anchor: number,
  from: number,
  direction: -1 | 1,
  count: number,
): number {
  let index = from;
  let remaining = Math.max(0, count);
  while (remaining > 0) {
    const candidate = nextVisualLineIndex(rows, anchor, index, direction);
    if (candidate === index) break;
    index = candidate;
    remaining -= 1;
  }
  return index;
}

function nextVisualLineIndex(
  rows: readonly OutlineRow[],
  anchor: number,
  from: number,
  direction: -1 | 1,
): number {
  const movingTowardAnchor = direction === 1 ? from < anchor : from > anchor;

  if (direction === 1 && !movingTowardAnchor) {
    const mask = coveredMask(rows, selectableIds(rows, anchor, from));
    let candidate = from + 1;
    while (
      candidate < rows.length &&
      (mask[candidate] || isProvisional(rows[candidate].block.id))
    ) {
      candidate += 1;
    }
    return candidate < rows.length ? candidate : from;
  }

  if (direction === -1 && movingTowardAnchor) {
    const roots = selectionRoots(rows, selectableIds(rows, anchor, from));
    for (let cursor = roots.length - 1; cursor >= 0; cursor -= 1) {
      const candidate = rows.findIndex((row) => row.block.id === roots[cursor].block.id);
      if (candidate < from) return candidate;
    }
    return from;
  }

  let candidate = from + direction;
  while (candidate >= 0 && candidate < rows.length && isProvisional(rows[candidate].block.id)) {
    candidate += direction;
  }
  return candidate >= 0 && candidate < rows.length ? candidate : from;
}

export function edgeVisualLineIndex(
  rows: readonly OutlineRow[],
  anchor: number,
  edge: "first" | "last",
): number {
  const direction = edge === "first" ? 1 : -1;
  let boundary = edge === "first" ? 0 : rows.length - 1;
  while (boundary >= 0 && boundary < rows.length && isProvisional(rows[boundary].block.id)) {
    boundary += direction;
  }
  boundary = Math.max(0, Math.min(rows.length - 1, boundary));
  const roots = selectionRoots(rows, selectableIds(rows, anchor, boundary));
  const target = edge === "first" ? roots[0] : roots[roots.length - 1];
  return target ? rows.findIndex((row) => row.block.id === target.block.id) : anchor;
}
