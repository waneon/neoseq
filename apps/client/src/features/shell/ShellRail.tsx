// The graph's rail: its name and actions, the places it holds, the reader's
// favourites and recent documents, and the way to settings. On a phone it is
// the drawer the library button opens.

import type { Favourite } from "../../entities/favourites";
import type { RefObject } from "react";
import type { RemoteGraphConnection } from "../../core-port/directory";
import { NavLink } from "react-router";
import {
  CalendarDaysIcon,
  FileTextIcon,
  HashIcon,
  KeyboardIcon,
  PanelLeftIcon,
  SearchIcon,
  SettingsIcon,
  SquarePenIcon,
  XIcon,
} from "lucide-react";
import { GraphSession } from "../../core-port/session";
import { type TagSnapshot } from "../../core-port/snapshot";
import { TagMark } from "../tags/TagIdentity";
import { Button } from "@/ui/shadcn/button";
import { graphPath } from "../graphs/routing";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/ui/shadcn/tooltip";
import { Shortcut } from "../commands/Shortcut";
import { formatBinding, useShortcutBindings } from "../commands/shortcuts";
import { useNotify } from "../notify/context";
import { useI18n } from "../../i18n";
import { FavouriteRail } from "./FavouriteRail";
import { GraphSwitcher } from "./GraphSwitcher";

export type RecentEntry =
  | { kind: "page"; id: string; name: string }
  | { kind: "tag"; id: string; name: string; tag: TagSnapshot };

export function ShellRail({
  railRef,
  open,
  onClose,
  repositoryId,
  graphId,
  name,
  remote,
  readonly,
  pageCount,
  tagCount,
  starred,
  recent,
  session,
  onToggleRail,
  onSearch,
  onCreatePage,
  onManageMembers,
  onShortcuts,
  onSettings,
  onExit,
}: {
  railRef: RefObject<HTMLElement | null>;
  open: boolean;
  onClose: () => void;
  repositoryId: string;
  graphId: string;
  name: string;
  remote: RemoteGraphConnection | null;
  readonly: boolean;
  pageCount: number;
  tagCount: number;
  starred: Favourite[];
  recent: RecentEntry[];
  session: GraphSession;
  onToggleRail: () => void;
  onSearch: () => void;
  onCreatePage: () => void;
  onManageMembers: () => void;
  onShortcuts: () => void;
  onSettings: () => void;
  onExit: () => void;
}) {
  const notify = useNotify();
  const { message } = useI18n();
  const bindings = useShortcutBindings();
  return (
    <nav
      id="graph-navigation"
      className="shell-sidebar"
      ref={railRef}
      data-open={open}
      aria-label={message("shell.graphNavigation")}
      data-testid="sidebar"
      onClick={(event) => {
        if (event.button !== 0 || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey)
          return;
        const link = event.target instanceof Element ? event.target.closest("a[href]") : null;
        if (!(link instanceof HTMLAnchorElement) || !event.currentTarget.contains(link)) return;
        if (link.target && link.target !== "_self") return;
        // Activating a rail link is navigation even when it names the
        // current route. Settings/search buttons retain their invoker.
        onClose();
      }}
    >
      <div className="rail-head">
        <GraphSwitcher
          repositoryId={repositoryId}
          graphId={graphId}
          name={name}
          remote={remote !== null}
          canManageMembers={remote?.role === "owner"}
          onManageMembers={onManageMembers}
          onExit={onExit}
        />
        <Button
          size="icon"
          className="rail-collapse"
          aria-label={message("commands.label.hideSidebar")}
          aria-keyshortcuts={formatBinding(bindings.sidebar)}
          onClick={onToggleRail}
        >
          <PanelLeftIcon aria-hidden />
        </Button>
        <Button
          size="icon"
          className="drawer-close"
          aria-label={message("shell.closeMenu")}
          onClick={onClose}
        >
          <XIcon aria-hidden />
        </Button>
      </div>
      <div className="rail-actions">
        <button
          className="rail-action"
          onClick={onSearch}
          aria-label={message("commands.searchLabel")}
          aria-keyshortcuts={formatBinding(bindings.palette)}
          data-testid="open-palette"
        >
          <SearchIcon aria-hidden />
          <span className="nav-label">{message("shell.search")}</span>
          <Shortcut binding={bindings.palette} plain />
        </button>
        <button
          className="rail-action"
          disabled={readonly}
          onClick={onCreatePage}
          data-testid="new-page"
        >
          <SquarePenIcon aria-hidden />
          <span className="nav-label">{message("shell.newPage")}</span>
        </button>
      </div>
      <div className="rail-navigation">
        <div className="shell-nav">
          <NavLink className="shell-nav-item" to={graphPath(repositoryId, graphId, "journal")}>
            <CalendarDaysIcon aria-hidden />
            <span className="nav-label">{message("shell.journal")}</span>
          </NavLink>
          <NavLink
            className="shell-nav-item"
            to={graphPath(repositoryId, graphId, "pages")}
            end
            data-testid="nav-pages"
          >
            <FileTextIcon aria-hidden />
            <span className="nav-label">{message("shell.pages")}</span>
            <span className="nav-count" aria-hidden>
              {pageCount}
            </span>
          </NavLink>
          <NavLink
            className="shell-nav-item"
            to={graphPath(repositoryId, graphId, "tags")}
            end
            data-testid="nav-tags"
          >
            <HashIcon aria-hidden />
            <span className="nav-label">{message("shell.tags")}</span>
            <span className="nav-count" aria-hidden>
              {tagCount}
            </span>
          </NavLink>
        </div>
        {/* An empty section is a heading with nothing under it; it is absent. */}
        {starred.length > 0 && (
          <section className="rail-section" aria-labelledby="rail-favourites">
            <h2 id="rail-favourites">{message("shell.favourites")}</h2>
            <FavouriteRail
              repositoryId={repositoryId}
              graphId={graphId}
              starred={starred}
              readonly={readonly}
              session={session}
              notify={notify}
              message={message}
            />
          </section>
        )}
        {recent.length > 0 && (
          <section className="rail-section" aria-labelledby="rail-recent">
            <h2 id="rail-recent">{message("shell.recent")}</h2>
            <div className="shell-nav" data-testid="recent-list">
              {recent.map((entry) => (
                <NavLink
                  key={entry.id}
                  className="shell-nav-item"
                  to={graphPath(
                    repositoryId,
                    graphId,
                    `${entry.kind === "page" ? "p" : "t"}/${entry.id}`,
                  )}
                  title={entry.name}
                >
                  {entry.kind === "page" ? (
                    <FileTextIcon aria-hidden />
                  ) : (
                    <TagMark tag={entry.tag} />
                  )}
                  <span className="nav-label">{entry.name}</span>
                </NavLink>
              ))}
            </div>
          </section>
        )}
      </div>
      <div className="rail-footer">
        <button
          className="shell-nav-item"
          onClick={onSettings}
          aria-keyshortcuts={formatBinding(bindings.settings)}
          data-testid="open-settings"
        >
          <SettingsIcon aria-hidden />
          <span className="nav-label">{message("shell.settings")}</span>
        </button>
        <Tooltip>
          <TooltipTrigger>
            <Button
              size="icon"
              className="rail-help"
              aria-label={message("commands.label.keyboardShortcuts")}
              aria-keyshortcuts={formatBinding(bindings.shortcuts)}
              onClick={onShortcuts}
            >
              <KeyboardIcon aria-hidden />
            </Button>
          </TooltipTrigger>
          <TooltipContent>
            {message("commands.label.keyboardShortcuts")}
            <Shortcut binding={bindings.shortcuts} plain />
          </TooltipContent>
        </Tooltip>
      </div>
    </nav>
  );
}
