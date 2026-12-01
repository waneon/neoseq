// A tag's identity panel shows the tag the graph holds, with the reader's choices over it.

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { TagSnapshot } from "../../src/core-port/snapshot";
import { groupOptions, identityCommands } from "../../src/features/tags/tag-identity-draft";
import { GRAPH_ID, mountAt } from "./harness";

const reading: TagSnapshot = {
  id: "reading",
  name: "Reading",
  properties: [],
  defaults: [],
  blocks: [],
};
const labels = { ungrouped: "Ungrouped", create: (name: string) => `Create ${name}` };

describe("the identity draft", () => {
  it("writes only touched fields whose value differs from the graph", () => {
    expect(identityCommands(reading, {})).toEqual([]);
    expect(identityCommands(reading, { color: null, mark: "" })).toEqual([]);
    expect(identityCommands(reading, { mark: "📚📚", group: "  Areas " })).toEqual([
      {
        type: "set_property",
        owner: { kind: "tag", tag_id: "reading" },
        key: "builtin.tag-icon",
        value: { type: "string", value: "📚" },
      },
      {
        type: "set_property",
        owner: { kind: "tag", tag_id: "reading" },
        key: "builtin.tag-group",
        value: { type: "string", value: "Areas" },
      },
    ]);
  });

  it("offers matching groups and creating a name nobody uses yet", () => {
    expect(groupOptions(["Areas", "Home"], null, labels).map((row) => row.value)).toEqual([
      null,
      "Areas",
      "Home",
    ]);
    expect(groupOptions(["Areas", "Home"], "are", labels)).toEqual([
      { value: "Areas", label: "Areas" },
      { value: "are", label: "Create are", create: true },
    ]);
    expect(groupOptions(["Areas"], "areas", labels)).toEqual([{ value: "Areas", label: "Areas" }]);
  });
});

describe("the identity panel", () => {
  it("follows the graph while open and saves what it shows", async () => {
    const { session, settle } = await mountAt(`/g/${GRAPH_ID}/tags`);
    await settle(() => session.execute({ type: "ensure_tag", tag_id: "reading", name: "Reading" }));
    await screen.findByTestId("tag-row");
    await settle(() => fireEvent.click(screen.getByTestId("tag-mark")));
    const panel = await screen.findByTestId("tag-identity");

    // Another replica paints the tag while the panel is open.
    await settle(() =>
      session.execute({
        type: "set_property",
        owner: { kind: "tag", tag_id: "reading" },
        key: "builtin.tag-color",
        value: { type: "string", value: "teal" },
      }),
    );
    expect(within(panel).getByTestId("tag-colour-teal")).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(within(panel).getByRole("button", { name: "No colour" }));
    await settle(() => fireEvent.click(within(panel).getByTestId("tag-identity-done")));
    await waitFor(() => expect(screen.queryByTestId("tag-identity")).not.toBeInTheDocument());
    const tag = session.getState().snapshot.tags[0];
    expect(tag.properties.some((field) => field.key === "builtin.tag-color")).toBe(false);
  });
});
