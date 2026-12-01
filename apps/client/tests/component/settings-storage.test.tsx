// Whether storage is persistent has one source: the session's storage capabilities.

import { screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { SettingsDialog } from "../../src/features/settings/SettingsDialog";
import { GRAPH_ID, mountAt } from "./harness";

const original = Object.getOwnPropertyDescriptor(navigator, "storage");
afterEach(() => {
  if (original) Object.defineProperty(navigator, "storage", original);
  else delete (navigator as { storage?: unknown }).storage;
});

describe("storage settings", () => {
  it("says what the session's storage capabilities say", async () => {
    // A second answer from the page itself must not overrule the session's.
    Object.defineProperty(navigator, "storage", {
      configurable: true,
      value: { persisted: () => Promise.resolve(false), persist: () => Promise.resolve(false) },
    });
    const { session } = await mountAt(
      `/g/${GRAPH_ID}/custom`,
      <SettingsDialog
        graphId={GRAPH_ID}
        section="storage"
        onSection={() => {}}
        onClose={() => {}}
      />,
    );
    await waitFor(() => expect(session.getState().capabilities?.persisted).toBe(true));
    await waitFor(() =>
      expect(screen.getByTestId("settings-persisted")).toHaveTextContent("granted"),
    );
    await Promise.resolve();
    expect(screen.getByTestId("settings-persisted")).not.toHaveTextContent("not granted");
  });
});
