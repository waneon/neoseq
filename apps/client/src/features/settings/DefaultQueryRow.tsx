import { useId, useMemo } from "react";
import {
  ChevronDownIcon,
  ChevronRightIcon,
  ChevronUpIcon,
  MoreHorizontalIcon,
  Trash2Icon,
} from "lucide-react";
import { Input } from "@/ui/shadcn/input";
import { Button } from "@/ui/shadcn/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import type { Command } from "../../core-port/commands";
import type { QueryViewKind } from "../../core-port/snapshot";
import type { AuthoredQueryRequest } from "../../generated/core-port";
import { QUERY_LANGUAGE } from "../../generated/core-port";
import {
  defaultQueryKey,
  MAX_DEFAULT_QUERY_TITLE,
  type DefaultQuery,
} from "../../entities/default-queries";
import { columnSourceKey, offeredColumnSources } from "../../entities/query-vocabulary";
import { encodePlan, QUERY_PLAN_VERSION, type QueryPlan } from "../../entities/query-plan";
import { useToday } from "../time/use-local-clock";
import { useQueryAnswer } from "../query/execution";
import { answerLabel } from "../query/labels";
import { QueryBuilder } from "../query/QueryBuilder";
import {
  columnChoices,
  QueryColumnsControl,
  type ColumnChoice,
} from "../query/QueryColumnsControl";
import { planSummary, summaryLabel } from "../query/summary";
import { useQueryVocabulary } from "../query/vocabulary";
import { useNotify } from "../notify/context";
import { useSession, useSessionSelector } from "../shell/session-context";
import { useI18n } from "../../i18n";
import { activeView, columnToggle, hiddenVariables } from "./default-query-columns";
import { useDefaultQueryDrafts } from "./use-default-query-drafts";

/** The two layouts a journal may read an answer through. */
const LAYOUTS: QueryViewKind[] = ["list", "table"];

/**
 * One standing question: a one-line row that previews the journal's caption and
 * count, and, opened, its name, conditions, and layout.
 */
export function DefaultQueryRow({
  query,
  open,
  first,
  last,
  index,
  onOpen,
}: {
  query: DefaultQuery;
  open: boolean;
  first: boolean;
  last: boolean;
  index: number;
  onOpen: (open: boolean) => void;
}) {
  const session = useSession();
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.snapshot === right.snapshot && left.readonlyReason === right.readonlyReason,
  );
  const notify = useNotify();
  const { message, formatJournalDate } = useI18n();
  const bodyId = useId();
  const view = activeView(query);
  const saveFailed = (cause: unknown): void => {
    notify.failure(message("failure.saveQuery"), cause);
  };
  const drafts = useDefaultQueryDrafts(query, view, saveFailed);
  const { plan, title, unsupportedPlan } = drafts;
  const today = useToday();
  // The same request the journal will make, so the two share one execution: the
  // count here is the count there rather than a second opinion about it.
  const request = useMemo<AuthoredQueryRequest | null>(
    () =>
      plan
        ? { kind: "built", plan, today }
        : unsupportedPlan
          ? null
          : { kind: "raw_sparql", language: QUERY_LANGUAGE, source: view.definition.source },
    [view.definition.source, plan, today, unsupportedPlan],
  );
  const answer = useQueryAnswer(
    JSON.stringify([defaultQueryKey(query), view.id]),
    request,
    unsupportedPlan ? message("query.unsupportedPlan") : null,
  );
  const count = answerLabel(answer, null, message);
  const vocabulary = useQueryVocabulary();

  const summary = plan
    ? planSummary(plan, {
        snapshot: state.snapshot,
        message,
        formatDate: formatJournalDate,
        vocabulary,
      })
    : unsupportedPlan
      ? { lead: message("query.unsupportedPlan"), detail: null }
      : { lead: "SPARQL", detail: null };
  const name = title || summaryLabel(summary);

  const owner = { kind: "graph_default", default_query_id: query.id } as const;
  const executeCommand = (command: Command): Promise<void> =>
    session
      .execute(command)
      .then(() => undefined)
      .catch(saveFailed);
  const save = (command: Command): void => {
    void executeCommand(command);
  };
  /** The plan is authority; its marked SPARQL is regenerated beside it. */
  const commitPlan = (next: QueryPlan): Promise<void> => {
    drafts.dropPlan();
    return executeCommand({
      type: "set_query_plan",
      owner,
      view_id: view.id,
      plan: { version: QUERY_PLAN_VERSION, payload: encodePlan(next) },
    });
  };

  const hidden = hiddenVariables(view);
  const choices = plan
    ? columnChoices(
        offeredColumnSources(vocabulary, plan.subject),
        plan.columns,
        new Set(
          plan.columns
            .filter((column) => hidden.has(column.id))
            .map((column) => columnSourceKey(column.source)),
        ),
        plan.subject,
        message,
      )
    : [];

  const toggleColumn = (choice: ColumnChoice, shown: boolean) => {
    if (!plan) return;
    const toggle = columnToggle(plan, view, choice, shown);
    if (toggle.kind === "add") void commitPlan(toggle.plan);
    else if (toggle.kind === "show") save({ type: "put_query_view", owner, view: toggle.view });
    else if (toggle.kind === "remove") {
      void (async () => {
        await commitPlan(toggle.plan);
        if (toggle.view) await executeCommand({ type: "put_query_view", owner, view: toggle.view });
      })();
    }
  };

  const question = summaryLabel(summary);
  const readonly = state.readonlyReason !== null;
  return (
    <div className="default-query" data-open={open || undefined}>
      <div className="default-query-head">
        <button
          type="button"
          className="default-query-summary"
          aria-expanded={open}
          aria-controls={open ? bodyId : undefined}
          data-testid="default-query-disclose"
          onClick={() => onOpen(!open)}
        >
          <ChevronRightIcon className="default-query-chevron" aria-hidden />
          <span className="default-query-text">
            <span className="default-query-name">{name}</span>
            {/* Named, the question still says what it asks. */}
            {title && <span className="default-query-question">{question}</span>}
          </span>
          {count && (
            <span
              className="query-count"
              data-state={answer.error ? "error" : undefined}
              aria-busy={answer.loading || undefined}
              data-testid="default-query-count"
            >
              {count}
            </span>
          )}
        </button>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              size="icon"
              variant="ghost"
              className="default-query-actions"
              aria-label={message("settings.defaultQueryActions", { name })}
              disabled={readonly}
              data-testid="default-query-actions"
            >
              <MoreHorizontalIcon aria-hidden />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            {/* Order is the order they are read in, and a list this short is
                ordered by saying so — the drag a longer list would earn buys
                nothing a phone or a keyboard can use. */}
            <DropdownMenuItem
              disabled={first || readonly}
              data-testid="default-query-up"
              onSelect={() =>
                save({
                  type: "move_default_query",
                  default_query_id: query.id,
                  index: index - 1,
                })
              }
            >
              <ChevronUpIcon aria-hidden />
              {message("common.moveUp")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={last || readonly}
              data-testid="default-query-down"
              onSelect={() =>
                save({
                  type: "move_default_query",
                  default_query_id: query.id,
                  index: index + 1,
                })
              }
            >
              <ChevronDownIcon aria-hidden />
              {message("common.moveDown")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              variant="destructive"
              disabled={readonly}
              data-testid="default-query-remove"
              onSelect={() =>
                save({
                  type: "delete_default_query",
                  default_query_id: query.id,
                })
              }
            >
              <Trash2Icon aria-hidden />
              {message("settings.removeDefaultQuery")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      {open && (
        <div className="default-query-editor" id={bodyId}>
          {/* The name is the one thing here written in the reader's own words.
              Empty, it shows the question itself — which is also what the
              journal captions the answer with. */}
          <div className="default-query-field">
            <label className="settings-field-label" htmlFor={`${bodyId}-name`}>
              {message("settings.defaultQueryName")}
            </label>
            <Input
              id={`${bodyId}-name`}
              value={title}
              placeholder={question}
              maxLength={MAX_DEFAULT_QUERY_TITLE}
              data-testid="default-query-title"
              disabled={readonly}
              onChange={(event) => drafts.setTitle(event.target.value)}
            />
          </div>
          {/* The builder names its own parts; a label above it would repeat them. */}
          <div className="default-query-field">
            {plan ? (
              <QueryBuilder
                id={`${bodyId}-conditions`}
                plan={plan}
                snapshot={state.snapshot}
                readonly={readonly}
                onChange={drafts.setPlan}
              />
            ) : (
              // A question written by a build that had a SPARQL editor. It still
              // runs and still says what it asks; what it no longer has is an
              // editor, so the reader's choices here are to read it or delete it.
              <pre className="query-compiled" data-testid="default-query-compiled">
                <code>{view.definition.source}</code>
              </pre>
            )}
            {answer.error && (
              <p className="query-diagnostic" role="alert">
                {answer.error}
              </p>
            )}
          </div>
          {/* Settings authors the projection and may choose its initial layout;
              the journal may shape the current saved view without changing the
              question. Columns remain part of a table's question and disappear
              when the answer is read as a list. */}
          <div className="default-query-field">
            <span className="settings-field-label" id={`${bodyId}-layout`}>
              {message("settings.defaultQueryLayout")}
            </span>
            <div className="default-query-layout">
              <div className="segmented" role="group" aria-labelledby={`${bodyId}-layout`}>
                {LAYOUTS.map((layout) => (
                  <button
                    key={layout}
                    type="button"
                    aria-pressed={view.kind === layout}
                    disabled={readonly}
                    data-testid={`default-query-layout-${layout}`}
                    onClick={() =>
                      save({
                        type: "put_query_view",
                        owner,
                        view: { ...view, kind: layout },
                      })
                    }
                  >
                    {message(layout === "list" ? "query.viewList" : "query.viewTable")}
                  </button>
                ))}
              </div>
              {view.kind === "table" && plan && (
                <QueryColumnsControl
                  choices={choices}
                  disabled={readonly}
                  onToggle={toggleColumn}
                />
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
