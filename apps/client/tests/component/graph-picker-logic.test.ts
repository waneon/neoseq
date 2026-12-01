// The graph picker's decisions, without a picker.

import { describe, expect, it } from "vitest";
import { safeFilename } from "../../src/features/graphs/archive-file";
import { ACCOUNT_CHANGED, connectFailure } from "../../src/features/graphs/connect-failure";
import { deletionCopy } from "../../src/features/graphs/DeleteGraphDialog";
import { shownRepository } from "../../src/features/graphs/use-repository-selection";
import { listRepositories, ServerUrlError } from "../../src/repositories/directory";
import { RemoteApiError } from "../../src/sync/api";

describe("the graph picker", () => {
  it("shows this browser when the remembered repository is gone", () => {
    const repositories = listRepositories();
    expect(shownRepository(repositories, "r-forgotten")).toBe(repositories[0]);
    expect(shownRepository(repositories, repositories[0].id)).toBe(repositories[0]);
  });

  it("says that only removing a replica is not forever", () => {
    expect(deletionCopy({ local: true, server: false }).confirm).toBe("common.deleteForever");
    expect(deletionCopy({ local: false, server: false }).confirm).toBe("graph.removeReplicaAction");
    expect(deletionCopy({ local: false, server: true }).title).toBe("graph.deleteServerTitle");
  });

  it("tells a bad address, a rejected password, and an unreachable server apart", () => {
    const base = "https://app.example";
    expect(connectFailure(new RemoteApiError(401, "no"), "x", base)).toEqual({
      kind: "credentials",
    });
    expect(connectFailure(new Error(ACCOUNT_CHANGED), "x", base)).toEqual({ kind: "credentials" });
    expect(connectFailure(new TypeError("fetch"), "https://notes.example/a", base)).toEqual({
      kind: "unreachable",
      host: "notes.example",
    });
    const url = connectFailure(new ServerUrlError("invalid"), "::", base);
    expect(url.kind).toBe("url");
  });

  it("names an exported copy something a file system accepts", () => {
    expect(safeFilename(" a/b:c ")).toBe("a-b-c");
    expect(safeFilename("   ")).toBe("graph");
  });
});
