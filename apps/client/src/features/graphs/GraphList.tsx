import { DownloadIcon, MoreHorizontalIcon } from "lucide-react";
import type { GraphSummary } from "../../core-port/directory";
import { readAuthSession } from "../../sync/auth";
import { Button } from "@/ui/shadcn/button";
import { Skeleton } from "@/ui/shadcn/skeleton";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import { useI18n } from "../../i18n";

export function GraphListSkeleton({ label }: { label: string }) {
  return (
    <div
      className="graph-list graph-list-loading"
      role="status"
      aria-label={label}
      data-testid="graph-list-loading"
    >
      {[0, 1, 2, 3].map((row) => (
        <Skeleton key={row} className="graph-card-placeholder" aria-hidden />
      ))}
    </div>
  );
}

/** The graphs in one repository, each with the verbs this browser may use on it. */
export function GraphList({
  graphs,
  exporting,
  formatDate,
  onOpen,
  onExport,
  onRename,
  onDelete,
  onDeleteServer,
}: {
  graphs: GraphSummary[];
  exporting: string | null;
  formatDate: (date: string) => string;
  onOpen: (graph: GraphSummary) => void;
  onExport: (graph: GraphSummary) => void;
  onRename: (graph: GraphSummary) => void;
  onDelete: (graph: GraphSummary) => void;
  onDeleteServer: (graph: GraphSummary) => void;
}) {
  const { message } = useI18n();
  return (
    <ul className="graph-list" data-testid="graph-list">
      {graphs.map((graph) => {
        const actions = graph.kind === "local" || graph.cached || graph.role === "owner";
        return (
          <li key={`${graph.repository_id}:${graph.id}`} className="graph-card">
            <button
              className="graph-card-open"
              title={graph.name}
              onClick={() => onOpen(graph)}
              data-testid={`open-graph-${graph.name}`}
            >
              <span className="graph-card-text">
                <span className="name">{graph.name}</span>
                <span className="meta">
                  {graph.role && <>{message(`graph.${graph.role}`)} · </>}
                  {message("graph.created", { date: formatDate(graph.created_at) })}
                  {graph.kind === "remote" && graph.cached && (
                    <> · {message("repository.availableOffline")}</>
                  )}
                </span>
              </span>
            </button>
            {actions && (
              <div className="graph-actions">
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Button
                      size="icon"
                      variant="ghost"
                      aria-label={message("graph.actionsFor", { name: graph.name })}
                      data-graph-actions={graph.id}
                    >
                      <MoreHorizontalIcon aria-hidden />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuGroup>
                      {graph.kind === "local" && (
                        <DropdownMenuItem onSelect={() => onRename(graph)}>
                          {message("graph.rename")}
                        </DropdownMenuItem>
                      )}
                      <DropdownMenuItem
                        disabled={exporting !== null || (graph.kind === "remote" && !graph.cached)}
                        onSelect={() => onExport(graph)}
                        data-testid={`export-graph-${graph.name}`}
                      >
                        <DownloadIcon aria-hidden />
                        {exporting === graph.id
                          ? message("graph.exporting")
                          : message("graph.export")}
                      </DropdownMenuItem>
                    </DropdownMenuGroup>
                    <DropdownMenuSeparator />
                    <DropdownMenuGroup>
                      {(graph.kind === "local" || graph.cached) && (
                        <DropdownMenuItem variant="destructive" onSelect={() => onDelete(graph)}>
                          {message(graph.kind === "local" ? "graph.delete" : "graph.removeReplica")}
                        </DropdownMenuItem>
                      )}
                      {graph.kind === "remote" && graph.role === "owner" && (
                        <DropdownMenuItem
                          variant="destructive"
                          disabled={!readAuthSession(graph.repository_id)}
                          onSelect={() => onDeleteServer(graph)}
                          data-testid={`delete-server-graph-${graph.name}`}
                        >
                          {message("graph.deleteServer")}
                        </DropdownMenuItem>
                      )}
                    </DropdownMenuGroup>
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            )}
          </li>
        );
      })}
    </ul>
  );
}
