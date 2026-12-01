// Compaction is decided from the repository's Tail counters after each save,
// never by reading the Tail back, and the counters cover only the Tail newer
// than the current Base.

import { expect, it } from "vitest";
import "./wasm-test-port";
import { envelope } from "../../src/core-port/commands";
import { CORE_PORT_VERSION } from "../../src/generated/core-port";
import { steppedClock } from "../../src/graph-runtime/clock";
import { GraphRuntimeHost } from "../../src/graph-runtime/host";
import { MemoryGraphRepository, MemoryGraphStore } from "../../src/graph-runtime/memory-repository";

const GRAPH = "compaction-graph";

it("compacts once per 128 saves without reading the Tail back", async () => {
  let tailReads = 0;
  const repository = new MemoryGraphRepository(new MemoryGraphStore(), {
    afterRecoveryRead: (kind, records) => {
      if (kind === "tail") tailReads += records;
    },
  });
  const host = new GraphRuntimeHost({ repository: () => repository, clock: steppedClock() });
  const { graph_handle } = await host.open({
    contract_version: CORE_PORT_VERSION,
    locator: { repository_id: "local", graph_id: GRAPH },
    peer_id: 11,
  });
  const execute = (index: number) =>
    host.run(graph_handle, (runtime) =>
      runtime.execute({
        graph_handle,
        command: envelope(
          GRAPH,
          index === 0
            ? { type: "ensure_page", page_id: "home", title: "Home" }
            : { type: "rename_page", page_id: "home", title: `Home ${index}` },
        ),
        timeout_ms: 1_000,
      }),
    );

  for (let index = 0; index < 140; index += 1) await execute(index);

  const stats = await repository.storageStats(GRAPH);
  expect(stats.compacted_through).toBe(128);
  expect(stats.checkpoint_count).toBe(2);
  const metadata = await repository.metadata(GRAPH);
  expect(metadata.tail_count).toBe(12);
  expect(tailReads).toBe(0);
  host.dispose();
});
