// What a remote graph's session lets this tab do follows the server's word
// about the account while the graph is open.

import { afterEach, expect, it, vi } from "vitest";
import { GraphSession, type SessionPort } from "../../src/core-port/session";
import { registerRemoteGraph } from "../../src/core-port/directory";
import type { SyncState } from "../../src/core-port/port";
import { registerRemoteRepository } from "../../src/repositories/directory";
import { SyncAgent } from "../../src/sync/SyncAgent";
import { WasmTestPort } from "./wasm-test-port";

const sessions: GraphSession[] = [];
afterEach(async () => {
  await Promise.all(sessions.splice(0).map((session) => session.close()));
  vi.restoreAllMocks();
  localStorage.clear();
});

it("turns read-only when the server makes the account a viewer, and back", async () => {
  vi.spyOn(SyncAgent.prototype, "start").mockImplementation(() => {});
  const repository = registerRemoteRepository("remote-access", "https://sync.example.test", {
    principal: "account",
    username: "writer",
    token: "token",
    expires_at: Date.now() / 1000 + 3600,
    persistence: "session",
  });
  registerRemoteGraph(repository.id, "shared", "Shared", undefined, { role: "editor" });
  const state: SyncState = {
    version_vector: [],
    pending: 0,
    replica_id: 1,
    history_epoch: 1,
    has_server_base: true,
  };
  const port = Object.assign(new WasmTestPort(), {
    configureSync: vi.fn(async () => {}),
    syncState: vi.fn(async () => state),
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
  sessions.push(session);
  await session.open();
  expect(session.getState().readonlyReason).toBeNull();

  registerRemoteGraph(repository.id, "shared", "Shared", undefined, { role: "viewer" });
  expect(session.getState().readonlyReason).toBe("viewer");
  await expect(
    session.execute({ type: "ensure_page", page_id: "home", title: "Home" }),
  ).rejects.toMatchObject({ detail: { code: "read_only" } });

  registerRemoteGraph(repository.id, "shared", "Shared", undefined, { role: "editor" });
  expect(session.getState().readonlyReason).toBeNull();
});
