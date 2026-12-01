import {
  blockCompletionReducer,
  type BlockCompletion,
  type BlockCompletionState,
} from "../blocks/editor/BlockCompletions";
import type { Anchor } from "@/ui/anchored";
import type { Command } from "../../core-port/commands";
import type { DropTarget } from "./selection";

export interface PropertyRequest {
  blockId: string;
  key?: string;
  anchor: Anchor;
  selection?: { start: number; end: number };
  commandPrefix?: Command;
}

export interface TagRequest {
  blockId: string;
  anchor: Anchor;
}

export type OutlineOverlay =
  | BlockCompletionState
  | { kind: "property"; request: PropertyRequest }
  | { kind: "tag"; request: TagRequest }
  | { kind: "menu"; blockId: string; anchor: Anchor };

export type OverlayAction =
  | { type: "open"; overlay: Exclude<OutlineOverlay, { kind: "none" }> }
  | { type: "close"; kind?: OutlineOverlay["kind"] }
  | { type: "set-completion"; overlay: BlockCompletion | null }
  | { type: "activate"; kind: "slash" | "hash" | "page"; index: number }
  /** A block known by its reservation was created: whatever is open on it follows. */
  | { type: "rename-block"; from: string; to: string };

export function overlayReducer(state: OutlineOverlay, action: OverlayAction): OutlineOverlay {
  switch (action.type) {
    case "open":
      return action.overlay;
    case "close":
      return action.kind === undefined || state.kind === action.kind ? { kind: "none" } : state;
    case "set-completion":
      if (action.overlay) return action.overlay;
      return state.kind === "slash" || state.kind === "hash" || state.kind === "page"
        ? blockCompletionReducer(state, { type: "set", completion: null })
        : state;
    case "activate":
      return state.kind === "slash" || state.kind === "hash" || state.kind === "page"
        ? blockCompletionReducer(state, action)
        : state;
    case "rename-block":
      switch (state.kind) {
        case "slash":
        case "hash":
        case "page":
          return state.request.blockId === action.from
            ? blockCompletionReducer(state, {
                type: "replace-block",
                from: action.from,
                to: action.to,
              })
            : state;
        case "property":
        case "tag":
          return state.request.blockId === action.from
            ? ({ ...state, request: { ...state.request, blockId: action.to } } as OutlineOverlay)
            : state;
        case "menu":
          return state.blockId === action.from ? { ...state, blockId: action.to } : state;
        default:
          return state;
      }
  }
}

export type VisibleDropTarget = DropTarget & { top: number };
export type PointerGesture =
  { kind: "idle" } | { kind: "selecting" } | { kind: "dragging"; drop: VisibleDropTarget | null };

export type PointerGestureAction =
  | { type: "select" }
  | { type: "drag" }
  | { type: "drop"; target: VisibleDropTarget | null }
  | { type: "end" };

export function pointerGestureReducer(
  state: PointerGesture,
  action: PointerGestureAction,
): PointerGesture {
  switch (action.type) {
    case "select":
      return { kind: "selecting" };
    case "drag":
      return { kind: "dragging", drop: null };
    case "drop":
      return state.kind === "dragging" ? { ...state, drop: action.target } : state;
    case "end":
      return { kind: "idle" };
  }
}
