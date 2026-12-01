// A query document's saved views: which one is shown, and the collection's edits.

import { useMemo, useState } from "react";
import type { QueryView, QueryViewKind, QueryViewOptions } from "../../core-port/snapshot";
import { newQueryDocument } from "../../entities/query-document";
import { encodePlan, QUERY_PLAN_VERSION } from "../../entities/query-plan";
import { canonicalEntityName, nextAvailableEntityName } from "../../entities/names";
import type { MessageFunction } from "../../i18n";
import { randomUUID } from "@/lib/crypto";
import type { QueryAuthority, QueryBinding } from "./authority";
import type { QueryDefinition } from "./definition";

const defaultOptions = (): QueryViewOptions => ({
  compact: false,
  wrap: false,
  sort: [],
  list_sort: [],
});

/**
 * The views a surface offers and the one it shows. A document not written yet
 * shows the one view every query document is born with; its id matches the
 * core's, so the seed and the stored document are the same view. A presented
 * surface does not choose the document-wide default view: its selection is
 * local even while it may shape the selected view itself.
 */
export function useActiveView(binding: QueryBinding, authority: QueryAuthority) {
  const { document, seedPlan } = binding;
  const [localViewId, setLocalViewId] = useState<string | null>(null);
  const seedViews = useMemo<QueryView[]>(
    () =>
      newQueryDocument(
        "",
        seedPlan ? { version: QUERY_PLAN_VERSION, payload: encodePlan(seedPlan) } : null,
      ).views,
    [seedPlan],
  );
  const views = document?.views ?? seedViews;
  const preferredViewId =
    (authority.canManageViews ? null : localViewId) ?? document?.default_view_id ?? views[0].id;
  const activeView = views.find((view) => view.id === preferredViewId) ?? views[0];
  return { views, activeView, selectLocally: setLocalViewId };
}

export interface ViewCollection {
  select(viewId: string): void;
  add(kind: QueryViewKind): void;
  duplicate(view: QueryView): void;
  rename(view: QueryView, name: string): void;
  remove(view: QueryView): void;
  /** The order the strip now reads in; only views whose place changed are written. */
  reorder(next: QueryView[]): void;
  /** The same move from the keyboard: one step, expressed as the whole order. */
  move(view: QueryView, delta: -1 | 1): void;
  /** Writes the shown view's own layout, in either surface role. */
  putCurrent(next: QueryView): Promise<boolean>;
}

export function useViewCollection({
  binding,
  views,
  activeView,
  selectLocally,
  authority,
  definition,
  settle,
  report,
  message,
}: {
  binding: QueryBinding;
  views: QueryView[];
  activeView: QueryView;
  selectLocally: (viewId: string) => void;
  authority: QueryAuthority;
  definition: QueryDefinition;
  settle: () => Promise<boolean>;
  report: (cause: unknown) => void;
  message: MessageFunction;
}): ViewCollection {
  const nextPosition = () =>
    views.reduce((highest, view) => Math.max(highest, view.position), -1) + 1;
  const copy = (source: QueryView["definition"]) => ({
    ...source,
    plan: source.plan ? { ...source.plan } : null,
  });

  const putCurrent = async (next: QueryView): Promise<boolean> => {
    try {
      const hidesColumn = next.columns.some(
        (column) =>
          column.hidden &&
          !activeView.columns.find((current) => current.variable === column.variable)?.hidden,
      );
      if (hidesColumn && !(await settle())) return false;
      if (binding.kind === "managed") await definition.materialize();
      await authority.writeCurrentView((target) => ({
        type: "put_query_view",
        owner: target,
        view: next,
      }));
      return true;
    } catch (cause) {
      report(cause);
      return false;
    }
  };

  const putManaged = async (next: QueryView): Promise<boolean> => {
    try {
      await definition.materialize();
      await authority.writeViewCollection((target) => ({
        type: "put_query_view",
        owner: target,
        view: next,
      }));
      return true;
    } catch (cause) {
      report(cause);
      return false;
    }
  };

  const reorder = (next: QueryView[]) => {
    void (async () => {
      await definition.materialize();
      await authority.writeViewCollectionBatch((target) =>
        next.flatMap((view, position) =>
          view.position === position
            ? []
            : [{ type: "put_query_view", owner: target, view: { ...view, position } }],
        ),
      );
    })().catch(report);
  };

  return {
    select: (viewId) => {
      if (viewId === activeView.id) return;
      void (async () => {
        if (!(await settle())) return;
        if (!authority.canManageViews) {
          selectLocally(viewId);
          return;
        }
        await definition.flush();
        await authority.writeViewCollection((target) => ({
          type: "set_query_default_view",
          owner: target,
          view_id: viewId,
        }));
      })().catch(report);
    },
    // A new view opens on itself: adding one and not landing on it says nothing.
    add: (kind) => {
      const id = `v-${randomUUID()}`;
      const name = nextAvailableEntityName(
        message(kind === "table" ? "query.viewTable" : "query.viewList"),
        views.map((view) => view.name),
      );
      const position = nextPosition();
      const source = definition.inHand;
      void (async () => {
        if (!(await settle())) return;
        await definition.flush();
        await authority.writeViewCollectionBatch((target) => [
          {
            type: "put_query_view",
            owner: target,
            view: {
              id,
              name,
              definition: copy(source),
              kind,
              position,
              columns: [],
              options: defaultOptions(),
            },
          },
          { type: "set_query_default_view", owner: target, view_id: id },
        ]);
      })().catch(report);
    },
    duplicate: (view) => {
      const id = `v-${randomUUID()}`;
      const name = nextAvailableEntityName(
        view.name,
        views.map((item) => item.name),
      );
      const position = nextPosition();
      const source = view.id === activeView.id ? definition.inHand : view.definition;
      void (async () => {
        if (!(await settle())) return;
        if (view.id === activeView.id) await definition.flush();
        else await definition.materialize();
        await authority.writeViewCollectionBatch((target) => [
          {
            type: "put_query_view",
            owner: target,
            view: { ...view, id, name, position, definition: copy(source) },
          },
          { type: "set_query_default_view", owner: target, view_id: id },
        ]);
      })().catch(report);
    },
    rename: (view, name) => {
      const next = name.trim();
      if (!next || next === view.name) return;
      const taken = views.some(
        (item) =>
          item.id !== view.id && canonicalEntityName(item.name) === canonicalEntityName(next),
      );
      const unique = taken
        ? nextAvailableEntityName(
            next,
            views.map((item) => item.name),
          )
        : next;
      void putManaged({ ...view, name: unique });
    },
    remove: (view) => {
      if (views.length <= 1) return;
      void (async () => {
        if (view.id === activeView.id && !(await settle())) return;
        await definition.materialize();
        await authority.writeViewCollection((target) => ({
          type: "remove_query_view",
          owner: target,
          view_id: view.id,
        }));
      })().catch(report);
    },
    reorder,
    move: (view, delta) => {
      const index = views.findIndex((item) => item.id === view.id);
      const target = index + delta;
      if (index < 0 || target < 0 || target >= views.length) return;
      const next = [...views];
      [next[index], next[target]] = [next[target], next[index]];
      reorder(next);
    },
    putCurrent,
  };
}
