// What switching one column of a standing question writes.
//
// Settings authors which columns the question returns. A presented answer may
// hide one only in its saved view, so showing a hidden column restores it there
// rather than claiming it is still shown, and removing a column also drops it
// from the saved view.

import type { DefaultQuery } from "../../entities/default-queries";
import { withColumn, withoutColumn, type QueryPlan } from "../../entities/query-plan";
import type { ColumnChoice } from "../query/QueryColumnsControl";

export type DefaultQueryView = DefaultQuery["document"]["views"][number];

export type ColumnToggle =
  | { kind: "none" }
  /** The plan gains a column. */
  | { kind: "add"; plan: QueryPlan }
  /** A column the saved view hid is shown again. */
  | { kind: "show"; view: DefaultQueryView }
  /** The plan loses a column, and the saved view with it when it listed one. */
  | { kind: "remove"; plan: QueryPlan; view: DefaultQueryView | null };

/** The view the question is read through: its default, or its first. */
export function activeView(query: DefaultQuery): DefaultQueryView {
  return (
    query.document.views.find((view) => view.id === query.document.default_view_id) ??
    query.document.views[0]!
  );
}

/** The variables the saved view hides. */
export function hiddenVariables(view: DefaultQueryView): Set<string> {
  return new Set(view.columns.filter((column) => column.hidden).map((column) => column.variable));
}

export function columnToggle(
  plan: QueryPlan,
  view: DefaultQueryView,
  choice: ColumnChoice,
  shown: boolean,
): ColumnToggle {
  if (shown) {
    if (!choice.column) return { kind: "add", plan: withColumn(plan, choice.source) };
    const variable = choice.column.id;
    if (!hiddenVariables(view).has(variable)) return { kind: "none" };
    return {
      kind: "show",
      view: {
        ...view,
        columns: view.columns.map((column) =>
          column.variable === variable ? { ...column, hidden: false } : column,
        ),
      },
    };
  }
  if (!choice.column) return { kind: "none" };
  const variable = choice.column.id;
  const next = withoutColumn(plan, variable);
  if (next === plan) return { kind: "none" };
  return {
    kind: "remove",
    plan: next,
    view: view.columns.some((column) => column.variable === variable)
      ? { ...view, columns: view.columns.filter((column) => column.variable !== variable) }
      : null,
  };
}
