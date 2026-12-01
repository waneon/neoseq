// The outline's reads of the rendered page: which row is under the pointer,
// where a drop would land, and the textarea that edits a block.

import { rowIndexOf, type OutlineRow } from "../../entities/outline";
import { dropTarget, type DropTarget } from "./selection";

/**
 * Anything that floats over the outline and can be dismissed by clicking past
 * it. Read from the document rather than from React state because these come
 * from four different owners — a block's menu, the page's menu, an entity
 * autocomplete, a settings dialog — and the outline is not one of them.
 */
export const FLOATING_OVERLAY_SELECTOR =
  ".menu-surface,.dialog-surface,.ac-popover,.property-picker,.tag-picker,.slash-menu,.cmdk";

export interface Metrics {
  indent: number;
  slot: number;
}

/** The two layout tokens the drag arithmetic needs, read from CSS, never copied. */
export function readMetrics(section: HTMLElement | null): Metrics {
  const fallback = { indent: 24, slot: 20 };
  if (!section) return fallback;
  const styles = getComputedStyle(section);
  const indent = Number.parseFloat(styles.getPropertyValue("--indent"));
  const slot = Number.parseFloat(styles.getPropertyValue("--slot"));
  return {
    indent: Number.isFinite(indent) && indent > 0 ? indent : fallback.indent,
    slot: Number.isFinite(slot) && slot > 0 ? slot : fallback.slot,
  };
}

/**
 * The row index at a viewport Y, or the nearest one when the pointer is past
 * either end of what is rendered. Nearest rather than null is what lets a fast
 * drag past the edge keep extending while auto-scroll catches up.
 */
export function rowIndexAtPoint(
  viewport: HTMLElement | null,
  clientY: number,
  rows: OutlineRow[],
): number | null {
  if (!viewport) return null;
  let nearest: { index: number; distance: number } | null = null;
  for (const node of viewport.querySelectorAll<HTMLElement>("[data-block-id]")) {
    const id = node.dataset.blockId;
    if (!id) continue;
    const index = rowIndexOf(rows, id);
    if (index < 0) continue;
    const rect = node.getBoundingClientRect();
    if (clientY >= rect.top && clientY <= rect.bottom) return index;
    const distance = clientY < rect.top ? rect.top - clientY : clientY - rect.bottom;
    if (!nearest || distance < nearest.distance) nearest = { index, distance };
  }
  return nearest?.index ?? null;
}

/** Which gap the pointer is in, at which depth, and where to draw the line. */
export function resolveDrop(
  viewport: HTMLElement | null,
  rows: OutlineRow[],
  moving: ReadonlySet<string>,
  clientX: number,
  clientY: number,
  metrics: Metrics,
): (DropTarget & { top: number }) | null {
  if (!viewport) return null;
  const index = rowIndexAtPoint(viewport, clientY, rows);
  if (index === null) return null;
  const node = viewport.querySelector<HTMLElement>(
    `[data-block-id="${cssEscape(rows[index].block.id)}"]`,
  );
  if (!node) return null;
  const rect = node.getBoundingClientRect();
  const viewportRect = viewport.getBoundingClientRect();
  const after = clientY > rect.top + rect.height / 2;
  const gap = after ? index + 1 : index;
  const desired = Math.round((clientX - viewportRect.left - metrics.slot / 2) / metrics.indent);
  const target = dropTarget(rows, moving, gap, Math.max(0, desired));
  if (!target) return null;
  const top = (after ? rect.bottom : rect.top) - viewportRect.top;
  return { ...target, top };
}

export function cssEscape(value: string): string {
  return typeof CSS !== "undefined" && CSS.escape ? CSS.escape(value) : value;
}

/**
 * Runs a caret operation without letting the page follow the caret.
 *
 * `setSelectionRange` reveals the new caret, and "reveal" walks the whole scroll
 * chain: on a block long enough to outgrow the window — a pasted document, a
 * query result, a day's worth of notes in one bullet — restoring the selection
 * after an authoritative refresh scrolled the outline several hundred pixels,
 * seconds after the reader had pressed a line and started reading somewhere
 * else. The intent of the refresh is to keep the caret where it was, and the
 * page is part of where it was.
 *
 * Every ancestor scroller is captured, not just the page's, because the same
 * call also moves a dialog body or a query panel the editor happens to be in.
 */
export function keepingPageStill(node: HTMLElement, run: () => void): void {
  const saved: { element: Element; top: number; left: number }[] = [];
  for (let parent = node.parentElement; parent; parent = parent.parentElement) {
    if (parent.scrollHeight > parent.clientHeight || parent.scrollWidth > parent.clientWidth) {
      saved.push({
        element: parent,
        top: parent.scrollTop,
        left: parent.scrollLeft,
      });
    }
  }
  const pageX = window.scrollX;
  const pageY = window.scrollY;
  run();
  for (const entry of saved) {
    if (entry.element.scrollTop !== entry.top) entry.element.scrollTop = entry.top;
    if (entry.element.scrollLeft !== entry.left) entry.element.scrollLeft = entry.left;
  }
  if (window.scrollX !== pageX || window.scrollY !== pageY) window.scrollTo(pageX, pageY);
}

/** The textarea that edits `blockId`, if its row is mounted. */
export function blockTextarea(
  blockId: string,
  root: ParentNode = document,
): HTMLTextAreaElement | null {
  return root.querySelector<HTMLTextAreaElement>(
    `[data-block-id="${cssEscape(blockId)}"] textarea`,
  );
}
