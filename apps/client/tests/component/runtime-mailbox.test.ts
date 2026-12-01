// The runtime host orders every request for one graph itself, whoever sends
// it: the session's queue and the sync agent's outbox reads share one line.

import { describe, expect, it } from "vitest";
import "./wasm-test-port";
import { envelope } from "../../src/core-port/commands";
import { CORE_PORT_VERSION } from "../../src/generated/core-port";
import { steppedClock } from "../../src/graph-runtime/clock";
import { GraphRuntimeHost } from "../../src/graph-runtime/host";
import { MemoryGraphRepository } from "../../src/graph-runtime/memory-repository";

const GRAPH = "mailbox-graph";
const LOCATOR = { repository_id: "local", graph_id: GRAPH };

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

/** Holds each append at a gate the test opens. */
class GatedRepository extends MemoryGraphRepository {
  gate: Promise<void> | null = null;
  readonly entered = deferred();

  override async appendUpdate(...args: Parameters<MemoryGraphRepository["appendUpdate"]>) {
    if (this.gate) {
      this.entered.resolve();
      await this.gate;
    }
    return super.appendUpdate(...args);
  }
}

function hostOver(repository: MemoryGraphRepository) {
  return new GraphRuntimeHost({ repository: () => repository, clock: steppedClock() });
}

function open(host: GraphRuntimeHost) {
  return host.open({ contract_version: CORE_PORT_VERSION, locator: LOCATOR, peer_id: 5 });
}

describe("graph runtime mailbox", () => {
  it("answers an outbox read sent during a save only after the save is stored", async () => {
    const repository = new GatedRepository();
    const host = hostOver(repository);
    const { graph_handle } = await open(host);
    await host.run(graph_handle, (runtime) => runtime.configureSync());
    const release = deferred();
    repository.gate = release.promise;

    const executed = host.run(graph_handle, (runtime) =>
      runtime.execute({
        graph_handle,
        command: envelope(GRAPH, { type: "ensure_page", page_id: "home", title: "Home" }),
        timeout_ms: 1_000,
      }),
    );
    const sync = host.run(graph_handle, (runtime) => runtime.syncState());
    await repository.entered.promise;
    release.resolve();

    expect((await executed).save_status.status).toBe("saved_locally");
    expect((await sync).pending).toBe(1);
    host.dispose();
  });

  it("opens one replica when the same graph is opened twice at once", async () => {
    const host = hostOver(new MemoryGraphRepository());
    const results = await Promise.allSettled([open(host), open(host)]);

    expect(results.map((result) => result.status)).toEqual(["fulfilled", "rejected"]);
    expect(results[1]).toMatchObject({ reason: { code: "graph_already_open" } });
    host.dispose();
  });
});
