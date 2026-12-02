import { describe, expect, it } from "vitest";
import {
  initialVimState,
  interpretVimKey,
  normalCaretAfterEdit,
  type VimKey,
  type VimSnapshot,
} from "../../src/features/blocks/editor/vim/engine";

const snapshot = (value: string, selectionStart = 0): VimSnapshot => ({
  value,
  selectionStart,
  selectionEnd: selectionStart,
  editable: true,
});

const bare = (key: string): VimKey => ({
  key,
  shift: false,
  alt: false,
  ctrl: false,
  meta: false,
});

function press(value: VimSnapshot, ...keys: string[]) {
  let last = interpretVimKey(initialVimState(), value, bare(keys[0]));
  for (const key of keys.slice(1)) last = interpretVimKey(last.state, value, bare(key));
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

  it("lets an operator reach the line end that a Normal caret stops before", () => {
    expect(press(snapshot("ab", 1), "d", "l").effects).toEqual(
      press(snapshot("ab", 1), "x").effects,
    );
    expect(press(snapshot("ab", 1), "d", "l").effects[0]).toMatchObject({ from: 1, to: 2 });
    expect(press(snapshot("abcd", 1), "3", "x").effects).toEqual(
      press(snapshot("abcd", 1), "3", "d", "l").effects,
    );
    expect(press(snapshot("ab\n\ncd", 3), "d", "$").effects).toEqual([]);
    expect(press(snapshot("ab", 0), "d", "$").effects[0]).toMatchObject({ from: 0, to: 2 });

    expect(press(snapshot("one two", 4), "w").effects).toEqual([
      { kind: "selection", start: 6, end: 6 },
    ]);
    expect(press(snapshot("one two", 4), "d", "w").effects[0]).toMatchObject({ from: 4, to: 7 });
  });

  it("caps a counted operator's count like a single count", () => {
    expect(press(snapshot("one"), "9", "9", "9", "9", "9", "d", "d").effects).toEqual([
      { kind: "surface", command: { type: "delete-unit", count: 9999 } },
    ]);
    expect(
      press(snapshot("one"), "9", "9", "9", "9", "d", "9", "9", "9", "9", "d").effects,
    ).toEqual([{ kind: "surface", command: { type: "delete-unit", count: 9999 } }]);
    expect(press(snapshot("one"), "2", "d", "3", "d").effects).toEqual([
      { kind: "surface", command: { type: "delete-unit", count: 6 } },
    ]);
  });

  it("lets a pending g take the next key before a count in every mode", () => {
    const lines = { ...snapshot("one"), supportsVisualLine: true };
    expect(press(lines, "g", "2", "g").effects).toEqual([]);
    expect(press(lines, "g", "2", "g").state.prefix).toBe("g");

    const visual = press(lines, "V").state;
    let next = interpretVimKey(visual, lines, bare("g"));
    next = interpretVimKey(next.state, lines, bare("2"));
    expect(next.state).toMatchObject({ mode: "visual-line", prefix: null, count: "" });
    next = interpretVimKey(next.state, lines, bare("g"));
    expect(next.effects).toEqual([]);
    expect(next.state.prefix).toBe("g");
  });

  it("treats D and C as d$ and c$, counts and empty lines included", () => {
    const twoLines = snapshot("ab\ncd\nef", 1);
    expect(press(twoLines, "2", "D").effects).toEqual(press(twoLines, "2", "d", "$").effects);
    expect(press(twoLines, "2", "D").effects[0]).toMatchObject({ from: 1, to: 5 });

    const emptyLine = snapshot("ab\n\ncd", 3);
    for (const keys of [["C"], ["c", "$"]]) {
      const changed = press(emptyLine, ...keys);
      expect(changed.state.mode).toBe("insert");
      expect(changed.effects).toEqual([]);
    }
  });
});
