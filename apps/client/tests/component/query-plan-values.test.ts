import { describe, expect, it } from "vitest";
import type { FieldSemantics } from "../../src/generated/core-port";
import {
  defaultValueForField,
  valueForOperator,
  type PlanField,
} from "../../src/entities/query-plan";

const status: PlanField = { kind: "property", key: "builtin.task-status" };
const tag: PlanField = { kind: "tag" };

/** The parts of the core's semantics an operand reads. */
function semantics(value: FieldSemantics["value"], choices: string[] = []): FieldSemantics {
  return {
    value,
    typing: "declared",
    cardinality: "single",
    operators: [],
    order: { kind: "text", values: [], missing: "last" },
    choices,
  };
}
const STATUS = semantics("choice", ["backlog", "todo", "doing", "done", "cancelled"]);
const TAG = semantics("tag");

describe("a condition's value across operators", () => {
  it("carries a chosen value into a list and back", () => {
    const doing = { type: "text", value: "doing" } as const;
    expect(valueForOperator("any_of", status, doing, STATUS)).toEqual({
      type: "list",
      values: ["doing"],
    });
    expect(
      valueForOperator("equals", status, { type: "list", values: ["doing", "todo"] }, STATUS),
    ).toEqual(doing);
    expect(valueForOperator("any_of", tag, { type: "tag", value: "" }, TAG)).toEqual({
      type: "list",
      values: [],
    });
    expect(valueForOperator("equals", tag, { type: "list", values: ["t1"] }, TAG)).toEqual({
      type: "tag",
      value: "t1",
    });
  });

  it("gives operators without a value none, and fills an emptied list's field default", () => {
    expect(
      valueForOperator("is_set", status, { type: "text", value: "doing" }, STATUS),
    ).toBeUndefined();
    expect(valueForOperator("equals", tag, { type: "list", values: [] }, TAG)).toEqual({
      type: "tag",
      value: "",
    });
  });

  it("starts a status condition on open work, not on the backlog before it", () => {
    expect(defaultValueForField(status, STATUS)).toEqual({ type: "text", value: "todo" });
  });
});
