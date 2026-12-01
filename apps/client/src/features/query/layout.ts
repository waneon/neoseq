// How the shown view lays its answer out: its orders and its columns.

import { useEffect, useMemo, useState } from "react";
import type {
  QueryView,
  QueryViewColumn,
  QueryViewFieldSort,
  QueryViewSort,
} from "../../core-port/snapshot";
import type { QueryAuthority } from "./authority";
import type { ResultColumn } from "./cells";

/**
 * The view's saved orders. Reading is never read-only: on a read-only graph the
 * reader's own order sits over the saved one for as long as the surface shows
 * this view, because there is nowhere to save it. A header click is one
 * command, not a debounced stream.
 */
export function useViewSorts(
  activeView: QueryView,
  viewKey: string,
  authority: QueryAuthority,
  putCurrent: (next: QueryView) => Promise<boolean>,
) {
  const [readerTable, setReaderTable] = useState<QueryViewSort[] | null>(null);
  const [readerList, setReaderList] = useState<QueryViewFieldSort[] | null>(null);
  useEffect(() => {
    setReaderTable(null);
    setReaderList(null);
  }, [viewKey]);
  return {
    table: readerTable ?? activeView.options.sort ?? [],
    list: readerList ?? activeView.options.list_sort ?? [],
    setTable: (next: QueryViewSort[]) => {
      if (authority.canEditCurrentView) {
        void putCurrent({ ...activeView, options: { ...activeView.options, sort: next } });
      } else {
        setReaderTable(next);
      }
    },
    setList: (next: QueryViewFieldSort[]) => {
      if (authority.canEditCurrentView) {
        void putCurrent({ ...activeView, options: { ...activeView.options, list_sort: next } });
      } else {
        setReaderList(next);
      }
    },
  };
}

/**
 * Which of an answer's columns the view shows, in which order and at which
 * widths. The first layout change writes the whole running order, so later
 * ones have a list to patch rather than a partial one to merge into.
 */
export function useViewLayout(
  activeView: QueryView,
  columns: ResultColumn[],
  putCurrent: (next: QueryView) => Promise<boolean>,
) {
  const hidden = useMemo(
    () =>
      new Set(
        activeView.columns.filter((column) => column.hidden).map((column) => column.variable),
      ),
    [activeView.columns],
  );
  const ordered = useMemo(
    () =>
      inViewOrder(
        columns.filter((column) => !hidden.has(column.variable)),
        activeView,
      ),
    [columns, hidden, activeView],
  );

  const setColumn = (variable: string, patch: Partial<QueryViewColumn>) => {
    const base = viewColumnOrder(activeView, columns);
    const next = base.some((column) => column.variable === variable)
      ? base.map((column) => (column.variable === variable ? { ...column, ...patch } : column))
      : [...base, { variable, hidden: false, width: null, ...patch }];
    return putCurrent({ ...activeView, columns: dedupe(next) });
  };

  return {
    hidden,
    /** What the table draws, in the reader's order. */
    ordered,
    setColumn,
    /**
     * The widths the reader now owns, in one command. A table hands back every
     * column's width: a column never given one is drawn at the table's own
     * fallback, so writing one alone left the others to jump.
     */
    setWidths: (widths: Record<string, number | null>) => {
      const base = viewColumnOrder(activeView, columns);
      const known = new Set(base.map((column) => column.variable));
      return putCurrent({
        ...activeView,
        columns: dedupe([
          ...base.map((column) =>
            column.variable in widths ? { ...column, width: widths[column.variable] } : column,
          ),
          ...Object.entries(widths)
            .filter(([variable]) => !known.has(variable))
            .map(([variable, width]) => ({ variable, hidden: false, width })),
        ]),
      });
    },
    move: (variable: string, delta: -1 | 1) => {
      const order = viewColumnOrder(activeView, columns);
      const index = order.findIndex((column) => column.variable === variable);
      const target = index + delta;
      if (index < 0 || target < 0 || target >= order.length) return;
      const next = [...order];
      [next[index], next[target]] = [next[target], next[index]];
      void putCurrent({ ...activeView, columns: next });
    },
    /**
     * The running order the header just handed back. A column the view has
     * never met keeps the record the table gave it, so a drag never drops the
     * width or the visibility of any of them.
     */
    reorder: (order: string[]) => {
      const known = new Map(
        viewColumnOrder(activeView, columns).map((column) => [column.variable, column]),
      );
      const next = order.flatMap((variable) => {
        const column = known.get(variable);
        return column ? [column] : [];
      });
      const rest = [...known.values()].filter((column) => !order.includes(column.variable));
      void putCurrent({ ...activeView, columns: [...next, ...rest] });
    },
    /** The view's record of a column the query no longer has goes with it. */
    forget: (variable: string) => {
      if (!activeView.columns.some((column) => column.variable === variable)) return;
      void putCurrent({
        ...activeView,
        columns: activeView.columns.filter((column) => column.variable !== variable),
      });
    },
    setOption: (patch: Partial<QueryView["options"]>) =>
      putCurrent({ ...activeView, options: { ...activeView.options, ...patch } }),
  };
}

/** The reader's order first; anything the view has never seen keeps its place. */
function inViewOrder(columns: ResultColumn[], view: QueryView): ResultColumn[] {
  if (view.columns.length === 0) return columns;
  const position = new Map(view.columns.map((column, index) => [column.variable, index]));
  return [...columns].sort(
    (left, right) =>
      (position.get(left.variable) ?? Number.MAX_SAFE_INTEGER) -
      (position.get(right.variable) ?? Number.MAX_SAFE_INTEGER),
  );
}

/** The view's running order, extended with any column it has not met yet. */
function viewColumnOrder(view: QueryView, columns: ResultColumn[]): QueryViewColumn[] {
  const known = new Set(view.columns.map((column) => column.variable));
  return [
    ...view.columns,
    ...columns
      .filter((column) => !known.has(column.variable))
      .map((column) => ({ variable: column.variable, hidden: false, width: column.width })),
  ];
}

function dedupe(columns: QueryViewColumn[]): QueryViewColumn[] {
  const seen = new Set<string>();
  return columns.filter((column) => {
    if (seen.has(column.variable)) return false;
    seen.add(column.variable);
    return true;
  });
}
