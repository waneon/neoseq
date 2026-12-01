// Graph-scoped block edit targets.
//
// Every surface that edits a block's text (the outline, a query result cell)
// edits the same target, so there is one draft per block however many views
// show it. A target owns its draft buffer and everything about how that draft
// reaches the graph: what is in flight, what a rejection must restore, what a
// peer's change must rebase, and what happens when its block disappears. The
// store keeps the drafts of each owner in one immutable map so React can read
// them by identity.

import { useSyncExternalStore } from "react";
import type { Command, InlineContent } from "../../../core-port/commands";
import type { CommandResult } from "../../../generated/core-port";
import type { GraphSession, Publication } from "../../../core-port/session";
import type { UnsavedEdit } from "../../../core-port/unsaved";
import { isProvisional } from "../../../core-port/provisional";
import { CorePortFailure } from "../../../core-worker";
import { ActivityHold } from "../../../lib/activity";
import { outlineIndex } from "../../../core-port/outline-index";
import {
  findBlock,
  findOutline,
  outlineOwnerKey,
  type GraphSnapshot,
  type ContentRangeChange,
  type BlockSnapshot,
  type BlockContentUpdate,
  type OutlineOwner,
  type PageDirectoryEntry,
} from "../../../core-port/snapshot";
import {
  editBuffer,
  projectBuffer,
  spliceBuffer,
  bufferAtoms,
  bufferCommand,
  bufferIsClean,
  createContentBuffer,
  sameContent,
  settleBuffer,
  restoreBuffer,
  rebaseOnto,
  contentAtoms,
  inlineContent,
  type ContentAtom,
  type ContentBuffer,
} from "./content-buffer";

const EMPTY_BUFFERS: ReadonlyMap<string, ContentBuffer> = new Map();

/** The one draft a save cannot carry: its block is gone and no new one took it. */
const BLOCK_UNAVAILABLE = "The edited block is no longer available. Your draft has been retained.";

export interface ContentProjectionChange {
  before: readonly ContentAtom[];
  after: readonly ContentAtom[];
  mapping: readonly ContentRangeChange[];
  beforeDirectory: readonly PageDirectoryEntry[];
  afterDirectory: readonly PageDirectoryEntry[];
}

interface Composition {
  /** The canonical content the composition will rebase onto, once one arrives. */
  content: readonly InlineContent[] | null;
  mapping: ContentRangeChange[];
  beforeDirectory: readonly PageDirectoryEntry[];
  afterDirectory: readonly PageDirectoryEntry[];
}

/** A graph-scoped edit target, independent of the surface that currently displays it. */
export class BlockContentSession {
  private readonly listeners = new Set<(change: ContentProjectionChange) => void>();
  /** Drafts sent to the graph and not yet acknowledged, oldest first. */
  inFlight: readonly ContentBuffer[] = [];
  /** Queued submissions and projected structural commands not yet settled. */
  busy = 0;
  /** Semantic actions a rejected submission must carry next time. */
  retryActions: readonly Command[] = [];
  /** Where the block stood when a peer removed it under this draft. */
  orphan: { parentId: string | null; index: number } | null = null;
  /** Why a save cannot be carried, when it cannot. */
  unavailable: string | null = null;
  composition: Composition | null = null;

  constructor(
    private readonly store: ContentSessions,
    readonly owner: OutlineOwner,
    /** Provisional until the block is created; the created id afterwards. */
    public blockId: string,
  ) {}

  getSnapshot = (): ContentBuffer | undefined =>
    this.store.buffers(this.owner).get(this.blockId) ??
    this.store.canonical(this.owner, this.blockId);

  subscribe = (listener: () => void): (() => void) => this.store.subscribe(listener);

  get hasPendingActions(): boolean {
    return this.retryActions.length > 0;
  }

  get buffer(): ContentBuffer {
    const buffer = this.getSnapshot();
    if (!buffer) throw new Error("Content session has no source");
    return buffer;
  }

  replace(buffer: ContentBuffer): void {
    this.store.set(this, buffer);
  }

  /** `caret`, where input left it, places the edit within a repeated run. */
  edit(value: string, directory: readonly PageDirectoryEntry[], caret?: number): void {
    this.replace(editBuffer(this.buffer, projectBuffer(this.buffer, directory), value, caret));
  }

  splice(index: number, deleteCount: number, insert: readonly InlineContent[]): void {
    this.replace(spliceBuffer(this.buffer, index, deleteCount, insert));
  }

  /** Discard an explicit provisional edit or restore a history result. */
  reset(): void {
    this.retryActions = [];
    this.unavailable = null;
    this.store.set(
      this,
      this.observed ? this.store.canonical(this.owner, this.blockId) : undefined,
    );
  }

  /** All surfaces submit against one target buffer and keep subsequent input. */
  submit(actions: readonly Command[] = []): Promise<{ newerInput: boolean }> {
    return this.store.submit(this, actions);
  }

  /** A structural host has already projected this command's resulting source. */
  applyProjected(command: Command): Promise<CommandResult | null> {
    return this.store.applyProjected(this, command);
  }

  observe = (listener: (change: ContentProjectionChange) => void): (() => void) => {
    if (!this.store.buffers(this.owner).has(this.blockId)) {
      const canonical = this.store.canonical(this.owner, this.blockId);
      if (canonical) this.replace(canonical);
    }
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
      this.store.release(this);
    };
  };

  get observed(): boolean {
    return this.listeners.size > 0;
  }

  publish(change: ContentProjectionChange): void {
    for (const listener of this.listeners) listener(change);
  }

  setComposing(composing: boolean): void {
    this.store.setComposing(this, composing);
  }
}

export class ContentSessions {
  private readonly canonicalBuffers = new WeakMap<BlockSnapshot, ContentBuffer>();
  private readonly owners = new Map<string, ReadonlyMap<string, ContentBuffer>>();
  private readonly targets = new Map<string, BlockContentSession>();
  private readonly listeners = new Set<() => void>();
  private revision = 0;
  private readonly recoveredListeners = new Set<
    (from: BlockContentSession, blockId: string) => void
  >();
  /** Input that no submission has carried to the graph yet is unsettled work. */
  private readonly unsavedInput = new ActivityHold();
  /** Targets whose buffer holds unsaved input. */
  private readonly dirty = new Set<BlockContentSession>();

  constructor(private readonly graph?: GraphSession) {
    if (!graph) return;
    graph.preserveUnsaved(() => this.unsaved());
    graph.onBlockCreated((reservation, created) => this.adopt(reservation, created));
    let revision = graph.getState().canonicalRevision;
    let previous = graph.getState().snapshot;
    const unsubscribe = graph.subscribe(() => {
      const state = graph.getState();
      if (state.status === "closed") {
        unsubscribe();
        this.unsavedInput.set(false);
        return;
      }
      if (revision === state.canonicalRevision) return;
      revision = state.canonicalRevision;
      this.follow(state.publication, previous, state.snapshot);
      previous = state.snapshot;
    });
  }

  /** Brings every draft up to a newly published canonical state. */
  private follow(
    publication: Publication | null,
    before: GraphSnapshot,
    after: GraphSnapshot,
  ): void {
    const beforeDirectory = before.page_directory ?? [];
    const afterDirectory = after.page_directory ?? [];
    const updates = publication?.changes?.blocks ?? [];
    for (const target of [...this.targets.values()]) {
      const buffer = this.buffers(target.owner).get(target.blockId);
      if (!buffer || isProvisional(target.blockId)) continue;
      const canonical = this.canonical(target.owner, target.blockId);
      if (!canonical) {
        // Only a publication known to be this replica's own can remove a draft's block.
        this.lose(target, buffer, publication?.origin === "local" ? null : before);
        continue;
      }
      const update = updates.find(
        (entry) =>
          entry.block_id === target.blockId &&
          outlineOwnerKey(entry.owner) === outlineOwnerKey(target.owner),
      );
      if (target.composition) {
        target.composition.content = inlineContent(canonical.source);
        target.composition.mapping.push(...(update?.mapping ?? []));
        target.composition.afterDirectory = afterDirectory;
        continue;
      }
      const followed = this.rebase(target, buffer, canonical, update);
      if (!followed) continue;
      target.publish({
        before: bufferAtoms(buffer),
        after: bufferAtoms(followed.buffer),
        mapping: followed.mapping,
        beforeDirectory,
        afterDirectory,
      });
    }
  }

  /** A draft follows the canonical source; work in flight is reconciled by its submission. */
  private rebase(
    target: BlockContentSession,
    buffer: ContentBuffer,
    canonical: ContentBuffer,
    update: BlockContentUpdate | undefined,
  ): { buffer: ContentBuffer; mapping: readonly ContentRangeChange[] } | null {
    let next = { buffer, mapping: [] as readonly ContentRangeChange[] };
    if (update?.mapping.length || !sameContent(buffer.source, canonical.source)) {
      if (target.busy > 0) return null;
      // A change published without a mapping from this draft's source (a full
      // refresh, or one after a missed event) is diffed instead.
      next =
        update && sameContent(contentAtoms(update.content), canonical.source)
          ? rebaseOnto(buffer, update.content, update.mapping)
          : rebaseOnto(buffer, inlineContent(canonical.source));
      this.set(target, next.buffer);
    }
    // A restored block or a successfully mapped update establishes the baseline
    // again; an earlier failure must not poison future edits.
    if (sameContent(next.buffer.source, canonical.source)) target.unavailable = null;
    return next;
  }

  /**
   * A draft whose block left the graph. This replica's own removal takes a
   * clean draft with it; a peer's removal of a draft with input recreates the
   * block where it stood (`before` is the state that still showed it).
   */
  private lose(
    target: BlockContentSession,
    buffer: ContentBuffer,
    before: GraphSnapshot | null,
  ): void {
    const position = before ? positionIn(before, target.owner, target.blockId) : undefined;
    if (bufferIsClean(buffer) && target.busy === 0) this.set(target, undefined);
    else if (position) {
      target.orphan = position;
      if (target.busy === 0) this.recover(target);
    } else target.unavailable = BLOCK_UNAVAILABLE;
  }

  /**
   * A provisional target becomes the created block's target. This runs inside
   * the notification that first publishes the block, before any view renders it.
   */
  private adopt(reservation: string, created: string): void {
    for (const [key, target] of [...this.targets]) {
      if (target.blockId !== reservation) continue;
      const buffer = this.buffers(target.owner).get(reservation);
      this.set(target, undefined);
      this.targets.delete(key);
      target.blockId = created;
      this.targets.set(targetKey(target.owner, created), target);
      if (buffer && !bufferIsClean(buffer)) this.set(target, buffer);
      else if (target.observed) this.set(target, this.canonical(target.owner, created));
    }
  }

  /** Reports a draft given a new block after its own was removed elsewhere. */
  onRecovered(listener: (from: BlockContentSession, blockId: string) => void): () => void {
    this.recoveredListeners.add(listener);
    return () => this.recoveredListeners.delete(listener);
  }

  /** Writes an orphaned draft into a new block where its own block stood. */
  private recover(target: BlockContentSession): void {
    const graph = this.graph;
    const position = target.orphan;
    if (!graph || !position) return;
    target.orphan = null;
    let content: InlineContent[] = [];
    void graph
      .executePrepared(() => {
        const buffer = this.buffers(target.owner).get(target.blockId);
        if (!buffer) return null;
        content = inlineContent(bufferAtoms(buffer));
        const outline = findOutline(graph.getState().snapshot, target.owner);
        const parent =
          position.parentId && outline && findBlock(outline, position.parentId)
            ? position.parentId
            : null;
        const siblings = (parent ? findBlock(outline!, parent)?.children : outline?.blocks) ?? [];
        return {
          type: "insert_block",
          owner: target.owner,
          parent,
          index: Math.min(position.index, siblings.length),
          markdown: "",
        };
      })
      .then(async (result) => {
        const blockId = result?.created_block;
        if (!blockId) return;
        if (content.length) {
          await graph.execute({
            type: "splice_block_content",
            owner: target.owner,
            block_id: blockId,
            index: 0,
            delete: 0,
            insert: content,
          });
        }
        target.unavailable = null;
        this.set(target, undefined);
        for (const listener of this.recoveredListeners) listener(target, blockId);
      })
      .catch(() => {
        target.unavailable = BLOCK_UNAVAILABLE;
      });
  }

  setComposing(target: BlockContentSession, composing: boolean): void {
    if (composing) {
      const directory = this.graph?.getState().snapshot.page_directory ?? [];
      target.composition = {
        content: null,
        mapping: [],
        beforeDirectory: directory,
        afterDirectory: directory,
      };
      return;
    }
    const pending = target.composition;
    target.composition = null;
    if (!pending?.content) return;
    const before = target.buffer;
    const rebased = rebaseOnto(before, pending.content, pending.mapping);
    target.publish({
      before: bufferAtoms(before),
      after: bufferAtoms(rebased.buffer),
      mapping: rebased.mapping,
      beforeDirectory: pending.beforeDirectory,
      afterDirectory: pending.afterDirectory,
    });
    target.replace(rebased.buffer);
  }

  /** The canonical buffer of a block, provisional ids resolved once created. */
  canonical(owner: OutlineOwner, blockId: string): ContentBuffer | undefined {
    if (!this.graph) return undefined;
    const id = this.graph.blockId(blockId);
    if (!id) return undefined;
    const outline = findOutline(this.graph.getState().snapshot, owner);
    const block = outline && findBlock(outline, id);
    if (!block) return undefined;
    let buffer = this.canonicalBuffers.get(block);
    if (!buffer) {
      buffer = createContentBuffer(block.content);
      this.canonicalBuffers.set(block, buffer);
    }
    return buffer;
  }

  async applyProjected(
    target: BlockContentSession,
    command: Command,
  ): Promise<CommandResult | null> {
    if (!this.graph) throw new Error("Content submission requires a graph session");
    let counted = false;
    try {
      return await this.graph.executePrepared(() => {
        target.busy += 1;
        counted = true;
        return command;
      });
    } finally {
      if (counted) target.busy -= 1;
    }
  }

  async submit(
    target: BlockContentSession,
    actions: readonly Command[],
  ): Promise<{ newerInput: boolean }> {
    if (!this.graph) throw new Error("Content submission requires a graph session");
    let submitted: ContentBuffer | undefined;
    let submittedActions: readonly Command[] = [];
    try {
      await this.graph.executePrepared(() => {
        if (target.unavailable)
          throw new CorePortFailure({
            code: "target_missing",
            message: target.unavailable,
            retryable: false,
          });
        const buffer = target.buffer;
        const content = bufferCommand(buffer, target.owner, target.blockId);
        submittedActions = [...target.retryActions, ...actions].flatMap((action) =>
          action.type === "batch" ? action.commands : [action],
        );
        const commands = [...submittedActions, ...(content ? [content] : [])];
        if (commands.length === 0) return null;
        target.retryActions = [];
        submitted = buffer;
        target.inFlight = [...target.inFlight, buffer];
        target.busy += 1;
        target.replace(settleBuffer(buffer));
        return commands.length === 1 ? commands[0] : { type: "batch", commands };
      });
      if (!submitted) return { newerInput: false };
      const newerInput = !sameContent(bufferAtoms(target.buffer), bufferAtoms(submitted));
      const canonical = this.canonical(target.owner, target.blockId);
      if (!newerInput) {
        target.replace(canonical ?? settleBuffer(submitted));
      } else if (!canonical) {
        target.unavailable = BLOCK_UNAVAILABLE;
      } else if (!sameContent(target.buffer.source, canonical.source)) {
        // The graph merged something into the save; newer input moves onto it.
        target.replace(rebaseOnto(target.buffer, inlineContent(canonical.source)).buffer);
      }
      return { newerInput };
    } catch (error) {
      if (submitted && !(error instanceof CorePortFailure && error.applied)) {
        if (submittedActions.length) target.retryActions = submittedActions;
        target.replace(restoreBuffer(submitted, target.buffer));
        if (target.orphan) {
          this.recover(target);
          return { newerInput: false };
        }
      }
      throw error;
    } finally {
      if (submitted) {
        target.inFlight = target.inFlight.filter((entry) => entry !== submitted);
        target.busy -= 1;
        this.release(target);
      }
    }
  }

  /** Every block whose input the graph has not acknowledged, from what it knew. */
  private unsaved(): UnsavedEdit[] {
    const edits: UnsavedEdit[] = [];
    for (const target of this.targets.values()) {
      const buffer = this.buffers(target.owner).get(target.blockId);
      if (!buffer || (target.inFlight.length === 0 && bufferIsClean(buffer))) continue;
      edits.push({
        kind: "content",
        owner: target.owner,
        block_id: target.blockId,
        bases: [...target.inFlight, buffer].map((entry) => inlineContent(entry.source)),
        content: inlineContent(bufferAtoms(buffer)),
      });
    }
    return edits;
  }

  hasPendingActions(target: BlockContentSession): boolean {
    return target.hasPendingActions;
  }

  buffers(owner: OutlineOwner): ReadonlyMap<string, ContentBuffer> {
    return this.owners.get(outlineOwnerKey(owner)) ?? EMPTY_BUFFERS;
  }

  reset(target: BlockContentSession): void {
    target.reset();
  }

  set(target: BlockContentSession, buffer: ContentBuffer | undefined): void {
    const buffers = this.buffers(target.owner);
    if (buffers.get(target.blockId) === buffer) return;
    const next = new Map(buffers);
    if (buffer) next.set(target.blockId, buffer);
    else next.delete(target.blockId);
    const ownerKey = outlineOwnerKey(target.owner);
    if (next.size) this.owners.set(ownerKey, next);
    else this.owners.delete(ownerKey);
    if (buffer && !bufferIsClean(buffer)) this.dirty.add(target);
    else this.dirty.delete(target);
    this.unsavedInput.set(this.dirty.size > 0);
    this.revision += 1;
    for (const listener of this.listeners) listener();
  }

  /** Forgets a clean draft nobody shows and nothing is sending. */
  release(target: BlockContentSession): void {
    if (target.observed || target.busy > 0 || target.composition) return;
    const buffer = this.buffers(target.owner).get(target.blockId);
    if (target.hasPendingActions || (buffer && !bufferIsClean(buffer))) return;
    target.unavailable = null;
    this.set(target, undefined);
    // Keep this lightweight identity while the graph lives: React may still
    // hold the handle across an effect cleanup and immediate reattachment.
  }

  open(
    owner: OutlineOwner,
    blockId: string,
    content: readonly InlineContent[],
  ): BlockContentSession {
    const target = this.target(owner, blockId);
    if (!this.buffers(owner).has(target.blockId)) target.replace(createContentBuffer(content));
    return target;
  }

  /**
   * The one target for a block. A provisional id names its own target until
   * the created block is published, and the created block's target after.
   */
  target(owner: OutlineOwner, blockId: string): BlockContentSession {
    const existing = this.targets.get(targetKey(owner, blockId));
    if (existing) return existing;
    const id = this.graph?.blockId(blockId) ?? blockId;
    const key = targetKey(owner, id);
    let target = this.targets.get(key);
    if (!target) {
      target = new BlockContentSession(this, owner, id);
      this.targets.set(key, target);
    }
    return target;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getSnapshot = (): number => this.revision;
}

function targetKey(owner: OutlineOwner, blockId: string): string {
  return `${outlineOwnerKey(owner)}:${blockId}`;
}

const graphSessions = new WeakMap<GraphSession, ContentSessions>();

export function contentSessionsFor(graph: GraphSession): ContentSessions {
  let sessions = graphSessions.get(graph);
  if (!sessions) {
    sessions = new ContentSessions(graph);
    graphSessions.set(graph, sessions);
  }
  return sessions;
}

export function useContentSessions(graph: GraphSession, owner?: OutlineOwner): ContentSessions {
  const sessions = contentSessionsFor(graph);
  const snapshot = () => (owner ? sessions.buffers(owner) : sessions.getSnapshot());
  useSyncExternalStore(sessions.subscribe, snapshot, snapshot);
  return sessions;
}

const noSubscription = () => () => {};
const noBuffer = () => undefined;

export function useContentBuffer(target: BlockContentSession | null): ContentBuffer | undefined {
  return useSyncExternalStore(
    target?.subscribe ?? noSubscription,
    target?.getSnapshot ?? noBuffer,
    target?.getSnapshot ?? noBuffer,
  );
}

function positionIn(
  snapshot: GraphSnapshot,
  owner: OutlineOwner,
  blockId: string,
): { parentId: string | null; index: number } | undefined {
  const outline = findOutline(snapshot, owner);
  const row = outline && outlineIndex(outline.blocks).get(blockId);
  return row ? { parentId: row.parentId, index: row.index } : undefined;
}
