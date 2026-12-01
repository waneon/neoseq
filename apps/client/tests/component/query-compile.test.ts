import { describe, expect, it } from "vitest";
import { defaultPlan, decodePlan, QUERY_PLAN_VERSION } from "../../src/entities/query-plan";

describe("query plan grain", () => {
  it("reads entity plans and leaves a stored summary unsupported", () => {
    const entity = defaultPlan("block");
    expect(decodePlan(JSON.stringify(entity), QUERY_PLAN_VERSION)).not.toBeNull();
    const summary = {
      ...entity,
      grain: "summary",
      columns: [{ id: "count", source: { kind: "subject" }, aggregate: "count" }],
    };
    expect(decodePlan(JSON.stringify(summary), QUERY_PLAN_VERSION)).toBeNull();
  });

  it("does not reinterpret a v1 query whose renderer used to choose its row grain", () => {
    const { grain: _, ...old } = defaultPlan("block");
    expect(decodePlan(JSON.stringify({ ...old, version: 1 }), 1)).toBeNull();
    expect(decodePlan(JSON.stringify(old), QUERY_PLAN_VERSION)).toBeNull();
  });
});
