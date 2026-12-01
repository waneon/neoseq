// The builder's vocabulary is the graph's, not the pages this session loaded.

import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";
import { findPage, outlineOwnerKey, queryDocument } from "../../src/core-port/snapshot";
import { decodePlan, QUERY_PLAN_VERSION } from "../../src/entities/query-plan";
import { chooseFromMenu } from "./harness";
import { activeDefinition, createdBlock, createQuery, mountPage } from "./query-support";

const ELSEWHERE = { kind: "page", id: "elsewhere" } as const;

// The builder once listed only properties it found on loaded outlines, so its
// fields and their comparisons changed with which pages a reader had opened.
it("offers a property stored only on a page this session has not loaded", async () => {
  const harness = await mountPage();
  await createQuery(harness);
  await harness.settle(async () => {
    const { session } = harness;
    await session.execute({ type: "ensure_page", page_id: ELSEWHERE.id, title: "Elsewhere" });
    const inserted = await session.execute({
      type: "insert_block",
      owner: ELSEWHERE,
      parent: null,
      index: 0,
      markdown: "Far away",
    });
    await session.execute({
      type: "set_property",
      owner: { kind: "block", owner: ELSEWHERE, id: createdBlock(inserted) },
      key: "user.points",
      value: { type: "number", value: 3 },
    });
  });
  expect(harness.session.getState().hydratedOutlines.has(outlineOwnerKey(ELSEWHERE))).toBe(false);

  const storedCondition = () => {
    const home = findPage(harness.session.getState().snapshot, "home");
    const document = home && queryDocument(home.blocks[0].properties);
    const plan = document && activeDefinition(document).plan;
    return plan && decodePlan(plan.payload, QUERY_PLAN_VERSION)?.where.children[0];
  };
  const user = userEvent.setup();
  await user.click(screen.getAllByRole("button", { name: "Add filter" })[0]);
  await user.click(await screen.findByRole("option", { name: /points/i }));
  await screen.findByTestId("qb-filter-editor");
  // A stored number compares as a number.
  await chooseFromMenu(user, screen.getByTestId("qb-operator"), "is less than");
  await waitFor(() =>
    expect(storedCondition()).toMatchObject({
      field: { kind: "property", key: "user.points" },
      op: "lt",
      value: { type: "number" },
    }),
  );
});
