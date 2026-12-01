import type { ReactNode } from "react";
import {
  ChevronDownIcon,
  ChevronRightIcon,
  ChevronUpIcon,
  CodeIcon,
  ListFilterIcon,
  ListIcon,
  MoreHorizontalIcon,
  PlusIcon,
  Table2Icon,
  Trash2Icon,
} from "lucide-react";
import type { QueryView, QueryViewKind } from "../../core-port/snapshot";
import {
  DropdownMenu,
  DropdownMenuCheckboxGroup,
  DropdownMenuChoice,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import { QueryColumnsControl, type ColumnChoice } from "./QueryColumnsControl";
import {
  QuerySortControl,
  type SortControlEntry,
  type SortControlOption,
} from "./QuerySortControl";
import { summaryLabel, type QuerySummary } from "./summary";

/**
 * A query's heading: its name and question, how much it found, and the tools
 * that shape how the answer reads. It holds no state of its own.
 */
export function QueryHeader({
  title,
  summary,
  conditions,
  disclosure,
  columns,
  sort,
  view,
  actions,
}: {
  title?: string;
  summary: QuerySummary;
  /** The conditions trigger, when the view carries a plan. */
  conditions: {
    open: boolean;
    count: number;
    busy: boolean;
    controls: string;
    onToggle: () => void;
  } | null;
  disclosure: {
    label: string | null;
    collapsible: boolean;
    open: boolean;
    error: boolean;
    loading: boolean;
    controls: string;
    onPointerDown: () => void;
    onToggle: () => void;
  };
  columns: {
    choices: ColumnChoice[];
    disabled: boolean;
    onToggle: (choice: ColumnChoice, shown: boolean) => void;
  } | null;
  sort: {
    options: SortControlOption[];
    entries: SortControlEntry[];
    onChange: (next: SortControlEntry[]) => void;
  };
  view: {
    view: QueryView;
    editable: boolean;
    onPointerDown: () => void;
    onKind: (kind: QueryViewKind) => void;
    onOption: (patch: Partial<QueryView["options"]>) => void;
  };
  actions: {
    host?: ReactNode;
    onNewView: (() => void) | null;
    showSource: boolean;
    onToggleSource: () => void;
    onRemove?: () => void;
    removeDisabled: boolean;
  };
}) {
  const { message } = useI18n();
  const layoutName = message(view.view.kind === "table" ? "query.viewTable" : "query.viewList");
  const count = (
    <span
      className="query-count"
      data-state={disclosure.error ? "error" : undefined}
      data-static={disclosure.collapsible ? undefined : true}
      data-testid="query-count"
      aria-busy={!disclosure.collapsible && disclosure.loading ? true : undefined}
    >
      {disclosure.label}
    </span>
  );
  return (
    <div className="query-header">
      <div className="query-heading">
        <span className="query-title" data-testid={title ? "query-title" : undefined}>
          {title || summary.lead}
        </span>
        {conditions ? (
          <button
            type="button"
            className="query-question"
            aria-disabled={conditions.busy || undefined}
            aria-expanded={conditions.open}
            aria-controls={conditions.open ? conditions.controls : undefined}
            title={summaryLabel(summary)}
            data-testid="query-conditions-trigger"
            onClick={conditions.onToggle}
          >
            <ListFilterIcon aria-hidden />
            <span className="query-question-text">
              {summary.detail ?? message("query.conditions")}
            </span>
            {conditions.count > 1 && <span className="query-tool-count">{conditions.count}</span>}
            {conditions.open ? (
              <ChevronUpIcon className="query-tool-chevron" aria-hidden />
            ) : (
              <ChevronDownIcon className="query-tool-chevron" aria-hidden />
            )}
          </button>
        ) : (
          summary.detail && (
            <span className="query-summary" title={summary.detail}>
              {summary.detail}
            </span>
          )
        )}
      </div>
      <div className="query-header-actions">
        {disclosure.collapsible ? (
          <button
            type="button"
            className="query-disclosure"
            aria-expanded={disclosure.open}
            aria-controls={disclosure.controls}
            aria-label={message(disclosure.open ? "query.collapseResults" : "query.expandResults", {
              result: [title, disclosure.label].filter(Boolean).join(" · "),
            })}
            aria-busy={disclosure.loading || undefined}
            data-testid="query-disclosure"
            onPointerDown={disclosure.onPointerDown}
            onClick={disclosure.onToggle}
          >
            {disclosure.open ? <ChevronDownIcon aria-hidden /> : <ChevronRightIcon aria-hidden />}
            {count}
          </button>
        ) : (
          <span className="query-disclosure" data-testid="query-disclosure">
            {count}
          </span>
        )}
        <div className="query-result-tools">
          {columns && (
            <QueryColumnsControl
              choices={columns.choices}
              disabled={columns.disabled}
              onToggle={columns.onToggle}
            />
          )}
          {sort.options.length > 0 && (
            <QuerySortControl
              options={sort.options}
              sorts={sort.entries}
              onChange={sort.onChange}
            />
          )}
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                variant="ghost"
                className="query-tool query-layout-trigger"
                disabled={!view.editable}
                aria-label={message("query.displayOf", { layout: layoutName })}
                data-testid="query-view-trigger"
                data-view={view.view.kind}
                onPointerDown={view.onPointerDown}
              >
                {view.view.kind === "table" ? <Table2Icon aria-hidden /> : <ListIcon aria-hidden />}
                <span>{layoutName}</span>
                <ChevronDownIcon className="query-tool-chevron" aria-hidden />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuRadioGroup
                label={message("query.layout")}
                value={view.view.kind}
                onValueChange={(kind) => view.onKind(kind as QueryViewKind)}
              >
                <DropdownMenuChoice value="table">{message("query.viewTable")}</DropdownMenuChoice>
                <DropdownMenuChoice value="list">{message("query.viewList")}</DropdownMenuChoice>
              </DropdownMenuRadioGroup>
              <DropdownMenuSeparator />
              {/* A checked switch says what is on, rather than naming a verb. */}
              <DropdownMenuCheckboxGroup
                label={message("query.rows")}
                checked={(["compact", "wrap"] as const).filter(
                  (option) => view.view.options[option],
                )}
                onCheckedChange={(option, on) =>
                  view.onOption(option === "wrap" ? { wrap: on } : { compact: on })
                }
              >
                <DropdownMenuChoice value="compact">
                  {message("query.densityCompact")}
                </DropdownMenuChoice>
                {view.view.kind === "table" && (
                  <DropdownMenuChoice value="wrap">{message("query.wrap")}</DropdownMenuChoice>
                )}
              </DropdownMenuCheckboxGroup>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              size="icon"
              aria-label={message("query.actions")}
              data-testid="query-actions-trigger"
            >
              <MoreHorizontalIcon aria-hidden />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            {actions.host}
            {actions.host && <DropdownMenuSeparator />}
            {actions.onNewView && (
              <DropdownMenuItem onSelect={actions.onNewView}>
                <PlusIcon aria-hidden />
                {message("query.newView")}
              </DropdownMenuItem>
            )}
            <DropdownMenuItem onSelect={actions.onToggleSource}>
              <CodeIcon aria-hidden />
              {actions.showSource ? message("query.hideSource") : message("query.showSource")}
            </DropdownMenuItem>
            {actions.onRemove && (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  variant="destructive"
                  disabled={actions.removeDisabled}
                  onSelect={actions.onRemove}
                >
                  <Trash2Icon aria-hidden />
                  {message("query.remove")}
                </DropdownMenuItem>
              </>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </div>
  );
}
