// The state of one query result edit, without React.
//
// An edit binds a result cell to a direct field of the row's canonical block
// and moves through loading, an open markdown draft or picker, saving, and
// failure. These are its shapes and the pure transitions the editor hook
// applies; the hook owns timing, focus, and the session calls.

import type { QueryEntityRef } from "../../generated/core-port";
import type { SessionState } from "../../core-port/session";
import type { Command } from "../../core-port/commands";
import type { BlockSnapshot } from "../../core-port/snapshot";
import { findBlock, findOutline, outlineOwnerKey } from "../../core-port/snapshot";
import { type MessageFunction } from "../../i18n";
import { elementAnchor, snapshotAnchor, type Anchor } from "@/ui/anchored";
import { TASK_PRIORITY_KEY, TASK_STATUS_KEY } from "../../entities/tasks";
import { type AutoCloserMarker } from "../blocks/editor/auto-pair";
import { type BlockTextEdit } from "../blocks/editor/BlockTextArea";
import type { EditorKeymap } from "../../entities/settings";
import { type VimSession } from "../blocks/editor/vim/session";
import {
  type BlockCompletionRequest,
  type BlockPageOption,
  type BlockTagOption,
} from "../blocks/editor/BlockCompletions";
import { type BlockContentSession } from "../blocks/editor/content-session";
import { projectBuffer, type ContentBuffer } from "../blocks/editor/content-buffer";
import { type SlashItem } from "../blocks/editor/slash-commands";
import { type ResultColumn, type ResultViewRow } from "./cells";

export type BlockRef = Extract<QueryEntityRef, { kind: "block" }>;

export type QueryEditBinding =
  | { kind: "markdown"; block: BlockRef }
  | { kind: "property"; block: BlockRef; key: string }
  | { kind: "tags"; block: BlockRef };

export type DirectBlockField =
  { kind: "content" } | { kind: "property"; key: string } | { kind: "tags" };

export interface EditOrigin {
  row: ResultViewRow;
}

export interface PreparedSave {
  buffer: ContentBuffer;
  actions: Command[];
}

export type ActiveEdit =
  | {
      phase: "loading";
      binding: QueryEditBinding;
      origin: EditOrigin;
      anchor: Anchor;
    }
  | {
      phase: "error";
      binding: QueryEditBinding;
      origin: EditOrigin;
      anchor: Anchor;
      error: string;
    }
  | {
      phase: "markdown";
      binding: Extract<QueryEditBinding, { kind: "markdown" }>;
      origin: EditOrigin;
      anchor: Anchor;
      content: BlockContentSession;
      composing: boolean;
      completing: boolean;
      autoClosers: AutoCloserMarker[];
      saving: boolean;
      closeAfterSave: boolean;
      error: string | null;
    }
  | {
      phase: "picker";
      binding: Extract<QueryEditBinding, { kind: "property" | "tags" }>;
      origin: EditOrigin;
      anchor: Anchor;
      /** A status/priority cell owns a dedicated menu; command routes do not. */
      taskMenu: boolean;
      commandPrefix?: Command;
    };

export type PrepareSave = (current: Extract<ActiveEdit, { phase: "markdown" }>) => PreparedSave;

export interface QueryResultEditor {
  active:
    | (
        | Exclude<ActiveEdit, { phase: "markdown" }>
        | (Extract<ActiveEdit, { phase: "markdown" }> & {
            draft: string;
            references: ReturnType<typeof projectBuffer>["pageReferences"];
          })
      )
    | null;
  activeBlock?: BlockSnapshot;
  message: MessageFunction;
  keymap: EditorKeymap;
  vim: VimSession;
  /** Whether edits can begin; a read-only graph binds the same fields but never edits them. */
  writable: boolean;
  bindingFor(subject: QueryEntityRef | undefined, column: ResultColumn): QueryEditBinding | null;
  bindingForDirect(
    subject: QueryEntityRef | undefined,
    field: DirectBlockField,
  ): QueryEditBinding | null;
  isActive(binding: QueryEditBinding, row: ResultViewRow): boolean;
  begin(binding: QueryEditBinding, row: ResultViewRow, anchor: Anchor): void;
  setDraft(value: string, edit?: BlockTextEdit): void;
  setComposing(composing: boolean): void;
  setCompleting(completing: boolean): void;
  preserveDraftForPresentationChange(): void;
  consumePresentationChangeIntent(): boolean;
  commit(close: boolean): Promise<boolean>;
  cycleTask(): void;
  acceptSlash(request: BlockCompletionRequest, item: SlashItem): boolean;
  acceptTag(request: BlockCompletionRequest, option: BlockTagOption): boolean;
  acceptPage(request: BlockCompletionRequest, option: BlockPageOption): number | null;
  runHistory(redo: boolean): void;
  retry(): void;
  cancel(): void;
}

export function bindingKey(binding: QueryEditBinding): string {
  const owner = `${outlineOwnerKey(binding.block.owner)}:${binding.block.id}`;
  return binding.kind === "property"
    ? `${owner}:property:${binding.key}`
    : `${owner}:${binding.kind}`;
}

export function canAcceptCompletion(
  current: ActiveEdit | null,
): current is Extract<ActiveEdit, { phase: "markdown" }> {
  return current?.phase === "markdown" && !current.saving && !current.error;
}

export function blockFrom(state: SessionState, block: BlockRef): BlockSnapshot | undefined {
  const outline = findOutline(state.snapshot, block.owner);
  return outline ? findBlock(outline, block.id) : undefined;
}

/** A frozen box, for an anchor whose result row may disappear while loading. */
export function capturedElementAnchor(element: HTMLElement): Anchor {
  return snapshotAnchor(elementAnchor(element));
}

/** Whether a property key is one of the two the menu above serves. A key rather
 *  than a binding, so narrowing a binding stays the caller's own `kind` check:
 *  a guard that says "one of these two properties" also says "not any other
 *  property" on its false branch, which is not true. */
export function isTaskChoiceKey(key: string): boolean {
  return key === TASK_STATUS_KEY || key === TASK_PRIORITY_KEY;
}

export type MarkdownEdit = Extract<ActiveEdit, { phase: "markdown" }>;

/** Whether `latest` is still the edit `current` started: same row, same field. */
export function sameEditTarget(
  latest: ActiveEdit | null,
  current: MarkdownEdit,
): latest is MarkdownEdit {
  return (
    latest?.phase === "markdown" &&
    latest.origin === current.origin &&
    bindingKey(latest.binding) === bindingKey(current.binding)
  );
}

/** A write began; closing waits for it when either request asked to close. */
export function saveStarted(current: MarkdownEdit, close: boolean): MarkdownEdit {
  return { ...current, saving: true, closeAfterSave: close || current.closeAfterSave, error: null };
}

/** The write settled. With no newer input, an edit asked to close closes. */
export function saveSettled(latest: MarkdownEdit, newerInput: boolean): MarkdownEdit | null {
  if (!newerInput && latest.closeAfterSave) return null;
  return { ...latest, saving: false };
}

/** The write was rejected: the draft stays, with the reason, for Retry or Cancel. */
export function saveFailed(latest: MarkdownEdit, error: string): MarkdownEdit {
  return { ...latest, saving: false, closeAfterSave: false, error };
}
