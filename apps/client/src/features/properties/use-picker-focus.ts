// Where focus goes as the property picker changes stage, and how pressing its
// invoking control again starts it over.

import { useEffect, type RefObject } from "react";
import type { Anchor } from "@/ui/anchored";
import { isTouch } from "@/ui/input-modality";
import { useLatest } from "../../lib/react";
import type { PickerStage } from "./picker-stage";

/** The first control a value editor without a typed field can take focus on. */
const FIRST_VALUE_CONTROL =
  '.property-picker-list [role="option"]:not([disabled]), .property-picker-value input:not([disabled]), .property-picker-value button:not([disabled])';

/**
 * Each stage owns focus as it arrives. On touch, a list of choices waits for a
 * tap rather than raising the keyboard over itself; only a field that is typed
 * into takes focus.
 */
export function useStageFocus(
  stage: PickerStage["kind"],
  refs: {
    panel: RefObject<HTMLElement | null>;
    search: RefObject<HTMLElement | null>;
    name: RefObject<HTMLElement | null>;
  },
): void {
  const { panel, search, name } = refs;
  useEffect(() => {
    if (stage === "property") {
      if (!isTouch()) search.current?.focus({ preventScroll: true });
      return;
    }
    if (stage === "type") {
      name.current?.focus({ preventScroll: true });
      return;
    }
    if (panel.current?.contains(document.activeElement)) return;
    if (isTouch()) {
      panel.current?.focus({ preventScroll: true });
      return;
    }
    // Choice-only value editors have no autofocus input. The new stage owns
    // focus immediately; closing menus preserve that explicit transfer.
    panel.current?.querySelector<HTMLElement>(FIRST_VALUE_CONTROL)?.focus({ preventScroll: true });
  }, [name, panel, search, stage]);
}

/**
 * Pressing the control that opened the picker again starts it over where it
 * opened, unless a write is in flight.
 */
export function useRestartFromAnchor(anchor: Anchor, restart: () => void): void {
  const latest = useLatest(restart);
  useEffect(() => {
    const invoking = anchor?.geometry.kind === "element" ? anchor.geometry.element : null;
    if (!invoking) return;
    const onClick = () => latest.current();
    invoking.addEventListener("click", onClick);
    return () => invoking.removeEventListener("click", onClick);
  }, [anchor, latest]);
}
