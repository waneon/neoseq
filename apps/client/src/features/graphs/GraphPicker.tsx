// The startup screen: the graphs in this browser and in each connected server
// account, one tab per repository.
//
// The picker composes. Which repository is shown is `use-repository-selection`,
// its graphs are `useRepositoryCatalogs`, what the picker does to them is
// `use-graph-library`, and each dialog presents one act.

import { useRef, useState } from "react";
import {
  CloudIcon,
  HardDriveIcon,
  LogOutIcon,
  MoreHorizontalIcon,
  PlusIcon,
  UploadIcon,
} from "lucide-react";
import type { GraphSummary } from "../../core-port/directory";
import {
  LOCAL_REPOSITORY_ID,
  repositoryLabel,
  type RemoteRepository,
} from "../../repositories/directory";
import { readAuthSession, signOut } from "../../sync/auth";
import { Callout } from "../../ui/components";
import { Wordmark } from "../../ui/brand";
import { Button } from "@/ui/shadcn/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/ui/shadcn/tabs";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import { configuredTimezone } from "../../entities/journal";
import { useI18n } from "../../i18n";
import { DeleteGraphDialog } from "./DeleteGraphDialog";
import { CreateGraphDialog, ForgetRepositoryDialog, RenameGraphDialog } from "./GraphDialogs";
import { GraphList, GraphListSkeleton } from "./GraphList";
import { RepositoryDialog } from "./RepositoryDialog";
import { StartupPreferences } from "./StartupPreferences";
import { useGraphLibrary } from "./use-graph-library";
import { useRepositorySelection } from "./use-repository-selection";
import { repositoryCatalog, useRepositoryCatalogs } from "./useRepositoryCatalogs";

type GraphDialog =
  | { kind: "create" }
  | { kind: "rename"; graph: GraphSummary }
  | { kind: "delete"; graph: GraphSummary; server?: boolean }
  | { kind: "repository"; repository?: RemoteRepository }
  | { kind: "forget"; repository: RemoteRepository }
  | null;

const CREATED = { day: "numeric", month: "short", year: "numeric" } as const;

export function GraphPicker() {
  const { message, formatInstant } = useI18n();
  const { repositories, selected, choose, refresh } = useRepositorySelection();
  const { catalogs, refreshSelected } = useRepositoryCatalogs(selected);
  const library = useGraphLibrary();
  const { importing } = library;
  const [dialog, setDialog] = useState<GraphDialog>(null);
  const archiveInput = useRef<HTMLInputElement>(null);

  // Signing out keeps the account and its cached copies; only the session goes,
  // so the tab asks for the password again and everything is still there.
  const signOutOf = (repository: RemoteRepository) => {
    signOut(repository.id, repository.origin);
    refreshSelected();
  };

  const remote = selected?.kind === "remote" ? selected : null;
  const catalog = repositoryCatalog(catalogs, selected?.id);
  const initialLoading = catalog.status === "idle" || catalog.status === "loading";
  const canCreate = catalog.status === "ready" && !importing;
  const empty = catalog.status === "ready" && catalog.graphs.length === 0;
  const startCreating = () => setDialog({ kind: "create" });

  const repositoryMenu = remote && (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          size="icon"
          variant="ghost"
          aria-label={message("repository.actions")}
          data-testid="repository-actions"
        >
          <MoreHorizontalIcon aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuGroup>
          <DropdownMenuItem
            disabled={importing || !readAuthSession(remote.id)}
            onSelect={() => signOutOf(remote)}
          >
            <LogOutIcon aria-hidden />
            {message("repository.signOut")}
          </DropdownMenuItem>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <DropdownMenuGroup>
          <DropdownMenuItem
            variant="destructive"
            disabled={importing}
            onSelect={() => setDialog({ kind: "forget", repository: remote })}
          >
            {message("repository.forget")}
          </DropdownMenuItem>
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );

  return (
    <main className="picker picker-startup">
      <div className="picker-inner">
        <header className="picker-masthead">
          <p className="picker-wordmark">
            <Wordmark name={message("app.title")} />
          </p>
          <StartupPreferences />
        </header>

        <Tabs
          className="picker-library"
          selectedKey={selected?.id ?? null}
          onSelectionChange={(key) => choose(String(key))}
        >
          <div className="picker-heading">
            <h1>{message("graph.yourGraphs")}</h1>
            <div className="picker-heading-actions">
              {repositoryMenu}
              {!empty && (
                <Button onClick={startCreating} disabled={!canCreate} data-testid="new-graph">
                  <PlusIcon aria-hidden />
                  {message("startup.newGraph")}
                </Button>
              )}
            </div>
          </div>
          {/* Locations appear once there is more than one to choose between. */}
          <div className="picker-locations-strip" hidden={repositories.length < 2}>
            <TabsList className="picker-locations" aria-label={message("repository.tabsLabel")}>
              {repositories.map((repository) => (
                <TabsTrigger
                  key={repository.id}
                  id={repository.id}
                  isDisabled={importing}
                  aria-label={repositoryLabel(repository, message("repository.local"))}
                >
                  {repository.kind === "local" ? (
                    <HardDriveIcon aria-hidden />
                  ) : (
                    <CloudIcon aria-hidden />
                  )}
                  <span title={repositoryLabel(repository, message("repository.local"))}>
                    {repository.kind === "local"
                      ? message("repository.local")
                      : repository.username}
                  </span>
                  {repository.kind === "remote" && <small>{new URL(repository.origin).host}</small>}
                </TabsTrigger>
              ))}
            </TabsList>
          </div>

          {selected && (
            <TabsContent
              className="repository-panel"
              id={selected.id}
              aria-busy={initialLoading || catalog.refreshing || importing}
            >
              {catalog.status === "failed" && (
                <div className="picker-catalog-message">
                  <Callout tone="danger">
                    {remote
                      ? message("repository.unreachable", { host: new URL(remote.origin).host })
                      : message("repository.listFailed", {
                          detail: message("error.storageCorrupt"),
                        })}
                  </Callout>
                  <Button variant="secondary" onClick={refreshSelected}>
                    {message("common.retry")}
                  </Button>
                </div>
              )}
              {catalog.status === "auth" && remote && (
                <div className="picker-empty picker-auth">
                  <p>{message("repository.signInRequired")}</p>
                  <Button
                    variant="secondary"
                    onClick={() => setDialog({ kind: "repository", repository: remote })}
                  >
                    {message("graph.signIn")}
                  </Button>
                </div>
              )}
              {catalog.status === "ready" && catalog.stale && (
                <Callout>{message("repository.cachedOnly")}</Callout>
              )}
              {initialLoading && catalog.graphs.length === 0 && (
                <GraphListSkeleton label={message("repository.loading")} />
              )}
              {empty && (
                <div className="picker-empty" data-testid="picker-empty">
                  <p>{message(remote ? "repository.remoteEmpty" : "startup.emptyDetail")}</p>
                  <Button onClick={startCreating} disabled={!canCreate} data-testid="new-graph">
                    <PlusIcon aria-hidden />
                    {message("startup.firstGraph")}
                  </Button>
                </div>
              )}
              {catalog.graphs.length > 0 && (
                <GraphList
                  graphs={catalog.graphs}
                  exporting={library.exporting}
                  formatDate={(date) => formatInstant(date, configuredTimezone(), CREATED)}
                  onOpen={library.open}
                  onExport={library.exportCopy}
                  onRename={(graph) => setDialog({ kind: "rename", graph })}
                  onDelete={(graph) => setDialog({ kind: "delete", graph })}
                  onDeleteServer={(graph) => setDialog({ kind: "delete", graph, server: true })}
                />
              )}
            </TabsContent>
          )}
        </Tabs>

        <footer className="picker-footer">
          <Button
            variant="ghost"
            disabled={!canCreate}
            onClick={() => archiveInput.current?.click()}
            data-testid="import-graph"
          >
            <UploadIcon aria-hidden />
            {importing ? message("graph.importing") : message("startup.import")}
          </Button>
          <input
            ref={archiveInput}
            className="sr-only"
            type="file"
            accept=".neoseq,application/vnd.neoseq.graph+zip"
            tabIndex={-1}
            aria-hidden
            data-testid="import-graph-file"
            onChange={(event) => {
              const input = event.currentTarget;
              const file = input.files?.[0];
              if (!file || !selected) return;
              void library.importArchive(selected, file).finally(() => {
                input.value = "";
              });
            }}
          />
          <Button
            variant="ghost"
            data-testid="add-repository"
            disabled={importing}
            onClick={() => setDialog({ kind: "repository" })}
          >
            <CloudIcon aria-hidden />
            {message("startup.connectServer")}
          </Button>
        </footer>
      </div>

      {dialog?.kind === "create" && selected && (
        <CreateGraphDialog
          repository={selected}
          creating={library.creating}
          onClose={() => setDialog(null)}
          onCreate={(name) => {
            void library.create(selected, name).then((needsSignIn) => {
              if (needsSignIn) setDialog({ kind: "repository", repository: needsSignIn });
            });
          }}
        />
      )}
      {dialog?.kind === "rename" && (
        <RenameGraphDialog
          graph={dialog.graph}
          onClose={() => setDialog(null)}
          onRenamed={() => {
            setDialog(null);
            refreshSelected();
          }}
        />
      )}
      {dialog?.kind === "delete" && (
        <DeleteGraphDialog
          repositoryId={dialog.graph.repository_id}
          graphId={dialog.graph.id}
          name={dialog.graph.name}
          local={dialog.graph.kind === "local"}
          server={dialog.server}
          testId="confirm-delete-graph"
          returnFocus={() =>
            document.querySelector<HTMLButtonElement>(
              `[data-graph-actions="${CSS.escape(dialog.graph.id)}"]`,
            )
          }
          onClose={() => setDialog(null)}
          onDeleted={() => {
            setDialog(null);
            refreshSelected();
          }}
        />
      )}
      {dialog?.kind === "repository" && (
        <RepositoryDialog
          repository={dialog.repository}
          onClose={() => setDialog(null)}
          onConnected={(repository) => {
            setDialog(null);
            choose(repository.id);
            refresh();
          }}
        />
      )}
      {dialog?.kind === "forget" && (
        <ForgetRepositoryDialog
          repository={dialog.repository}
          onClose={() => setDialog(null)}
          onForgotten={() => {
            setDialog(null);
            choose(LOCAL_REPOSITORY_ID);
            refresh();
          }}
        />
      )}
    </main>
  );
}
