// The three completions a block offers while it is typed in: a slash command,
// a `#` tag and a `[[` page reference. What each offers, which one the text
// before the caret summons, and what choosing an entry writes together with
// the text that summoned it.

import { useMemo, type Dispatch, type RefObject } from "react";
import type { Command } from "../../core-port/commands";
import type { GraphSession } from "../../core-port/session";
import {
  findBlock,
  type BlockSnapshot,
  type OutlineOwner,
  type PageDirectoryEntry,
  type TagSnapshot,
} from "../../core-port/snapshot";
import type { OutlineRow } from "../../entities/outline";
import { useI18n } from "../../i18n";
import { snapshotAnchor } from "@/ui/anchored";
import { useNotify } from "../notify/context";
import { createQueryCommand } from "../query/commands";
import { codeFence, fencedSource } from "../code/fence";
import {
  completionAnchor,
  detectHash,
  detectPage,
  detectSlash,
  filterPageOptions,
  filterTagOptions,
  removeCompletionToken,
  tagOptionCommand,
  type BlockPageOption,
  type BlockTagOption,
} from "../blocks/editor/BlockCompletions";
import { preparePageCompletion } from "../blocks/editor/completion-edit";
import { buildSlashItems, filterSlashItems, type SlashItem } from "../blocks/editor/slash-commands";
import { contentSessionsFor } from "../../content/content-session";
import type { InlineContentProjection } from "../../content/inline-content";
import type { OutlineDraftAction } from "./draft-state";
import type { OutlineOverlay, OverlayAction, PropertyRequest } from "./interaction-state";

type TagOption = BlockTagOption;
type PageOption = BlockPageOption;

/** No block resolved yet; the open/closed decision doesn't depend on presence. */
const NO_TAGS: ReadonlySet<string> = new Set();

export function useBlockCompletions({
  overlay,
  dispatchOverlay,
  outline,
  tags,
  pageDirectory,
  editorDirectory,
  viewportRef,
  owner,
  session,
  readonly,
  pendingCaret,
  readDraft,
  dispatchDraft,
  commitDraftWith,
  stageDraftSplice,
  setPropertyRequest,
  setLanguageFor,
  scheduleFlush,
  closeCompletion,
}: {
  overlay: OutlineOverlay;
  dispatchOverlay: Dispatch<OverlayAction>;
  outline: { blocks: BlockSnapshot[] };
  tags: readonly TagSnapshot[];
  pageDirectory: readonly PageDirectoryEntry[];
  /** The page names drafts are projected with while input is mid-flight. */
  editorDirectory: RefObject<readonly PageDirectoryEntry[]>;
  viewportRef: RefObject<HTMLDivElement | null>;
  owner: OutlineOwner;
  session: GraphSession;
  readonly: boolean;
  pendingCaret: RefObject<number | null>;
  readDraft: (id: string) => InlineContentProjection | undefined;
  dispatchDraft: (action: OutlineDraftAction) => void;
  commitDraftWith: (
    id: string,
    next: string,
    action: Command | null,
    failure: string,
  ) => Promise<void>;
  stageDraftSplice: (id: string, next: string) => Command | null;
  setPropertyRequest: (request: PropertyRequest | null) => void;
  setLanguageFor: (id: string | null) => void;
  scheduleFlush: (id: string) => void;
  closeCompletion: (kind: "slash" | "hash" | "page") => void;
}) {
  const { message, compare } = useI18n();
  const notify = useNotify();
  const slashRequest = overlay.kind === "slash" ? overlay.request : null;
  const slashActive = overlay.kind === "slash" ? overlay.active : 0;
  const hashRequest = overlay.kind === "hash" ? overlay.request : null;
  const hashActive = overlay.kind === "hash" ? overlay.active : 0;
  const pageRequest = overlay.kind === "page" ? overlay.request : null;
  const pageActive = overlay.kind === "page" ? overlay.active : 0;

  const slashItems = useMemo(() => buildSlashItems(message), [message]);
  const slashResults = useMemo(
    () => (slashRequest ? filterSlashItems(slashItems, slashRequest.query) : []),
    [slashItems, slashRequest],
  );
  const slashIndex = Math.min(slashActive, Math.max(slashResults.length - 1, 0));
  const hashResults = useMemo<TagOption[]>(() => {
    if (!hashRequest) return [];
    const present = new Set(findBlock(outline, hashRequest.blockId)?.tags ?? []);
    return filterTagOptions(tags, hashRequest.query, present, compare, pageDirectory);
  }, [compare, hashRequest, outline, tags, pageDirectory]);
  const hashIndex = Math.min(hashActive, Math.max(hashResults.length - 1, 0));
  const pageResults = useMemo<PageOption[]>(
    () => (pageRequest ? filterPageOptions(pageDirectory, pageRequest.query, compare) : []),
    [compare, pageDirectory, pageRequest],
  );
  const pageIndex = Math.min(pageActive, Math.max(pageResults.length - 1, 0));

  /** Opens the completion the text before the caret asks for; true if one opened. */
  const updateCompletions = (
    blockId: string,
    value: string,
    textarea: HTMLTextAreaElement,
  ): boolean => {
    const request = <T extends object>(detected: T) => ({
      blockId,
      ...detected,
      anchor: textarea,
      scope: viewportRef.current ?? undefined,
    });
    const { selectionStart, selectionEnd } = textarea;
    const page = detectPage(value, selectionStart, selectionEnd);
    if (page) {
      const open = filterPageOptions(pageDirectory, page.query, compare).length > 0;
      dispatchOverlay({
        type: "set-completion",
        overlay: open ? { kind: "page", request: request(page), active: 0 } : null,
      });
      return open;
    }
    const slash = detectSlash(value, selectionStart, selectionEnd);
    if (slash) {
      const open = filterSlashItems(slashItems, slash.query).length > 0;
      dispatchOverlay({
        type: "set-completion",
        overlay: open ? { kind: "slash", request: request(slash), active: 0 } : null,
      });
      return open;
    }
    const hash = detectHash(value, selectionStart, selectionEnd);
    const open = hash
      ? filterTagOptions(tags, hash.query, NO_TAGS, compare, pageDirectory).length > 0
      : false;
    dispatchOverlay({
      type: "set-completion",
      overlay: hash && open ? { kind: "hash", request: request(hash), active: 0 } : null,
    });
    return open;
  };

  const acceptSlash = (row: OutlineRow, item?: SlashItem) => {
    const request = slashRequest;
    const chosen = item ?? slashResults[slashIndex];
    if (!request || request.blockId !== row.block.id || readonly || !chosen) return;
    // Removing the token can reconcile and replace the textarea before the
    // picker mounts. Its place is part of this gesture, so capture it while
    // the gesture's anchor still exists instead of handing the picker a detached
    // element whose bounding box is the origin.
    const pickerAnchor = snapshotAnchor(completionAnchor(request));
    const value = readDraft(row.block.id)?.markdown ?? row.block.markdown;
    const { value: next, caret } = removeCompletionToken(value, request);
    const edit = (text: string) =>
      dispatchDraft({
        type: "edit",
        id: row.block.id,
        value: text,
        baselineIfAbsent: row.block.markdown,
        autoClosers: [],
      });
    closeCompletion("slash");
    if (chosen.action.kind === "code") {
      // The block's own text becomes the code; the language is asked next.
      const source = fencedSource(next);
      edit(source);
      pendingCaret.current = codeFence(source)!.bodyEnd;
      setLanguageFor(row.block.id);
      scheduleFlush(row.block.id);
      return;
    }
    edit(next);
    pendingCaret.current = caret;
    if (chosen.action.kind === "set") {
      // A direct item is one keystroke to one property write — no picker.
      void commitDraftWith(
        row.block.id,
        next,
        {
          type: "set_property",
          owner: { kind: "block", owner, id: row.block.id },
          key: chosen.action.key,
          value: chosen.action.value,
        },
        message("failure.setProperty"),
      );
      return;
    }
    if (chosen.action.kind === "query") {
      void commitDraftWith(
        row.block.id,
        next,
        createQueryCommand({ kind: "block", owner, id: row.block.id }),
        message("failure.createQuery"),
      );
      return;
    }
    // A block still being created opens its picker once it exists.
    setPropertyRequest({
      blockId: row.block.id,
      key: chosen.action.key,
      anchor: pickerAnchor,
      selection: { start: caret, end: caret },
      commandPrefix: stageDraftSplice(row.block.id, next) ?? undefined,
    });
  };

  const acceptHash = (row: OutlineRow, option?: TagOption) => {
    const request = hashRequest;
    const chosen = option ?? hashResults[hashIndex];
    if (!request || request.blockId !== row.block.id || readonly || !chosen) return;
    // The token leaves the Markdown exactly as a slash token does: the tag
    // becomes structural membership, never text.
    const value = readDraft(row.block.id)?.markdown ?? row.block.markdown;
    const { value: next, caret } = removeCompletionToken(value, request);
    dispatchDraft({
      type: "edit",
      id: row.block.id,
      value: next,
      baselineIfAbsent: row.block.markdown,
      autoClosers: [],
    });
    pendingCaret.current = caret;
    closeCompletion("hash");
    void commitDraftWith(
      row.block.id,
      next,
      tagOptionCommand(chosen, { kind: "block", owner, id: row.block.id }),
      message(chosen.present ? "failure.lastEdit" : "failure.addTag"),
    );
  };

  const acceptPage = (row: OutlineRow, option?: PageOption) => {
    const request = pageRequest;
    const chosen = option ?? pageResults[pageIndex];
    if (!request || request.blockId !== row.block.id || readonly || !chosen) return;
    const id = row.block.id;
    const target = contentSessionsFor(session).open(owner, id, row.block.content);
    const prepared = preparePageCompletion(target.buffer, editorDirectory.current, request, chosen);
    target.replace(prepared.buffer);
    dispatchDraft({ type: "clear-auto-closers", ids: [id] });
    pendingCaret.current = prepared.caret;
    closeCompletion("page");
    void target.submit(prepared.actions).catch((error: unknown) => {
      notify.failure(message("failure.lastEdit"), error);
    });
  };

  return {
    slash: { request: slashRequest, results: slashResults, active: slashIndex },
    hash: { request: hashRequest, results: hashResults, active: hashIndex },
    page: { request: pageRequest, results: pageResults, active: pageIndex },
    updateCompletions,
    acceptSlash,
    acceptHash,
    acceptPage,
  };
}
