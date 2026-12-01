// The outline's optimistic structure: rows a command will create or join, shown
// before the core has answered. Text drafts belong to graph-scoped content
// sessions; this state only says where pending rows stand and which generated
// closers the outline is tracking. Every pending operation is already queued in
// the graph session when it is recorded here, and leaves when the publication
// that carries its result arrives.

import type { AutoCloserMarker } from "../blocks/editor/auto-pair";
import { useCallback } from "react";
import type { GraphSession } from "../../core-port/session";
import type { OutlineOwner, PageDirectoryEntry, PageReferenceSpan } from "../../core-port/snapshot";
import { useImmediateState } from "../../lib/react";
import { ContentSessions, useContentSessions } from "../blocks/editor/content-session";
import type { InlineContentProjection } from "../blocks/editor/inline-content";
import type { InlineContent } from "../../core-port/commands";
import type { OutlineRow } from "../../entities/outline";
import {
  bufferIsClean,
  contentFromProjection,
  createContentBuffer,
  settleBuffer,
  type ContentBuffer,
} from "../blocks/editor/content-buffer";

interface PendingCreationBase {
  /** The provisional id the session reserved for the new block. */
  blockId: string;
  /** Block the created row is positioned relative to; may itself be provisional. */
  anchorId: string;
  mode: "before" | "child" | "sibling";
  /** Authoritative content expected on the newly created block. */
  created: InlineContentProjection;
}

/** A new empty line beside or under its anchor. */
export interface PendingInsert extends PendingCreationBase {
  kind: "insert";
}

/** The anchor split in two; the created block takes one side of the split. */
export interface PendingSplit extends PendingCreationBase {
  kind: "split";
  splitIndex: number;
  /** The complete visible content of the anchor while the split is pending. */
  source: InlineContentProjection;
}

export type PendingCreation = PendingInsert | PendingSplit;
/** A creation before the session has reserved its block's id. */
export type NewCreation = Omit<PendingInsert, "blockId"> | Omit<PendingSplit, "blockId">;

export interface PendingMerge {
  kind: "merge";
  id: string;
  sourceId: string;
  targetId: string;
  /** Complete target content after deleting the boundary. */
  merged: InlineContentProjection;
  /** UTF-16 caret position between the original target and source content. */
  joinCaret: number;
}

export type PendingOutlineOperation = PendingCreation | PendingMerge;

export interface OutlineInteractionState {
  autoClosers: ReadonlyMap<string, readonly AutoCloserMarker[]>;
  pendingOperations: readonly PendingOutlineOperation[];
}

export interface OutlineDraftState extends OutlineInteractionState {
  buffers: ReadonlyMap<string, ContentBuffer>;
}

export const initialOutlineDraftState: OutlineInteractionState = {
  autoClosers: new Map(),
  pendingOperations: [],
};

/** The surface owns structural projections; semantic buffers belong to graph targets. */
export function useOutlineDraftState(graph: GraphSession, owner: OutlineOwner) {
  const sessions = useContentSessions(graph, owner);
  const [interaction, setInteraction, interactionRef] = useImmediateState({
    autoClosers: initialOutlineDraftState.autoClosers,
    pendingOperations: initialOutlineDraftState.pendingOperations,
  });
  const read = useCallback(
    (): OutlineDraftState => ({
      ...interactionRef.current,
      buffers: sessions.buffers(owner),
    }),
    [owner, sessions],
  );
  const dispatch = useCallback(
    (action: OutlineDraftAction, directory: readonly PageDirectoryEntry[] = []) => {
      setInteraction(
        applyOutlineDraftAction(interactionRef.current, sessions, owner, action, directory),
      );
    },
    [owner, sessions, setInteraction],
  );
  return { state: { ...interaction, buffers: sessions.buffers(owner) }, read, dispatch };
}

export type OutlineDraftAction =
  | {
      type: "edit";
      id: string;
      value: string;
      caret?: number;
      baselineIfAbsent?: string;
      contentIfAbsent?: readonly InlineContent[];
      autoClosers?: readonly AutoCloserMarker[];
      pageReferencesIfAbsent?: readonly PageReferenceSpan[];
    }
  | {
      type: "splice";
      id: string;
      source: readonly InlineContent[];
      index: number;
      delete: number;
      insert: readonly InlineContent[];
    }
  | { type: "settle"; id: string }
  | { type: "clear"; ids: readonly string[] }
  | { type: "clear-auto-closers"; ids: readonly string[] }
  | { type: "enqueue"; operation: PendingOutlineOperation }
  /** A pending row's block exists now: the row continues as that block. */
  | { type: "created"; reservation: string; blockId: string }
  /** Creations that will never land, with every creation placed relative to them. */
  | { type: "abandon"; blockIds: readonly string[] }
  | { type: "complete-merge"; id: string }
  | { type: "fail-merge"; id: string };

function without<K, V>(source: ReadonlyMap<K, V>, keys: readonly K[]): Map<K, V> {
  const next = new Map(source);
  for (const key of keys) next.delete(key);
  return next;
}

function withAutoClosers(
  source: ReadonlyMap<string, readonly AutoCloserMarker[]>,
  id: string,
  value: readonly AutoCloserMarker[],
): Map<string, readonly AutoCloserMarker[]> {
  const next = new Map(source);
  if (value.length === 0) next.delete(id);
  else next.set(id, value);
  return next;
}

/** The creations that fall with `roots`: they and everything placed relative to them. */
export function dependentCreations(
  operations: readonly PendingOutlineOperation[],
  roots: readonly string[],
): string[] {
  const fallen = new Set(roots);
  for (const operation of operations) {
    if (operation.kind !== "merge" && fallen.has(operation.anchorId)) fallen.add(operation.blockId);
  }
  return [...fallen];
}

export function applyOutlineDraftAction(
  state: OutlineInteractionState,
  sessions: ContentSessions,
  owner: OutlineOwner,
  action: OutlineDraftAction,
  directory: readonly PageDirectoryEntry[] = [],
): OutlineInteractionState {
  const target = (id: string) => sessions.target(owner, id);
  const reset = (ids: readonly string[]) => ids.forEach((id) => target(id).reset());
  switch (action.type) {
    case "edit": {
      const content =
        action.contentIfAbsent ??
        contentFromProjection(action.baselineIfAbsent ?? "", action.pageReferencesIfAbsent ?? []);
      sessions.open(owner, action.id, content).edit(action.value, directory, action.caret);
      return {
        ...state,
        autoClosers:
          action.autoClosers === undefined
            ? state.autoClosers
            : withAutoClosers(state.autoClosers, action.id, action.autoClosers),
      };
    }
    case "splice":
      sessions
        .open(owner, action.id, action.source)
        .splice(action.index, action.delete, action.insert);
      return state;
    case "settle": {
      const buffer = sessions.buffers(owner).get(action.id);
      if (buffer) target(action.id).replace(settleBuffer(buffer));
      return state;
    }
    case "clear":
      reset(action.ids);
      return { ...state, autoClosers: without(state.autoClosers, action.ids) };
    case "clear-auto-closers":
      return { ...state, autoClosers: without(state.autoClosers, action.ids) };
    case "enqueue": {
      const operation = action.operation;
      const projection = operation.kind === "merge" ? operation.merged : operation.created;
      target(operation.kind === "merge" ? operation.targetId : operation.blockId).replace(
        createContentBuffer(contentFromProjection(projection.markdown, projection.pageReferences)),
      );
      return { ...state, pendingOperations: [...state.pendingOperations, operation] };
    }
    case "created": {
      const { reservation, blockId } = action;
      if (
        !state.pendingOperations.some(
          (operation) => operation.kind !== "merge" && operation.blockId === reservation,
        )
      ) {
        return state;
      }
      const rename = (id: string) => (id === reservation ? blockId : id);
      const autoClosers = without(state.autoClosers, [reservation]);
      const generated = state.autoClosers.get(reservation);
      if (generated) autoClosers.set(blockId, generated);
      return {
        autoClosers,
        pendingOperations: state.pendingOperations.flatMap(
          (operation): PendingOutlineOperation[] => {
            if (operation.kind === "merge") {
              return [
                {
                  ...operation,
                  sourceId: rename(operation.sourceId),
                  targetId: rename(operation.targetId),
                },
              ];
            }
            if (operation.blockId === reservation) return [];
            return [{ ...operation, anchorId: rename(operation.anchorId) }];
          },
        ),
      };
    }
    case "abandon": {
      const ids = dependentCreations(state.pendingOperations, action.blockIds);
      const fallen = new Set(ids);
      const pendingOperations = state.pendingOperations.filter(
        (operation) => operation.kind === "merge" || !fallen.has(operation.blockId),
      );
      if (pendingOperations.length === state.pendingOperations.length) return state;
      reset(ids);
      return { autoClosers: without(state.autoClosers, ids), pendingOperations };
    }
    case "complete-merge": {
      const operation = state.pendingOperations.find(
        (entry) => entry.kind === "merge" && entry.id === action.id,
      );
      if (operation?.kind !== "merge") return state;
      const buffer = sessions.buffers(owner).get(operation.targetId);
      const ids = !buffer || bufferIsClean(buffer) ? [operation.targetId] : [];
      reset(ids);
      return {
        autoClosers: without(state.autoClosers, ids),
        pendingOperations: state.pendingOperations.filter((entry) => entry !== operation),
      };
    }
    case "fail-merge": {
      const operation = state.pendingOperations.find(
        (entry) => entry.kind === "merge" && entry.id === action.id,
      );
      if (operation?.kind !== "merge") return state;
      reset([operation.targetId]);
      return {
        autoClosers: without(state.autoClosers, [operation.targetId]),
        pendingOperations: state.pendingOperations.filter((entry) => entry !== operation),
      };
    }
  }
}

const EMPTY_PENDING_CONTENT: ReadonlyMap<string, InlineContentProjection> = new Map();

export interface PendingOutlineProjection {
  rows: OutlineRow[];
  content: ReadonlyMap<string, InlineContentProjection>;
}

/**
 * Applies every visible effect of a pending operation as one pure projection.
 * A split owns both the source head and its created tail, so no render can show
 * the same content in both blocks while the canonical command is in flight.
 */
export function projectPendingOperations(
  rows: OutlineRow[],
  pending: readonly PendingOutlineOperation[],
  drafts: ReadonlyMap<string, InlineContentProjection>,
): PendingOutlineProjection {
  if (pending.length === 0) return { rows, content: EMPTY_PENDING_CONTENT };
  let result = rows;
  const content = new Map<string, InlineContentProjection>();
  for (const entry of pending) {
    if (entry.kind === "merge") {
      const sourceIndex = result.findIndex((row) => row.block.id === entry.sourceId);
      const targetIndex = result.findIndex((row) => row.block.id === entry.targetId);
      if (sourceIndex < 0 || targetIndex < 0) continue;
      const source = result[sourceIndex];
      const target = result[targetIndex];
      const targetChildCount = result.filter((row) => row.parentId === entry.targetId).length;
      const sourceChildCount = result.filter((row) => row.parentId === entry.sourceId).length;
      const mergedChildCount = targetChildCount + sourceChildCount;
      content.set(entry.targetId, {
        markdown: drafts.get(entry.targetId)?.markdown ?? entry.merged.markdown,
        pageReferences: drafts.get(entry.targetId)?.pageReferences ?? entry.merged.pageReferences,
      });
      let sourceSubtreeEnd = sourceIndex + 1;
      while (sourceSubtreeEnd < result.length && result[sourceSubtreeEnd].depth > source.depth)
        sourceSubtreeEnd += 1;
      const hidden = target.collapsed
        ? new Set(result.slice(sourceIndex, sourceSubtreeEnd).map((row) => row.block.id))
        : new Set([entry.sourceId]);
      result = result
        .filter((row) => !hidden.has(row.block.id))
        .map((row) => {
          if (row.block.id === entry.targetId) {
            return {
              ...row,
              hasChildren: row.hasChildren || source.hasChildren,
            };
          }
          if (row.parentId === entry.targetId) {
            return { ...row, siblingCount: mergedChildCount };
          }
          if (row.parentId === entry.sourceId) {
            return {
              ...row,
              parentId: entry.targetId,
              index: targetChildCount + row.index,
              siblingCount: mergedChildCount,
            };
          }
          return row;
        });
      continue;
    }
    const sourceIndex = result.findIndex((row) => row.block.id === entry.anchorId);
    if (sourceIndex < 0) continue;
    const source = result[sourceIndex];
    // A split at the start leaves the anchor's text whole and the caret in it,
    // so input that races the acknowledgement shows there.
    if (entry.kind === "split")
      content.set(
        entry.anchorId,
        (entry.mode === "before" && drafts.get(entry.anchorId)) || entry.source,
      );
    let insertAt = entry.mode === "before" ? sourceIndex : sourceIndex + 1;
    if (entry.mode === "sibling") {
      while (insertAt < result.length && result[insertAt].depth > source.depth) insertAt += 1;
    }
    const pendingRow: OutlineRow = {
      block: {
        id: entry.blockId,
        markdown: entry.created.markdown,
        content: contentFromProjection(entry.created.markdown, entry.created.pageReferences),
        page_references: [...entry.created.pageReferences],
        properties: [],
        tags: [],
        children: [],
      },
      depth: entry.mode === "child" ? source.depth + 1 : source.depth,
      parentId: entry.mode === "child" ? source.block.id : source.parentId,
      index: entry.mode === "child" ? 0 : source.index + (entry.mode === "before" ? 0 : 1),
      siblingCount: entry.mode === "child" ? 1 : source.siblingCount + 1,
      hasChildren: false,
      collapsed: false,
    };
    content.set(entry.blockId, {
      markdown: drafts.get(entry.blockId)?.markdown ?? entry.created.markdown,
      pageReferences: drafts.get(entry.blockId)?.pageReferences ?? entry.created.pageReferences,
    });
    result = [...result.slice(0, insertAt), pendingRow, ...result.slice(insertAt)];
  }
  return { rows: result, content };
}
