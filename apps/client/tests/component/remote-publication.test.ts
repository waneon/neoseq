// A peer's text edit reaches editors with the mapping the core computed for it.

import { afterEach, expect, it } from "vitest";
import { envelope } from "../../src/core-port/commands";
import type { GraphSession } from "../../src/core-port/session";
import { findPage } from "../../src/core-port/snapshot";
import { WasmGraphCore } from "../../src/wasm/neoseq_core.js";
import { openWasmSession } from "./wasm-test-port";

const owner = { kind: "page", id: "home" } as const;
const sessions: GraphSession[] = [];
afterEach(async () => {
  await Promise.all(sessions.splice(0).map((session) => session.close()));
});

it("publishes a remote content import with its mapping and origin", async () => {
  const { session, port } = await openWasmSession();
  sessions.push(session);
  await session.execute({ type: "ensure_page", page_id: owner.id, title: "Home" });
  await session.execute({ type: "insert_block", owner, parent: null, index: 0, markdown: "abc" });
  await session.hydrateOutline(owner);
  const block = findPage(session.getState().snapshot, owner.id)!.blocks[0];

  const peer = WasmGraphCore.fromSnapshot("test-graph", 999n, port.exportSnapshot());
  peer.executeJson(
    JSON.stringify(
      envelope("test-graph", {
        type: "splice_block_content",
        owner,
        block_id: block.id,
        index: 1,
        delete: 0,
        insert: [{ type: "markdown", value: "X" }],
      }),
    ),
    "2026-10-15T00:00:00Z",
  );
  const inbound = session as unknown as { applyRemote(bytes: ArrayBuffer): Promise<void> };
  await inbound.applyRemote(peer.exportSnapshot().buffer as ArrayBuffer);

  expect(findPage(session.getState().snapshot, owner.id)!.blocks[0].markdown).toBe("aXbc");
  const publication = session.getState().publication;
  expect(publication?.origin).toBe("remote");
  expect(publication?.changes?.blocks).toEqual([
    expect.objectContaining({
      block_id: block.id,
      mapping: [{ index: 1, delete: 0, insert: 1 }],
    }),
  ]);
  peer.free();
});
