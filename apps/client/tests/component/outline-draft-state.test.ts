import { beforeEach, describe, expect, it } from "vitest";
import { projectBuffer, projectContent } from "../../src/features/blocks/editor/content-buffer";
import {
  initialOutlineDraftState as initialInteraction,
  applyOutlineDraftAction,
  type OutlineDraftAction,
  type OutlineDraftState,
} from "../../src/features/outline/draft-state";

import { ContentSessions } from "../../src/features/blocks/editor/content-session";
const owner = { kind: "page", id: "page-1" } as const;
let sessions: ContentSessions;
let initialOutlineDraftState: OutlineDraftState;
beforeEach(() => {
  sessions = new ContentSessions();
  initialOutlineDraftState = { ...initialInteraction, buffers: sessions.buffers(owner) };
});
function outlineDraftReducer(
  state: OutlineDraftState,
  action: OutlineDraftAction,
): OutlineDraftState {
  const next = applyOutlineDraftAction(state, sessions, owner, action);
  const buffers = sessions.buffers(owner);
  return next === state && buffers === state.buffers ? state : { ...next, buffers };
}

describe("outline draft state", () => {
  it("lets a created row continue as its block and renames what was placed after it", () => {
    const first = {
      kind: "insert" as const,
      blockId: "provisional:1",
      anchorId: "block-1",
      mode: "sibling" as const,
      created: { markdown: "", pageReferences: [] },
    };
    const second = {
      kind: "insert" as const,
      blockId: "provisional:2",
      anchorId: "provisional:1",
      mode: "sibling" as const,
      created: { markdown: "", pageReferences: [] },
    };
    let state = outlineDraftReducer(initialOutlineDraftState, {
      type: "enqueue",
      operation: first,
    });
    state = outlineDraftReducer(state, { type: "enqueue", operation: second });
    state = outlineDraftReducer(state, {
      type: "created",
      reservation: "provisional:1",
      blockId: "block-2",
    });

    expect(state.pendingOperations).toEqual([{ ...second, anchorId: "block-2" }]);
  });

  it("keeps baseline creation and generated closer provenance in one edit", () => {
    const marker = { offset: 4, opener: "[", closer: "]" };
    const state = outlineDraftReducer(initialOutlineDraftState, {
      type: "edit",
      id: "block-1",
      value: "[text]",
      baselineIfAbsent: "text",
      autoClosers: [marker],
    });

    expect(projectBuffer(state.buffers.get("block-1")!, []).markdown).toBe("[text]");
    expect(projectContent(state.buffers.get("block-1")!.source, []).markdown).toBe("text");
    expect(state.autoClosers.get("block-1")).toEqual([marker]);
  });

  it("abandons a failed creation with every row placed after it, and nothing else", () => {
    const creation = (blockId: string, anchorId: string) => ({
      kind: "insert" as const,
      blockId,
      anchorId,
      mode: "sibling" as const,
      created: { markdown: "", pageReferences: [] },
    });
    let state = outlineDraftReducer(initialOutlineDraftState, {
      type: "edit",
      id: "block-1",
      value: "kept",
      baselineIfAbsent: "",
    });
    for (const operation of [
      creation("provisional:1", "block-1"),
      creation("provisional:2", "provisional:1"),
      creation("provisional:3", "block-1"),
    ]) {
      state = outlineDraftReducer(state, { type: "enqueue", operation });
    }
    state = outlineDraftReducer(state, {
      type: "edit",
      id: "provisional:2",
      value: "lost",
    });
    state = outlineDraftReducer(state, { type: "abandon", blockIds: ["provisional:1"] });

    expect(
      state.pendingOperations.map((operation) => operation.kind !== "merge" && operation.blockId),
    ).toEqual(["provisional:3"]);
    expect(projectBuffer(state.buffers.get("block-1")!, []).markdown).toBe("kept");
    expect(state.buffers.has("provisional:2")).toBe(false);
  });

  it("owns the merged target draft until acknowledgement or failure", () => {
    const operation = {
      kind: "merge" as const,
      id: "merge-1",
      sourceId: "block-2",
      targetId: "block-1",
      merged: { markdown: "headtail", pageReferences: [] },
      joinCaret: 4,
    };
    const pending = outlineDraftReducer(initialOutlineDraftState, {
      type: "enqueue",
      operation,
    });
    expect(projectBuffer(pending.buffers.get("block-1")!, []).markdown).toBe("headtail");
    expect(projectContent(pending.buffers.get("block-1")!.source, []).markdown).toBe("headtail");

    const typed = outlineDraftReducer(pending, {
      type: "edit",
      id: "block-1",
      value: "headtail!",
    });
    const completed = outlineDraftReducer(typed, { type: "complete-merge", id: "merge-1" });
    expect(completed.pendingOperations).toEqual([]);
    expect(projectBuffer(completed.buffers.get("block-1")!, []).markdown).toBe("headtail!");
    expect(projectContent(completed.buffers.get("block-1")!.source, []).markdown).toBe("headtail");

    const failed = outlineDraftReducer(pending, { type: "fail-merge", id: "merge-1" });
    expect(failed.pendingOperations).toEqual([]);
    expect(failed.buffers.has("block-1")).toBe(false);
  });

  it("renames a merge queued behind a provisional source", () => {
    let state = outlineDraftReducer(initialOutlineDraftState, {
      type: "enqueue",
      operation: {
        kind: "insert",
        blockId: "provisional:1",
        anchorId: "block-1",
        mode: "sibling",
        created: { markdown: "", pageReferences: [] },
      },
    });
    state = outlineDraftReducer(state, {
      type: "enqueue",
      operation: {
        kind: "merge",
        id: "merge-1",
        sourceId: "provisional:1",
        targetId: "block-1",
        merged: { markdown: "head", pageReferences: [] },
        joinCaret: 4,
      },
    });
    state = outlineDraftReducer(state, {
      type: "created",
      reservation: "provisional:1",
      blockId: "block-2",
    });

    expect(state.pendingOperations).toEqual([
      expect.objectContaining({ kind: "merge", sourceId: "block-2", targetId: "block-1" }),
    ]);
  });
});
