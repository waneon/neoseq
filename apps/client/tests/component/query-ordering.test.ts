// The one comparator runs the order the core declares, with locale collation.

import { describe, expect, it } from "vitest";
import type { OrderSemantics, RdfTerm } from "../../src/generated/core-port";
import { EMPTY_SNAPSHOT } from "../../src/core-port/snapshot";
import type { CellContext, ResultViewRow } from "../../src/features/query/cells";
import {
  compareTerms,
  inferOrderSemantics,
  orderRows,
  type SortKey,
} from "../../src/features/query/ordering";

const XSD = "http://www.w3.org/2001/XMLSchema#";
const context: CellContext = {
  snapshot: EMPTY_SNAPSHOT,
  message: ((key: string) => key) as CellContext["message"],
  formatDate: (value) => value,
  formatTime: (value) => value,
  compare: new Intl.Collator("ko", { usage: "sort", sensitivity: "base", numeric: true }).compare,
};

const order = (kind: OrderSemantics["kind"], extra: Partial<OrderSemantics> = {}) =>
  ({ kind, values: [], missing: "last", ...extra }) as OrderSemantics;
// As the core declares them for the registry's two ranked task fields.
const PRIORITY = order("ranked", { values: ["low", "medium", "high"], missing: "lowest" });
const STATUS = order("ranked", { values: ["backlog", "todo", "doing", "done", "cancelled"] });

function string(value: string): RdfTerm {
  return { kind: "literal", value, datatype: `${XSD}string` };
}

function row(key: string, fields: Record<string, RdfTerm[]>): ResultViewRow {
  return { key, values: {}, fields };
}

/** Sort keys reading a row's projected order fields. */
function keys(entries: Record<string, OrderSemantics>, time?: string): Map<string, SortKey> {
  return new Map(
    Object.entries(entries).map(([id, ordering]) => [
      id,
      {
        ordering,
        values: (item: ResultViewRow) => item.fields[id] ?? [],
        time: time ? (item: ResultViewRow) => item.fields[time]?.[0] : undefined,
      },
    ]),
  );
}

function sorted(semantics: OrderSemantics, values: Array<RdfTerm | undefined>, descending = false) {
  // Real rows are objects whose term may be undefined, so wrap terms to keep
  // Array.prototype.sort from moving undefined itself.
  return values
    .map((term) => ({ term }))
    .sort((left, right) => {
      const comparison = compareTerms(left.term, right.term, semantics, context, descending);
      return descending ? -comparison : comparison;
    })
    .map(({ term }) => term?.value);
}

describe("query ordering", () => {
  it("orders a moment by date, then its time of day, keeping a missing date last", () => {
    const fixtures = [
      { id: "afternoon", date: "2026-09-06", time: "15:00" },
      { id: "missing", time: "08:00" },
      { id: "next-day", date: "2026-09-07", time: "00:00" },
      { id: "no-time", date: "2026-09-06" },
      { id: "morning-b", date: "2026-09-06", time: "09:30" },
      { id: "invalid-time", date: "2026-09-06", time: "25:00" },
      { id: "previous-day", date: "2026-09-05", time: "23:59" },
      { id: "midnight", date: "2026-09-06", time: "00:00" },
      { id: "morning-a", date: "2026-09-06", time: "09:30" },
      { id: "earlier-minute", date: "2026-09-06", time: "09:05" },
    ];
    const rows = fixtures.map(({ id, date, time }) =>
      row(id, {
        moment: date ? [{ kind: "literal", value: date, datatype: `${XSD}date` }] : [],
        "moment:time": time ? [string(time)] : [],
        content: [string(id)],
      }),
    );
    const sortKeys = keys({ moment: order("date") }, "moment:time");
    sortKeys.set("content", keys({ content: order("text") }).get("content")!);
    const ascending = [
      "previous-day",
      "midnight",
      "earlier-minute",
      "morning-a",
      "morning-b",
      "afternoon",
      "invalid-time",
      "no-time",
      "next-day",
      "missing",
    ];
    const descending = [
      "next-day",
      "afternoon",
      "morning-a",
      "morning-b",
      "earlier-minute",
      "midnight",
      "invalid-time",
      "no-time",
      "previous-day",
      "missing",
    ];
    for (const [down, expected] of [
      [false, ascending],
      [true, descending],
    ] as const) {
      const terms = [
        { key: "moment", descending: down },
        { key: "content", descending: false },
      ];
      expect(orderRows(rows, terms, sortKeys, context).map((item) => item.key)).toEqual(expected);
    }
  });

  it("orders ranked values by rank, independent of their labels", () => {
    const values = [string("high"), string("low"), string("medium")];
    expect(sorted(PRIORITY, values)).toEqual(["low", "medium", "high"]);
    expect(sorted(PRIORITY, values, true)).toEqual(["high", "medium", "low"]);
  });

  it("ranks a missing priority below low while keeping open-choice values last", () => {
    const values = [undefined, string("urgent"), string("high"), string("low")];
    expect(sorted(PRIORITY, values)).toEqual([undefined, "low", "high", "urgent"]);
    expect(sorted(PRIORITY, values, true)).toEqual(["high", "low", undefined, "urgent"]);
    // A status without a value is outside its progression in either direction.
    expect(sorted(STATUS, [undefined, string("todo")], true)).toEqual(["todo", undefined]);
  });

  it("keeps unknown ranked values last when descending vector cells are compared", () => {
    const rows = [
      row("unknown", { priority: [string("urgent")] }),
      row("high", { priority: [string("high")] }),
      row("low", { priority: [string("low")] }),
      row("missing", {}),
    ];
    const sortKeys = keys({ priority: PRIORITY });
    const terms = [{ key: "priority", descending: true }];
    expect(orderRows(rows, terms, sortKeys, context).map((item) => item.key)).toEqual([
      "high",
      "low",
      "missing",
      "unknown",
    ]);
  });

  it("applies terms in precedence order and compares repeated values as sorted vectors", () => {
    const rows = [
      row("b", { group: [string("B")], owners: [string("Alpha")] }),
      row("a1", { group: [string("A")], owners: [string("Beta"), string("Zulu")] }),
      row("a2", { group: [string("A")], owners: [string("Alpha")] }),
      row("a3", { group: [string("A")] }),
    ];
    const sortKeys = keys({ group: order("text"), owners: order("text") });
    const ordered = orderRows(
      rows,
      [
        { key: "group", descending: false },
        { key: "owners", descending: true },
      ],
      sortKeys,
      context,
    );
    expect(ordered.map((item) => item.key)).toEqual(["a1", "a2", "a3", "b"]);
    expect(rows.map((item) => item.key)).toEqual(["b", "a1", "a2", "a3"]);
  });

  it("skips a term this answer does not carry and keeps the query's order for ties", () => {
    const rows = [row("b", {}), row("a", {})];
    const terms = [{ key: "property:user.unknown", descending: false }];
    expect(orderRows(rows, terms, keys({}), context).map((item) => item.key)).toEqual(["b", "a"]);
  });

  it("infers typed order only for hand-written SPARQL results", () => {
    const terms = ["10", "2"].map((value) => ({
      kind: "literal" as const,
      value,
      datatype: `${XSD}integer`,
    }));
    const semantics = inferOrderSemantics(terms);
    expect(semantics).toEqual(order("number"));
    expect(
      [...terms]
        .sort((left, right) => compareTerms(left, right, semantics, context, false))
        .map((term) => term.value),
    ).toEqual(["2", "10"]);
  });
});
