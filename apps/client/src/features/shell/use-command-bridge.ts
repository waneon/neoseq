// The bridge commands reach the shell through: overlays it opens, and the
// property and page targets the focused surface has registered.

import { useMemo, useRef } from "react";
import {
  createContextualHandlerRegistry,
  type CommandBridge,
  type PageActions,
} from "../commands/context";
import { type SettingsSection } from "../settings/settings-sections";
import { useLatest } from "../../lib/react";

export function useCommandBridge({
  openPalette,
  openShortcuts,
  openSettings,
  createPage,
}: {
  openPalette: () => void;
  openShortcuts: () => void;
  openSettings: (section?: SettingsSection) => void;
  createPage: () => Promise<void>;
}): CommandBridge {
  const blockProperties = useRef(createContextualHandlerRegistry<(key?: string) => void>());
  const pageProperties = useRef<((key?: string) => void) | null>(null);
  const pageActions = useRef<PageActions | null>(null);
  const createPageRef = useLatest(createPage);

  const bridge = useMemo<CommandBridge>(
    () => ({
      openPalette,
      openShortcuts,
      openSettings,
      createPage: () => void createPageRef.current(),
      // Availability is read when the palette builds its catalog, so moving
      // the caret between blocks does not repaint the shell.
      registerBlockProperties: (handler) => blockProperties.current.register(handler),
      setPageProperties: (handler) => {
        pageProperties.current = handler;
      },
      setPageActions: (actions) => {
        pageActions.current = actions;
      },
      availability: () => ({
        properties:
          blockProperties.current.current() !== undefined || pageProperties.current !== null,
        pageInfo: pageActions.current !== null,
        pageDelete: pageActions.current?.remove !== undefined,
      }),
      requestProperties: (key?: string) => {
        const handler = blockProperties.current.current() ?? pageProperties.current;
        if (!handler) return false;
        handler(key);
        return true;
      },
      requestPageInfo: () => {
        const action = pageActions.current?.info;
        if (!action) return false;
        action();
        return true;
      },
      requestPageDelete: () => {
        const action = pageActions.current?.remove;
        if (!action) return false;
        action();
        return true;
      },
    }),
    [openPalette, openSettings, openShortcuts],
  );
  return bridge;
}
