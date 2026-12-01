// What switching a standing question's column writes.

import { describe, expect, it } from "vitest";
import { defaultPlan } from "../../src/entities/query-plan";
import {
  columnToggle,
  type DefaultQueryView,
} from "../../src/features/settings/default-query-columns";
import type { ColumnChoice } from "../../src/features/query/QueryColumnsControl";

const plan = defaultPlan("block");
const view = {
  id: "v1",
  kind: "table",
  columns: [
    { variable: "text", hidden: false, width: null },
    { variable: "page", hidden: true, width: null },
  ],
} as unknown as DefaultQueryView;
const choice = (id: string | null): ColumnChoice => ({
  key: id ?? "tags",
  source: id === "page" ? { kind: "page" } : { kind: "tags" },
  label: id ?? "Tags",
  column: id === null ? null : (plan.columns.find((column) => column.id === id) ?? null),
  shown: false,
});

describe("a standing question's columns", () => {
  it("shows a column the saved view hid by restoring it there", () => {
    const toggle = columnToggle(plan, view, choice("page"), true);
    expect(toggle.kind).toBe("show");
    if (toggle.kind === "show") {
      expect(toggle.view.columns.find((column) => column.variable === "page")?.hidden).toBe(false);
    }
  });

  it("adds a column the plan lacks, and removes one from the plan and the view together", () => {
    expect(columnToggle(plan, view, choice(null), true).kind).toBe("add");
    const removed = columnToggle(plan, view, choice("page"), false);
    expect(removed.kind).toBe("remove");
    if (removed.kind === "remove") {
      expect(removed.plan.columns.map((column) => column.id)).toEqual(["text"]);
      expect(removed.view?.columns.map((column) => column.variable)).toEqual(["text"]);
    }
    expect(columnToggle(plan, view, choice(null), false).kind).toBe("none");
  });
});
