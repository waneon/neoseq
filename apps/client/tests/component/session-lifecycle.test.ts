// Closing a session at any point of its life leaves nothing running.

import { afterEach, expect, it, vi } from "vitest";
import { GraphSession, type SessionPort } from "../../src/core-port/session";
import { registerRemoteGraph } from "../../src/core-port/directory";
import type { SyncState } from "../../src/core-port/port";
import { registerRemoteRepository } from "../../src/repositories/directory";
import { SyncAgent } from "../../src/sync/SyncAgent";
import { openWasmSession, WasmTestPort } from "./wasm-test-port";

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
});

it("never starts syncing a remote graph closed while it opens", async () => {
  const start = vi.spyOn(SyncAgent.prototype, "start").mockImplementation(() => {});
  const repository = registerRemoteRepository("remote-closing", "https://sync.example.test", {
    principal: "account",
    username: "writer",
    token: "token",
    expires_at: Date.now() / 1000 + 3600,
    persistence: "session",
  });
  registerRemoteGraph(repository.id, "shared", "Shared", undefined, { role: "editor" });
  let answer!: (state: SyncState) => void;
  let asked!: () => void;
  const answering = new Promise<void>((resolve) => (asked = resolve));
  const port = Object.assign(new WasmTestPort(), {
    configureSync: vi.fn(async () => {}),
    syncState: vi.fn(() => {
      asked();
      return new Promise<SyncState>((settle) => (answer = settle));
    }),
    nextSyncFrame: vi.fn(async () => null),
    acknowledgeOutbox: vi.fn(async () => {}),
    importRemote: vi.fn<NonNullable<SessionPort["importRemote"]>>(),
    replaceRemote: vi.fn(async () => {}),
    encodeSyncMessage: vi.fn(async () => new ArrayBuffer(0)),
    decodeSyncMessage: vi.fn<NonNullable<SessionPort["decodeSyncMessage"]>>(),
  });
  const session = new GraphSession(
    "shared",
    port,
    {
      repository_id: repository.id,
      server_url: repository.origin,
      account_id: "account",
      username: "writer",
      role: "editor",
    },
    repository.id,
  );
  const opening = session.open();
  await answering;
  const closing = session.close();
  answer({
    version_vector: [],
    pending: 0,
    replica_id: 1,
    history_epoch: 1,
    has_server_base: true,
  });
  await Promise.all([opening, closing]);

  expect(session.getState().status).toBe("closed");
  expect(start).not.toHaveBeenCalled();
});

it("finishes a command queued before the session closes", async () => {
  const { session } = await openWasmSession("closing-graph");
  await session.execute({ type: "ensure_page", page_id: "home", title: "Home" });
  const queued = session.execute({ type: "ensure_page", page_id: "next", title: "Next" });
  const closing = session.close();
  await expect(queued).resolves.toMatchObject({ command_id: expect.any(String) });
  await closing;
});
