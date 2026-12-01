// The answer a query surface shows: its frame, its columns, and its rows.

import { useEffect, useLayoutEffect, useMemo, useReducer, useRef } from "react";
import type { QueryResult } from "../../generated/core-port";
import type { GraphSession, SessionState } from "../../core-port/session";
import type {
  OutlineOwner,
  QueryView,
  QueryViewFieldSort,
  QueryViewSort,
} from "../../core-port/snapshot";
import { findOutline, outlineOwnerKey, sameHeaders } from "../../core-port/snapshot";
import type { MessageFunction } from "../../i18n";
import { useSession, useSessionSelector } from "../shell/session-context";
import {
  resultViewRows,
  type CellContext,
  type ResultColumn,
  type ResultViewRow,
  type RowsResult,
} from "./cells";
import type { AnswerFrame } from "./execution";
import { columnLabel } from "./labels";
import { inferOrderSemantics, orderRows, type SortKey } from "./ordering";

/**
 * The session state an answer reads: the graph's headers and the documents its
 * rows live in. Writing elsewhere leaves it alone; while `followAll` is set (its
 * conditions are open, so the builder offers the graph's names) it follows
 * every change.
 *
 * What it follows is only known once the answer's rows are, later in the same
 * render. So whenever that changes, the state is checked again against what it
 * now follows: a document hydrated or edited in between would otherwise stay
 * invisible until some unrelated publication arrived.
 */
export function useAnswerSessionState() {
  const session = useSession();
  const followed = useRef<Followed>({ all: true, owners: [] });
  const refollowed = useRef(false);
  const [, recheck] = useReducer((count: number) => count + 1, 0);
  const state = useSessionSelector(
    (current) => current,
    (left, right) => sameAnswerState(left, right, followed.current),
  );
  const follow = (all: boolean, owners: readonly OutlineOwner[]) => {
    const previous = followed.current;
    if (previous.all === all && sameOwners(previous.owners, owners)) return;
    followed.current = { all, owners };
    refollowed.current = true;
  };
  useLayoutEffect(() => {
    if (!refollowed.current) return;
    refollowed.current = false;
    if (!sameAnswerState(state, session.getState(), followed.current)) recheck();
  });
  return { state, follow };
}

interface Followed {
  all: boolean;
  owners: readonly OutlineOwner[];
}

function sameAnswerState(left: SessionState, right: SessionState, followed: Followed): boolean {
  return (
    left.readonlyReason === right.readonlyReason &&
    left.status === right.status &&
    (left.snapshot === right.snapshot ||
      (!followed.all &&
        sameHeaders(left.snapshot, right.snapshot) &&
        followed.owners.every(
          (owner) =>
            findOutline(left.snapshot, owner) === findOutline(right.snapshot, owner) &&
            left.hydratedOutlines.has(outlineOwnerKey(owner)) ===
              right.hydratedOutlines.has(outlineOwnerKey(owner)),
        )))
  );
}

function sameOwners(left: readonly OutlineOwner[], right: readonly OutlineOwner[]): boolean {
  return (
    left.length === right.length &&
    left.every((owner, index) => outlineOwnerKey(owner) === outlineOwnerKey(right[index]))
  );
}

/**
 * The executed descriptor owns column meaning for as long as its answer is
 * visible. A draft may already ask another question while this frame remains.
 */
function answerDescriptor(result: QueryResult | null): string {
  if (result?.kind === "built") {
    return JSON.stringify([result.kind, result.subject, result.columns]);
  }
  return JSON.stringify(
    result?.kind === "select" ? [result.kind, result.variables] : (result?.kind ?? null),
  );
}

/**
 * The frame on screen. Membership refreshes replace it, and may pin a row an
 * edit removed. While a result edit is active, a changed descriptor or a
 * failure instead keeps the complete old frame until the editor settles, so old
 * values never acquire the field meaning or authority of a newer question.
 */
export function useHeldFrame(
  incoming: AnswerFrame | null,
  incomingError: string | null,
  editing: boolean,
) {
  const displayed = useRef(incoming);
  const hold = Boolean(
    editing &&
    displayed.current &&
    (incomingError ||
      answerDescriptor(displayed.current.result) !== answerDescriptor(incoming?.result ?? null)),
  );
  if (!hold) displayed.current = incoming;
  return { frame: displayed.current, error: hold ? null : incomingError };
}

/** Each column as both renderers read it. The descriptor says how it orders and edits. */
export function resultColumns(
  result: RowsResult,
  view: QueryView,
  message: MessageFunction,
): ResultColumn[] {
  const widths = new Map(view.columns.map((column) => [column.variable, column.width]));
  if (result.kind === "built") {
    return result.columns.map((column) => ({
      variable: column.id,
      label: columnLabel(column, result.subject, message),
      source: column.source,
      timeColumn: column.time_column,
      statusColumn: column.status_column,
      ordering: column.semantics.order,
      editable: column.semantics.editable,
      sortable: true,
      numeric: column.semantics.value === "number" || column.semantics.value === "integer",
      width: widths.get(column.id) ?? null,
    }));
  }
  // A hand-written query declares nothing, so its datatypes are all there is.
  return result.variables.map((variable) => {
    const ordering = inferOrderSemantics(result.rows.map((row) => row[variable]));
    return {
      variable,
      label: `?${variable}`,
      ordering,
      sortable: true,
      numeric: ordering.kind === "number",
      width: widths.get(variable) ?? null,
    };
  });
}

/** The distinct outlines a result's block rows live in, in a stable order. */
export function resultBlockOwners(rows: readonly ResultViewRow[]): OutlineOwner[] {
  return [
    ...new Map(
      rows.flatMap((row) => {
        if (row.subject?.kind !== "block") return [];
        const owner: OutlineOwner = row.subject.owner;
        return [[outlineOwnerKey(owner), owner] as const];
      }),
    ).values(),
  ].sort((left, right) => outlineOwnerKey(left).localeCompare(outlineOwnerKey(right)));
}

/**
 * Canonical content carries stable page-reference spans that RDF text cannot,
 * and a block list draws each block's own marks, so those surfaces read the
 * canonical blocks of the outlines their rows live in.
 */
export function useResultHydration(
  session: GraphSession,
  state: SessionState,
  owners: readonly OutlineOwner[],
  needed: boolean,
  onFailure: (cause: unknown) => void,
) {
  useEffect(() => {
    if (!needed || state.status !== "ready") return;
    const missing = owners.filter(
      (owner) =>
        !state.hydratedOutlines.has(outlineOwnerKey(owner)) &&
        findOutline(state.snapshot, owner) !== undefined,
    );
    if (missing.length === 0) return;
    void session.hydrateOutlines(missing).catch(onFailure);
  }, [needed, onFailure, owners, session, state.hydratedOutlines, state.snapshot, state.status]);
}

/**
 * The rows each renderer draws, ordered by the view's saved terms. A table
 * orders by its columns; a block list by the order fields the core projected,
 * so both read values the core typed. A row being edited out of the answer
 * stays where the reader is writing in it.
 */
export function useOrderedRows({
  result,
  rows,
  columns,
  tableSorts,
  listSorts,
  pinned,
  context,
}: {
  result: QueryResult | null;
  rows: ResultViewRow[];
  columns: ResultColumn[];
  tableSorts: readonly QueryViewSort[];
  listSorts: readonly QueryViewFieldSort[];
  pinned: ResultViewRow | null;
  context: CellContext;
}) {
  const tableKeys = useMemo(
    () =>
      new Map<string, SortKey>(
        columns
          .filter((column) => column.sortable)
          .map((column) => [
            column.variable,
            {
              ordering: column.ordering,
              values: (row) => row.values[column.variable] ?? [],
              time: column.timeColumn ? (row) => row.values[column.timeColumn!]?.[0] : undefined,
            },
          ]),
      ),
    [columns],
  );
  const listKeys = useMemo(
    () =>
      new Map<string, SortKey>(
        (result?.kind === "built" ? (result.fields ?? []) : []).map((field) => [
          field.id,
          {
            ordering: field.semantics.order,
            values: (row) => row.fields[field.id] ?? [],
            time: field.time_field ? (row) => row.fields[field.time_field!]?.[0] : undefined,
          },
        ]),
      ),
    [result],
  );
  const orderedTable = useMemo(
    () =>
      orderRows(
        rows,
        tableSorts.map((sort) => ({ key: sort.variable, descending: sort.descending })),
        tableKeys,
        context,
      ),
    [context, rows, tableKeys, tableSorts],
  );
  const orderedList = useMemo(
    () =>
      orderRows(
        rows,
        listSorts.map((sort) => ({ key: sort.field, descending: sort.descending })),
        listKeys,
        context,
      ),
    [context, listKeys, listSorts, rows],
  );
  const shownTable = useRef<ResultViewRow[]>([]);
  const shownList = useRef<ResultViewRow[]>([]);
  const table = useMemo(
    () => keepInPlace(orderedTable, pinned, shownTable.current),
    [orderedTable, pinned],
  );
  const list = useMemo(
    () => keepInPlace(orderedList, pinned, shownList.current),
    [orderedList, pinned],
  );
  shownTable.current = table;
  shownList.current = list;
  return { table, list };
}

/** The rows an answer holds, keyed by stable entity identity. */
export function useResultRows(result: RowsResult | null): ResultViewRow[] {
  return useMemo(() => (result ? resultViewRows(result) : []), [result]);
}

/** Inserts `pinned` after the rows that preceded it in `shown`, the order last on screen. */
function keepInPlace(
  rows: ResultViewRow[],
  pinned: ResultViewRow | null,
  shown: ResultViewRow[],
): ResultViewRow[] {
  if (!pinned) return rows;
  const position = shown.findIndex((row) => row.key === pinned.key);
  const preceding = new Set(shown.slice(0, Math.max(position, 0)).map((row) => row.key));
  let at = position < 0 ? rows.length : 0;
  rows.forEach((row, index) => {
    if (preceding.has(row.key)) at = index + 1;
  });
  return [...rows.slice(0, at), pinned, ...rows.slice(at)];
}
