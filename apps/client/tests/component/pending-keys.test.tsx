// Keys pressed on a line still being created act on it once it exists.

import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";
import { findPage } from "../../src/core-port/snapshot";
import { GRAPH_ID, mountAt } from "./harness";

async function holdCreation(keys: string) {
  const harness = await mountAt(`/g/${GRAPH_ID}/p/home`);
  await harness.settle(async () => {
    await harness.session.execute({ type: "ensure_page", page_id: "home", title: "Home" });
    await harness.session.execute({
      type: "insert_block",
      owner: { kind: "page", id: "home" },
      parent: null,
      index: 0,
      markdown: "one",
    });
  });
  const source = (await screen.findByLabelText("Block text")) as HTMLTextAreaElement;
  const user = userEvent.setup();
  await user.click(source);
  source.setSelectionRange(3, 3);
  // The core holds the line's creation while the keys arrive.
  let release!: () => void;
  const held = new Promise<void>((resolve) => (release = resolve));
  harness.port.beforeExecute = async (command) => {
    if (command.type !== "split_block" && command.type !== "insert_block") return;
    harness.port.beforeExecute = null;
    await held;
  };
  await user.keyboard(`{Enter}${keys}`);
  release();
  return () => findPage(harness.session.getState().snapshot, "home")?.blocks.map((b) => b.markdown);
}

it("moves a new line once it exists", async () => {
  const blocks = await holdCreation("two{Alt>}{ArrowUp}{/Alt}");
  await waitFor(() => expect(blocks()).toEqual(["two", "one"]));
});

it("undoes a new line once it exists", async () => {
  const blocks = await holdCreation("{Control>}z{/Control}");
  await waitFor(() => expect(blocks()).toEqual(["one"]));
});
