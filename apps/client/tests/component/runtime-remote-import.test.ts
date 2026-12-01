// A remote update is stored before the replica applies it, so storage never
// falls behind the document a session shows.

import { expect, it } from "vitest";
import { envelope } from "../../src/core-port/commands";
import { CORE_PORT_VERSION } from "../../src/generated/core-port";
import { WasmGraphCore } from "../../src/wasm/neoseq_core.js";
import { MemoryGraphStore, WasmTestPort, openWasmSession } from "./wasm-test-port";

const GRAPH = "remote-import-order";

async function pageIds(port: WasmTestPort): Promise<string[]> {
  const { summary } = await port.read({ graph_handle: port.graphHandle });
  return summary.pages.map((page) => page.id).sort();
}

it("leaves the replica unchanged when a remote update cannot be stored", async () => {
  const store = new MemoryGraphStore();
  const { session, port } = await openWasmSession(GRAPH, store);
  await session.execute({ type: "ensure_page", page_id: "home", title: "Home" });
  const peer = WasmGraphCore.fromSnapshot(GRAPH, 999n, port.exportSnapshot());
  peer.executeJson(
    JSON.stringify(envelope(GRAPH, { type: "ensure_page", page_id: "remote", title: "Remote" })),
    "2026-09-28T00:00:00Z",
  );
  const update = peer.exportSnapshot();
  peer.free();

  port.failNextSave = { code: "storage_full", message: "Storage is full", retryable: true };
  await expect(port.importRemote(port.graphHandle, update.slice().buffer)).rejects.toMatchObject({
    detail: { code: "storage_full" },
  });
  expect(await pageIds(port)).toEqual(["home"]);

  await port.importRemote(port.graphHandle, update.slice().buffer);
  expect(await pageIds(port)).toEqual(["home", "remote"]);
  await session.close();

  const reopened = new WasmTestPort(store);
  await reopened.openGraph({
    contract_version: CORE_PORT_VERSION,
    locator: { repository_id: "local", graph_id: GRAPH },
    peer_id: 7,
  });
  expect(await pageIds(reopened)).toEqual(["home", "remote"]);
  reopened.terminate();
});
