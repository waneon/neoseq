// Where a dragged tag lands, read against the graph as it is when it lands.

import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { Command } from "../../src/core-port/commands";
import { GRAPH_ID, mountAt } from "./harness";

/** jsdom ships no `DataTransfer`; a drag only needs the fields we touch. */
const transfer = () => ({
  setData: () => {},
  getData: () => "",
  dropEffect: "",
  effectAllowed: "",
});
/** jsdom lays nothing out, so every box is empty: above it is its upper half. */
const upperHalf = { clientY: -1 };

const rowNames = () => screen.getAllByTestId("tag-row-link").map((link) => link.textContent);

async function mountAreas() {
  const harness = await mountAt(`/g/${GRAPH_ID}/tags`);
  await harness.settle(async () => {
    for (const [id, name] of [
      ["a", "Alpha"],
      ["b", "Bravo"],
      ["c", "Charlie"],
    ]) {
      await harness.session.execute({ type: "ensure_tag", tag_id: id, name });
      await harness.session.execute({
        type: "set_property",
        owner: { kind: "tag", tag_id: id },
        key: "builtin.tag-group",
        value: { type: "string", value: "Areas" },
      });
    }
  });
  await waitFor(() => expect(rowNames()).toEqual(["Alpha", "Bravo", "Charlie"]));
  const commands: Command[] = [];
  harness.port.beforeExecute = (command) => {
    commands.push(command);
  };
  return { ...harness, commands };
}

describe("dragging a tag", () => {
  it("stands still when dropped into its own gap", async () => {
    const { settle, commands } = await mountAreas();
    const alpha = screen.getAllByTestId("tag-row")[0];
    fireEvent.dragStart(alpha, { dataTransfer: transfer() });
    fireEvent.dragOver(alpha, { dataTransfer: transfer(), ...upperHalf });
    await settle(() => fireEvent.drop(alpha, { dataTransfer: transfer() }));

    expect(commands).toEqual([]);
    expect(rowNames()).toEqual(["Alpha", "Bravo", "Charlie"]);
  });

  it("files the tag the graph holds at the drop, not the one picked up", async () => {
    const { session, settle } = await mountAreas();
    fireEvent.dragStart(screen.getAllByTestId("tag-row")[0], { dataTransfer: transfer() });
    // Another replica files Alpha elsewhere while the pointer travels.
    await settle(() =>
      session.execute({
        type: "set_property",
        owner: { kind: "tag", tag_id: "a" },
        key: "builtin.tag-group",
        value: { type: "string", value: "Home" },
      }),
    );
    const charlie = screen
      .getAllByTestId("tag-row")
      .find((row) => row.textContent?.includes("Charlie"))!;
    fireEvent.dragOver(charlie, { dataTransfer: transfer() });
    await settle(() => fireEvent.drop(charlie, { dataTransfer: transfer() }));

    // Dropped below Charlie in Areas, so that is where it is filed.
    const alpha = session.getState().snapshot.tags.find((tag) => tag.id === "a")!;
    expect(alpha.properties.find((field) => field.key === "builtin.tag-group")?.values).toEqual([
      { type: "string", value: "Areas" },
    ]);
    await waitFor(() => expect(rowNames()).toEqual(["Bravo", "Charlie", "Alpha"]));
  });
});
