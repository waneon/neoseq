import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { Link, NavLink, Outlet, useLocation, useNavigate, useParams } from "react-router";
import {
  CalendarDaysIcon,
  LibraryIcon,
  PanelLeftIcon,
  SearchIcon,
  SquarePenIcon,
} from "lucide-react";
import { GraphSession } from "../../core-port/session";
import { graphConnection, graphName, subscribeGraphDirectory } from "../../core-port/directory";
import { findTag, isDeleted, pageKind, pageTitle, sameHeaders } from "../../core-port/snapshot";
import { favourites } from "../../entities/favourites";
import { Button, buttonClass } from "@/ui/shadcn/button";
import { graphPath } from "../graphs/routing";
import { DocumentNameConflicts } from "./DocumentNameConflicts";
import { LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/ui/shadcn/tooltip";
import { setTheme, storedTheme, subscribeTheme, type Theme } from "../../ui/theme";
import { nextAvailableEntityName, namedDocuments } from "../../entities/names";
import { CommandContext } from "../commands/context";
import { CommandPalette } from "../commands/CommandPalette";
import { Shortcut } from "../commands/Shortcut";
import { ShortcutSheet } from "../commands/ShortcutSheet";
import { formatBinding, useShortcutBindings } from "../commands/shortcuts";
import { useNotify } from "../notify/context";
import { buildCommands } from "../commands/catalog";
import { SettingsDialog } from "../settings/SettingsDialog";
import { SessionContext, useSessionSelector } from "./session-context";
import { RemoteMembersDialog } from "../sync/RemoteMembersDialog";
import { useI18n } from "../../i18n";
import { HistoryProvider, useHistoryActions } from "../history/context";
import { DocumentChromeSlot } from "./document-chrome";
import { useRecentVisits, useVisitRecorder } from "./recent";
import { randomUUID } from "@/lib/crypto";
import { BrowserHistory } from "./BrowserHistory";
import { HistoryControls } from "./HistoryControls";
import { SessionCollaborationStatus, SessionSaveStatus } from "./SessionStatus";
import { ShellLoading } from "./ShellLoading";
import { useScrolledTitle } from "./use-scrolled-title";
import { useCommandBridge } from "./use-command-bridge";
import { useDrawerFocus } from "./use-drawer-focus";
import { useGlobalShortcuts } from "./use-global-shortcuts";
import { useGraphSession } from "./use-graph-session";
import { usePaletteSources } from "./use-palette-sources";
import { useSessionNotices } from "./use-session-notices";
import { useSettingsRoute } from "./use-settings-route";
import { ShellRail, type RecentEntry } from "./ShellRail";
import { READONLY_COPY } from "./readonly-copy";

const RAIL_KEY = "neoseq.rail";

type ShellOverlay = "palette" | "shortcuts" | "members" | null;

export function GraphShell() {
  const { repositoryId = LOCAL_REPOSITORY_ID, graphId = "" } = useParams();
  const navigate = useNavigate();
  const location = useLocation();
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const closeSidebar = useCallback(() => setSidebarOpen(false), []);

  useEffect(() => {
    const desktop = window.matchMedia("(min-width: 841px)");
    const closeOnDesktop = () => {
      if (desktop.matches) closeSidebar();
    };
    desktop.addEventListener("change", closeOnDesktop);
    return () => desktop.removeEventListener("change", closeOnDesktop);
  }, [closeSidebar]);

  useEffect(() => {
    // Settings changes the query string while the reader stays in this place.
    // Keep its invoking drawer/control available until actual page navigation.
    setSidebarOpen(false);
  }, [location.pathname]);

  const session = useGraphSession(repositoryId, graphId);
  if (!session) return <ShellLoading />;
  return (
    <SessionContext.Provider value={session}>
      <HistoryProvider session={session} graphId={graphId}>
        <ShellBody
          key={`${repositoryId}:${graphId}`}
          session={session}
          repositoryId={repositoryId}
          graphId={graphId}
          sidebarOpen={sidebarOpen}
          onToggleSidebar={() => setSidebarOpen((open) => !open)}
          onCloseSidebar={closeSidebar}
          onExit={() => navigate("/")}
        />
      </HistoryProvider>
    </SessionContext.Provider>
  );
}

function ShellBody({
  session,
  repositoryId,
  graphId,
  sidebarOpen,
  onToggleSidebar,
  onCloseSidebar,
  onExit,
}: {
  session: GraphSession;
  repositoryId: string;
  graphId: string;
  sidebarOpen: boolean;
  onToggleSidebar: () => void;
  onCloseSidebar: () => void;
  onExit: () => void;
}) {
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.status === right.status &&
      left.readonlyReason === right.readonlyReason &&
      // The shell names documents; it never reads their writing.
      sameHeaders(left.snapshot, right.snapshot) &&
      left.recovery === right.recovery,
  );
  const navigate = useNavigate();
  const location = useLocation();
  const notify = useNotify();
  const { message, formatJournalDate, compare } = useI18n();
  const bindings = useShortcutBindings();
  const history = useHistoryActions();
  // Renaming happens in the settings dialog, which sits over this rail; both have
  // to say the same thing while they are on screen together.
  const name = useSyncExternalStore(
    subscribeGraphDirectory,
    () => graphName(repositoryId, graphId),
    () => graphName(repositoryId, graphId),
  );
  const [overlay, setOverlay] = useState<ShellOverlay>(null);
  const theme = useSyncExternalStore<Theme>(subscribeTheme, storedTheme, storedTheme);
  const [railCollapsed, setRailCollapsed] = useState(() => {
    try {
      return localStorage.getItem(RAIL_KEY) === "collapsed";
    } catch {
      return false;
    }
  });
  const sidebarRef = useRef<HTMLElement>(null);

  const readonly = state.readonlyReason !== null;
  const readonlyReason = state.readonlyReason;
  const remote = graphConnection(repositoryId, graphId);

  const openPalette = useCallback(() => setOverlay("palette"), []);
  const openShortcuts = useCallback(() => setOverlay("shortcuts"), []);
  useDrawerFocus(sidebarOpen, sidebarRef, onCloseSidebar);
  const { settingsSection, openSettings, closeSettings } = useSettingsRoute(() => setOverlay(null));

  const currentPage = /\/p\/([^/]+)$/.exec(location.pathname)?.[1];
  const currentTag = /\/t\/([^/]+)$/.exec(location.pathname)?.[1];
  const pages = useMemo(
    () =>
      state.snapshot.pages
        .filter((page) => pageKind(page) === "regular" && !isDeleted(page))
        .sort((left, right) => compare(pageTitle(left), pageTitle(right))),
    [compare, state.snapshot],
  );

  const tags = useMemo(
    () => [...state.snapshot.tags].sort((left, right) => compare(left.name, right.name)),
    [compare, state.snapshot],
  );

  const starred = useMemo(() => favourites(state.snapshot, compare), [compare, state.snapshot]);

  const visitScope = `${repositoryId}:${graphId}`;
  useVisitRecorder(
    visitScope,
    currentPage
      ? { kind: "page", id: decodeSegment(currentPage) }
      : currentTag
        ? { kind: "tag", id: decodeSegment(currentTag) }
        : null,
  );
  const visits = useRecentVisits(visitScope);
  // Favourites already have a place in the rail; recent lists only the rest.
  const recent = useMemo((): RecentEntry[] => {
    const kept = new Set(starred.map((entry) => entry.id));
    return visits
      .filter((visit) => !kept.has(visit.id))
      .flatMap((visit): RecentEntry[] => {
        if (visit.kind === "page") {
          const page = pages.find((candidate) => candidate.id === visit.id);
          return page ? [{ kind: "page" as const, id: page.id, name: pageTitle(page) }] : [];
        }
        const tag = findTag(state.snapshot, visit.id);
        return tag ? [{ kind: "tag" as const, id: tag.id, name: tag.name, tag }] : [];
      })
      .slice(0, 8);
  }, [pages, starred, state.snapshot, visits]);

  // A navigation opens its destination at the top, including choosing the place
  // already on screen; one scroller serves every document, so nothing else
  // resets it. Changing only the query (settings) keeps the reader's place.
  const arrived = useRef(location);
  useLayoutEffect(() => {
    const previous = arrived.current;
    arrived.current = location;
    if (previous.key === location.key) return;
    if (previous.pathname === location.pathname && previous.search !== location.search) return;
    for (const scroller of document.querySelectorAll("#page-content .page-scroll"))
      scroller.scrollTop = 0;
  }, [location]);

  const [documentSlot, setDocumentSlot] = useState<HTMLElement | null>(null);
  const scrolledTitle = useScrolledTitle(location.pathname);

  const createPage = useCallback(
    async (title?: string) => {
      if (readonly) return;
      const pageId = `p-${randomUUID()}`;
      const pageName =
        title ??
        nextAvailableEntityName(
          message("page.untitled"),
          // The session's names now, not those of the render that made this callback.
          namedDocuments(session.getState().snapshot)
            .filter((entry) => !entry.deleted)
            .map((entry) => entry.title),
        );
      try {
        await session.execute({ type: "ensure_page", page_id: pageId, title: pageName });
      } catch (error) {
        notify.failure(message("failure.createPage", { name: pageName }), error);
        return;
      }
      // An untitled page is named first: its title opens selected, which an
      // inert document behind the drawer would refuse.
      onCloseSidebar();
      navigate(graphPath(repositoryId, graphId, `p/${pageId}`), {
        state: title === undefined ? { name: true } : undefined,
      });
    },
    [graphId, message, navigate, notify, onCloseSidebar, readonly, repositoryId, session],
  );

  const toggleRail = useCallback(() => {
    setRailCollapsed((collapsed) => {
      const next = !collapsed;
      try {
        localStorage.setItem(RAIL_KEY, next ? "collapsed" : "expanded");
      } catch {
        // Persistence is a nicety; the current session still honours the choice.
      }
      return next;
    });
  }, []);

  const bridge = useCommandBridge({ openPalette, openShortcuts, openSettings, createPage });

  const applyTheme = useCallback((next: Theme) => {
    setTheme(next);
  }, []);

  useGlobalShortcuts({
    overlayOpen: settingsSection !== null || overlay !== null,
    settingsOpen: settingsSection !== null,
    bridge,
    openPalette,
    openShortcuts,
    toggleRail,
    openSettings: () => openSettings(),
    closeSettings,
  });
  useSessionNotices(readonlyReason, state.recovery, openSettings);

  const { today, dynamic, searchGraph } = usePaletteSources({
    session,
    snapshot: state.snapshot,
    repositoryId,
    graphId,
    readonly,
    createPage,
  });
  const journalMatch = /\/journal(?:\/(\d{4}-\d{2}-\d{2}))?$/.exec(location.pathname);
  const currentDate = journalMatch ? (journalMatch[1] ?? today) : null;

  // A calm, delayed loader (rather than a full-bleed card) prevents the
  // sub-frame "Opening graph…" flash on fast local opens.
  if (state.status === "opening") return <ShellLoading />;

  if (state.status === "error") {
    return (
      <main className="picker">
        <div className="picker-inner">
          <div className="tombstone" data-testid="graph-error">
            <h1>{message("graph.loadError")}</h1>
            <p>{message("error.internal")}</p>
            <div className="actions">
              <Link to="/" className={buttonClass("secondary", "default")}>
                {message("graph.backToGraphs")}
              </Link>
            </div>
          </div>
        </div>
      </main>
    );
  }

  const commands = buildCommands({
    pages,
    tags,
    repositoryId,
    graphId,
    today,
    currentDate,
    readonlyReason,
    theme,
    navigate,
    createPage,
    onExit,
    notify,
    bridge,
    openMembers: remote ? () => setOverlay("members") : null,
    toggleRail,
    railCollapsed,
    applyTheme,
    message,
    formatJournalDate,
    bindings,
    history,
    commandAvailability: bridge.availability(),
  });

  return (
    <CommandContext.Provider value={bridge}>
      <div className="shell" data-rail={railCollapsed ? "collapsed" : "expanded"}>
        <a className="skip-link" href="#page-content">
          {message("shell.skipContent")}
        </a>
        {sidebarOpen && (
          <button
            className="shell-scrim"
            aria-label={message("shell.closeMenu")}
            onClick={onToggleSidebar}
          />
        )}
        <ShellRail
          railRef={sidebarRef}
          open={sidebarOpen}
          onClose={onCloseSidebar}
          repositoryId={repositoryId}
          graphId={graphId}
          name={name}
          remote={remote}
          readonly={readonly}
          pageCount={pages.length}
          tagCount={tags.length}
          starred={starred}
          recent={recent}
          session={session}
          onToggleRail={toggleRail}
          onSearch={openPalette}
          onCreatePage={() => void createPage()}
          onManageMembers={() => setOverlay("members")}
          onShortcuts={openShortcuts}
          onSettings={() => openSettings()}
          onExit={onExit}
        />
        <main className="shell-main" inert={sidebarOpen || undefined}>
          <header className="shell-topbar" data-titled={scrolledTitle !== null || undefined}>
            <div className="topbar-start">
              <Tooltip>
                <TooltipTrigger>
                  <Button
                    size="icon"
                    className="rail-toggle"
                    aria-label={message("shell.showSidebar")}
                    aria-keyshortcuts={formatBinding(bindings.sidebar)}
                    onClick={toggleRail}
                  >
                    <PanelLeftIcon aria-hidden />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>
                  {message("shell.showSidebar")}
                  <Shortcut binding={bindings.sidebar} plain />
                </TooltipContent>
              </Tooltip>
              <span className="mobile-workspace">{name}</span>
              <BrowserHistory />
              <span className="topbar-title" aria-hidden={scrolledTitle === null}>
                {scrolledTitle}
              </span>
            </div>
            <div className="topbar-end">
              <SessionSaveStatus />
              <SessionCollaborationStatus />
              {readonlyReason && (
                <span
                  className="readonly-label"
                  data-testid="readonly-pill"
                  title={message(READONLY_COPY[readonlyReason].label)}
                >
                  {message(READONLY_COPY[readonlyReason].label)}
                </span>
              )}
              <div className="topbar-document" ref={setDocumentSlot} />
              <div className="topbar-history">
                <HistoryControls commands={commands} />
              </div>
            </div>
          </header>
          <div className="shell-content" id="page-content">
            <DocumentChromeSlot.Provider value={documentSlot}>
              <DocumentNameConflicts />
              <Outlet />
            </DocumentChromeSlot.Provider>
          </div>
          <nav className="mobile-navigation" aria-label={message("shell.mobile.navigation")}>
            <NavLink to={graphPath(repositoryId, graphId, "journal")}>
              <CalendarDaysIcon aria-hidden />
              <span>{message("shell.journal")}</span>
            </NavLink>
            <button
              type="button"
              onClick={() => setOverlay("palette")}
              aria-label={message("commands.searchLabel")}
              data-testid="mobile-search"
            >
              <SearchIcon aria-hidden />
              <span>{message("shell.search")}</span>
            </button>
            <button
              type="button"
              disabled={readonly}
              onClick={() => void createPage()}
              data-testid="mobile-new-page"
            >
              <SquarePenIcon aria-hidden />
              <span>{message("shell.mobile.write")}</span>
            </button>
            <button
              type="button"
              className="shell-toggle"
              aria-label={sidebarOpen ? message("shell.closeMenu") : message("shell.openMenu")}
              aria-expanded={sidebarOpen}
              aria-controls="graph-navigation"
              data-current={
                currentPage !== undefined ||
                currentTag !== undefined ||
                /\/(?:tags|pages)$/.test(location.pathname)
              }
              onClick={onToggleSidebar}
            >
              <LibraryIcon aria-hidden />
              <span>{message("shell.mobile.library")}</span>
            </button>
          </nav>
        </main>
      </div>
      {overlay === "palette" && (
        <CommandPalette
          commands={commands}
          dynamic={dynamic}
          search={searchGraph}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "shortcuts" && <ShortcutSheet onClose={() => setOverlay(null)} />}
      {overlay === "members" && remote && (
        <RemoteMembersDialog
          graphId={graphId}
          connection={remote}
          onClose={() => setOverlay(null)}
        />
      )}
      {settingsSection && (
        <SettingsDialog
          repositoryId={repositoryId}
          graphId={graphId}
          section={settingsSection}
          onSection={openSettings}
          onClose={closeSettings}
        />
      )}
    </CommandContext.Provider>
  );
}

/** A path segment as typed; a stray "%" names a document that does not exist. */
function decodeSegment(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}
