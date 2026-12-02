// Turns what the core reports into the snapshot the session shows. The core
// publishes authoritative values and text mappings, or a scope of outlines to
// reread; the publisher installs them with structural sharing, rereads only
// hydrated owners in that scope, and follows the core's event cursor so it
// knows when a change can be described by mappings and when editors must diff.
//
// Callers run on the session's graph lane, so no two publications interleave.

import type { CorePort } from "../generated/core-port";
import type { GraphChanges, GraphSnapshot, OutlineOwner } from "./snapshot";
import { mergeOutline, mergeSummary, outlineOwnerKey } from "./snapshot";
import { applyContentUpdates } from "./content-patch";
import type { Publication, SaveState, SessionStore } from "./session-state";

type ReconcileScope =
  | { kind: "summary" }
  /** `summary` is false when the core reports that only these outlines changed. */
  | { kind: "outlines"; owners: readonly OutlineOwner[]; summary: boolean }
  | { kind: "all-hydrated-outlines" };

type ReadPort = Pick<CorePort, "subscribe" | "read" | "readOutline">;

export class SnapshotPublisher {
  private cursor = 0;
  /** Set from the start of a reconcile until it publishes; a reconcile that
   * failed leaves canonical state the snapshot may not show yet. */
  private stale = false;

  constructor(
    private readonly port: ReadPort,
    private readonly store: SessionStore,
    private readonly handle: () => string,
  ) {}

  /** Publishes an applied change, with its mappings when nothing unseen came before it. */
  async publish(
    changes: GraphChanges,
    save: SaveState,
    publication: Omit<Publication, "changes">,
  ): Promise<void> {
    const continuous = await this.consumeEvents(publication.origin);
    if (changes.kind === "content" && continuous) {
      const state = this.store.state;
      this.store.patch({
        snapshot: applyContentUpdates(state.snapshot, changes.blocks),
        save,
        revision: state.revision + 1,
        canonicalRevision: state.canonicalRevision + 1,
        publication: { ...publication, changes },
      });
      return;
    }
    const scope: ReconcileScope =
      changes.kind === "refresh" && changes.outlines !== null
        ? { kind: "outlines", owners: changes.outlines, summary: changes.summary }
        : { kind: "all-hydrated-outlines" };
    // A missed event invalidates the mapping from the client's old baseline.
    await this.reconcile(save, scope, true, {
      ...publication,
      changes: continuous ? changes : null,
    });
  }

  /** Publishes remote history the core replaced wholesale, without mappings. */
  replaced(): Promise<void> {
    return this.reconcile(this.store.state.save, { kind: "all-hydrated-outlines" }, true, {
      origin: "remote",
      commandId: null,
      changes: null,
    });
  }

  /** Publishes the graph as a replica opened again from storage holds it. */
  reopened(): Promise<void> {
    this.cursor = 0;
    return this.reconcile(this.store.state.save, { kind: "all-hydrated-outlines" }, true);
  }

  /** Rereads the summary to show a new save state; canonical data is unchanged. */
  saved(save: SaveState): Promise<void> {
    return this.reconcile(save);
  }

  /** Publishes canonical state an earlier reconcile failed to publish. */
  async ensureCurrent(): Promise<void> {
    if (this.stale) {
      await this.reconcile(this.store.state.save, { kind: "all-hydrated-outlines" }, true);
    }
  }

  /** Reads one outline into the snapshot unless it is already there. */
  async hydrate(owner: OutlineOwner): Promise<void> {
    const key = outlineOwnerKey(owner);
    if (this.store.state.status !== "ready" || this.store.state.hydratedOutlines.has(key)) return;
    const response = await this.port.readOutline({ graph_handle: this.handle(), owner });
    const state = this.store.state;
    const hydratedOutlines = new Set(state.hydratedOutlines);
    hydratedOutlines.add(key);
    this.store.patch({
      snapshot: mergeOutline(state.snapshot, response.outline),
      hydratedOutlines,
      revision: state.revision + 1,
    });
  }

  /** Reads every listed outline the graph has and the snapshot lacks, publishing once. */
  async hydrateAll(owners: readonly OutlineOwner[]): Promise<void> {
    if (this.store.state.status !== "ready") return;
    const missing = owners.filter(
      (owner) =>
        outlineExists(this.store.state.snapshot, owner) &&
        !this.store.state.hydratedOutlines.has(outlineOwnerKey(owner)),
    );
    if (missing.length === 0) return;

    // Reads do not depend on each other: send them together rather than paying
    // a worker round trip per owner.
    const responses = await Promise.all(
      missing.map((owner) => this.port.readOutline({ graph_handle: this.handle(), owner })),
    );
    const state = this.store.state;
    let snapshot = state.snapshot;
    for (const response of responses) snapshot = mergeOutline(snapshot, response.outline);
    const hydratedOutlines = new Set(state.hydratedOutlines);
    for (const owner of missing) hydratedOutlines.add(outlineOwnerKey(owner));
    this.store.patch({ snapshot, hydratedOutlines, revision: state.revision + 1 });
  }

  /** Drains events, refreshes graph metadata, then rehydrates the change's scope. */
  private async reconcile(
    save: SaveState,
    scope: ReconcileScope = { kind: "summary" },
    canonicalChanged = false,
    publication: Publication | null = null,
  ): Promise<void> {
    if (this.stale) {
      scope = { kind: "all-hydrated-outlines" };
      canonicalChanged = true;
      publication = publication && { ...publication, changes: null };
    }
    this.stale = true;
    const handle = this.handle();
    try {
      const batch = await this.port.subscribe({ graph_handle: handle, after_cursor: this.cursor });
      this.cursor = batch.next_cursor;
    } catch {
      // A failed event poll falls through to the authoritative re-read below.
    }
    let snapshot =
      scope.kind === "outlines" && !scope.summary
        ? this.store.state.snapshot
        : mergeSummary(
            (await this.port.read({ graph_handle: handle })).summary,
            this.store.state.snapshot,
          );
    const hydrated = this.store.state.hydratedOutlines;
    const ownersToRead =
      scope.kind === "all-hydrated-outlines"
        ? [...hydrated].map((key) => parseOutlineKey(key, snapshot))
        : scope.kind === "outlines"
          ? scope.owners.filter((owner) => hydrated.has(outlineOwnerKey(owner)))
          : [];
    for (const owner of ownersToRead) {
      if (!outlineExists(snapshot, owner)) continue;
      const response = await this.port.readOutline({ graph_handle: handle, owner });
      snapshot = mergeOutline(snapshot, response.outline);
    }
    const state = this.store.state;
    const hydratedOutlines = new Set(
      [...state.hydratedOutlines].filter((key) =>
        outlineExists(snapshot, parseOutlineKey(key, snapshot)),
      ),
    );
    for (const owner of ownersToRead) {
      if (outlineExists(snapshot, owner)) hydratedOutlines.add(outlineOwnerKey(owner));
    }
    this.stale = false;
    this.store.patch({
      snapshot,
      hydratedOutlines,
      save,
      revision: state.revision + 1,
      canonicalRevision: canonicalChanged ? state.canonicalRevision + 1 : state.canonicalRevision,
      publication: canonicalChanged ? publication : state.publication,
    });
  }

  /**
   * Advances the event cursor over the publication being made. False when the
   * events since the last publication include anything this one does not
   * account for (a reported gap, or a change from the other origin), so its
   * mappings no longer start from the client's state.
   */
  private async consumeEvents(origin: Publication["origin"]): Promise<boolean> {
    try {
      const batch = await this.port.subscribe({
        graph_handle: this.handle(),
        after_cursor: this.cursor,
      });
      if (batch.resync_required || batch.events.some((event) => event.source !== origin)) {
        return false;
      }
      this.cursor = batch.next_cursor;
      return true;
    } catch {
      return false;
    }
  }
}

function parseOutlineKey(key: string, snapshot: GraphSnapshot): OutlineOwner {
  const separator = key.indexOf(":");
  const kind = key.slice(0, separator);
  const id = key.slice(separator + 1);
  if (kind !== "document" || !id) {
    throw new Error(`invalid outline key: ${key}`);
  }
  return { kind: snapshot.tags.some((tag) => tag.id === id) ? "tag" : "page", id };
}

function outlineExists(snapshot: GraphSnapshot, owner: OutlineOwner): boolean {
  return (
    snapshot.pages.some((page) => page.id === owner.id) ||
    snapshot.tags.some((tag) => tag.id === owner.id)
  );
}
