// A result edit's save transitions, without React.

import { describe, expect, it } from "vitest";
import {
  saveFailed,
  saveSettled,
  saveStarted,
  sameEditTarget,
  type MarkdownEdit,
} from "../../src/features/query/edit-session";

const block = { kind: "block", owner: { kind: "page", id: "p" }, id: "b" } as const;
const edit = {
  phase: "markdown",
  binding: { kind: "markdown", block },
  origin: { row: { key: "block:page:p:b", values: {}, fields: {} } },
  anchor: {} as MarkdownEdit["anchor"],
  content: {} as MarkdownEdit["content"],
  composing: false,
  completing: false,
  autoClosers: [],
  saving: false,
  closeAfterSave: false,
  error: null,
} satisfies MarkdownEdit;

describe("a result edit's save", () => {
  it("closes after a requested close only when no newer input arrived", () => {
    const saving = saveStarted(edit, true);
    expect(saving).toMatchObject({ saving: true, closeAfterSave: true });
    expect(saveSettled(saving, false)).toBeNull();
    expect(saveSettled(saving, true)).toMatchObject({ saving: false });
  });

  it("keeps a rejected draft open with its reason", () => {
    expect(saveFailed(saveStarted(edit, true), "offline")).toMatchObject({
      saving: false,
      closeAfterSave: false,
      error: "offline",
    });
  });

  it("applies a settlement only to the edit that started it", () => {
    expect(sameEditTarget(edit, edit)).toBe(true);
    expect(sameEditTarget({ ...edit, origin: { ...edit.origin } }, edit)).toBe(false);
    expect(sameEditTarget(null, edit)).toBe(false);
  });
});
