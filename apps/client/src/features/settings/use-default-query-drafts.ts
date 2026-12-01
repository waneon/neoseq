// A standing question's name and conditions while the reader edits them.
//
// Typing edits drafts; the graph hears of them after a pause through the shared
// deferred-command path, so a keystroke never waits on a round trip that would
// overwrite the next one. A draft ends once the graph holds what it says.

import { useEffect, useMemo, useState } from "react";
import type { Command } from "../../core-port/commands";
import type { DefaultQuery } from "../../entities/default-queries";
import {
  decodePlan,
  encodePlan,
  QUERY_PLAN_VERSION,
  type QueryPlan,
} from "../../entities/query-plan";
import { useDeferredCommand } from "../shell/deferred-command";
import type { DefaultQueryView } from "./default-query-columns";

export interface DefaultQueryDrafts {
  /** The conditions shown: the draft, or the stored plan. `null` when it cannot be read. */
  plan: QueryPlan | null;
  /** The stored plan is one this build cannot read. */
  unsupportedPlan: boolean;
  title: string;
  setPlan(plan: QueryPlan): void;
  setTitle(title: string): void;
  /** Ends the conditions draft for a plan that is written at once. */
  dropPlan(): void;
}

export function useDefaultQueryDrafts(
  query: DefaultQuery,
  view: DefaultQueryView,
  onFailure: (cause: unknown) => void,
): DefaultQueryDrafts {
  // The payload, not the record: every write rebuilds the stored object, so a
  // memo keyed on its identity would recompile the plan on each keystroke of the
  // name beside it.
  const storedPlan = view.definition.plan;
  const savedPlan = useMemo(
    () => (storedPlan ? decodePlan(storedPlan.payload, storedPlan.version) : null),
    [storedPlan],
  );
  const [planDraft, setPlanDraft] = useState<QueryPlan | null>(null);
  const [titleDraft, setTitleDraft] = useState<string | null>(null);
  const plan = planDraft ?? savedPlan;
  const planDraftPayload = planDraft && encodePlan(planDraft);

  useEffect(() => {
    if (planDraftPayload !== null && planDraftPayload === storedPlan?.payload) setPlanDraft(null);
  }, [planDraftPayload, storedPlan?.payload]);
  useEffect(() => {
    if (titleDraft === query.title) setTitleDraft(null);
  }, [titleDraft, query.title]);

  const owner = { kind: "graph_default", default_query_id: query.id } as const;
  const planCommand: Command | null =
    planDraftPayload !== null && planDraftPayload !== storedPlan?.payload
      ? {
          type: "set_query_plan",
          owner,
          view_id: view.id,
          plan: { version: QUERY_PLAN_VERSION, payload: planDraftPayload },
        }
      : null;
  const titleCommand: Command | null =
    titleDraft !== null && titleDraft !== query.title
      ? { type: "rename_default_query", default_query_id: query.id, title: titleDraft }
      : null;
  useDeferredCommand(planCommand, `plan:${query.id}:${view.id}`, onFailure);
  useDeferredCommand(titleCommand, `title:${query.id}`, onFailure);

  return {
    plan,
    unsupportedPlan: storedPlan != null && plan === null,
    title: titleDraft ?? query.title,
    setPlan: setPlanDraft,
    setTitle: setTitleDraft,
    dropPlan: () => setPlanDraft(null),
  };
}
