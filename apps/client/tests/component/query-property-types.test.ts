// A property the graph defines is offered and ordered as the type it is stored with.

import { expect, it } from "vitest";
import type { CatalogQueryResult, PlanField } from "../../src/generated/core-port";
import { defaultValueForField } from "../../src/entities/query-plan";
import { queryVocabulary } from "../../src/entities/query-vocabulary";
import { mountTypedGraph } from "./query-graph-properties";

it("types graph-defined properties by the values the index stores", async () => {
  const { session } = await mountTypedGraph();
  const vocabulary = queryVocabulary(
    (await session.query({ kind: "catalog" })) as CatalogQueryResult,
  );
  const field = (key: string) =>
    vocabulary.field("block", { kind: "property", key } satisfies PlanField);

  const estimate = field("user.estimate")!;
  expect(estimate.typing).toBe("stored");
  expect(estimate.operators).toContain("lt");
  expect(estimate.operators).not.toContain("contains");
  expect(estimate.order.kind).toBe("number");
  expect(defaultValueForField({ kind: "property", key: "user.estimate" }, estimate)).toEqual({
    type: "number",
    value: 0,
  });
  expect(field("user.done")!.operators).toContain("is_true");
  expect(field("user.link")!.value).toBe("page");
  expect(field("user.due")!.order.kind).toBe("date");
  // A key the graph does not store is not offered.
  expect(field("user.unknown")).toBeUndefined();
  expect(vocabulary.properties.find((item) => item.key === "user.estimate")?.types).toEqual([
    { type: "number", count: 1 },
  ]);
});
