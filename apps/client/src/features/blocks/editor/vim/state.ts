// Modal grammar state and the snapshot of text the interpreter reads.
//
// Every mode transition builds its next state here, so a command never
// carries a stale count, operator or prefix into the mode it enters.

export type VimMode = "normal" | "insert" | "operator-pending" | "visual-line";
export type VimOperator = "delete" | "change" | "indent" | "outdent";
export type VimTextObjectModifier = "inner" | "around";

export interface VimState {
  mode: VimMode;
  count: string;
  operator: VimOperator | null;
  operatorCount: number;
  textObject: VimTextObjectModifier | null;
  prefix: "g" | null;
  /** Logical column retained across vertical motion. */
  desiredColumn: number | null;
}

export interface VimSnapshot {
  value: string;
  selectionStart: number;
  selectionEnd: number;
  editable: boolean;
  /** Whether this host can turn a linewise selection into structural units. */
  supportsVisualLine?: boolean;
  /** Whether word motions may continue through adjacent text units. */
  supportsCrossBlockWords?: boolean;
}

export function initialVimState(mode: VimMode = "normal"): VimState {
  return {
    mode,
    count: "",
    operator: null,
    operatorCount: 1,
    textObject: null,
    prefix: null,
    desiredColumn: null,
  };
}

export function normalState(desiredColumn: number | null = null): VimState {
  return { ...initialVimState(), desiredColumn };
}

export function insertState(): VimState {
  return initialVimState("insert");
}

export function visualLineState(): VimState {
  return initialVimState("visual-line");
}

export function operatorPendingState(operator: VimOperator, count: number): VimState {
  return { ...initialVimState("operator-pending"), operator, operatorCount: count };
}

/** The caret the interpreter acts from: the selection start, inside the text. */
export function caretOf(snapshot: VimSnapshot): number {
  return Math.max(0, Math.min(snapshot.selectionStart, snapshot.value.length));
}
