// Where a journal's standing questions are written.
//
// The journal reads them and this writes them, which is the whole shape of the
// feature: a standing question is set up once and then read every day, so its
// editor belongs with this graph's other settings and not parked under the
// writing it sits below (designs/query.md § One Document, Different Contexts).
//
// **A row states the question, not the machinery.** Its caption is the same
// phrase the journal will print above the answer, and beside it the same count
// the journal will print beside it — so the row is a preview at the size it will
// render, which is what every other choice in this dialog owes the reader. A
// broken query says so here, where it can be fixed, and not only there.
//
// **One entrance, the same one the outline has.** `/` builds a query; so does
// this. Nothing here is a second authoring grammar: the builder is the product's
// own, and what it compiles is stored beside the plan exactly as the graph stores
// its own queries. A standing question read as a table says which columns it
// returns here too, because those columns are part of the question; the saved
// view can then be shaped wherever its answer is read.
//
// **The list is read; one question is edited.** Rows are one line each — the
// name, the question beneath it when named, and the count — and opening one
// lays its name, conditions and layout out below it. Here the conditions are the
// point of opening it, so they are always shown; folding them is the journal's.
//
// This module is the list; `DefaultQueryRow` is one question, its drafts are
// `use-default-query-drafts`, and what a column switch writes is
// `default-query-columns`.

import { useState } from "react";
import { PlusIcon } from "lucide-react";
import { MAX_DEFAULT_QUERIES, newDefaultQueryDocument } from "../../entities/default-queries";
import {
  defaultPlan,
  encodePlan,
  QUERY_PLAN_VERSION,
  type QueryPlan,
} from "../../entities/query-plan";
import { useNotify } from "../notify/context";
import { useSession, useSessionSelector } from "../shell/session-context";
import { useI18n } from "../../i18n";
import { randomUUID } from "@/lib/crypto";
import { DefaultQueryRow } from "./DefaultQueryRow";

export function DefaultQueriesSection() {
  const { message } = useI18n();
  const session = useSession();
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.snapshot === right.snapshot && left.readonlyReason === right.readonlyReason,
  );
  const notify = useNotify();
  const queries = state.snapshot.settings.default_queries;
  // One editor at a time. A builder is five rows tall, and eight of them open at
  // once turns a pane that scrolls into a pane that only scrolls.
  const [openId, setOpenId] = useState<string | null>(null);
  const full = queries.length >= MAX_DEFAULT_QUERIES;

  /** A new query opens on itself: adding one and not landing on it says nothing. */
  const create = (plan: QueryPlan) => {
    const id = `dq-${randomUUID()}`;
    void session
      .execute({
        type: "create_default_query",
        default_query_id: id,
        title: "",
        document: newDefaultQueryDocument(
          "",
          { version: QUERY_PLAN_VERSION, payload: encodePlan(plan) },
          "list",
        ),
      })
      .then(() => setOpenId(id))
      .catch((cause: unknown) => {
        notify.failure(message("failure.saveQuery"), cause);
      });
  };

  return (
    <section className="settings-section">
      <div className="default-queries" data-testid="settings-default-queries">
        {queries.length === 0 && (
          <p className="default-queries-empty">{message("settings.emptyQueries")}</p>
        )}
        {queries.map((query, index) => (
          <DefaultQueryRow
            key={query.id}
            query={query}
            open={openId === query.id}
            first={index === 0}
            last={index === queries.length - 1}
            index={index}
            onOpen={(open) => setOpenId(open ? query.id : null)}
          />
        ))}
        {/* The list's own last row, so adding is where the next one will be. */}
        <button
          type="button"
          className="default-query-add"
          disabled={full || state.readonlyReason !== null}
          data-testid="add-default-query"
          onClick={() => create(defaultPlan("block"))}
        >
          <PlusIcon aria-hidden />
          {message("settings.addDefaultQuery")}
        </button>
      </div>
      {/* A disabled button has to say what would re-enable it. */}
      {full && (
        <p className="field-error" role="status">
          {message("settings.defaultQueryLimit", { count: MAX_DEFAULT_QUERIES })}
        </p>
      )}
    </section>
  );
}
