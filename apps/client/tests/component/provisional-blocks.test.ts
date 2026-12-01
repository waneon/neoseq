// Commands may name a block before the command that creates it has run.

import { afterEach, expect, it } from "vitest";
import type { GraphSession } from "../../src/core-port/session";
import { findPage } from "../../src/core-port/snapshot";
import { openWasmSession } from "./wasm-test-port";

const owner = { kind: "page", id: "home" } as const;
const sessions: GraphSession[] = [];
afterEach(async () => {
  await Promise.all(sessions.splice(0).map((session) => session.close()));
});

async function open() {
  const opened = await openWasmSession();
  sessions.push(opened.session);
  await opened.session.execute({ type: "ensure_page", page_id: owner.id, title: "Home" });
  await opened.session.hydrateOutline(owner);
  return opened;
}

const texts = (session: GraphSession) =>
  findPage(session.getState().snapshot, owner.id)!.blocks.map((block) => block.markdown);

it("sends commands that name a reserved block with the created id in its place", async () => {
  const { session } = await open();
  const reserved = session.reserveBlock();
  const created: string[] = [];
  session.onBlockCreated((reservation, blockId) => {
    // Announced inside the publication that first shows the block.
    expect(findPage(session.getState().snapshot, owner.id)!.blocks.map((b) => b.id)).toContain(
      blockId,
    );
    created.push(`${reservation}=${blockId}`);
  });
  const insert = session.execute(
    { type: "insert_block", owner, parent: null, index: 0, markdown: "" },
    reserved,
  );
  const edit = session.execute({
    type: "splice_block_content",
    owner,
    block_id: reserved,
    index: 0,
    delete: 0,
    insert: [{ type: "markdown", value: "typed" }],
  });
  const blockId = (await insert).created_block!;
  await edit;

  expect(texts(session)).toEqual(["typed"]);
  expect(created).toEqual([`${reserved}=${blockId}`]);
  expect(session.blockId(reserved)).toBe(blockId);
  expect(session.reservationOf(blockId)).toBe(reserved);
  await expect(session.whenBlockCreated(reserved)).resolves.toBe(blockId);
});

it("rejects commands that name a block whose creation failed", async () => {
  const { session, port } = await open();
  const reserved = session.reserveBlock();
  port.beforeExecute = (command) => {
    if (command.type === "insert_block") throw new Error("rejected");
  };
  const insert = session.execute(
    { type: "insert_block", owner, parent: null, index: 0, markdown: "" },
    reserved,
  );
  const indent = session.execute({ type: "indent_blocks", owner, block_ids: [reserved] });

  await expect(insert).rejects.toThrow();
  await expect(indent).rejects.toMatchObject({ detail: { code: "target_missing" } });
  expect(session.blockId(reserved)).toBeNull();
  await expect(session.whenBlockCreated(reserved)).resolves.toBeNull();
  port.beforeExecute = null;
});
