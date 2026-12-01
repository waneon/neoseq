// Result cells that edit: block content, task marks, and bound property values.

import { useRef, type ReactNode } from "react";
import type { RdfTerm } from "../../generated/core-port";
import type { BlockSnapshot } from "../../core-port/snapshot";
import { cn } from "../../lib/utils";
import { elementAnchor } from "@/ui/anchored";
import { DropdownMenu, DropdownMenuTrigger } from "@/ui/shadcn/dropdown-menu";
import { TASK_PRIORITY_KEY, TASK_STATUS_KEY } from "../../entities/tasks";
import { PriorityGlyph, TaskStatusGlyph } from "../tasks/glyphs";
import { TaskStatusMenu } from "../tasks/StatusControl";
import { TaskPriorityMenu } from "../tasks/PriorityControl";
import { BlockMarkdown } from "../markdown/BlockMarkdown";
import { hasMarkdownSyntax } from "../markdown/profile";
import { priorityLabel, statusLabel } from "../tasks/labels";
import { useSessionSelector } from "../shell/session-context";
import { CellValue, type CellContext, type ResultColumn, type ResultViewRow } from "./cells";
import {
  blockFrom,
  capturedElementAnchor,
  isTaskChoiceKey,
  type QueryEditBinding,
  type QueryResultEditor,
} from "./edit-session";
import { QueryMarkdownField } from "./QueryMarkdownField";

/**
 * A closed enumeration edits in place, from the same menu the outline opens.
 *
 * Status and priority used to route through the generic property picker like
 * every other bound cell, which meant one value had two popups: four radio rows
 * when the reader pressed the mark on a line, and a two-stage key/value panel
 * when they pressed the same value in a table. designs/interaction.md § Choice forbids two look-alike
 * controls that open different popups; a single value with two of them is the
 * same defect from the other end.
 *
 * `null` when this is not one of the two, or when the block is not hydrated yet —
 * the caller falls back to its own trigger and the picker.
 */
function TaskMenuFor({
  binding,
  block,
  value,
}: {
  binding: Extract<QueryEditBinding, { kind: "property" }>;
  block: BlockSnapshot;
  value: string;
}): ReactNode {
  if (binding.key === TASK_STATUS_KEY) {
    return <TaskStatusMenu owner={binding.block.owner} block={block} status={value} />;
  }
  if (binding.key === TASK_PRIORITY_KEY) {
    return <TaskPriorityMenu owner={binding.block.owner} block={block} priority={value} />;
  }
  return null;
}

/**
 * The cell for one of those two, and the reason it is a component rather than a
 * branch: the menu needs the canonical block, and the canonical block is not
 * there yet.
 *
 * A query result names blocks on pages this client has never loaded, so reading
 * one out of the snapshot answers `undefined` for most rows in a real graph. The
 * first version treated that as "not a task choice" and quietly fell through to
 * the generic property picker — which meant the same value opened four radio rows
 * on a one-page graph and a two-stage key/value panel on a real one. designs/interaction.md § Choice
 * forbids two look-alike controls that open different popups; one value with two
 * of them, chosen by whether a page happens to be resident, is worse.
 *
 * So the menu is *controlled*, and the press runs the editor's own hydrate step
 * first. That step already exists, already reports its failures, and already
 * marks the trigger while it is in flight; the menu simply opens on the far side
 * of it, when there is a block for it to be about.
 */
function TaskChoiceCell({
  binding,
  row,
  column,
  context,
  editor,
  className,
  value,
  current,
  ariaLabel,
}: {
  binding: Extract<QueryEditBinding, { kind: "property" }>;
  row: ResultViewRow;
  column: ResultColumn;
  context: CellContext;
  editor: QueryResultEditor;
  className?: string;
  value: ReactNode;
  current: string;
  ariaLabel?: string;
}) {
  const active = editor.isActive(binding, row) ? editor.active : null;
  const block = active?.phase === "picker" ? editor.activeBlock : undefined;
  const trigger = useRef<HTMLButtonElement>(null);
  return (
    <DropdownMenu
      modal={false}
      open={block !== undefined}
      onOpenChange={(next) => {
        if (next) editor.begin(binding, row, elementAnchor(trigger.current));
        else editor.cancel();
      }}
    >
      <DropdownMenuTrigger asChild>
        <button
          ref={trigger}
          type="button"
          className={cn("query-edit-trigger", className)}
          disabled={!editor.writable}
          data-query-column={column.variable}
          data-active={active ? true : undefined}
          data-testid={`query-edit-${column.variable}`}
          aria-busy={active?.phase === "loading" || undefined}
          aria-label={ariaLabel}
          title={context.message("query.editResult", { column: column.label })}
        >
          {value}
        </button>
      </DropdownMenuTrigger>
      {block && <TaskMenuFor binding={binding} block={block} value={current} />}
    </DropdownMenu>
  );
}

/**
 * A canonical block's content in an entity-style query row.
 *
 * The settled projection is the outline's full Markdown renderer, not the
 * compact phrasing renderer used inside a table cell. Only the edit controller
 * differs: Enter commits this reference edit instead of splitting structure.
 */
export function EditableBlockContent({
  markdown,
  row,
  context,
  editor,
}: {
  markdown: string;
  row: ResultViewRow;
  context: CellContext;
  editor: QueryResultEditor;
}) {
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.snapshot === right.snapshot && left.readonlyReason === right.readonlyReason,
  );
  const binding = editor.bindingForDirect(row.subject, { kind: "content" });
  const block = binding?.kind === "markdown" ? blockFrom(state, binding.block) : undefined;
  const pageReferences = block?.page_references ?? [];
  const current = binding && editor.isActive(binding, row) ? editor.active : null;
  if (binding?.kind === "markdown") {
    return (
      <QueryMarkdownField
        editor={editor}
        binding={binding}
        row={row}
        value={markdown}
        className="block-line query-block-content"
        label={context.message("outline.blockText")}
        editLabel={context.message("query.field.text")}
        surface="queryList"
      />
    );
  }

  const content = hasMarkdownSyntax(markdown, pageReferences.length > 0) ? (
    <BlockMarkdown
      markdown={markdown}
      pageReferences={pageReferences}
      graphId={state.snapshot.graph_id}
      className="block-line outline-markdown query-block-content"
    />
  ) : (
    <span className="block-line query-block-content" dir="auto">
      {markdown}
    </span>
  );

  if (current?.phase !== "error") return content;
  return (
    <span className="query-result-edit-problem query-block-content-problem">
      {content}
      <span role="alert">{current.error}</span>
      <button type="button" onClick={editor.retry}>
        {context.message("common.retryShort")}
      </button>
      <button type="button" onClick={editor.cancel}>
        {context.message("common.cancel")}
      </button>
    </span>
  );
}

/** Status and priority occupy the same hanging-indent controls as the outline. */
export function EditableBlockTaskMark({
  kind,
  value,
  row,
  column,
  context,
  editor,
}: {
  kind: "status" | "priority";
  value: string;
  row: ResultViewRow;
  column?: ResultColumn;
  context: CellContext;
  editor: QueryResultEditor;
}) {
  const key = kind === "status" ? TASK_STATUS_KEY : TASK_PRIORITY_KEY;
  const fallbackLabel = context.message(kind === "status" ? "task.statusLabel" : "task.priority");
  const model: ResultColumn = column ?? {
    variable: `block-${kind}`,
    label: fallbackLabel,
    source: { kind: "property", key },
    // A mark draws one value; it never orders rows.
    ordering: { kind: "text", values: [], missing: "last" },
    sortable: true,
    numeric: false,
    width: null,
  };
  const binding = editor.bindingForDirect(row.subject, { kind: "property", key });
  const glyph =
    kind === "status" ? <TaskStatusGlyph status={value} /> : <PriorityGlyph priority={value} />;
  const label =
    kind === "status"
      ? context.message("task.statusIs", { status: statusLabel(value, context.message) })
      : context.message("task.priorityIs", { priority: priorityLabel(value, context.message) });
  if (!binding) {
    return (
      <span
        className={kind === "status" ? "task-status-toggle" : "task-priority-toggle"}
        role="img"
        aria-label={label}
      >
        {glyph}
      </span>
    );
  }
  return (
    <TaskChoiceCell
      binding={binding as Extract<QueryEditBinding, { kind: "property" }>}
      row={row}
      column={model}
      context={context}
      editor={editor}
      className={kind === "status" ? "task-status-toggle" : "task-priority-toggle"}
      value={glyph}
      current={value}
      ariaLabel={label}
    />
  );
}

export function EditableCellValue({
  terms,
  column,
  context,
  row,
  editor,
  className,
  wrap = true,
}: {
  terms: RdfTerm[] | undefined;
  column: ResultColumn;
  context: CellContext;
  row: ResultViewRow;
  editor: QueryResultEditor;
  className?: string;
  wrap?: boolean;
}): ReactNode {
  const term = terms?.[0];
  const binding = editor.bindingFor(row.subject, column);
  const current = binding && editor.isActive(binding, row) ? editor.active : null;
  if (binding?.kind === "markdown") {
    return (
      <QueryMarkdownField
        editor={editor}
        binding={binding}
        row={row}
        value={term?.kind === "literal" ? term.value : ""}
        className={className}
        label={context.message("outline.blockText")}
        column={column}
        surface="queryTable"
        wrap={wrap}
      />
    );
  }
  const displayContext = binding ? { ...context, onOpen: undefined } : context;
  const value = (
    <CellValue
      terms={terms}
      column={column}
      context={displayContext}
      subject={row.subject}
      row={row.values}
    />
  );
  if (!binding) return className ? <span className={className}>{value}</span> : value;

  if (current?.phase === "error") {
    return (
      <span className={cn("query-result-edit-problem", className)}>
        {value}
        <span role="alert">{current.error}</span>
        <button type="button" onClick={editor.retry}>
          {context.message("common.retryShort")}
        </button>
        <button type="button" onClick={editor.cancel}>
          {context.message("common.cancel")}
        </button>
      </span>
    );
  }

  // A closed enumeration opens its own menu from the cell (see `TaskChoiceCell`).
  if (binding.kind === "property" && isTaskChoiceKey(binding.key)) {
    return (
      <TaskChoiceCell
        binding={binding}
        row={row}
        column={column}
        context={context}
        editor={editor}
        className={className}
        value={value}
        current={term?.kind === "literal" ? term.value : ""}
      />
    );
  }

  const trigger = (
    <button
      type="button"
      className={cn("query-edit-trigger", className)}
      disabled={!editor.writable}
      data-query-column={column.variable}
      data-active={current ? true : undefined}
      data-testid={`query-edit-${column.variable}`}
      dir="auto"
      aria-busy={current?.phase === "loading" || undefined}
      title={context.message("query.editResult", { column: column.label })}
      // The *box* the press happened in, not the element it happened on.
      // Beginning an edit hydrates the block this row names, hydrating rebuilds
      // the result, and this button is gone before the panel it opens has
      // measured anything — so the panel would place itself from nothing and
      // land in the middle of the window's top edge. The press had a place on
      // screen; that is the anchor (`ui/anchored` § Anchor).
      onClick={(event) => editor.begin(binding, row, capturedElementAnchor(event.currentTarget))}
    >
      {value}
    </button>
  );
  return trigger;
}

export function EditableStatusValue({
  terms,
  column,
  context,
  row,
  editor,
}: {
  terms: RdfTerm[] | undefined;
  column: ResultColumn;
  context: CellContext;
  row: ResultViewRow;
  editor: QueryResultEditor;
}) {
  const term = terms?.[0];
  const binding = editor.bindingFor(row.subject, column);
  if (term?.kind !== "literal" && !binding) return null;
  const status = term?.kind === "literal" ? term.value : "";
  if (!binding) {
    return (
      <span className="query-list-status">
        <TaskStatusGlyph status={status} />
      </span>
    );
  }
  const current = editor.isActive(binding, row) ? editor.active : null;
  // The same menu the outline's own mark opens — a list result is a row of
  // blocks, so pressing the mark on one has to do what pressing it on a line
  // does (see `TaskChoiceCell`).
  if (binding.kind === "property" && isTaskChoiceKey(binding.key)) {
    return (
      <TaskChoiceCell
        binding={binding}
        row={row}
        column={column}
        context={context}
        editor={editor}
        className="query-list-status"
        value={<TaskStatusGlyph status={status} />}
        current={status}
      />
    );
  }
  return (
    <button
      type="button"
      className="query-list-status query-edit-trigger"
      disabled={!editor.writable}
      data-query-column={column.variable}
      data-active={current ? true : undefined}
      aria-busy={current?.phase === "loading" || undefined}
      title={context.message("query.editResult", { column: column.label })}
      onClick={(event) => editor.begin(binding, row, elementAnchor(event.currentTarget))}
    >
      <TaskStatusGlyph status={status} />
    </button>
  );
}
