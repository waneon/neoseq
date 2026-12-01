// Pointer gestures over the outline: a range selection dragged from any quiet
// part of a row (or the margin beside it), and a drag of blocks by their bullet.
// Both listen on the window rather than on the element they started from: a
// virtualized row can be recycled out of the DOM mid-drag, and pointer capture
// on a removed element takes the rest of the gesture with it.

import {
  useCallback,
  useEffect,
  useReducer,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import { isProvisional } from "../../core-port/provisional";
import { rowIndexOf, type OutlineRow } from "../../entities/outline";
import { hasMarkdownSyntax } from "../markdown/profile";
import type { BlockActivationMethod } from "../blocks/editor/activation";
import { cssEscape, readMetrics, resolveDrop, rowIndexAtPoint } from "./dom";
import { pointerGestureReducer } from "./interaction-state";
import { sameIds, selectableIds, type DropTarget } from "./selection";
import type { BlockSelection } from "./use-block-selection";

/** How far a bullet must travel before a click becomes a drag. */
const DRAG_THRESHOLD_PX = 4;
/** Edge band that pulls the scroll container along during a drag. */
const AUTOSCROLL_BAND_PX = 56;
const AUTOSCROLL_MAX_PX = 18;

export function usePointerGestures({
  rowsRef,
  viewportRef,
  sectionRef,
  scrollElement,
  readonly,
  focusedRef,
  selection,
  takeTreeFocus,
  activateBlock,
  moveTo,
}: {
  rowsRef: RefObject<OutlineRow[]>;
  viewportRef: RefObject<HTMLDivElement | null>;
  sectionRef: RefObject<HTMLElement | null>;
  scrollElement: HTMLElement | null;
  readonly: boolean;
  focusedRef: RefObject<string | null>;
  selection: BlockSelection;
  takeTreeFocus: () => void;
  activateBlock: (
    id: string | null,
    caret: number | undefined,
    inputMethod: BlockActivationMethod,
  ) => void;
  /** Moves the selection roots among `moving` to a drop target. */
  moveTo: (target: DropTarget, moving: ReadonlySet<string>) => void;
}) {
  const { selectedRef, setSelected, anchorId, clearSelection, leaveVisualLine } = selection;
  const [pressedSourceId, setPressedSourceId] = useState<string | null>(null);
  const [pointerGesture, dispatchPointerGesture] = useReducer(pointerGestureReducer, {
    kind: "idle",
  });
  const releasePointer = useRef<(() => void) | null>(null);
  const autoScroll = useRef<{ speed: number; frame: number } | null>(null);

  /** The Shift-click anchor, resolved against the outline as it is now. */
  const anchorRowIndex = useCallback(
    (rows: OutlineRow[]) => (anchorId.current ? rowIndexOf(rows, anchorId.current) : -1),
    [anchorId],
  );

  // Focus can leave a source editor at pointerdown, before the browser resolves
  // the eventual click. Keep that source's geometry until the gesture finishes:
  // collapsing a wrapped Markdown URL into its label otherwise moves the target
  // row out from under the pointer between down and up.
  useEffect(() => {
    let releaseFrame: number | null = null;
    let pointerId: number | null = null;
    const release = () => {
      if (releaseFrame !== null) cancelAnimationFrame(releaseFrame);
      releaseFrame = null;
      if (pointerId === null) return;
      pointerId = null;
      setPressedSourceId(null);
    };
    const press = (event: PointerEvent) => {
      if (event.button !== 0) return;
      if (releaseFrame !== null) cancelAnimationFrame(releaseFrame);
      releaseFrame = null;
      const id = focusedRef.current;
      const source = id
        ? viewportRef.current?.querySelector<HTMLTextAreaElement>(
            `[data-block-id="${cssEscape(id)}"] .outline-input`,
          )
        : null;
      const semanticInline = rowsRef.current.some(
        (row) => row.block.id === id && row.block.page_references.length > 0,
      );
      // Plain-text rows have no presentation handoff to hold. Avoid creating a
      // gesture (and deferred React work) for unrelated controls and swipes.
      if (!source || !hasMarkdownSyntax(source.value, semanticInline)) {
        release();
        return;
      }
      pointerId = event.pointerId;
      setPressedSourceId(id);
    };
    const finish = (event: PointerEvent) => {
      if (event.pointerId !== pointerId) return;
      // Release after click handlers consume native state. Capture-phase React
      // updates can reset a controlled checkbox before its onChange reads it.
      // A cancelled or dragged gesture may produce no click, so the next frame
      // also releases its hold.
      releaseFrame = requestAnimationFrame(release);
    };
    document.addEventListener("pointerdown", press, true);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", release);
    window.addEventListener("click", release);
    window.addEventListener("blur", release);
    return () => {
      if (releaseFrame !== null) cancelAnimationFrame(releaseFrame);
      document.removeEventListener("pointerdown", press, true);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", release);
      window.removeEventListener("click", release);
      window.removeEventListener("blur", release);
    };
  }, [focusedRef]);

  const stopAutoScroll = useCallback(() => {
    if (!autoScroll.current) return;
    cancelAnimationFrame(autoScroll.current.frame);
    autoScroll.current = null;
  }, []);

  const updateAutoScroll = useCallback(
    (clientY: number) => {
      const container = scrollElement;
      if (!container) return;
      const rect = container.getBoundingClientRect();
      const above = rect.top + AUTOSCROLL_BAND_PX - clientY;
      const below = clientY - (rect.bottom - AUTOSCROLL_BAND_PX);
      const speed =
        above > 0
          ? -Math.min(AUTOSCROLL_MAX_PX, (above / AUTOSCROLL_BAND_PX) * AUTOSCROLL_MAX_PX)
          : below > 0
            ? Math.min(AUTOSCROLL_MAX_PX, (below / AUTOSCROLL_BAND_PX) * AUTOSCROLL_MAX_PX)
            : 0;
      if (speed === 0) {
        stopAutoScroll();
        return;
      }
      if (autoScroll.current) {
        autoScroll.current.speed = speed;
        return;
      }
      const step = () => {
        const active = autoScroll.current;
        if (!active || !container) return;
        container.scrollTop += active.speed;
        active.frame = requestAnimationFrame(step);
      };
      autoScroll.current = { speed, frame: requestAnimationFrame(step) };
    },
    [scrollElement, stopAutoScroll],
  );

  const endGesture = useCallback(() => {
    releasePointer.current?.();
    releasePointer.current = null;
    stopAutoScroll();
  }, [stopAutoScroll]);

  useEffect(() => endGesture, [endGesture]);

  const listen = useCallback(
    (
      onMove: (event: PointerEvent) => void,
      onFinish: (event: PointerEvent, cancelled: boolean) => void,
    ) => {
      // A second press while a gesture is live retires the first one. Without
      // this its window listeners would outlive it, and a later bare move would
      // still be driving a drag nobody is holding.
      endGesture();
      const move = (event: PointerEvent) => onMove(event);
      const finish = (cancelled: boolean) => (event: PointerEvent) => {
        endGesture();
        onFinish(event, cancelled);
      };
      const release = finish(false);
      const cancel = finish(true);
      window.addEventListener("pointermove", move);
      window.addEventListener("pointerup", release);
      window.addEventListener("pointercancel", cancel);
      releasePointer.current = () => {
        window.removeEventListener("pointermove", move);
        window.removeEventListener("pointerup", release);
        window.removeEventListener("pointercancel", cancel);
      };
    },
    [endGesture],
  );

  /** Selection by row range, started from any quiet writing-surface area. */
  const beginRangeSelection = useCallback(
    (
      start: number,
      point: {
        clientX: number;
        clientY: number;
        shiftKey: boolean;
        preventDefault(): void;
      },
      immediate: boolean,
      options?: {
        /**
         * Activate only once the pointer reaches a *different* row. This is how
         * a drag that starts inside the focused textarea stays a text selection
         * until it visibly leaves the block — at which point it becomes what
         * crossing a block boundary has to mean: a block selection.
         */
        requireRowChange?: boolean;
      },
    ) => {
      if (start < 0) return;
      const extend = point.shiftKey ? anchorRowIndex(rowsRef.current) : -1;
      const anchor = extend >= 0 ? extend : start;
      const startX = point.clientX;
      const startY = point.clientY;
      let active = immediate;
      anchorId.current = rowsRef.current[anchor]?.block.id ?? null;

      const activate = () => {
        // A native text selection may already be underway (the drag began in a
        // focused textarea); it must not survive next to a block selection.
        window.getSelection()?.removeAllRanges();
        leaveVisualLine();
        takeTreeFocus();
        dispatchPointerGesture({ type: "select" });
        setSelected(selectableIds(rowsRef.current, anchor, start));
      };
      if (immediate) {
        point.preventDefault();
        activate();
      }

      listen(
        (move) => {
          if (!active) {
            if (options?.requireRowChange) {
              const under = rowIndexAtPoint(viewportRef.current, move.clientY, rowsRef.current);
              if (under === null || under === start) return;
            } else if (
              Math.abs(move.clientY - startY) + Math.abs(move.clientX - startX) <
              DRAG_THRESHOLD_PX
            ) {
              return;
            }
            active = true;
            move.preventDefault();
            activate();
          }
          updateAutoScroll(move.clientY);
          const index = rowIndexAtPoint(viewportRef.current, move.clientY, rowsRef.current);
          if (index === null) return;
          const next = selectableIds(rowsRef.current, anchor, index);
          setSelected((current) => (sameIds(current, next) ? current : next));
        },
        () => {
          if (!active) {
            // The press never became a drag: a plain click on quiet space, which
            // is first of all the way *out* of an existing selection.
            if (!point.shiftKey && selectedRef.current.size > 0) clearSelection();
            return;
          }
          dispatchPointerGesture({ type: "end" });
          takeTreeFocus();
        },
      );
    },
    [anchorRowIndex, clearSelection, leaveVisualLine, listen, takeTreeFocus, updateAutoScroll],
  );

  const onGripPointerDown = useCallback(
    (row: OutlineRow, event: ReactPointerEvent) => {
      if (event.button !== 0 || event.pointerType === "touch") return;
      beginRangeSelection(rowIndexOf(rowsRef.current, row.block.id), event, true);
    },
    [beginRangeSelection],
  );

  const onSurfacePointerDown = useCallback(
    (row: OutlineRow, event: ReactPointerEvent) => {
      // Touch movement belongs to native scrolling and text selection. Desktop
      // range selection must never take over an ordinary swipe.
      if (event.button !== 0 || event.pointerType === "touch") return;
      const target = event.target;
      if (!(target instanceof HTMLElement)) return;
      if (
        target.closest(
          "button, a, select, input, [contenteditable='true'], .outline-tags, .block-chips, .query-block",
        )
      ) {
        return;
      }
      if (target instanceof HTMLTextAreaElement) {
        if (!target.classList.contains("outline-input")) return;
        if (document.activeElement === target) {
          // A drag inside the block being written is a text selection until it
          // crosses into another row; then it is a block selection starting here.
          beginRangeSelection(rowIndexOf(rowsRef.current, row.block.id), event, false, {
            requireRowChange: true,
          });
          return;
        }
      }
      beginRangeSelection(rowIndexOf(rowsRef.current, row.block.id), event, false);
    },
    [beginRangeSelection],
  );

  // The centered page leaves a broad quiet margin beside the outline. At the
  // same vertical position as the rows it behaves like the writing surface,
  // so a selection drag does not have to begin on a tiny gutter target.
  useEffect(() => {
    if (!scrollElement) return;
    const onPointerDown = (event: PointerEvent) => {
      if (
        event.button !== 0 ||
        event.pointerType === "touch" ||
        !(event.target instanceof HTMLElement)
      )
        return;
      if (event.target.closest(".page-body")) return;
      const viewport = viewportRef.current;
      if (!viewport || rowsRef.current.length === 0) return;
      const rect = viewport.getBoundingClientRect();
      if (event.clientY < rect.top || event.clientY > rect.bottom) return;
      const index = rowIndexAtPoint(viewport, event.clientY, rowsRef.current);
      if (index !== null) beginRangeSelection(index, event, false);
    };
    scrollElement.addEventListener("pointerdown", onPointerDown);
    return () => scrollElement.removeEventListener("pointerdown", onPointerDown);
  }, [beginRangeSelection, scrollElement]);

  /** The bullet is the block's handle: press, move, and the subtree travels. */
  const onBulletPointerDown = useCallback(
    (row: OutlineRow, event: ReactPointerEvent) => {
      if (event.button !== 0 || event.pointerType === "touch") return;
      if (isProvisional(row.block.id)) {
        // Nothing to drag or act on yet, and the press must not go on to open
        // a menu with no content.
        event.preventDefault();
        return;
      }
      const index = rowIndexOf(rowsRef.current, row.block.id);
      if (index < 0) return;

      // Shift extends the selection, ⌘/⌃ toggles one row: the two gestures a
      // list has meant everywhere for thirty years. Both hand the keyboard to the
      // tree, because leaving the caret in a textarea while rows are highlighted
      // is exactly the ambiguity the two states are meant not to have.
      const anchor = anchorRowIndex(rowsRef.current);
      if (event.shiftKey && anchor >= 0) {
        event.preventDefault();
        leaveVisualLine();
        takeTreeFocus();
        setSelected(selectableIds(rowsRef.current, anchor, index));
        return;
      }
      if (event.metaKey || event.ctrlKey) {
        event.preventDefault();
        leaveVisualLine();
        takeTreeFocus();
        anchorId.current = row.block.id;
        setSelected((current) => {
          const next = new Set(current);
          if (next.has(row.block.id)) next.delete(row.block.id);
          else next.add(row.block.id);
          return next;
        });
        return;
      }

      event.preventDefault();
      // The anchor moves on every plain press, so a following ⇧-click extends
      // from the row the user actually last touched. It is stored by id: a row
      // index stops meaning anything the moment a block is inserted or deleted.
      anchorId.current = row.block.id;
      const startX = event.clientX;
      const startY = event.clientY;
      const moving = selectedRef.current.has(row.block.id)
        ? new Set(selectedRef.current)
        : selectableIds(rowsRef.current, index, index);
      let started = false;
      let target: DropTarget | null = null;
      const metrics = readMetrics(sectionRef.current);

      listen(
        (move) => {
          if (!started) {
            if (
              Math.abs(move.clientY - startY) + Math.abs(move.clientX - startX) <
              DRAG_THRESHOLD_PX
            ) {
              return;
            }
            if (readonly) return;
            started = true;
            leaveVisualLine();
            takeTreeFocus();
            setSelected(moving);
            dispatchPointerGesture({ type: "drag" });
          }
          updateAutoScroll(move.clientY);
          const resolved = resolveDrop(
            viewportRef.current,
            rowsRef.current,
            moving,
            move.clientX,
            move.clientY,
            metrics,
          );
          target = resolved;
          dispatchPointerGesture({ type: "drop", target: resolved });
        },
        (_event, cancelled) => {
          dispatchPointerGesture({ type: "end" });
          if (cancelled) return;
          if (!started) {
            // A press that never travelled is a click: put the caret in the line.
            activateBlock(row.block.id, undefined, "pointer");
            return;
          }
          if (target) moveTo(target, moving);
        },
      );
    },
    [moveTo, activateBlock, leaveVisualLine, listen, readonly, updateAutoScroll],
  );

  return {
    pointerGesture,
    /** A source editor whose geometry is held until the press that left it ends. */
    pressedSourceId,
    onGripPointerDown,
    onSurfacePointerDown,
    onBulletPointerDown,
  };
}
