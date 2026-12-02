import { describe, expect, it } from "vitest";
import {
  initialVimState,
  interpretVimKey,
  normalCaretAfterEdit,
  type VimSnapshot,
} from "../../src/features/blocks/editor/vim/engine";

const snapshot = (value: string, selectionStart = 0): VimSnapshot => ({
  value,
  selectionStart,
  selectionEnd: selectionStart,
  editable: true,
});

function press(value: VimSnapshot, ...keys: string[]) {
  let last = interpretVimKey(initialVimState(), value, {
    key: keys[0],
    shift: false,
    alt: false,
    ctrl: false,
    meta: false,
  });
  for (const key of keys.slice(1)) {
    last = interpretVimKey(last.state, value, {
      key,
      shift: false,
      alt: false,
      ctrl: false,
      meta: false,
    });
  }
  return last;
}

describe("Vim engine rules shared across commands", () => {
  it("rests a Normal caret on its line's last grapheme after an edit", () => {
    expect(press(snapshot("ab\ncd", 1), "x").effects[0]).toMatchObject({
      from: 1,
      to: 2,
      selectionStart: 0,
    });
    expect(press(snapshot("ab\ncd", 1), "D").effects[0]).toMatchObject({ selectionStart: 0 });
    expect(normalCaretAfterEdit("ab\n", 3)).toBe(3);
    expect(normalCaretAfterEdit("ab", 2)).toBe(1);
    expect(normalCaretAfterEdit("", 0)).toBe(0);
  });
});
