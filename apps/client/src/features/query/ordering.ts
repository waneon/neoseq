// One comparator for every query renderer.
//
// The Rust core declares how a field's values order (`OrderSemantics`: ranked,
// number, date, boolean, text, or an entity's label, and where a missing value
// goes) and projects the values to compare. This module runs that declaration
// with the reader's locale collation. Rendering is a separate projection, so a
// translated label can never move a row. Only a hand-written SPARQL column,
// which has no declaration, has its order inferred from its datatypes.

import type { OrderSemantics, RdfTerm } from "../../generated/core-port";
import { isTimeOfDay } from "../../entities/tasks";
import { entityName, type CellContext, type ResultViewRow } from "./cells";

/** One way to order rows: what it compares and where its values come from. */
export interface SortKey {
  ordering: OrderSemantics;
  values(row: ResultViewRow): readonly RdfTerm[];
  /** A moment's time of day, which refines equal dates. */
  time?(row: ResultViewRow): RdfTerm | undefined;
}

export interface SortTerm {
  key: string;
  descending: boolean;
}

const TEXT_ORDER: OrderSemantics = { kind: "text", values: [], missing: "last" };

function fixedBucket(comparison: number, descending: boolean): number {
  // The row comparator reverses descending order. Bucket placement is
  // invariant, so pre-reverse it here: known values and bound values stay ahead
  // of fallbacks in either direction.
  return descending ? -comparison : comparison;
}

function textOf(term: RdfTerm, semantics: OrderSemantics, context: CellContext): string {
  if (semantics.kind === "entity_label" && term.kind === "iri" && term.entity) {
    return entityName(term.entity, context);
  }
  return term.value;
}

/**
 * An ascending term comparator. `descending` is needed only to pre-compensate
 * direction-invariant buckets; the row comparator reverses the semantic value
 * comparison itself.
 */
export function compareTerms(
  left: RdfTerm | undefined,
  right: RdfTerm | undefined,
  semantics: OrderSemantics,
  context: CellContext,
  descending: boolean,
): number {
  if (!left && !right) return 0;
  if (semantics.kind === "ranked") {
    if (semantics.missing === "last" && (!left || !right)) {
      return fixedBucket(left ? -1 : 1, descending);
    }
    const leftRank = left ? semantics.values.indexOf(left.value) : -1;
    const rightRank = right ? semantics.values.indexOf(right.value) : -1;
    // A stored value outside the declared domain stays after every ranked
    // value and after a ranked absence, in either direction.
    const leftFallback = Boolean(left) && leftRank < 0;
    const rightFallback = Boolean(right) && rightRank < 0;
    if (leftFallback !== rightFallback) return fixedBucket(leftFallback ? 1 : -1, descending);
    if (leftFallback && rightFallback) return context.compare(left!.value, right!.value);
    // An absence that ranks below the lowest value reverses with the order.
    if (!left || !right) return left ? 1 : -1;
    if (leftRank !== rightRank) return leftRank - rightRank;
    return context.compare(left.value, right.value);
  }
  // A missing value is outside the order: after every value in either
  // direction, unless the field declares it the rank below the lowest one.
  if (!left || !right) {
    if (semantics.missing === "lowest") return left ? 1 : -1;
    return fixedBucket(left ? -1 : 1, descending);
  }
  if (semantics.kind === "number") {
    const leftNumber = Number(left.value);
    const rightNumber = Number(right.value);
    if (Number.isFinite(leftNumber) && Number.isFinite(rightNumber)) {
      return leftNumber - rightNumber;
    }
  }
  if (semantics.kind === "boolean") {
    const rank = (value: string) => (value === "true" || value === "1" ? 1 : 0);
    return rank(left.value) - rank(right.value);
  }
  // ISO local dates compare chronologically as strings. Text and entity names
  // use the product's one locale-aware, numeric collator.
  if (semantics.kind === "date") {
    return left.value === right.value ? 0 : left.value < right.value ? -1 : 1;
  }
  return context.compare(textOf(left, semantics, context), textOf(right, semantics, context));
}

interface SortValue {
  terms: readonly RdfTerm[];
  time?: RdfTerm;
}

function validTime(term: RdfTerm | undefined): RdfTerm | undefined {
  return term?.kind === "literal" && isTimeOfDay(term.value) ? term : undefined;
}

/** Repeated fields compare as semantically sorted vectors. */
function compareValues(
  { terms: left, time: leftTime }: SortValue,
  { terms: right, time: rightTime }: SortValue,
  semantics: OrderSemantics,
  context: CellContext,
  descending: boolean,
): number {
  if (left.length === 0 || right.length === 0) {
    return compareTerms(left[0], right[0], semantics, context, descending);
  }
  const ascending = (a: RdfTerm, b: RdfTerm) => compareTerms(a, b, semantics, context, false);
  const leftValues = [...left].sort(ascending);
  const rightValues = [...right].sort(ascending);
  const shared = Math.min(leftValues.length, rightValues.length);
  for (let index = 0; index < shared; index += 1) {
    const comparison = compareTerms(
      leftValues[index],
      rightValues[index],
      semantics,
      context,
      descending,
    );
    if (comparison !== 0) return comparison;
  }
  const lengthComparison = leftValues.length - rightValues.length;
  if (lengthComparison !== 0) return lengthComparison;
  // A companion clock refines equal dates before the next saved sort term.
  // Missing or invalid clocks stay last within that day in either direction.
  return compareTerms(validTime(leftTime), validTime(rightTime), TEXT_ORDER, context, descending);
}

/**
 * Apply one saved presentation order to a result before a renderer sees it. A
 * term whose key this answer does not carry (a removed column, or an order
 * field the next answer will project) is skipped. Equal rows keep the query's
 * order, which is stable entity identity, because Array sorting is stable.
 */
export function orderRows(
  rows: readonly ResultViewRow[],
  sorts: readonly SortTerm[],
  keys: ReadonlyMap<string, SortKey>,
  context: CellContext,
): ResultViewRow[] {
  const applicable = sorts.flatMap((sort) => {
    const key = keys.get(sort.key);
    return key ? [{ ...sort, sortKey: key }] : [];
  });
  if (applicable.length === 0 || rows.length < 2) return [...rows];
  const read = new Map(
    rows.map((row) => [
      row,
      applicable.map(({ sortKey }) => ({ terms: sortKey.values(row), time: sortKey.time?.(row) })),
    ]),
  );
  return [...rows].sort((left, right) => {
    const leftValues = read.get(left)!;
    const rightValues = read.get(right)!;
    for (const [index, sort] of applicable.entries()) {
      const comparison = compareValues(
        leftValues[index],
        rightValues[index],
        sort.sortKey.ordering,
        context,
        sort.descending,
      );
      if (comparison !== 0) return sort.descending ? -comparison : comparison;
    }
    return 0;
  });
}

const NUMERIC_DATATYPE = /#(?:double|decimal|integer|float|long|int)$/u;
const DATE_DATATYPE = /#date$/u;
const BOOLEAN_DATATYPE = /#boolean$/u;

/** Best-effort order for a hand-written SPARQL column with no plan behind it. */
export function inferOrderSemantics(terms: Iterable<RdfTerm | undefined>): OrderSemantics {
  const bound = [...terms].filter((term): term is RdfTerm => term !== undefined);
  const every = (test: (term: RdfTerm) => boolean) => bound.length > 0 && bound.every(test);
  const kind: OrderSemantics["kind"] = every((term) => term.kind === "iri")
    ? "entity_label"
    : every((term) => term.kind === "literal" && NUMERIC_DATATYPE.test(term.datatype))
      ? "number"
      : every((term) => term.kind === "literal" && DATE_DATATYPE.test(term.datatype))
        ? "date"
        : every((term) => term.kind === "literal" && BOOLEAN_DATATYPE.test(term.datatype))
          ? "boolean"
          : "text";
  return { kind, values: [], missing: "last" };
}
