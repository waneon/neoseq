// The settings dialog as URL state.

import { useCallback } from "react";
import { useSearchParams } from "react-router";
import {
  isSettingsSection,
  type SettingsSection,
  SETTINGS_PARAM,
} from "../settings/settings-sections";

export function useSettingsRoute(onOpen: () => void) {
  const [searchParams, setSearchParams] = useSearchParams();
  // The open settings section lives in the URL, so the browser's own Back closes
  // the dialog and a link can point straight at one section.
  const settingsParam = searchParams.get(SETTINGS_PARAM);
  const settingsSection = isSettingsSection(settingsParam) ? settingsParam : null;

  const openSettings = useCallback(
    (
      section: SettingsSection = window.matchMedia("(max-width: 600px)").matches
        ? "index"
        : "appearance",
    ) => {
      onOpen();
      const next = new URLSearchParams(searchParams);
      const wasOpen = next.has(SETTINGS_PARAM);
      next.set(SETTINGS_PARAM, section);
      // Opening pushes, so Back closes the dialog. Moving between its sections
      // replaces, so Back does not have to walk back out through every section
      // the user glanced at on the way.
      setSearchParams(next, wasOpen ? { replace: true } : undefined);
    },
    [searchParams, setSearchParams],
  );

  const closeSettings = useCallback(() => {
    const next = new URLSearchParams(searchParams);
    next.delete(SETTINGS_PARAM);
    setSearchParams(next, { replace: true });
  }, [searchParams, setSearchParams]);
  return { settingsSection, openSettings, closeSettings };
}
