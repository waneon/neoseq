// The browser half of dragging an item into a new place in a list.
//
// Every reorderable list holds the item in the reader's hand and the gap it
// would drop into in React state, where a drop can read them; the drag payload
// only exists to make the gesture real to the browser. The arithmetic of where
// the item lands belongs to `entities/ordering`.

import { useState, type DragEvent } from "react";
import type { SeamSide } from "../entities/ordering";

/** Starts a move gesture on the dragged element. */
export function beginMove(event: DragEvent<HTMLElement>, label: string): void {
  event.dataTransfer.setData("text/plain", label);
  event.dataTransfer.effectAllowed = "move";
}

/** Lets the element under the pointer take the drop as a move. */
export function acceptMove(event: DragEvent<HTMLElement>): void {
  event.preventDefault();
  event.dataTransfer.dropEffect = "move";
}

/** Which half of the element under the pointer the drag is over. */
export function pointerSide(event: DragEvent<HTMLElement>): SeamSide {
  const box = event.currentTarget.getBoundingClientRect();
  return event.clientY < box.top + box.height / 2 ? "before" : "after";
}

export interface ReorderDrag<Carried, Seam> {
  /** What the reader is holding, or `null` between gestures. */
  carried: Carried | null;
  /** Where it would land if released now. */
  seam: Seam | null;
  start(carried: Carried): void;
  aim(seam: Seam): void;
  /** The pointer left every place that takes the drop. */
  lose(): void;
  end(): void;
  /** Ends the gesture, handing what was carried and where to `place` when it has a place. */
  drop(place: (carried: Carried, seam: Seam) => void): void;
}

/** One reorder gesture: the item in hand and the gap it would drop into. */
export function useReorderDrag<Carried, Seam>(): ReorderDrag<Carried, Seam> {
  const [state, setState] = useState<{ carried: Carried; seam: Seam | null } | null>(null);
  return {
    carried: state?.carried ?? null,
    seam: state?.seam ?? null,
    start: (carried) => setState({ carried, seam: null }),
    aim: (seam) => setState((current) => (current ? { ...current, seam } : null)),
    lose: () => setState((current) => (current ? { ...current, seam: null } : null)),
    end: () => setState(null),
    drop: (place) => {
      if (state?.seam != null) place(state.carried, state.seam);
      setState(null);
    },
  };
}
