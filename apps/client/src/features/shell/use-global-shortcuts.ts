// The application's keyboard shortcuts, arbitrated in one window listener.

import { useEffect } from "react";
import { type CommandBridge } from "../commands/context";
import { isTextEntry } from "../commands/keys";
import {
  bindingMatches,
  matchShortcut,
  useShortcutBindings,
  type ShortcutHandler,
} from "../commands/shortcuts";
import { useNotify } from "../notify/context";
import { runHistory } from "../commands/catalog";
import { useI18n } from "../../i18n";
import { useHistoryActions } from "../history/context";

export function useGlobalShortcuts({
  overlayOpen,
  settingsOpen,
  bridge,
  openPalette,
  openShortcuts,
  toggleRail,
  openSettings,
  closeSettings,
}: {
  /** A palette, sheet or dialog is up and owns the keyboard. */
  overlayOpen: boolean;
  settingsOpen: boolean;
  bridge: CommandBridge;
  openPalette: () => void;
  openShortcuts: () => void;
  toggleRail: () => void;
  openSettings: () => void;
  closeSettings: () => void;
}): void {
  const notify = useNotify();
  const { message } = useI18n();
  const bindings = useShortcutBindings();
  const history = useHistoryActions();

  // One listener, one arbitration order — and one more rule than before: a modal
  // surface owns the keyboard while it is up. Opening the palette over a
  // focus-trapping dialog would leave the palette's own input unable to keep
  // focus, so the global layer stands down instead of racing it.
  useEffect(() => {
    const undo = (redo: boolean) =>
      void runHistory(history, notify, message, redo, { kind: "global-shortcut" });
    const handlers: ShortcutHandler[] = [
      { binding: bindings.palette, run: openPalette },
      { binding: bindings.shortcuts, run: openShortcuts },
      { binding: bindings.sidebar, run: toggleRail },
      { binding: bindings.settings, run: () => openSettings() },
    ];
    const onKeyDown = (event: KeyboardEvent) => {
      if (overlayOpen) {
        // The one binding that still answers while Settings is up: pressing it
        // again shuts the thing it opened, which is what a toggle owes the user.
        if (settingsOpen) {
          const closing = matchShortcut(event, [
            { binding: bindings.settings, run: closeSettings },
          ]);
          if (closing) {
            event.preventDefault();
            closing.run(event);
          }
        }
        return;
      }
      // Printing is the browser's established Mod+P action. We only claim the
      // chord when the current page or focused block has a real property target.
      if (bindingMatches(event, bindings.properties)) {
        if (bridge.requestProperties()) event.preventDefault();
        return;
      }
      const handler = matchShortcut(event, handlers);
      if (handler) {
        event.preventDefault();
        handler.run(event);
        return;
      }
      // Undo/redo stay outside text fields: inside one, the platform's own text
      // undo is what a user editing a page title or a property value expects.
      // The outline's textarea is the exception and handles the document undo
      // itself, because there its text edits *are* the document.
      if (isTextEntry(event.target)) return;
      const history = matchShortcut(event, [
        { binding: bindings.undo, run: () => undo(false) },
        { binding: bindings.redo, run: () => undo(true) },
      ]);
      if (history) {
        event.preventDefault();
        history.run(event);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    bindings,
    bridge,
    closeSettings,
    message,
    notify,
    openSettings,
    openPalette,
    openShortcuts,
    overlayOpen,
    settingsOpen,
    toggleRail,
    history,
  ]);
}
