// Key classification and count parsing.

import type { VimState } from "./state";

export interface VimKey {
  key: string;
  shift: boolean;
  alt: boolean;
  ctrl: boolean;
  meta: boolean;
}

export function isEscape(key: VimKey): boolean {
  return key.key === "Escape" || (key.ctrl && key.key === "[");
}

export function isRedo(key: VimKey): boolean {
  return key.ctrl && !key.meta && !key.alt && key.key.toLowerCase() === "r";
}

/**
 * Keys Vim never owns: the context menu, and modifier chords that keep their
 * application and browser arbitration. Vim owns bare keys and Shift variants.
 */
export function passesThrough(key: VimKey): boolean {
  if (key.key === "ContextMenu" || (key.shift && key.key === "F10")) return true;
  return key.ctrl || key.meta || key.alt;
}

/** Arrow and editing keys spelled as the Vim motion they stand for. */
export function motionKey(key: string): string {
  switch (key) {
    case "ArrowLeft":
    case "Backspace":
      return "h";
    case "ArrowDown":
    case "Enter":
      return "j";
    case "ArrowUp":
      return "k";
    case "ArrowRight":
      return "l";
    case "Home":
      return "0";
    case "End":
      return "$";
    default:
      return key;
  }
}

/** The largest count a command repeats by, however its counts were typed. */
const MAX_COUNT = 9999;
const COUNT_DIGITS = String(MAX_COUNT).length;

/** The state with `key` appended to its count, or null when `key` is no count digit. */
export function countDigit(state: VimState, key: VimKey): VimState | null {
  const digit = /^[1-9]$/.test(key.key) || (key.key === "0" && state.count.length > 0);
  if (!digit) return null;
  return { ...state, count: `${state.count}${key.key}`.slice(0, COUNT_DIGITS) };
}

/**
 * The repeat count of the command `state` completes. A count typed before an
 * operator multiplies the one typed after it, as in `2d3w`, and the product
 * keeps the same ceiling as either count alone.
 */
export function commandCount(state: VimState): number {
  const typed = state.count ? Number.parseInt(state.count, 10) : 1;
  return Math.max(1, Math.min(state.operatorCount * typed, MAX_COUNT));
}
