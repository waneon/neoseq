// A tab without the lease shows what the holder saves and takes over when it leaves.

import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { findPage } from "../../src/core-port/snapshot";
import type { GraphSession } from "../../src/core-port/session";
import { MemoryGraphStore, WasmTestPort } from "./wasm-test-port";

const owner = { kind: "page", id: "home" } as const;
const originalLocks = navigator.locks;
const sessions: GraphSession[] = [];

beforeEach(() => {
  Object.defineProperty(navigator, "locks", { configurable: true, value: undefined });
});

afterEach(async () => {
  await Promise.all(sessions.splice(0).map((session) => session.close()));
  Object.defineProperty(navigator, "locks", { configurable: true, value: originalLocks });
});

/** A fresh module graph stands in for another tab with its own lease table. */
async function openInAnotherTab(store: MemoryGraphStore, port = new WasmTestPort(store)) {
  vi.resetModules();
  const { GraphSession } = await import("../../src/core-port/session");
  const session = new GraphSession("follow-graph", port);
  sessions.push(session);
  await session.open();
  return { session, port };
}

const texts = (session: GraphSession) =>
  findPage(session.getState().snapshot, "home")?.blocks.map((block) => block.markdown);

it("follows the holder's saves and takes the lease when the holder closes", async () => {
  const store = new MemoryGraphStore();
  const { session: writer } = await openInAnotherTab(store);
  await writer.execute({ type: "ensure_page", page_id: "home", title: "Home" });
  const { session: reader } = await openInAnotherTab(store);
  expect(reader.getState().readonlyReason).toBe("lease");
  await reader.hydrateOutline(owner);

  await writer.execute({ type: "insert_block", owner, parent: null, index: 0, markdown: "saved" });
  await vi.waitFor(() => expect(texts(reader)).toEqual(["saved"]));

  await writer.close();
  await vi.waitFor(() => expect(reader.getState().readonlyReason).toBeNull(), { timeout: 3_000 });
  await reader.execute({ type: "insert_block", owner, parent: null, index: 1, markdown: "mine" });
  expect(texts(reader)).toEqual(["saved", "mine"]);
});

it("gives up the lease when the follower cannot reopen the graph to take over", async () => {
  const store = new MemoryGraphStore();
  const { session: writer } = await openInAnotherTab(store);
  const failing = new WasmTestPort(store);
  const { session: reader } = await openInAnotherTab(store, failing);
  vi.spyOn(failing, "openGraph").mockRejectedValue(new Error("storage is gone"));

  await writer.close();
  await vi.waitFor(() => expect(reader.getState().status).toBe("error"), { timeout: 3_000 });
  const { session: next } = await openInAnotherTab(store);
  await vi.waitFor(() => expect(next.getState().readonlyReason).toBeNull(), { timeout: 3_000 });
});

it("shows a following tab the write the holder saved on retry", async () => {
  const store = new MemoryGraphStore();
  const { session: writer, port } = await openInAnotherTab(store);
  await writer.execute({ type: "ensure_page", page_id: "home", title: "Home" });
  const { session: reader } = await openInAnotherTab(store);
  await reader.hydrateOutline(owner);

  port.failNextSave = { code: "storage_full", message: "Storage is full", retryable: true };
  await writer.execute({ type: "insert_block", owner, parent: null, index: 0, markdown: "late" });
  expect(writer.getState().save.kind).toBe("unsaved");
  await writer.retry();
  expect(writer.getState().save.kind).toBe("saved");
  await vi.waitFor(() => expect(texts(reader)).toEqual(["late"]));
});
