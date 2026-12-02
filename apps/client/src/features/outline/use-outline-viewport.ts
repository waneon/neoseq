// Where the outline's rows are on the page: the virtualizer that mounts only
// the rows in view, and the two ways a row is brought into view, a navigation
// arrival (keyboard, history, a followed link) and a history reveal that
// expands the row's ancestors first.

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useReducer,
  useRef,
  useState,
  type Dispatch,
  type RefObject,
  type SetStateAction,
} from "react";
import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import type { GraphSession } from "../../core-port/session";
import type { BlockSnapshot, OutlineOwner } from "../../core-port/snapshot";
import { flattenOutline, rowIndexOf, type OutlineRow } from "../../entities/outline";
import { useHistoryActions, type HistoryRevealRequest } from "../history/context";
import type { BlockActivationMethod } from "../blocks/editor/activation";
import { textOffset } from "../blocks/editor/selection";
import { blockTextarea, cssEscape } from "./dom";

export interface NavigationRevealRequest {
  id: string;
  sequence: number;
}

export function useOutlineViewport({
  owner,
  session,
  revision,
  rows,
  focusedId,
  focusedRef,
  scrollElement,
  viewportRef,
  outlineRef,
  setCollapsed,
  reveal,
  setNavigationHighlight,
  navigationReveal,
  setNavigationReveal,
  revealNavigationTarget,
  activateBlock,
  publishSelection,
}: {
  owner: OutlineOwner;
  session: GraphSession;
  /** Advances whenever the authoritative outline may have changed. */
  revision: number;
  rows: OutlineRow[];
  focusedId: string | null;
  focusedRef: RefObject<string | null>;
  scrollElement: HTMLElement | null;
  viewportRef: RefObject<HTMLDivElement | null>;
  outlineRef: RefObject<{ blocks: BlockSnapshot[] }>;
  setCollapsed: (update: (current: ReadonlySet<string>) => ReadonlySet<string>) => void;
  reveal: (ids: ReadonlySet<string>) => void;
  setNavigationHighlight: (request: HistoryRevealRequest | null) => void;
  navigationReveal: NavigationRevealRequest | null;
  setNavigationReveal: Dispatch<SetStateAction<NavigationRevealRequest | null>>;
  revealNavigationTarget: (id: string | null) => void;
  activateBlock: (
    id: string | null,
    caret: number | undefined,
    inputMethod: BlockActivationMethod,
  ) => void;
  publishSelection: (blockId: string, textarea: HTMLTextAreaElement) => void;
}) {
  const history = useHistoryActions();
  //
  // The rows are virtualized against the *page* scroller, because an outline
  // scrolls together with everything above it: a title, its properties, and on a
  // tag its defaults and its query results. So "how far has the reader scrolled"
  // is measured from the top of the page, while "where does row 40 sit" is
  // measured from the top of the outline. The virtualizer compares those two
  // numbers to decide which rows exist, so it has to be told the distance
  // between their origins. Left at zero it builds the window that would be right
  // if the outline began at the top of the page — the wrong band of rows by
  // exactly the header's height. It is the same arithmetic that aims
  // `scrollToIndex`, so a revealed block landed off-screen by the same distance.
  //
  // That height is not a constant: a query panel fills in when its results
  // arrive, a disclosure opens, a default is added. So it is measured rather
  // than assumed, and re-measured whenever anything that can push the outline
  // down changes size.
  const [scrollMargin, setScrollMargin] = useState<number | null>(null);
  const populated = rows.length > 0;
  useLayoutEffect(() => {
    const viewport = viewportRef.current;
    if (!scrollElement || !viewport || !scrollElement.contains(viewport)) return;

    const measure = () => {
      const offset =
        viewport.getBoundingClientRect().top -
        scrollElement.getBoundingClientRect().top +
        scrollElement.scrollTop;
      // A fractional layout would otherwise re-render the whole outline on every
      // observation without moving a single row.
      setScrollMargin((current) =>
        current !== null && Math.abs(current - offset) < 1 ? current : offset,
      );
    };
    measure();

    // jsdom (component tests) has no layout and no ResizeObserver: there every
    // rect is 0, which is the right answer for a page with no header to clear.
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    // Everything that can move the outline down: each box between it and the
    // scroller, and everything laid out above each of those. A box that appears
    // or disappears needs no watching of its own — it changes the height of the
    // parent already in this walk.
    for (let node: Element | null = viewport; node; node = node.parentElement) {
      observer.observe(node);
      for (let above = node.previousElementSibling; above; above = above.previousElementSibling) {
        observer.observe(above);
      }
      if (node === scrollElement) break;
    }
    return () => observer.disconnect();
  }, [populated, scrollElement]);

  // Rows are placed only once the outline knows where it sits in the scroller:
  // placed at a guessed margin, they would read as above the reader and every
  // measurement would pull the scroll position.
  const focusedIndexRef = useRef(-1);
  focusedIndexRef.current =
    focusedId === null ? -1 : rows.findIndex((row) => row.block.id === focusedId);
  const virtualizer = useVirtualizer({
    enabled: scrollElement === null || scrollMargin !== null,
    count: rows.length,
    getScrollElement: () => scrollElement,
    estimateSize: () => 30,
    overscan: 10,
    scrollMargin: scrollMargin ?? 0,
    // Attaching to the scroller writes this offset back to it. Several outlines
    // share one scroller in a continuous journal, so a later one must adopt
    // where the reader is rather than return them to the top.
    initialOffset: () => scrollElement?.scrollTop ?? 0,
    // jsdom (component tests) has no layout; the observer corrects this in
    // real browsers.
    initialRect: { width: 800, height: 600 },
    // A row created from a reservation keeps the key it was first shown under,
    // so its textarea, caret and composition survive the block's creation.
    getItemKey: (index) => {
      const id = rows[index].block.id;
      return session.reservationOf(id) ?? id;
    },
    // The row being edited stays mounted while it scrolls away: unmounting its
    // textarea would drop the caret, and on a phone the keyboard with it.
    rangeExtractor: (range) => {
      const indexes = defaultRangeExtractor(range);
      const editing = focusedIndexRef.current;
      if (editing < 0 || editing >= range.count || indexes.includes(editing)) return indexes;
      return [...indexes, editing].sort((left, right) => left - right);
    },
  });

  // ── Navigation ────────────────────────────────────────────────────────────

  const [historyRevealRevision, bumpHistoryReveal] = useReducer(
    (revision: number) => revision + 1,
    0,
  );
  const pendingHistoryReveal = useRef<HistoryRevealRequest | null>(null);
  const revealHistoryTarget = useCallback(
    (request: HistoryRevealRequest) => {
      const allRows = flattenOutline(outlineRef.current, new Set());
      const target = allRows.find((row) => row.block.id === request.blockId);
      if (!target) return false;

      const parents = new Map(allRows.map((row) => [row.block.id, row.parentId]));
      const ancestors = new Set<string>();
      let parentId = target.parentId;
      while (parentId) {
        ancestors.add(parentId);
        parentId = parents.get(parentId) ?? null;
      }
      if (ancestors.size > 0) {
        setCollapsed((current) => {
          const next = new Set(current);
          let changed = false;
          for (const id of ancestors) changed = next.delete(id) || changed;
          return changed ? next : current;
        });
      }

      reveal(new Set([request.blockId]));
      setNavigationHighlight(request);
      pendingHistoryReveal.current = request;
      bumpHistoryReveal();
      return true;
    },
    [outlineRef, reveal, setCollapsed],
  );

  // History owns *what* should be revealed; the mounted outliner owns *how*.
  // Re-register after reconciliation so a cross-page request can be retried as
  // soon as the destination page is present in the authoritative snapshot.
  useEffect(
    () => history.registerRevealer(owner, revealHistoryTarget),
    [history, owner, revealHistoryTarget, revision],
  );

  useEffect(() => {
    const request = pendingHistoryReveal.current;
    if (!request) return;
    const index = rowIndexOf(rows, request.blockId);
    if (index < 0) return;
    const block = rows[index].block;
    const caret =
      request.index === undefined
        ? undefined
        : textOffset(
            { markdown: block.markdown, pageReferences: block.page_references },
            request.index,
          );
    if (request.focus && focusedRef.current !== request.blockId) {
      activateBlock(request.blockId, caret, "programmatic");
    } else {
      const textarea = viewportRef.current && blockTextarea(request.blockId, viewportRef.current);
      if (request.focus && caret !== undefined && textarea && textarea === document.activeElement) {
        textarea.setSelectionRange(caret, caret);
        publishSelection(request.blockId, textarea);
      }
      revealNavigationTarget(request.blockId);
    }
    pendingHistoryReveal.current = null;
  }, [activateBlock, historyRevealRevision, publishSelection, revealNavigationTarget, rows]);

  // A navigation arrival asks to be revealed exactly once. Focus itself is a
  // durable editing state and must not imply durable scroll ownership: after a
  // reader starts scrolling, virtualizer renders may continue while that same
  // textarea remains focused.
  //
  // "Bring the focused row into view" is the right behaviour for a row that
  // arrived from the keyboard and the wrong one for a row the pointer just
  // pressed: a block carrying a long query result is taller than the viewport,
  // so aligning it moves the page out from under the caret the user placed.
  // A tall row only needs to intersect the viewport; a normal writing line must
  // fit completely so a keyboard arrival cannot leave its caret under the edge.
  useEffect(() => {
    if (!navigationReveal) return;
    const consume = () =>
      setNavigationReveal((current) =>
        current?.sequence === navigationReveal.sequence ? null : current,
      );
    const index = rowIndexOf(rows, navigationReveal.id);
    if (index < 0) return;
    const behavior = window.matchMedia("(prefers-reduced-motion: reduce)").matches
      ? "auto"
      : "smooth";
    const element = viewportRef.current?.querySelector(
      `[data-block-id="${cssEscape(navigationReveal.id)}"]`,
    );
    if (element && scrollElement) {
      const row = element.getBoundingClientRect();
      const view = scrollElement.getBoundingClientRect();
      const visible =
        row.height > view.height
          ? row.bottom > view.top && row.top < view.bottom
          : row.top >= view.top && row.bottom <= view.bottom;
      if (visible) {
        consume();
        return;
      }
      // A mounted row already has exact geometry. Reveal only the nearest edge,
      // once; focus and later row measurements do not own another scroll.
      if (typeof element.scrollIntoView === "function") {
        element.scrollIntoView({ block: "nearest", inline: "nearest", behavior });
        consume();
        return;
      }
    }
    // The virtualizer owns the whole journey to an unmounted destination,
    // including measurements as it arrives. Do not start a second native scroll.
    // The page owns material below the outline (including its append target).
    // An end alignment to the virtualizer's last item uses the entire page's
    // maximum scroll offset and can push that item's caret above the viewport.
    virtualizer.scrollToIndex(index, { align: "start", behavior });
    consume();
  }, [navigationReveal, rows, scrollElement, virtualizer]);

  return { virtualizer, scrollMargin };
}
