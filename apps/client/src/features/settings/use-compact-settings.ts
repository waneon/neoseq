import { useSyncExternalStore } from "react";

const COMPACT_SETTINGS = "(max-width: 600px)";

function subscribe(listener: () => void) {
  const media = window.matchMedia(COMPACT_SETTINGS);
  media.addEventListener("change", listener);
  return () => media.removeEventListener("change", listener);
}

function snapshot() {
  return window.matchMedia(COMPACT_SETTINGS).matches;
}

/**
 * Whether Settings is laid out as an index of sections and one section at a
 * time, as on a phone, rather than as a sidebar beside the open section.
 */
export function useCompactSettings(): boolean {
  return useSyncExternalStore(subscribe, snapshot, () => false);
}
