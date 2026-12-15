// The property picker's stages, catalog, and writes, without a picker.

import { describe, expect, it } from "vitest";
import { EMPTY_SNAPSHOT, type PropertyField } from "../../src/core-port/snapshot";
import { propertyCandidates } from "../../src/features/properties/picker-candidates";
import { chosenStage, previousStage, typedStage } from "../../src/features/properties/picker-stage";
import { cardinalityIn, momentWrite } from "../../src/features/properties/picker-writes";
import { pageValueLabel } from "../../src/features/properties/property-display";
import type { MessageFunction } from "../../src/i18n";

const message = ((key: string, values?: Record<string, unknown>) =>
  values ? `${key}:${JSON.stringify(values)}` : key) as MessageFunction;
const today = "2026-12-01";

const effort: PropertyField = {
  key: "user.effort",
  value_type: "number",
  cardinality: "set",
  values: [{ type: "number", value: 3 }],
};

describe("picker stages", () => {
  it("opens a known property on its value and an unknown one on its type", () => {
    expect(chosenStage("user.effort", [effort], "effort", today)).toEqual({
      kind: "value",
      key: "user.effort",
      valueType: "number",
      draft: { type: "number", value: 3 },
    });
    expect(chosenStage("user.mood", [], "mood", today)).toEqual({ kind: "type", name: "mood" });
  });

  it("returns a property being created to its name, keeping a draft that still fits", () => {
    const named = {
      kind: "type" as const,
      name: "Mood",
      draft: { type: "string" as const, value: "ok" },
    };
    const valued = typedStage(named, "string", today);
    expect(valued).toMatchObject({ key: "user.mood", draft: { value: "ok" }, customName: "Mood" });
    expect(previousStage(valued)).toEqual({
      kind: "type",
      name: "Mood",
      draft: { type: "string", value: "ok" },
    });
    expect(typedStage(named, "number", today)).toMatchObject({ draft: { type: "number" } });
  });
});

describe("picker writes", () => {
  it("reads one cardinality per key, the field's before the registry's", () => {
    expect(cardinalityIn([effort], "user.effort")).toBe("set");
    expect(cardinalityIn([], "user.effort")).toBe("single");
  });

  it("writes a moment and its time together, leaving an untouched recurrence alone", () => {
    const owner = { kind: "page", id: "home" } as const;
    const planned = momentWrite({
      owner,
      bag: [],
      key: "builtin.task-deadline",
      date: "2026-12-02",
      time: null,
      repeat: undefined,
      writeTarget: "page",
    });
    expect(planned).toEqual({
      command: {
        type: "set_properties",
        owner,
        changes: [
          { key: "builtin.task-deadline", value: { type: "date", value: "2026-12-02" } },
          { key: "builtin.task-deadline-time", value: null },
        ],
      },
    });
  });

  it("makes a block an open task with its first date, and only then", () => {
    const owner = { kind: "block", owner: { kind: "page", id: "home" }, id: "b1" } as const;
    const field = (key: string, type: "string" | "date", value: string): PropertyField => ({
      key,
      value_type: type,
      cardinality: "single",
      values: [{ type, value }],
    });
    const changedKeys = (bag: PropertyField[], writeTarget: "block" | "page" | "tag_default") => {
      const planned = momentWrite({
        owner,
        bag,
        key: "builtin.task-scheduled",
        date: "2026-12-02",
        time: null,
        repeat: undefined,
        writeTarget,
      });
      return "command" in planned && planned.command.type === "set_properties"
        ? planned.command.changes.map((change) => [change.key, change.value?.value ?? null])
        : planned;
    };
    const dated = [
      ["builtin.task-scheduled", "2026-12-02"],
      ["builtin.task-scheduled-time", null],
    ];

    expect(changedKeys([effort], "block")).toEqual([...dated, ["builtin.task-status", "todo"]]);
    // A status the block already has is the user's, settled or not.
    expect(changedKeys([field("builtin.task-status", "string", "done")], "block")).toEqual(dated);
    // A block dated without a status stays that way through later date edits.
    for (const key of ["builtin.task-scheduled", "builtin.task-deadline"]) {
      expect(changedKeys([field(key, "date", "2026-11-30")], "block")).toEqual(dated);
    }
    expect(changedKeys([], "tag_default")).toEqual(dated);
  });

  it("offers to create a bare name as a user property", () => {
    const candidates = propertyCandidates({
      bag: [effort],
      query: "mood",
      writeTarget: "page",
      displayName: (key) => key,
      compare: (left, right) => left.localeCompare(right),
    });
    expect(candidates.at(-1)).toEqual({ key: "user.mood", existing: false, create: true });
  });
});

describe("a page-valued property", () => {
  it("names a page the snapshot has not loaded by its directory title", () => {
    const snapshot = {
      ...EMPTY_SNAPSHOT,
      page_directory: [
        { id: "p1", title: "Plans", journal_date: null, deleted: false },
        { id: "p2", title: "Old", journal_date: null, deleted: true },
      ],
    };
    expect(pageValueLabel(snapshot, "p1", message)).toBe("Plans");
    expect(pageValueLabel(snapshot, "p2", message)).toBe('properties.deleted:{"name":"Old"}');
  });
});
