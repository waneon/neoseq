// Visual Line: linewise intents over the host's structural selection.

import {
  handled,
  passed,
  surfaceEffect,
  type VimInterpretation,
  type VimVisualLineCommand,
} from "./effects";
import { commandCount, countDigit, isEscape, motionKey, passesThrough, type VimKey } from "./keys";
import { normalState, visualLineState, type VimState } from "./state";

function finish(action: "cancel" | "delete" | "indent" | "outdent"): VimInterpretation {
  return handled(normalState(), [surfaceEffect({ type: "visual-line", action })]);
}

function stay(command?: VimVisualLineCommand): VimInterpretation {
  return handled(visualLineState(), command ? [surfaceEffect(command)] : []);
}

export function interpretVisualLine(state: VimState, key: VimKey): VimInterpretation {
  if (isEscape(key) || key.key === "V") return finish("cancel");
  if (passesThrough(key)) return passed(state);
  // As in Normal mode, a pending `g` takes the next key before a count can:
  // `g2g` is no command.
  if (state.prefix === "g") {
    return key.key === "g" ? stay({ type: "visual-line", action: "edge", edge: "first" }) : stay();
  }
  const counted = countDigit(state, key);
  if (counted) return handled(counted);

  const count = commandCount(state);
  const motion = motionKey(key.key);
  if (key.key === "g") return handled({ ...state, prefix: "g" });
  if (key.key === "G") return stay({ type: "visual-line", action: "edge", edge: "last" });
  if (motion === "j") return stay({ type: "visual-line", action: "move", direction: 1, count });
  if (motion === "k") return stay({ type: "visual-line", action: "move", direction: -1, count });
  if (key.key === "d" || key.key === "x" || key.key === "Delete" || key.key === "Backspace") {
    return finish("delete");
  }
  if (key.key === ">" || (key.key === "Tab" && !key.shift)) return finish("indent");
  if (key.key === "<" || (key.key === "Tab" && key.shift)) return finish("outdent");

  // Unsupported linewise commands remain inside Visual Line without falling
  // through to the tree's non-modal selection grammar.
  return stay();
}
