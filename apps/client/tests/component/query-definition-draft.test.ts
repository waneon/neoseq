// A plan draft follows the saved plan until the reader writes ahead of it.

import { describe, expect, it } from "vitest";
import { definitionReducer, initialDraft, planInHand } from "../../src/features/query/definition";
import { defaultPlan, type QueryPlan } from "../../src/entities/query-plan";

const saved = defaultPlan("block");
const edited: QueryPlan = { ...saved, limit: 5 };
const remote: QueryPlan = { ...saved, limit: 7 };

describe("the query definition draft", () => {
  it("keeps newer unsaved input over an incoming plan in the same view", () => {
    let draft = initialDraft("all", saved);
    draft = definitionReducer(draft, {
      type: "edit",
      viewId: "all",
      plan: edited,
      incoming: saved,
    });
    draft = definitionReducer(draft, { type: "adopt", viewId: "all", incoming: remote });
    expect(draft.plan).toBe(edited);
    // The saved payload caught up: the draft is clean and follows remote edits.
    draft = definitionReducer(draft, { type: "adopt", viewId: "all", incoming: edited });
    draft = definitionReducer(draft, { type: "adopt", viewId: "all", incoming: remote });
    expect(draft.plan).toBe(remote);
  });

  it("adopts another view's own definition and never shows the previous one", () => {
    let draft = initialDraft("all", saved);
    draft = definitionReducer(draft, {
      type: "edit",
      viewId: "all",
      plan: edited,
      incoming: saved,
    });
    expect(planInHand(draft, "second", remote, false)).toBe(remote);
    draft = definitionReducer(draft, { type: "adopt", viewId: "second", incoming: remote });
    expect(planInHand(draft, "second", remote, false)).toBe(remote);
    expect(planInHand(draft, "second", remote, true)).toBeNull();
  });
});
