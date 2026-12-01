// The query definition a surface is authoring: a draft over the saved plan.
//
// The saved document is the truth after a remote edit or a reload; the local
// plan is the truth while the reader is shaping it. The draft keeps the saved
// payload it was based on, so an older save acknowledgment cannot replace newer
// input, and once the saved payload catches up, later remote edits are adopted
// again. Switching views adopts that view's own definition.

import { useEffect, useMemo, useReducer, useRef } from "react";
import type { QueryView } from "../../core-port/snapshot";
import {
  decodePlan,
  encodePlan,
  QUERY_PLAN_VERSION,
  type QueryPlan,
} from "../../entities/query-plan";
import { useLatest } from "../../lib/react";
import { useDeferredCommand } from "../shell/deferred-command";
import type { QueryAuthority, QueryBinding } from "./authority";

const PLAN_SAVE_DEBOUNCE_MS = 600;

export interface DefinitionDraft {
  viewId: string;
  plan: QueryPlan | null;
  /** The saved payload this draft started from. */
  basePayload: string | null;
}

export type DefinitionAction =
  /** The view, or the plan saved for it, changed underneath the draft. */
  | { type: "adopt"; viewId: string; incoming: QueryPlan | null }
  /** The reader shaped the plan. */
  | { type: "edit"; viewId: string; plan: QueryPlan; incoming: QueryPlan | null };

export function initialDraft(viewId: string, incoming: QueryPlan | null): DefinitionDraft {
  return { viewId, plan: incoming, basePayload: incoming ? encodePlan(incoming) : null };
}

export function definitionReducer(
  current: DefinitionDraft,
  action: DefinitionAction,
): DefinitionDraft {
  const incomingPayload = action.incoming ? encodePlan(action.incoming) : null;
  if (action.type === "edit") {
    return {
      viewId: action.viewId,
      plan: action.plan,
      basePayload: current.viewId === action.viewId ? current.basePayload : incomingPayload,
    };
  }
  // Unsaved input in the same view survives an incoming plan; a clean draft
  // follows it.
  const dirty =
    current.viewId === action.viewId &&
    current.plan !== null &&
    encodePlan(current.plan) !== current.basePayload;
  return {
    viewId: action.viewId,
    plan: dirty && action.incoming ? current.plan : action.incoming,
    basePayload: incomingPayload,
  };
}

/**
 * The plan a view runs and shows. A tab change is a synchronous identity
 * change: until the draft adopts the new view, the incoming definition is used
 * directly, so one view never executes or saves another view's plan.
 */
export function planInHand(
  draft: DefinitionDraft,
  viewId: string,
  incoming: QueryPlan | null,
  unsupported: boolean,
): QueryPlan | null {
  if (unsupported) return null;
  return draft.viewId === viewId ? draft.plan : incoming;
}

export interface QueryDefinition {
  plan: QueryPlan | null;
  /** What the view saves when no draft differs from it. */
  incomingPlan: QueryPlan | null;
  /** A stored plan this build cannot read: it stays visible and runs nowhere. */
  unsupportedPlan: boolean;
  /** The definition a new or duplicated view copies: the plan in hand, if any. */
  inHand: QueryView["definition"];
  /** Every plan edit, from the builder and the column switches alike. */
  change(next: QueryPlan): Promise<boolean>;
  /** A save boundary such as a view switch: a pending debounce must not lose a draft. */
  flush(): Promise<void>;
  /** Writes a managed seed so view commands always find a document. */
  materialize(): Promise<void>;
}

export function useQueryDefinition({
  binding,
  activeView,
  authority,
  settle,
  onSaveFailure,
}: {
  binding: QueryBinding;
  activeView: QueryView;
  authority: QueryAuthority;
  /** Settles a result edit before the answer's columns change under it. */
  settle: () => Promise<boolean>;
  onSaveFailure: (cause: unknown) => void;
}): QueryDefinition {
  const { document, seedPlan } = binding;
  const storedPlan = useMemo(
    () =>
      activeView.definition.plan
        ? decodePlan(activeView.definition.plan.payload, activeView.definition.plan.version)
        : null,
    [activeView.definition.plan],
  );
  const unsupportedPlan = activeView.definition.plan != null && storedPlan === null;
  const storedPayload = storedPlan ? encodePlan(storedPlan) : null;
  const incomingPlan = storedPlan ?? (document ? null : (seedPlan ?? null));
  const incomingPlanRef = useLatest(incomingPlan);
  const [draft, dispatch] = useReducer(definitionReducer, undefined, () =>
    initialDraft(activeView.id, incomingPlan),
  );
  useEffect(
    () => dispatch({ type: "adopt", viewId: activeView.id, incoming: incomingPlanRef.current }),
    [activeView.id, incomingPlanRef, storedPayload],
  );
  const plan = planInHand(draft, activeView.id, incomingPlan, unsupportedPlan);

  // Nobody has shaped this query yet, so nothing is written for it yet. The flag
  // is what keeps merely *visiting* a seeded surface out of the graph's history.
  const shaped = useRef(document !== undefined);
  if (document !== undefined) shaped.current = true;

  // One command per pause in the editing, never one per keystroke, and never
  // one at all for a seed nobody has touched.
  const unsavedPayload =
    plan && authority.canEditDefinition && shaped.current ? encodePlan(plan) : storedPayload;
  useDeferredCommand(
    unsavedPayload === storedPayload || unsavedPayload === null
      ? null
      : {
          type: "set_query_plan",
          owner: binding.owner,
          view_id: activeView.id,
          plan: { version: QUERY_PLAN_VERSION, payload: unsavedPayload },
        },
    activeView.id,
    onSaveFailure,
    PLAN_SAVE_DEBOUNCE_MS,
  );

  const flush = async () => {
    if (!authority.canEditDefinition || !plan) return;
    const payload = encodePlan(plan);
    if (document && payload === storedPayload) return;
    shaped.current = true;
    await authority.writeDefinition((target) => ({
      type: "set_query_plan",
      owner: target,
      view_id: activeView.id,
      plan: { version: QUERY_PLAN_VERSION, payload },
    }));
  };

  return {
    plan,
    incomingPlan,
    unsupportedPlan,
    inHand: plan
      ? {
          source: "",
          language: activeView.definition.language,
          plan: { version: QUERY_PLAN_VERSION, payload: encodePlan(plan) },
        }
      : activeView.definition,
    change: async (next) => {
      if (!authority.canEditDefinition) return false;
      // A new subject or column set changes what the answer's cells mean.
      if (
        plan &&
        JSON.stringify([plan.subject, plan.columns]) !==
          JSON.stringify([next.subject, next.columns]) &&
        !(await settle())
      ) {
        return false;
      }
      shaped.current = true;
      dispatch({ type: "edit", viewId: activeView.id, plan: next, incoming: incomingPlan });
      return true;
    },
    flush,
    materialize: async () => {
      if (document) return;
      await flush();
    },
  };
}
