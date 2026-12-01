// The compact navigation drawer as a temporary layer with one focus owner.

import type { RefObject } from "react";
import { useEffect } from "react";

/**
 * While the drawer is open, focus starts in it, Tab cycles within it and Escape
 * closes it; closing returns focus to where it was unless the drawer's own
 * action has claimed it.
 */
export function useDrawerFocus(
  open: boolean,
  drawerRef: RefObject<HTMLElement | null>,
  onClose: () => void,
): void {
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement;
    const drawer = drawerRef.current;
    if (!drawer) return;
    const focusable = () =>
      [...drawer.querySelectorAll<HTMLElement>("a[href], button:not(:disabled), input")].filter(
        (element) => element.getClientRects().length > 0,
      );
    focusable()[0]?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      // A dismissed overlay can unmount before this event reaches document.
      if (
        event.defaultPrevented ||
        (event.target instanceof Element &&
          event.target.closest('[role="dialog"], [role="menu"]')) ||
        document.querySelector('[role="dialog"], [role="menu"]')
      )
        return;
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
      } else if (event.key === "Tab") {
        const targets = focusable();
        const first = targets[0];
        const last = targets.at(-1);
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last?.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first?.focus();
        }
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      // Return focus only if nothing the drawer opened has claimed it.
      const owner = document.activeElement;
      const unclaimed = !owner || owner === document.body || drawer.contains(owner);
      if (unclaimed && previous instanceof HTMLElement && previous.isConnected) previous.focus();
    };
  }, [drawerRef, onClose, open]);
}
