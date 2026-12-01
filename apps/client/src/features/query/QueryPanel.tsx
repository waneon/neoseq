// One query surface: the question, its saved views, and the answer they show.
//
// The panel composes; it owns no state machine. The definition draft lives in
// `definition.ts`, write authority in `authority.ts`, the view collection in
// `views.ts`, layout and orders in `layout.ts`, the answer's frame and rows in
// `answer.ts`, and result editing in `edit.tsx`.

import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import type { AuthoredQueryRequest, QueryEntityRef } from "../../generated/core-port";
import { QUERY_LANGUAGE } from "../../entities/query-compile";
import {
  countConditions,
  withColumn,
  withoutColumn,
  type PlanField,
  type QueryPlan,
} from "../../entities/query-plan";
import {
  columnSourceKey,
  fieldFromId,
  offeredColumnSources,
  offeredFields,
  queryFieldId,
} from "../../entities/query-vocabulary";
import { isSettledStatus, isTaskDateKey } from "../../entities/tasks";
import { usePhone } from "@/ui/input-modality";
import { useI18n } from "../../i18n";
import { useStableCallback } from "../../lib/react";
import { useHistoryActions } from "../history/context";
import { useNotify } from "../notify/context";
import { useDueTiers } from "../settings/preferences";
import { useSession } from "../shell/session-context";
import { taskMomentDue } from "../tasks/moment-presentation";
import { useLocalClock, useToday } from "../time/use-local-clock";
import {
  resultBlockOwners,
  resultColumns,
  useAnswerSessionState,
  useHeldFrame,
  useOrderedRows,
  useResultHydration,
  useResultRows,
} from "./answer";
import { queryAuthority, type QueryBinding } from "./authority";
import type { CellContext } from "./cells";
import { useQueryDefinition } from "./definition";
import { QueryEditPortals, useQueryResultEditor } from "./edit";
import { useQueryAnswer } from "./execution";
import { answerLabel, fieldLabel } from "./labels";
import { useViewLayout, useViewSorts } from "./layout";
import { queryResultsAreOpen, rememberQueryResultsOpen, useQueryConditions } from "./presentation";
import { QueryBuilder } from "./QueryBuilder";
import { columnChoices, type ColumnChoice } from "./QueryColumnsControl";
import { QueryHeader } from "./QueryHeader";
import { QueryOutput } from "./QueryOutput";
import type { SortControlEntry } from "./QuerySortControl";
import { QueryViewTabs } from "./QueryViewTabs";
import { planSummary, type QuerySummary } from "./summary";
import { useActiveView, useViewCollection } from "./views";
import { useQueryVocabulary } from "./vocabulary";

export type { QueryBinding } from "./authority";

export interface QueryPanelProps {
  /** The document's identity and this surface's authority over it. */
  binding: QueryBinding;
  /** Stable identity for the cached answer: one per surface, not per render. */
  executionKey: string;
  variant: "inline" | "page";
  /** The section's accessible name. */
  label: string;
  /**
   * The name the reader gave this query, when they gave it one. It is the
   * panel's title, because a standing question is known by what its owner
   * called it and not by what it asks.
   */
  title?: string;
  /** Rows this surface's host adds to the actions menu, above its own verbs. */
  actions?: ReactNode;
  /** The block's own `Remove query`. A tag's query is part of the tag. */
  onRemove?: () => void;
}

/** A different execution key remounts the surface, so all its local state changes identity together. */
export function QueryPanel(props: QueryPanelProps) {
  return <QueryPanelSurface key={props.executionKey} {...props} />;
}

function QueryPanelSurface({
  binding,
  executionKey,
  variant,
  label,
  title,
  actions,
  onRemove,
}: QueryPanelProps) {
  const session = useSession();
  const { state, follow } = useAnswerSessionState();
  const notify = useNotify();
  const history = useHistoryActions();
  const { message, formatJournalDate, formatCompactDate, formatTimeOfDay, compare } = useI18n();
  const phone = usePhone();
  const dueTiers = useDueTiers();
  const today = useToday();
  const vocabulary = useQueryVocabulary();
  const readonly = state.readonlyReason !== null;
  const authority = queryAuthority(session, binding, readonly);
  const report = useStableCallback((cause: unknown) =>
    notify.failure(message("failure.saveQuery"), cause),
  );

  const { views, activeView, selectLocally } = useActiveView(binding, authority);
  const viewExecutionKey = JSON.stringify([executionKey, activeView.id]);
  const viewKey = JSON.stringify([session.graphId, viewExecutionKey]);

  const resultEditor = useQueryResultEditor({
    session,
    state,
    // Edit authority comes from the displayed row and its descriptor. A newer
    // answer must not cancel an editor that still owns an unsaved target.
    enabled: !readonly,
    message,
  });
  const settle = async (): Promise<boolean> => {
    if (resultEditor.active?.phase === "markdown") return resultEditor.commit(true);
    if (resultEditor.active) resultEditor.cancel();
    return true;
  };

  const definition = useQueryDefinition({
    binding,
    activeView,
    authority,
    settle,
    onSaveFailure: report,
  });
  const { plan, unsupportedPlan } = definition;
  const collection = useViewCollection({
    binding,
    views,
    activeView,
    selectLocally,
    authority,
    definition,
    settle,
    report,
    message,
  });
  const sorts = useViewSorts(activeView, viewKey, authority, collection.putCurrent);

  const [editing, setEditing] = useQueryConditions(
    activeView,
    binding.kind === "managed" && unwritten(definition.incomingPlan),
  );
  const [savingConditions, setSavingConditions] = useState(false);
  const [showSource, setShowSource] = useState(false);
  useEffect(() => setShowSource(false), [viewKey]);
  const outputId = useId();
  const builderId = useId();
  const focusBuilderOnOpen = useRef(false);
  useEffect(() => {
    if (!editing || !focusBuilderOnOpen.current) return;
    focusBuilderOnOpen.current = false;
    window.document
      .getElementById(builderId)
      ?.querySelector<HTMLElement>("button:not(:disabled), input:not(:disabled)")
      ?.focus();
  }, [builderId, editing]);
  const [resultsOpen, setResultsOpen] = useState(() =>
    queryResultsAreOpen(session.graphId, viewExecutionKey),
  );
  useEffect(() => {
    setResultsOpen(queryResultsAreOpen(session.graphId, viewExecutionKey));
  }, [session.graphId, viewExecutionKey]);

  // A built query runs from the plan in hand, so a result follows an edit
  // without waiting for the write that persists it. A block list orders by
  // fields the core projects beside the columns; the table asks the same
  // question, so switching layout never changes the request.
  const orderFieldsKey = JSON.stringify(
    plan?.subject === "block"
      ? sorts.list.flatMap((sort) => {
          const field = fieldFromId(sort.field);
          return field ? [field] : [];
        })
      : [],
  );
  const orderFields = useMemo<PlanField[]>(() => JSON.parse(orderFieldsKey), [orderFieldsKey]);
  const source = activeView.definition.source;
  const request = useMemo<AuthoredQueryRequest | null>(
    () =>
      plan
        ? {
            kind: "built",
            plan,
            today,
            ...(orderFields.length > 0 ? { order_fields: orderFields } : {}),
          }
        : unsupportedPlan
          ? null
          : { kind: "raw_sparql", language: QUERY_LANGUAGE, source },
    [orderFields, plan, source, today, unsupportedPlan],
  );
  const answer = useQueryAnswer(
    viewExecutionKey,
    request,
    unsupportedPlan ? message("query.unsupportedPlan") : null,
  );
  const { frame, error } = useHeldFrame(answer.frame, answer.error, Boolean(resultEditor.active));
  const result = frame?.result ?? null;
  const select = result && (result.kind === "built" || result.kind === "select") ? result : null;
  const canonicalBlockView =
    activeView.kind === "list" && result?.kind === "built" && result.subject === "block";
  const columns = useMemo(
    () => (select ? resultColumns(select, activeView, message) : []),
    [select, activeView, message],
  );
  const layout = useViewLayout(activeView, columns, collection.putCurrent);

  /**
   * How far off a moment is, for every renderer that draws one. The thresholds
   * and tones are the reader's, and a settled row has no urgency left, the same
   * two rules the strip under a block follows. A shared clock refreshes the
   * presentation at minute and calendar boundaries.
   */
  const taskClock = useLocalClock(
    columns.some(
      (column) => column.source?.kind === "property" && isTaskDateKey(column.source.key),
    ),
  );
  const momentDue = useCallback(
    (date: string, time: string | undefined, status: string | undefined) =>
      taskMomentDue({
        date,
        time,
        settled: status !== undefined && isSettledStatus(status),
        ...taskClock,
        tiers: dueTiers,
      }),
    [dueTiers, taskClock],
  );
  const cellContext = useMemo<CellContext>(
    () => ({
      snapshot: state.snapshot,
      message,
      // A phone's columns have room for the day, not the sentence.
      formatDate: phone ? formatCompactDate : formatJournalDate,
      formatTime: formatTimeOfDay,
      compare,
      momentDue,
      onOpen: (entity: QueryEntityRef) => {
        history.open(entity);
      },
    }),
    [
      state.snapshot,
      message,
      phone,
      formatCompactDate,
      formatJournalDate,
      formatTimeOfDay,
      compare,
      momentDue,
      history,
    ],
  );

  const resultRows = useResultRows(select);
  const owners = useMemo(() => resultBlockOwners(resultRows), [resultRows]);
  follow(editing, owners);
  const hydrationFailed = useStableCallback((cause: unknown) =>
    notify.failure(message("failure.loadPage"), cause),
  );
  useResultHydration(
    session,
    state,
    owners,
    canonicalBlockView || columns.some((column) => column.source?.kind === "content"),
    hydrationFailed,
  );

  const tableSorts = useMemo(() => {
    const orderable = new Set(
      columns.filter((column) => column.sortable).map((column) => column.variable),
    );
    return sorts.table.filter((sort) => orderable.has(sort.variable));
  }, [columns, sorts.table]);
  /** A block list orders by the builder's own field vocabulary. */
  const listSortFields = useMemo(
    () =>
      result?.kind === "built" && result.subject === "block"
        ? offeredFields(vocabulary, "block")
        : [],
    [result, vocabulary],
  );
  const listSorts = useMemo(() => {
    const orderable = new Set<string>(listSortFields.map(queryFieldId));
    return sorts.list.filter((sort) => orderable.has(sort.field));
  }, [listSortFields, sorts.list]);
  const activeOrigin = resultEditor.active?.origin.row;
  const pinnedRow =
    activeOrigin && !resultRows.some((row) => row.key === activeOrigin.key) ? activeOrigin : null;
  const ordered = useOrderedRows({
    result,
    rows: resultRows,
    columns,
    tableSorts,
    listSorts,
    pinned: pinnedRow,
    context: cellContext,
  });
  const visibleRows = canonicalBlockView ? ordered.list : ordered.table;

  // The heading and disclosure describe the plan currently being authored.
  const summary = useMemo<QuerySummary>(
    () =>
      plan
        ? planSummary(plan, {
            snapshot: state.snapshot,
            message,
            formatDate: formatJournalDate,
            vocabulary,
          })
        : unsupportedPlan
          ? { lead: message("query.unsupportedPlan"), detail: null }
          : { lead: "SPARQL", detail: null },
    [plan, state.snapshot, message, formatJournalDate, unsupportedPlan, vocabulary],
  );

  // The table is memoized; its handlers keep one identity across renders.
  const tableHandlers = {
    sort: useStableCallback(sorts.setTable),
    resize: useStableCallback(layout.setWidths),
    hide: useStableCallback((variable: string) => layout.setColumn(variable, { hidden: true })),
    move: useStableCallback(layout.move),
    reorder: useStableCallback(layout.reorder),
  };

  if (!binding.document && !binding.seedPlan) return null;

  /**
   * Every column this table could draw, and which of them it does. On is one
   * meaning: the query selects it and this table draws it. A list draws
   * canonical entities, not a grid, so it has no panel.
   */
  const choosesColumns = activeView.kind === "table" && binding.kind === "managed" && plan !== null;
  const choices =
    choosesColumns && plan
      ? columnChoices(
          offeredColumnSources(vocabulary, plan.subject),
          plan.columns,
          new Set(
            plan.columns
              .filter((column) => layout.hidden.has(column.id))
              .map((column) => columnSourceKey(column.source)),
          ),
          plan.subject,
          message,
        )
      : [];
  const toggleColumn = async (choice: ColumnChoice, shown: boolean) => {
    if (!plan) return;
    const existing = choice.column;
    if (shown) {
      if (!existing) await definition.change(withColumn(plan, choice.source));
      else if (layout.hidden.has(existing.id))
        void layout.setColumn(existing.id, { hidden: false });
      return;
    }
    if (!existing) return;
    // The last column standing is not a switch a reader can throw.
    const next = withoutColumn(plan, existing.id);
    if (next === plan || !(await definition.change(next))) return;
    layout.forget(existing.id);
  };

  const sortOptions = canonicalBlockView
    ? listSortFields.map((field) => ({
        key: queryFieldId(field),
        label: fieldLabel(field, "block", message),
      }))
    : columns.flatMap((column) =>
        column.sortable ? [{ key: column.variable, label: column.label }] : [],
      );
  const sortEntries: SortControlEntry[] = canonicalBlockView
    ? listSorts.map((sort) => ({ key: sort.field, descending: sort.descending }))
    : tableSorts.map((sort) => ({ key: sort.variable, descending: sort.descending }));
  const setSortEntries = (next: SortControlEntry[]) => {
    if (canonicalBlockView) {
      sorts.setList(next.map((sort) => ({ field: sort.key, descending: sort.descending })));
    } else {
      sorts.setTable(next.map((sort) => ({ variable: sort.key, descending: sort.descending })));
    }
  };

  const toggleEditing = async () => {
    if (savingConditions) return;
    if (readonly) {
      setEditing(!editing);
      return;
    }
    setSavingConditions(true);
    const saved = await layout.setOption({ conditions_open: !editing });
    if (!saved) focusBuilderOnOpen.current = false;
    setSavingConditions(false);
  };
  const toggleResults = async () => {
    const nextOpen = !resultsOpen;
    if (!nextOpen && resultEditor.active) {
      if (resultEditor.active.phase === "markdown") {
        if (!(await resultEditor.commit(true))) return;
      } else {
        resultEditor.cancel();
      }
    }
    rememberQueryResultsOpen(session.graphId, viewExecutionKey, nextOpen);
    setResultsOpen(nextOpen);
  };

  const tabbed = variant === "page" || views.length > 1;
  const resultLabel = answerLabel(
    { frame, error, loading: answer.loading, run: answer.run },
    visibleRows.length,
    message,
  );
  const collapsible = Boolean(
    error || result?.kind === "ask" || (select && visibleRows.length > 0),
  );
  const preserveDraft = () => resultEditor.preserveDraftForPresentationChange();

  return (
    <section
      className="query-block"
      data-variant={variant}
      aria-label={label}
      data-testid="query-block"
      // Diagnostic, not chrome: which index revision answered is where a test
      // or a console reads it, while the header stays the query's name.
      data-revision={result?.revision}
    >
      <QueryHeader
        title={title}
        summary={summary}
        conditions={
          plan
            ? {
                open: editing,
                count: countConditions(plan.where),
                busy: savingConditions,
                controls: builderId,
                onToggle: toggleEditing,
              }
            : null
        }
        disclosure={{
          label: resultLabel,
          collapsible,
          open: resultsOpen,
          error: Boolean(error),
          loading: answer.loading,
          controls: outputId,
          onPointerDown: preserveDraft,
          onToggle: () => void toggleResults(),
        }}
        columns={
          choosesColumns
            ? { choices, disabled: !authority.canEditDefinition, onToggle: toggleColumn }
            : null
        }
        sort={{ options: sortOptions, entries: sortEntries, onChange: setSortEntries }}
        view={{
          view: activeView,
          editable: authority.canEditCurrentView,
          onPointerDown: preserveDraft,
          onKind: (kind) => void collection.putCurrent({ ...activeView, kind }),
          onOption: (patch) => void layout.setOption(patch),
        }}
        actions={{
          host: actions,
          onNewView:
            authority.canManageViews && !tabbed ? () => collection.add(activeView.kind) : null,
          showSource,
          onToggleSource: () => setShowSource((open) => !open),
          onRemove,
          removeDisabled: readonly,
        }}
      />
      {tabbed && (
        <QueryViewTabs
          views={views}
          activeView={activeView}
          readonly={!authority.canManageViews}
          panelId={outputId}
          onSelect={collection.select}
          onAdd={collection.add}
          onReorder={collection.reorder}
          onRename={collection.rename}
          onDuplicate={collection.duplicate}
          onRemove={collection.remove}
          onMove={collection.move}
        />
      )}
      {editing && plan && (
        <QueryBuilder
          id={builderId}
          plan={plan}
          snapshot={state.snapshot}
          readonly={!authority.canEditDefinition}
          onChange={definition.change}
        />
      )}
      {/* Rust-derived compatibility SPARQL, or the hand-written source when this
          document has no typed plan. It is never the built query's authority. */}
      {showSource && (
        <pre className="query-compiled" data-testid="query-compiled">
          <code>{source}</code>
        </pre>
      )}
      <QueryOutput
        id={outputId}
        hidden={collapsible && !resultsOpen}
        loading={answer.loading}
        error={error}
        result={result}
        view={activeView}
        rows={visibleRows}
        columns={columns}
        shownColumns={layout.ordered}
        canonicalBlockView={canonicalBlockView}
        context={cellContext}
        editor={resultEditor}
        pinnedRowKey={pinnedRow?.key}
        editableView={authority.canEditCurrentView}
        tableSorts={tableSorts}
        table={tableHandlers}
        onEditConditions={
          authority.canEditDefinition && plan && !editing
            ? {
                busy: savingConditions,
                open: () => {
                  focusBuilderOnOpen.current = true;
                  void toggleEditing();
                },
              }
            : null
        }
      />
      <QueryEditPortals editor={resultEditor} />
    </section>
  );
}

/**
 * Whether nobody has said what this query looks for yet, the one case where
 * the answer is not the interesting part of the surface. A plan with no
 * conditions matches everything, so the editor is what the reader came for.
 */
function unwritten(plan: QueryPlan | null): boolean {
  return plan !== null && plan.where.children.length === 0;
}
