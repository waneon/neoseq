import type { ComponentProps } from "react";
import { ListFilterIcon, SearchIcon } from "lucide-react";
import type { QueryView } from "../../core-port/snapshot";
import type { QueryResult } from "../../generated/core-port";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import type { CellContext, ResultColumn, ResultViewRow } from "./cells";
import type { QueryResultEditor } from "./edit";
import { QueryGenericListView, QueryListView } from "./QueryListView";
import { QueryTableView } from "./QueryTableView";
import type { useViewLayout } from "./layout";

/** The answer under a query's heading, drawn by the view's renderer. */
export function QueryOutput({
  id,
  hidden,
  loading,
  error,
  result,
  view,
  rows,
  columns,
  shownColumns,
  canonicalBlockView,
  context,
  editor,
  pinnedRowKey,
  editableView,
  tableSorts,
  table,
  onEditConditions,
}: {
  id: string;
  hidden: boolean;
  loading: boolean;
  error: string | null;
  result: QueryResult | null;
  view: QueryView;
  rows: ResultViewRow[];
  /** Every column the answer carries. */
  columns: ResultColumn[];
  /** The columns the view shows, in its order. */
  shownColumns: ResultColumn[];
  canonicalBlockView: boolean;
  context: CellContext;
  editor: QueryResultEditor;
  pinnedRowKey: string | undefined;
  editableView: boolean;
  tableSorts: ComponentProps<typeof QueryTableView>["sorts"];
  table: {
    sort: ComponentProps<typeof QueryTableView>["onSort"];
    resize: ReturnType<typeof useViewLayout>["setWidths"];
    hide: (variable: string) => void;
    move: ReturnType<typeof useViewLayout>["move"];
    reorder: ReturnType<typeof useViewLayout>["reorder"];
  };
  /** Opens the builder from the empty state, when this surface may author. */
  onEditConditions: { busy: boolean; open: () => void } | null;
}) {
  const { message } = useI18n();
  const rowsResult = result?.kind === "built" || result?.kind === "select";
  return (
    <div
      id={id}
      className="query-output"
      hidden={hidden}
      aria-busy={loading}
      data-testid="query-output"
    >
      {error && (
        <p className="query-diagnostic" role="alert">
          {error}
        </p>
      )}
      {!error && result?.kind === "ask" && (
        <p className="query-ask" data-value={result.value}>
          {result.value ? message("query.askTrue") : message("query.askFalse")}
        </p>
      )}
      {/* A refresh keeps the answer on screen, empty or not, so the page
          below does not jump while it runs. */}
      {!error && rowsResult && rows.length === 0 && (
        <div className="query-empty" data-testid="query-empty">
          <SearchIcon aria-hidden />
          <p>{message("query.emptyHint")}</p>
          {onEditConditions && (
            <Button
              variant="secondary"
              className="query-tool"
              aria-disabled={onEditConditions.busy || undefined}
              onClick={onEditConditions.open}
            >
              <ListFilterIcon aria-hidden />
              {message("query.editConditions")}
            </Button>
          )}
        </div>
      )}
      {!error && rowsResult && rows.length > 0 && view.kind === "table" && (
        <QueryTableView
          columns={shownColumns}
          rows={rows}
          context={context}
          editor={editor}
          pinnedRowKey={pinnedRowKey}
          compact={view.options.compact}
          wrap={view.options.wrap}
          sorts={tableSorts}
          onSort={table.sort}
          editable={editableView}
          onResize={table.resize}
          onHide={table.hide}
          onMove={table.move}
          onReorder={table.reorder}
        />
      )}
      {!error && rowsResult && rows.length > 0 && canonicalBlockView && (
        <QueryListView
          rows={rows}
          context={context}
          editor={editor}
          pinnedRowKey={pinnedRowKey}
          compact={view.options.compact}
        />
      )}
      {!error && rowsResult && rows.length > 0 && view.kind === "list" && !canonicalBlockView && (
        <QueryGenericListView
          columns={columns}
          rows={rows}
          context={context}
          editor={editor}
          pinnedRowKey={pinnedRowKey}
          compact={view.options.compact}
        />
      )}
    </div>
  );
}
