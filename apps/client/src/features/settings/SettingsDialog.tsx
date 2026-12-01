// Settings is a dialog with two explicit scopes. Browser preferences apply to
// every graph; graph settings travel with the current graph. Keeping the active
// section in the URL makes sections linkable and lets Back close the dialog
// without losing editor context.
//
// The dialog is navigation and composition; each section is its own module and
// `settings-sections` is the one list of them.

import { useEffect, useId, useRef } from "react";
import { ChevronLeftIcon, ChevronRightIcon } from "lucide-react";
import { LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { Dialog } from "../../ui/components";
import { useI18n } from "../../i18n";
import { AppearanceSection } from "./AppearanceSection";
import { DangerSection } from "./DangerSection";
import { DefaultQueriesSection } from "./DefaultQueries";
import { GraphSection } from "./GraphSection";
import { JournalSection } from "./JournalSection";
import { LanguageSection } from "./LanguageSection";
import { SETTINGS_GROUPS, SETTINGS_SECTIONS, type SettingsSection } from "./settings-sections";
import { ShortcutEditor } from "./ShortcutEditor";
import { StorageSection } from "./StorageSection";
import { TasksSection } from "./TasksSection";
import { useCompactSettings } from "./use-compact-settings";

export function SettingsDialog({
  repositoryId = LOCAL_REPOSITORY_ID,
  graphId,
  section,
  onSection,
  onClose,
}: {
  repositoryId?: string;
  graphId: string;
  section: SettingsSection;
  onSection: (section: SettingsSection) => void;
  onClose: () => void;
}) {
  const { message } = useI18n();
  const heading = useId();
  const compact = useCompactSettings();
  const showIndex = compact && section === "index";
  const activeSection = section === "index" ? "appearance" : section;
  const activeTab = useRef<HTMLButtonElement>(null);
  const pageHeading = useRef<HTMLHeadingElement>(null);
  const returnSection = useRef(activeSection);
  const navigationSection = compact ? returnSection.current : activeSection;
  const active = SETTINGS_SECTIONS.find((entry) => entry.id === activeSection)!;

  useEffect(() => {
    if (section !== "index") returnSection.current = section;
    if (compact && !showIndex) pageHeading.current?.focus({ preventScroll: true });
  }, [compact, section, showIndex]);

  useEffect(() => {
    const tab = activeTab.current;
    const reveal = () => tab?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    reveal();
    if (!tab?.parentElement || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(reveal);
    observer.observe(tab.parentElement);
    return () => observer.disconnect();
  }, [compact, section]);

  return (
    <Dialog title={message("settings.title")} onClose={onClose} size="settings">
      <div
        className="settings-shell"
        data-view={showIndex ? "index" : "section"}
        data-testid="settings-dialog"
      >
        {compact && !showIndex && (
          <button
            className="settings-back"
            type="button"
            aria-label={message("settings.mobileBack")}
            data-testid="settings-back"
            onClick={() => onSection("index")}
          >
            <ChevronLeftIcon aria-hidden />
          </button>
        )}
        {(!compact || showIndex) && (
          <nav className="settings-nav" aria-label={message("settings.sections")}>
            {SETTINGS_GROUPS.map((group) => (
              <div className="settings-group" key={group.label}>
                <h3>{message(group.label)}</h3>
                <div className="settings-group-links">
                  {group.sections.map((entry) => (
                    <button
                      key={entry.id}
                      type="button"
                      ref={entry.id === navigationSection ? activeTab : undefined}
                      autoFocus={entry.id === navigationSection}
                      className="settings-tab"
                      aria-current={!compact && entry.id === activeSection ? "page" : undefined}
                      aria-controls={!compact ? `${heading}-pane` : undefined}
                      data-destructive={entry.id === "danger" || undefined}
                      data-testid={`settings-tab-${entry.id}`}
                      onClick={() => onSection(entry.id)}
                    >
                      <span className="settings-tab-icon">
                        <entry.icon aria-hidden />
                      </span>
                      <span className="settings-tab-copy">
                        <span>{message(entry.label)}</span>
                        {compact && (
                          <span className="settings-tab-description">
                            {message(entry.mobileDescription)}
                          </span>
                        )}
                      </span>
                      {compact && <ChevronRightIcon className="settings-tab-chevron" aria-hidden />}
                    </button>
                  ))}
                </div>
              </div>
            ))}
          </nav>
        )}
        {!showIndex && (
          <div
            className="settings-pane"
            id={`${heading}-pane`}
            key={activeSection}
            role="region"
            aria-labelledby={heading}
          >
            <header className="settings-page-header">
              <h2 id={heading} ref={pageHeading} tabIndex={compact ? -1 : undefined}>
                {message(active.label)}
              </h2>
              {"description" in active && <p>{message(active.description)}</p>}
            </header>
            <div className="settings-page-content">
              {activeSection === "appearance" && <AppearanceSection />}
              {activeSection === "language" && <LanguageSection />}
              {activeSection === "journal" && <JournalSection />}
              {activeSection === "queries" && <DefaultQueriesSection />}
              {activeSection === "tasks" && <TasksSection />}
              {activeSection === "keyboard" && <ShortcutEditor />}
              {activeSection === "storage" && <StorageSection />}
              {activeSection === "graph" && (
                <GraphSection repositoryId={repositoryId} graphId={graphId} />
              )}
              {activeSection === "danger" && (
                <DangerSection repositoryId={repositoryId} graphId={graphId} />
              )}
            </div>
          </div>
        )}
      </div>
    </Dialog>
  );
}
