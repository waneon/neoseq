// Virtualized outline editor. Rows are addressed by stable BlockId; text
// edits become inline-content splices at IME-safe boundaries; structural
// keys map to core commands and the authoritative snapshot re-render is the
// only state path.
//
// There are two kinds of "current" here and they are deliberately different
// things. The *caret* is where text goes, and it lives in one textarea. The
// *selection* is a set of blocks a structural command will act on — dragged out
// along the strip beside the bullets, moved by dragging any of its bullets, and
// deleted, indented or outdented as one. A caret and a selection never coexist:
// taking one drops the other, so Delete can only ever mean one thing.
//
// A block the outline creates (Enter, a new child) is shown and focused at once
// under an id the graph session reserves for it. Its text, Tab, a slash choice
// and undo are ordinary commands naming that id, queued behind the creation,
// and the session substitutes the created id. When the block is published the
// row continues as that block in the same render, so the outline never replays
// intents of its own.

import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  type ClipboardEvent,
  type CSSProperties,
  type KeyboardEvent,
} from "react";
import { flushSync } from "react-dom";
import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import type { Command, InlineContent } from "../../core-port/commands";
import type { OutlineFragment } from "../../core-port/fragment";
import { isProvisional } from "../../core-port/provisional";
import {
  findBlock,
  findOutline,
  projectInlineContent,
  sameHeaders,
  sameOutlineOwner,
  type BlockSnapshot,
  type OutlineOwner,
  type PageDirectoryEntry,
} from "../../core-port/snapshot";
import { flattenOutline, rowIndexOf, type OutlineRow } from "../../entities/outline";
import { useI18n, type MessageKey } from "../../i18n";
import { useImmediateState, useLatest } from "../../lib/react";
import {
  caretAnchor,
  elementAnchor,
  pointAnchor,
  snapshotAnchor,
  type Anchor,
} from "@/ui/anchored";
import { isTouch, useTouch } from "@/ui/input-modality";
import { holdKeyboard } from "@/ui/keyboard-bridge";
import { CARET_RELEASED, focusOverlayOwner, isTextEntry } from "@/ui/overlay-focus";
import { useCommands } from "../commands/context";
import { useShortcutBindings } from "../commands/shortcuts";
import { useNotify } from "../notify/context";
import { useSession, useSessionSelector } from "../shell/session-context";
import { useHistoryActions, type HistoryRevealRequest } from "../history/context";
import { PropertyPicker } from "../properties/PropertyPicker";
import { TagPicker } from "../properties/TagPicker";
import { createQueryCommand } from "../query/commands";
import { cycleTaskCommand } from "../tasks/commands";
import { useEditorKeymap } from "../settings/preferences";
import { codeFence, fencedSource, withInfo } from "../code/fence";
import { transformAutoClosers, type AutoCloserMarker } from "../blocks/editor/auto-pair";
import {
  useBlockActivationEntrance,
  vimModeForActivation,
  type BlockActivationMethod,
} from "../blocks/editor/activation";
import {
  BlockPageMenu,
  BlockSlashMenu,
  BlockTagMenu,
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
import {
  bufferCommand,
  bufferIsClean,
  bufferSplices,
  projectBuffer,
} from "../../content/content-buffer";
import { contentSessionsFor, type BlockContentSession } from "../../content/content-session";
import { inlineSelection, writeInlineClipboard } from "../blocks/editor/inline-clipboard";
import { joinInlineContentProjections, planInlineEdit } from "../../content/inline-content";
import { buildSlashItems, filterSlashItems, type SlashItem } from "../blocks/editor/slash-commands";
import { textOffset } from "../blocks/editor/selection";
import { BLOCK_SURFACE_POLICY } from "../blocks/editor/surface-policy";
import {
  caretForVerticalEntry,
  normalCaretAfterEdit,
  wordEditsAcrossUnits,
  wordMotionAcrossUnits,
  type VimMode,
  type VimVisualLineCommand,
  type VimWordMotionCommand,
} from "../blocks/editor/vim/engine";
import { vimKeyFromEvent } from "../blocks/editor/vim/dom";
import { useVimSession } from "../blocks/editor/vim/session";
import { BlockMenu } from "./BlockMenu";
import { MemoBlockRow, blockRowProps } from "./BlockRow";
import {
  buildClipboardBundle,
  createOutlineFragment,
  isPlainEmptyBlock,
  setClipboardData,
  writeClipboardBundle,
  type OutlineClipboardItem,
} from "./clipboard";
import { blockTextarea, cssEscape, FLOATING_OVERLAY_SELECTOR, keepingPageStill } from "./dom";
import {
  projectPendingOperations,
  useOutlineDraftState,
  type OutlineDraftAction,
  type PendingMerge,
} from "./draft-state";
import { EMPTY_PROJECTION, type EditorContext } from "./editor";
import { overlayReducer, type PropertyRequest, type TagRequest } from "./interaction-state";
import { onBlockKeyDown } from "./keyboard";
import { MobileEditorToolbar } from "./MobileEditorToolbar";
import {
  coveredIds,
  coveredMask,
  edgeVisualLineIndex,
  sameIds,
  selectableIds,
  selectionRoots,
  stepVisualLineIndex,
  type DropTarget,
} from "./selection";
import {
  ancestorPath,
  litFor,
  nextCollapsed,
  rowAbove,
  siblingMove,
  survivorAfter,
} from "./structure";
import { useBlockSelection, type VisualLineRange } from "./use-block-selection";
import { useDraftSaving } from "./use-draft-saving";
import { usePointerGestures } from "./use-pointer-gestures";
import { usePendingStructure } from "./use-pending-structure";
import { useCaretPresence } from "./use-presence";

/**
 * How long a row the user just uncovered carries `data-revealed`. Matches
 * `--dur-disclose` plus a frame, so the attribute outlives the animation it
 * starts rather than cutting it off part-way.
 */
const REVEAL_MS = 220;
const NOTHING_REVEALED: ReadonlySet<string> = new Set();
const NO_AUTO_CLOSERS: readonly AutoCloserMarker[] = [];
/** No block resolved yet — the open/closed decision doesn't depend on presence. */
const NO_TAGS: ReadonlySet<string> = new Set();

const VIM_MODE_MESSAGE = {
  normal: "vim.mode.normal",
  insert: "vim.mode.insert",
  "operator-pending": "vim.mode.operatorPending",
  "visual-line": "vim.mode.visualLine",
} as const satisfies Record<VimMode, MessageKey>;

interface NavigationRevealRequest {
  id: string;
  sequence: number;
}

type TagOption = BlockTagOption;
type PageOption = BlockPageOption;

interface OutlinerProps {
  owner: OutlineOwner;
  blocks: BlockSnapshot[];
  scrollElement: HTMLElement | null;
}

/**
 * Callers name the owner with a fresh literal. One outline is one document, so
 * it re-renders only when its blocks or scroll container change, and its rows
 * see one owner identity for as long as it is mounted.
 */
export const Outliner = memo(
  OutlinerView,
  (left, right) =>
    left.owner.kind === right.owner.kind &&
    left.owner.id === right.owner.id &&
    left.blocks === right.blocks &&
    left.scrollElement === right.scrollElement,
);

function OutlinerView({ owner: ownerProp, blocks, scrollElement }: OutlinerProps) {
  const ownerKind = ownerProp.kind;
  const ownerId = ownerProp.id;
  const owner = useMemo(
    () => ({ kind: ownerKind, id: ownerId }) as OutlineOwner,
    [ownerKind, ownerId],
  );
  const session = useSession();
  // An outline follows its own document and the names it can reference; an
  // edit to another document on screen leaves it alone.
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.readonlyReason === right.readonlyReason &&
      left.presence === right.presence &&
      findOutline(left.snapshot, owner) === findOutline(right.snapshot, owner) &&
      sameHeaders(left.snapshot, right.snapshot),
  );
  const commands = useCommands();
  const history = useHistoryActions();
  const notify = useNotify();
  const bindings = useShortcutBindings();
  const keymap = useEditorKeymap();
  const vim = useVimSession(keymap === "vim");
  const { message, compare } = useI18n();
  const readonly = state.readonlyReason !== null;
  const ownerRef = useLatest(owner);

  // ── The outline as shown ──────────────────────────────────────────────────
  //
  // GraphSession resolves commands only after reconciling its snapshot, so the
  // authoritative outline is read from it directly: a parent render that still
  // carries the previous page object cannot briefly remove a row.
  const outline = findOutline(state.snapshot, owner) ?? { blocks };
  const outlineRef = useLatest(outline);
  const pageDirectory = useMemo(
    () =>
      state.snapshot.page_directory ??
      state.snapshot.pages.map((page) => ({
        id: page.id,
        title: page.title,
        journal_date: null,
        deleted: false,
      })),
    [state.snapshot.page_directory, state.snapshot.pages],
  );
  const {
    state: draftState,
    dispatch: applyDraft,
    read: readDraftState,
  } = useOutlineDraftState(session, owner);
  /** The page names drafts are projected with; held still while input is mid-flight. */
  const editorDirectory = useRef<readonly PageDirectoryEntry[]>([]);
  const dispatchDraft = useCallback(
    (action: OutlineDraftAction) => {
      applyDraft(
        action.type === "edit"
          ? { ...action, contentIfAbsent: findBlock(outlineRef.current, action.id)?.content }
          : action,
        editorDirectory.current,
      );
    },
    [applyDraft, outlineRef],
  );
  const readDraft = useCallback(
    (id: string) => {
      const buffer = readDraftState().buffers.get(id);
      return buffer ? projectBuffer(buffer, editorDirectory.current) : undefined;
    },
    [readDraftState],
  );

  // ── Floating layers ───────────────────────────────────────────────────────
  const [overlay, dispatchOverlay] = useReducer(overlayReducer, { kind: "none" });
  const propertyRequest = overlay.kind === "property" ? overlay.request : null;
  const tagRequest = overlay.kind === "tag" ? overlay.request : null;
  const slashRequest = overlay.kind === "slash" ? overlay.request : null;
  const slashActive = overlay.kind === "slash" ? overlay.active : 0;
  const hashRequest = overlay.kind === "hash" ? overlay.request : null;
  const hashActive = overlay.kind === "hash" ? overlay.active : 0;
  const pageRequest = overlay.kind === "page" ? overlay.request : null;
  const pageActive = overlay.kind === "page" ? overlay.active : 0;
  const menuFor = overlay.kind === "menu" ? overlay.blockId : null;
  const menuAnchor = overlay.kind === "menu" ? overlay.anchor : null;
  const setPropertyRequest = useCallback((request: PropertyRequest | null) => {
    dispatchOverlay(
      request
        ? { type: "open", overlay: { kind: "property", request } }
        : { type: "close", kind: "property" },
    );
  }, []);
  const setTagRequest = useCallback((request: TagRequest | null) => {
    dispatchOverlay(
      request
        ? { type: "open", overlay: { kind: "tag", request } }
        : { type: "close", kind: "tag" },
    );
  }, []);
  const closeCompletion = useCallback((kind: "slash" | "hash" | "page") => {
    dispatchOverlay({ type: "close", kind });
  }, []);
  const activateCompletion = useCallback((kind: "slash" | "hash" | "page", index: number) => {
    dispatchOverlay({ type: "activate", kind, index });
  }, []);
  const setMenuFor = useCallback((blockId: string | null, anchor: Anchor = null) => {
    dispatchOverlay(
      blockId
        ? { type: "open", overlay: { kind: "menu", blockId, anchor } }
        : { type: "close", kind: "menu" },
    );
  }, []);

  const composing = useRef(false);
  const [compositionRevision, finishComposition] = useReducer(
    (revision: number) => revision + 1,
    0,
  );
  // Native composition and completion consume the projection that received
  // their input. Releasing either boundary picks up the latest page directory.
  if (!composing.current && !slashRequest && !hashRequest && !pageRequest) {
    editorDirectory.current = pageDirectory;
  }
  const draftProjections = useMemo(
    () =>
      new Map(
        [...draftState.buffers].map(([id, buffer]) => [
          id,
          projectBuffer(buffer, editorDirectory.current),
        ]),
      ),
    [
      draftState.buffers,
      pageDirectory,
      compositionRevision,
      slashRequest,
      hashRequest,
      pageRequest,
    ],
  );

  const [collapsed, setCollapsed, collapsedRef] = useImmediateState<ReadonlySet<string>>(new Set());
  const [revealed, setRevealed] = useState<ReadonlySet<string>>(NOTHING_REVEALED);
  const revealTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const reveal = useCallback((ids: ReadonlySet<string>) => {
    setRevealed(ids);
    if (revealTimer.current) clearTimeout(revealTimer.current);
    revealTimer.current = setTimeout(() => {
      revealTimer.current = null;
      setRevealed(NOTHING_REVEALED);
    }, REVEAL_MS);
  }, []);
  useEffect(
    () => () => {
      if (revealTimer.current) clearTimeout(revealTimer.current);
    },
    [],
  );

  const projectedCollapsed = useMemo(() => {
    const projected = new Set(collapsed);
    for (const operation of draftState.pendingOperations) {
      if (operation.kind === "merge" && !collapsed.has(operation.targetId)) {
        projected.delete(operation.sourceId);
      }
    }
    return projected;
  }, [collapsed, draftState.pendingOperations]);
  const structuralRows = useMemo(
    () => flattenOutline(outline, projectedCollapsed),
    [outline, projectedCollapsed],
  );
  const pendingProjection = useMemo(
    () => projectPendingOperations(structuralRows, draftState.pendingOperations, draftProjections),
    [draftProjections, draftState.pendingOperations, structuralRows],
  );
  const rows = pendingProjection.rows;
  const rowsRef = useLatest(rows);
  const menuRow = menuFor === null ? null : (rows.find((row) => row.block.id === menuFor) ?? null);

  // ── Caret and selection ───────────────────────────────────────────────────
  const selection = useBlockSelection({
    outlineRef,
    revision: state.revision,
    resetVim: vim.reset,
  });
  const {
    selected,
    setSelected,
    selectedRef,
    visualLine,
    setVisualLine,
    visualLineRef,
    anchorId,
    clearVisualLineState,
    clearSelection,
    deselect,
  } = selection;
  const selectionCount = useMemo(
    () => rows.reduce((count, row) => count + Number(selected.has(row.block.id)), 0),
    [rows, selected],
  );

  const [focusedId, setFocusedId, focusedRef] = useImmediateState<string | null>(null);
  const pendingCaret = useRef<number | null>(null);
  const tabLeaves = useRef(false);
  /**
   * A press that lands in a settled line is a pointer-owned entrance — the reader
   * is going to write — but the browser hands that entrance over as a bare
   * `focus`, and the `click` that would have said so arrives one paint too late.
   * The press marks itself on the way down, and the entrance is read rather than
   * guessed.
   */
  const activationEntrance = useBlockActivationEntrance();
  const [sourceId, setSourceId, sourceIdRef] = useImmediateState<string | null>(null);
  const [languageFor, setLanguageFor] = useState<string | null>(null);
  /** Whether `value` is edited as code here: a code block not opened as source. */
  const editsAsCode = (id: string, value: string) =>
    sourceIdRef.current !== id && codeFence(value) !== null;
  // Source editing is an act on one block; it ends when the caret leaves it.
  useEffect(() => {
    if (sourceId !== null && focusedId !== sourceId) setSourceId(null);
  }, [focusedId, setSourceId, sourceId]);

  const revealSequence = useRef(0);
  const [navigationReveal, setNavigationReveal] = useState<NavigationRevealRequest | null>(null);
  const revealNavigationTarget = useCallback((id: string | null) => {
    if (id === null) {
      setNavigationReveal(null);
      return;
    }
    revealSequence.current += 1;
    setNavigationReveal({ id, sequence: revealSequence.current });
  }, []);
  const [navigationHighlight, setNavigationHighlight] = useState<HistoryRevealRequest | null>(null);
  useEffect(() => {
    if (!navigationHighlight) return;
    const timer = setTimeout(() => setNavigationHighlight(null), 1100);
    return () => clearTimeout(timer);
  }, [navigationHighlight]);

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const sectionRef = useRef<HTMLElement | null>(null);

  /**
   * One entrance to a caret. Pointer-owned entrances start writing; keyboard
   * and programmatic moves retain the modal state. Visual Line is cleared here
   * without an intermediate Normal reset, so call order cannot overwrite the
   * mode chosen by the same activation.
   */
  const activateBlock = useCallback(
    (id: string | null, caret: number | undefined, inputMethod: BlockActivationMethod) => {
      const previous = focusedRef.current;
      if (previous !== null && previous !== id) {
        dispatchDraft({ type: "clear-auto-closers", ids: [previous] });
      }
      pendingCaret.current = caret ?? null;
      setFocusedId(id);
      // The caret and the block selection are two answers to "what does the next
      // command act on", so only one of them may exist at a time.
      if (id !== null) {
        const leavingVisualLine = visualLineRef.current !== null;
        deselect();
        clearVisualLineState();
        const activationMode = vimModeForActivation(keymap, readonly, inputMethod);
        if (activationMode) vim.reset(activationMode);
        else if (keymap === "vim" && leavingVisualLine) vim.reset();
      }
      revealNavigationTarget(
        id !== null && (inputMethod === "keyboard" || inputMethod === "programmatic") ? id : null,
      );
    },
    [
      clearVisualLineState,
      deselect,
      dispatchDraft,
      keymap,
      readonly,
      revealNavigationTarget,
      vim.reset,
    ],
  );

  /**
   * Focus leaving a row's text is what returns a Markdown block to its reading
   * projection. It has to be answered here rather than in the row, because a
   * `blur` says only that the textarea lost focus — never where focus went — and
   * the row is not the thing that knows: the answer arrives with the next focus
   * event, and for a press on quiet space it is "nowhere at all".
   *
   * Two destinations are *not* leaving: something else inside the same row (a
   * chip, the bullet), and anything floating over the page (a menu, the property
   * picker, a dialog) — in both cases the caret is coming straight back, and
   * re-rendering the row underneath the thing that is opening is exactly what it
   * must not do.
   *
   * Switching to another window needs no case of its own. Every engine keeps
   * `document.activeElement` on the element that had focus when the window loses
   * it — that is how the caret is still there on return — so the same test that
   * asks "is focus still in this row?" answers this too.
   */
  const endEdit = useCallback(
    (id: string) => {
      if (focusedRef.current !== id) return;
      dispatchDraft({ type: "clear-auto-closers", ids: [id] });
      setFocusedId(null);
      revealNavigationTarget(null);
    },
    [dispatchDraft, revealNavigationTarget],
  );

  const releaseFocus = useCallback(
    (id: string) => {
      requestAnimationFrame(() => {
        if (focusedRef.current !== id) return;
        const active = document.activeElement;
        if (active instanceof Element) {
          // On touch an edit is its keyboard: a control elsewhere in the row
          // took the caret away, and nothing will hand it back.
          const inRow = active.closest(`[data-block-id="${cssEscape(id)}"]`);
          if (inRow && !(isTouch() && !isTextEntry(active))) return;
          if (active.closest(`[data-block-toolbar-for="${cssEscape(id)}"]`)) return;
          if (active.closest(FLOATING_OVERLAY_SELECTOR)) return;
        }
        endEdit(id);
      });
    },
    [endEdit],
  );

  /**
   * Hands the keyboard to the tree. A selection and a caret are the two answers
   * to "what does the next key act on", so taking one has to take the other's
   * focus with it — otherwise ⌫ reaches a textarea while rows sit highlighted.
   */
  const takeTreeFocus = useCallback(() => {
    if (focusedRef.current !== null) {
      dispatchDraft({ type: "clear-auto-closers", ids: [focusedRef.current] });
    }
    setFocusedId(null);
    const active = document.activeElement;
    if (active instanceof HTMLTextAreaElement) active.blur();
    viewportRef.current?.focus({ preventScroll: true });
    revealNavigationTarget(null);
  }, [dispatchDraft, revealNavigationTarget]);

  // ── Saving and presence ───────────────────────────────────────────────────
  const completionBlock =
    slashRequest?.blockId ?? hashRequest?.blockId ?? pageRequest?.blockId ?? null;
  const { flushNow, scheduleFlush, cancelFlush } = useDraftSaving({
    session,
    ownerRef,
    readDraftState,
    composing,
    heldBlock: completionBlock,
    onFailure: (error) => notify.failure(message("failure.lastEdit"), error),
  });
  const publishSelection = useCaretPresence(session, owner, focusedId);

  /**
   * Stages the text edit that consumed a completion token, so the property
   * picker can commit it together with its own write: neither half survives a
   * rejection of the other, and one undo restores both.
   */
  const stageDraftSplice = useCallback(
    (id: string, next: string): Command | null => {
      cancelFlush(id);
      if (readDraft(id)?.markdown !== next) dispatchDraft({ type: "edit", id, value: next });
      const buffer = readDraftState().buffers.get(id);
      const command = buffer && bufferCommand(buffer, ownerRef.current, id);
      if (!command) return null;
      dispatchDraft({ type: "settle", id });
      return command;
    },
    [cancelFlush, dispatchDraft, ownerRef, readDraft, readDraftState],
  );

  /** Commits a block's text together with a semantic action chosen while typing it. */
  const commitDraftWith = useCallback(
    async (id: string, next: string, action: Command | null, failure: string) => {
      cancelFlush(id);
      if (readDraft(id)?.markdown !== next) dispatchDraft({ type: "edit", id, value: next });
      try {
        await contentSessionsFor(session)
          .target(ownerRef.current, id)
          .submit(action ? [action] : []);
      } catch (error) {
        notify.failure(failure, error);
      }
    },
    [cancelFlush, dispatchDraft, notify, ownerRef, readDraft, session],
  );

  const run = useCallback(
    (command: Command, summary: string) =>
      session.execute(command).catch((error: unknown) => {
        notify.failure(summary, error);
        return undefined;
      }),
    [notify, session],
  );

  const runHistory = useCallback(
    (id: string, redo: boolean) => {
      void (async () => {
        if (!(await flushNow(id))) return;
        try {
          await history.run(redo ? "redo" : "undo", {
            kind: "outline",
            owner: ownerRef.current,
            blockId: id,
          });
          // The shared target rebases history publications, including newer input.
        } catch (error) {
          notify.failure(redo ? message("failure.redo") : message("failure.undo"), error);
        }
      })();
    },
    [flushNow, history, message, notify, ownerRef],
  );

  // ── Block identity ────────────────────────────────────────────────────────

  // A block created from a reservation keeps the row it was typed into: whatever
  // this outline holds under the reservation moves to the created id inside the
  // notification that first publishes the block, so the same render shows both.
  useEffect(
    () =>
      session.onBlockCreated((reservation, blockId) => {
        if (focusedRef.current === reservation) setFocusedId(blockId);
        if (sourceIdRef.current === reservation) setSourceId(blockId);
        setLanguageFor((current) => (current === reservation ? blockId : current));
        dispatchOverlay({ type: "rename-block", from: reservation, to: blockId });
        dispatchDraft({ type: "created", reservation, blockId });
      }),
    [dispatchDraft, session, setFocusedId, setSourceId],
  );

  // Generated closers belong to a block that is still on the page.
  useEffect(() => {
    const ids = [...readDraftState().autoClosers.keys()].filter(
      (id) => !isProvisional(id) && !findBlock(outlineRef.current, id),
    );
    if (ids.length) dispatchDraft({ type: "clear-auto-closers", ids });
  }, [dispatchDraft, state.revision]);

  // A collaborator removed the block being written in; its draft now lives in
  // a new block where that one stood, and the caret follows it there.
  useEffect(
    () =>
      contentSessionsFor(session).onRecovered((from, blockId) => {
        if (!sameOutlineOwner(from.owner, ownerRef.current)) return;
        const focused = focusedRef.current;
        if (focused === from.blockId || focused === null) {
          activateBlock(blockId, undefined, "programmatic");
        }
        notify.show({
          tone: "info",
          key: "draft-recovered",
          title: message("outline.draftRecovered"),
        });
      }),
    [activateBlock, message, notify, ownerRef, session],
  );

  // A focused block that leaves the outline — undone, deleted elsewhere — hands
  // the caret to the nearest row above it, so the next keystroke has a place.
  const shownRows = useRef(rows);
  useEffect(() => {
    const before = shownRows.current;
    shownRows.current = rows;
    const focused = focusedRef.current;
    if (!focused || isProvisional(focused) || rows.some((row) => row.block.id === focused)) return;
    const position = rowIndexOf(before, focused);
    if (position < 0) return;
    const remaining = new Set(rows.map((row) => row.block.id));
    const fallback =
      before
        .slice(0, position)
        .reverse()
        .find((row) => remaining.has(row.block.id)) ?? rows[0];
    activateBlock(fallback?.block.id ?? null, undefined, "programmatic");
  }, [activateBlock, rows]);

  // ── Structural edits ──────────────────────────────────────────────────────

  const { createBlock, submitMerge } = usePendingStructure({
    session,
    ownerRef,
    outlineRef,
    collapsedRef,
    readDraftState,
    readDraft,
    dispatchDraft,
    focusedRef,
    activateBlock,
    flushNow,
    cancelFlush,
  });

  const mergeSequence = useRef(0);
  const preparingMerge = useRef(false);
  const taskCycleQueue = useRef(Promise.resolve());

  /** Moves the roots of `moving` to a drop target. */
  const moveTo = useCallback(
    (target: DropTarget, moving: ReadonlySet<string>) => {
      const roots = selectionRoots(rowsRef.current, moving);
      if (roots.length === 0) return;
      void run(
        {
          type: "move_blocks",
          block_ids: roots.map((root) => root.block.id),
          owner: ownerRef.current,
          parent: target.parentId,
          after: target.afterId,
        },
        message("failure.moveBlocks", { count: roots.length }),
      );
    },
    [message, ownerRef, rowsRef, run],
  );

  // ── Vim over the outline ──────────────────────────────────────────────────

  const visualCaret = useCallback(
    (range: VisualLineRange): number => {
      const allRows = rowsRef.current;
      const anchor = rowIndexOf(allRows, range.anchorId);
      const head = rowIndexOf(allRows, range.headId);
      const row = allRows[head];
      if (!row) return 0;
      const value = readDraft(row.block.id)?.markdown ?? row.block.markdown;
      if (head === anchor) return Math.min(range.returnCaret, value.length);
      return caretForVerticalEntry(value, head < anchor ? -1 : 1, range.returnColumn);
    },
    [readDraft, rowsRef],
  );

  const exitVisualLine = useCallback(
    (range: VisualLineRange) => {
      const caret = visualCaret(range);
      setVisualLine(null);
      anchorId.current = null;
      setSelected(new Set());
      return caret;
    },
    [anchorId, setSelected, setVisualLine, visualCaret],
  );

  const runVimVisualLine = useCallback(
    (command: VimVisualLineCommand, row?: OutlineRow, allRows: OutlineRow[] = rowsRef.current) => {
      if (command.action === "begin") {
        if (!row || readonly || isProvisional(row.block.id)) {
          vim.reset();
          return;
        }
        void flushNow(row.block.id);
        const anchor = rowIndexOf(allRows, row.block.id);
        if (anchor < 0) {
          vim.reset();
          return;
        }
        const head = stepVisualLineIndex(allRows, anchor, anchor, 1, command.count - 1);
        const range: VisualLineRange = {
          anchorId: row.block.id,
          headId: allRows[head].block.id,
          returnCaret: command.caret,
          returnColumn: command.column,
        };
        anchorId.current = range.anchorId;
        setVisualLine(range);
        setSelected(selectableIds(allRows, anchor, head));
        takeTreeFocus();
        revealNavigationTarget(range.headId);
        return;
      }

      const range = visualLineRef.current;
      if (!range) {
        vim.reset();
        return;
      }
      const anchor = rowIndexOf(allRows, range.anchorId);
      const head = rowIndexOf(allRows, range.headId);
      if (anchor < 0 || head < 0) {
        clearSelection();
        return;
      }

      if (command.action === "move" || command.action === "edge") {
        const target =
          command.action === "move"
            ? stepVisualLineIndex(allRows, anchor, head, command.direction, command.count)
            : edgeVisualLineIndex(allRows, anchor, command.edge);
        const next = { ...range, headId: allRows[target].block.id };
        setVisualLine(next);
        setSelected(selectableIds(allRows, anchor, target));
        revealNavigationTarget(next.headId);
        return;
      }
      if (command.action === "cancel") {
        activateBlock(range.headId, exitVisualLine(range), "keyboard");
        return;
      }

      const roots = selectionRoots(allRows, selectedRef.current);
      if (roots.length === 0) {
        activateBlock(range.headId, exitVisualLine(range), "keyboard");
        return;
      }
      const blockIds = roots.map((entry) => entry.block.id);
      if (command.action === "delete") {
        const mask = coveredMask(allRows, selectedRef.current);
        const fallback = survivorAfter(allRows, mask, mask.findIndex(Boolean));
        exitVisualLine(range);
        void run(
          { type: "delete_blocks", owner, block_ids: blockIds },
          message("failure.deleteBlocks", { count: roots.length }),
        ).then(() => activateBlock(fallback?.block.id ?? null, 0, "programmatic"));
        return;
      }
      activateBlock(range.headId, exitVisualLine(range), "keyboard");
      void run(
        {
          type: command.action === "indent" ? "indent_blocks" : "outdent_blocks",
          owner,
          block_ids: blockIds,
        },
        message(command.action === "indent" ? "failure.indentBlock" : "failure.outdentBlock"),
      );
    },
    [
      activateBlock,
      anchorId,
      clearSelection,
      flushNow,
      exitVisualLine,
      message,
      owner,
      readonly,
      revealNavigationTarget,
      rowsRef,
      run,
      selectedRef,
      setSelected,
      setVisualLine,
      takeTreeFocus,
      vim.reset,
      visualLineRef,
    ],
  );

  const runVimWordMotion = useCallback(
    (
      command: VimWordMotionCommand,
      row: OutlineRow,
      units: OutlineRow[],
      textarea: HTMLTextAreaElement,
    ) => {
      const current = units.findIndex((entry) => entry.block.id === row.block.id);
      if (current < 0) return;
      const values = units.map(
        (entry) => readDraft(entry.block.id)?.markdown ?? entry.block.markdown,
      );

      if (command.operator === null) {
        const target = wordMotionAcrossUnits(
          values,
          { unit: current, offset: command.caret },
          command.motion,
          command.count,
        );
        const targetRow = units[target.unit];
        if (!targetRow) return;
        if (targetRow.block.id === row.block.id) {
          textarea.setSelectionRange(target.offset, target.offset);
          publishSelection(row.block.id, textarea);
          return;
        }
        void flushNow(row.block.id);
        activateBlock(targetRow.block.id, target.offset, "keyboard");
        return;
      }

      if (readonly) return;
      const plan = wordEditsAcrossUnits(
        values,
        { unit: current, offset: command.caret },
        command.motion,
        command.count,
      );
      if (plan.edits.length === 0) {
        if (command.operator === "change") vim.reset();
        return;
      }

      const updates = plan.edits.flatMap((edit) => {
        const targetRow = units[edit.unit];
        if (!targetRow) return [];
        const value = values[edit.unit];
        return [{ row: targetRow, next: `${value.slice(0, edit.from)}${value.slice(edit.to)}` }];
      });
      if (updates.length === 0) return;

      for (const update of updates) void flushNow(update.row.block.id);
      for (const update of updates) {
        dispatchDraft({
          type: "edit",
          id: update.row.block.id,
          value: update.next,
          baselineIfAbsent: update.row.block.markdown,
          autoClosers: [],
        });
      }
      closeCompletion("slash");
      closeCompletion("hash");
      closeCompletion("page");

      const caretRow = units[plan.caret.unit];
      if (!caretRow) return;
      const caretValue =
        updates.find((update) => update.row.block.id === caretRow.block.id)?.next ??
        values[plan.caret.unit];
      const caret =
        command.operator === "change"
          ? Math.min(plan.caret.offset, caretValue.length)
          : normalCaretAfterEdit(caretValue, plan.caret.offset);
      const currentUpdate = updates.find((update) => update.row.block.id === row.block.id);
      if (caretRow.block.id === row.block.id) {
        if (currentUpdate) textarea.value = currentUpdate.next;
        textarea.setSelectionRange(caret, caret);
        publishSelection(row.block.id, textarea);
      } else {
        activateBlock(caretRow.block.id, caret, "keyboard");
      }

      const ids = updates.map((update) => update.row.block.id);
      const splices = updates.flatMap((update) => {
        const buffer = readDraftState().buffers.get(update.row.block.id);
        if (!buffer) return [];
        const result = bufferSplices(buffer, update.row.block.id);
        dispatchDraft({ type: "settle", id: update.row.block.id });
        return result;
      });
      if (splices.length === 0) return;
      void session
        .execute({ type: "splice_block_contents", owner, splices })
        .catch((error: unknown) => {
          dispatchDraft({ type: "clear", ids });
          notify.failure(message("failure.lastEdit"), error);
        });
    },
    [
      activateBlock,
      closeCompletion,
      dispatchDraft,
      flushNow,
      message,
      notify,
      owner,
      publishSelection,
      readDraft,
      readDraftState,
      readonly,
      session,
      vim.reset,
    ],
  );

  // ── Pointer ───────────────────────────────────────────────────────────────

  const {
    pointerGesture,
    pressedSourceId,
    onGripPointerDown,
    onSurfacePointerDown,
    onBulletPointerDown,
  } = usePointerGestures({
    rowsRef,
    viewportRef,
    sectionRef,
    scrollElement,
    readonly,
    focusedRef,
    selection,
    takeTreeFocus,
    activateBlock,
    moveTo,
  });
  const dragging = pointerGesture.kind === "dragging";
  const marqueeing = pointerGesture.kind === "selecting";
  const drop = pointerGesture.kind === "dragging" ? pointerGesture.drop : null;

  // Whether the press now in flight began while something was floating over the
  // page. It has to be sampled here, on `window` in the capture phase, because
  // that is the only listener that runs *before* React Aria's own document-level
  // dismisser: by the time a click reaches the append region, the menu it was
  // aimed past has already been unmounted, and asking "is a menu open?" then
  // always answers no. See `dismissTransient`.
  const overlayAtPressStart = useRef(false);
  useEffect(() => {
    const sample = () => {
      overlayAtPressStart.current = document.querySelector(FLOATING_OVERLAY_SELECTOR) !== null;
    };
    window.addEventListener("pointerdown", sample, true);
    return () => window.removeEventListener("pointerdown", sample, true);
  }, []);

  const onRowContextMenu = useCallback(
    (row: OutlineRow, event: React.MouseEvent) => {
      event.preventDefault();
      if (isProvisional(row.block.id)) return;
      // Right-clicking outside the selection collapses it onto the row under the
      // pointer; inside it, the selection is what the menu is about.
      if (!selectedRef.current.has(row.block.id)) {
        anchorId.current = row.block.id;
        setSelected(new Set());
      }
      const textarea =
        event.currentTarget
          .closest<HTMLElement>('[data-testid="outline-row"]')
          ?.querySelector<HTMLTextAreaElement>("textarea") ?? null;
      setMenuFor(row.block.id, pointAnchor(event.clientX, event.clientY, textarea));
    },
    [anchorId, selectedRef, setMenuFor, setSelected],
  );

  // ── Clipboard ─────────────────────────────────────────────────────────────

  const copySelection = useCallback(() => {
    const fragment = createOutlineFragment(state.snapshot, outline, selectedRef.current);
    if (!fragment) return;
    void writeClipboardBundle(buildClipboardBundle(fragment)).catch((error: unknown) => {
      notify.failure(message("failure.copyBlocks"), error);
    });
  }, [message, notify, outline, selectedRef, state.snapshot]);

  const onCopySelection = useCallback(
    (event: ClipboardEvent<HTMLDivElement>) => {
      if (selectedRef.current.size === 0) return;
      const fragment = createOutlineFragment(state.snapshot, outline, selectedRef.current);
      if (!fragment) return;
      event.preventDefault();
      setClipboardData(event.clipboardData, buildClipboardBundle(fragment));
    },
    [outline, selectedRef, state.snapshot],
  );

  /** Pastes blocks after a row, or in its place when the row is an empty line. */
  const pasteBlocks = useCallback(
    (
      row: OutlineRow,
      command: (placement: {
        parent: string | null;
        index: number;
        replace: string | null;
      }) => Command,
    ) => {
      void flushNow(row.block.id);
      const draft = readDraft(row.block.id)?.markdown ?? row.block.markdown;
      const replace = isPlainEmptyBlock(row.block, draft) ? row.block.id : null;
      void session
        .execute(
          command({ parent: row.parentId, index: replace ? row.index : row.index + 1, replace }),
        )
        .then(
          (result) => {
            if (result.created_block) activateBlock(result.created_block, undefined, "keyboard");
          },
          (error: unknown) => notify.failure(message("failure.pasteBlocks"), error),
        );
    },
    [activateBlock, flushNow, message, notify, readDraft, session],
  );

  const pasteOutline = useCallback(
    (row: OutlineRow, items: OutlineClipboardItem[]) => {
      if (readonly || items.length === 0) return;
      pasteBlocks(row, (placement) => ({ type: "insert_outline", owner, ...placement, items }));
    },
    [owner, pasteBlocks, readonly],
  );

  const pasteFragment = useCallback(
    (row: OutlineRow, fragment: OutlineFragment) => {
      if (readonly || fragment.items.length === 0) return;
      pasteBlocks(row, (placement) => ({ type: "paste_outline", owner, ...placement, fragment }));
    },
    [owner, pasteBlocks, readonly],
  );

  // ── Completions ───────────────────────────────────────────────────────────

  const slashItems = useMemo(() => buildSlashItems(message), [message]);
  const slashResults = useMemo(
    () => (slashRequest ? filterSlashItems(slashItems, slashRequest.query) : []),
    [slashItems, slashRequest],
  );
  const slashIndex = Math.min(slashActive, Math.max(slashResults.length - 1, 0));
  const hashResults = useMemo<TagOption[]>(() => {
    if (!hashRequest) return [];
    const present = new Set(findBlock(outline, hashRequest.blockId)?.tags ?? []);
    return filterTagOptions(
      state.snapshot.tags,
      hashRequest.query,
      present,
      compare,
      pageDirectory,
    );
  }, [compare, hashRequest, outline, state.snapshot.tags, pageDirectory]);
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
      ? filterTagOptions(state.snapshot.tags, hash.query, NO_TAGS, compare, pageDirectory).length >
        0
      : false;
    dispatchOverlay({
      type: "set-completion",
      overlay: hash && open ? { kind: "hash", request: request(hash), active: 0 } : null,
    });
    return open;
  };

  // ── The editor ────────────────────────────────────────────────────────────

  const draftOf = (row: OutlineRow) =>
    pendingProjection.content.get(row.block.id)?.markdown ??
    draftProjections.get(row.block.id)?.markdown ??
    row.block.markdown;
  const pageReferencesOf = (block: BlockSnapshot) =>
    pendingProjection.content.get(block.id)?.pageReferences ??
    draftProjections.get(block.id)?.pageReferences ??
    block.page_references ??
    [];

  const indent = (row: OutlineRow) => {
    void flushNow(row.block.id);
    // The block becomes the last child of the sibling above it. A collapsed
    // sibling opens, so the block and its caret stay where the reader is.
    const siblings = row.parentId
      ? (findBlock(outlineRef.current, row.parentId)?.children ?? [])
      : outlineRef.current.blocks;
    const parent = siblings[row.index - 1]?.id;
    if (parent && collapsedRef.current.has(parent)) {
      setCollapsed((current) => nextCollapsed(current, parent));
    }
    void run(
      { type: "indent_blocks", owner, block_ids: [row.block.id] },
      message("failure.indentBlock"),
    );
  };
  const outdent = (row: OutlineRow) => {
    void flushNow(row.block.id);
    void run(
      { type: "outdent_blocks", owner, block_ids: [row.block.id] },
      message("failure.outdentBlock"),
    );
  };
  /** One user gesture over a selection crosses the core boundary as one command. */
  const restructureSelection = (type: "indent_blocks" | "outdent_blocks") => {
    const roots = selectionRoots(rowsRef.current, selectedRef.current);
    if (roots.length === 0) return;
    void run(
      { type, owner, block_ids: roots.map((root) => root.block.id) },
      message(type === "indent_blocks" ? "failure.indentBlock" : "failure.outdentBlock"),
    );
  };

  const editor: EditorContext = {
    session,
    notify,
    message,
    owner,
    graphId: state.snapshot.graph_id,
    readonly,
    keymap,
    vim,
    focusedId,
    pendingCaret,
    tabLeaves,
    activationEntrance,
    propertyRequest,
    tagRequest,
    slashRequest,
    slashResults,
    slashActive: slashIndex,
    hashRequest,
    hashResults,
    hashActive: hashIndex,
    pageRequest,
    pageResults,
    pageActive: pageIndex,
    menuFor,
    menuAnchor,
    covered: selected,
    revealed,
    navigationHighlight,
    selectionCount,
    presence: [...state.presence.values()].filter(
      (peer) => peer.owner !== undefined && sameOutlineOwner(peer.owner, owner),
    ),
    sourceId,
    languageFor,
    toggleSource: (row) => {
      const id = row.block.id;
      const textarea = blockTextarea(id);
      setSourceId(sourceIdRef.current === id ? null : id);
      activateBlock(id, textarea?.selectionStart, "keyboard");
    },
    setLanguage: (row, info) => {
      if (readonly) return;
      const value = readDraft(row.block.id)?.markdown ?? row.block.markdown;
      const fence = codeFence(value);
      if (!fence || fence.info === info) return;
      dispatchDraft({
        type: "edit",
        id: row.block.id,
        value: withInfo(value, fence, info),
        baselineIfAbsent: row.block.markdown,
        autoClosers: [],
      });
      void flushNow(row.block.id);
    },
    openLanguage: setLanguageFor,
    activateBlock,
    releaseFocus,
    endEdit,
    publishSelection,
    takeTreeFocus,
    selectOnly: (row) => {
      if (isProvisional(row.block.id)) return;
      anchorId.current = row.block.id;
      takeTreeFocus();
      const index = rowIndexOf(rowsRef.current, row.block.id);
      setSelected(selectableIds(rowsRef.current, index, index));
    },
    openMenu: setMenuFor,
    openProperties: (id, key, anchor = null) => {
      const element = anchor instanceof HTMLElement ? anchor : (anchor?.owner ?? null);
      setPropertyRequest({
        blockId: id,
        key,
        anchor:
          anchor instanceof HTMLTextAreaElement
            ? caretAnchor(anchor, anchor.selectionStart)
            : anchor instanceof HTMLElement
              ? elementAnchor(anchor)
              : anchor,
        selection:
          element instanceof HTMLTextAreaElement
            ? { start: element.selectionStart, end: element.selectionEnd }
            : undefined,
      });
    },
    openTags: (id, anchor = null) => {
      setTagRequest({
        blockId: id,
        anchor:
          anchor instanceof HTMLTextAreaElement
            ? caretAnchor(anchor, anchor.selectionStart)
            : anchor instanceof HTMLElement
              ? elementAnchor(anchor)
              : anchor,
      });
    },
    closeSlash: () => closeCompletion("slash"),
    setSlashActive: (index) => activateCompletion("slash", index),
    cycleTask: (row) => {
      if (readonly) return;
      // Presses queue, so each cycles from the status the one before it left.
      taskCycleQueue.current = taskCycleQueue.current.then(async () => {
        const id = await session.whenBlockCreated(row.block.id);
        const current = findOutline(session.getState().snapshot, owner);
        const block = id && current && findBlock(current, id);
        if (!block) return;
        await commitDraftWith(
          block.id,
          readDraft(block.id)?.markdown ?? block.markdown,
          cycleTaskCommand(owner, block),
          message("failure.setProperty"),
        );
      });
    },
    acceptSlash: (row, item) => {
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
    },
    closeHash: () => closeCompletion("hash"),
    setHashActive: (index) => activateCompletion("hash", index),
    acceptHash: (row, option) => {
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
    },
    copyInline: (row, event, cut) => {
      const textarea = event.currentTarget;
      const { selectionStart, selectionEnd } = textarea;
      if (selectionStart === selectionEnd) return;
      const id = row.block.id;
      const target = contentSessionsFor(session).open(owner, id, row.block.content);
      const projection = projectBuffer(target.buffer, editorDirectory.current);
      const range = inlineSelection(
        target.buffer,
        projection.markdown,
        projection.pageReferences,
        selectionStart,
        selectionEnd,
      );
      const text = projection.markdown.slice(selectionStart, selectionEnd);
      const graphId = session.getState().snapshot.graph_id;
      if (!writeInlineClipboard(event.clipboardData, graphId, text, range.content)) return;
      event.preventDefault();
      if (!cut || readonly) return;
      replaceInline(target, textarea, range, [], selectionStart);
      scheduleFlush(id);
    },
    pasteInline: (row, textarea, content) => {
      const id = row.block.id;
      const target = contentSessionsFor(session).open(owner, id, row.block.content);
      const projection = projectBuffer(target.buffer, editorDirectory.current);
      const { selectionStart, selectionEnd } = textarea;
      const range = inlineSelection(
        target.buffer,
        projection.markdown,
        projection.pageReferences,
        selectionStart,
        selectionEnd,
      );
      const inserted = projectInlineContent(content, editorDirectory.current).markdown;
      replaceInline(target, textarea, range, content, selectionStart + inserted.length);
      scheduleFlush(id);
    },
    closePage: () => closeCompletion("page"),
    setPageActive: (index) => activateCompletion("page", index),
    acceptPage: (row, option) => {
      const request = pageRequest;
      const chosen = option ?? pageResults[pageIndex];
      if (!request || request.blockId !== row.block.id || readonly || !chosen) return;
      const id = row.block.id;
      const target = contentSessionsFor(session).open(owner, id, row.block.content);
      const prepared = preparePageCompletion(
        target.buffer,
        editorDirectory.current,
        request,
        chosen,
      );
      target.replace(prepared.buffer);
      dispatchDraft({ type: "clear-auto-closers", ids: [id] });
      pendingCaret.current = prepared.caret;
      closeCompletion("page");
      void target.submit(prepared.actions).catch((error: unknown) => {
        notify.failure(message("failure.lastEdit"), error);
      });
    },
    toggleCollapse: (id) => {
      if (visualLineRef.current) clearSelection();
      const expanding = collapsedRef.current.has(id);
      const next = nextCollapsed(collapsedRef.current, id);
      const after = flattenOutline(outlineRef.current, next);
      setCollapsed(next);

      // Expanding is the one structural change in the outline that leaves no
      // other trace: rows the user has never seen simply exist on the next frame,
      // in the middle of a list, and the eye has nothing to follow. The rows this
      // gesture uncovered — and only those, never a row the virtualizer happened
      // to mount while scrolling — fade up while the chevron turns.
      if (expanding) {
        const before = new Set(rowsRef.current.map((row) => row.block.id));
        const uncovered = after.map((row) => row.block.id).filter((entry) => !before.has(entry));
        if (uncovered.length > 0) reveal(new Set(uncovered));
      }

      // A row that just went out of sight cannot stay selected: ⌫ and ⇥ resolve
      // the selection against the *visible* outline, so a hidden member would
      // make them quietly do nothing. Expanding a selected parent is the inverse
      // gesture and materializes the passengers it deliberately reveals. This
      // is a local selection gesture, unlike a later document revision, so it is
      // allowed to change concrete membership.
      if (selectedRef.current.size > 0) {
        if (expanding) {
          const expanded = coveredIds(after, selectedRef.current);
          if (!sameIds(expanded, selectedRef.current)) setSelected(expanded);
        } else {
          const visible = new Set(after.map((row) => row.block.id));
          const kept = new Set([...selectedRef.current].filter((entry) => visible.has(entry)));
          if (kept.size !== selectedRef.current.size) setSelected(kept);
        }
      }
    },
    draftOf,
    autoClosersOf: (blockId) => draftState.autoClosers.get(blockId) ?? NO_AUTO_CLOSERS,
    pageReferencesOf,
    onInput: (row, value, textarea, edit) => {
      const previous = readDraft(row.block.id)?.markdown ?? row.block.markdown;
      let closers = transformAutoClosers(
        previous,
        value,
        readDraftState().autoClosers.get(row.block.id) ?? [],
        edit?.preferredStart,
        edit?.preferredEnd,
      );
      const generated = edit?.autoCloser;
      if (generated) {
        closers = [
          ...closers.filter(
            (marker) => marker.offset !== generated.offset || marker.closer !== generated.closer,
          ),
          generated,
        ];
      }
      dispatchDraft({
        type: "edit",
        id: row.block.id,
        value,
        caret: textarea.selectionEnd,
        baselineIfAbsent: row.block.markdown,
        pageReferencesIfAbsent: row.block.page_references ?? [],
        autoClosers: closers,
      });
      if (composing.current) return;
      const completing =
        !editsAsCode(row.block.id, value) && updateCompletions(row.block.id, value, textarea);
      if (completing) cancelFlush(row.block.id);
      else scheduleFlush(row.block.id);
    },
    onCompositionStart: (row) => {
      composing.current = true;
      cancelFlush(row.block.id);
    },
    onCompositionEnd: (row, textarea) => {
      composing.current = false;
      finishComposition();
      const value = readDraft(row.block.id)?.markdown ?? row.block.markdown;
      if (editsAsCode(row.block.id, value) || !updateCompletions(row.block.id, value, textarea))
        scheduleFlush(row.block.id);
    },
    onKeyDown: (row, event) => onBlockKeyDown(editor, row, rowsRef.current, event, bindings),
    flushNow,
    runHistory,
    onGripPointerDown,
    onSurfacePointerDown,
    onBulletPointerDown,
    onRowContextMenu,
    pressStartedOverOverlay: () => overlayAtPressStart.current,
    // Clicking past a menu, a popover or a selection is first a way *out* of it.
    // The empty region under the last block is a real button — it makes a block —
    // which meant dismissing a block menu by clicking below the writing also
    // appended an empty row the user never asked for, every time. React Aria has
    // already closed its own layer by now; what is left to undo is the outline's
    // share of the same gesture.
    dismissTransient: () => {
      dispatchOverlay({ type: "close" });
      if (selectedRef.current.size > 0) clearSelection();
    },
    pasteOutline,
    pasteFragment,
    enqueuePendingInsert: (row, mode, inputMethod) => {
      createBlock(
        { kind: "insert", anchorId: row.block.id, mode, created: EMPTY_PROJECTION },
        inputMethod,
      );
    },
    enqueuePendingSplit: (row, index, head, tail, asChild, inputMethod) => {
      const leading = index === 0;
      createBlock(
        {
          kind: "split",
          anchorId: row.block.id,
          mode: leading ? "before" : asChild ? "child" : "sibling",
          splitIndex: index,
          source: leading ? tail : head,
          created: leading ? head : tail,
        },
        inputMethod,
      );
    },
    mergeBackward: (row, allRows, textarea, inputMethod) => {
      if (preparingMerge.current) return;
      const pending = isProvisional(row.block.id);
      if (readDraftState().pendingOperations.length > 0 && !pending) return;
      // The line above: the previous sibling, or its last shown descendant.
      const target = row.index > 0 ? allRows[rowIndexOf(allRows, row.block.id) - 1] : undefined;
      if (!target || (!pending && isProvisional(target.block.id))) return;
      // A block still being created saves its input behind its creation, which
      // is already ahead of the merge in the queue.
      const dirty = [target.block.id, row.block.id].filter((id) => {
        const buffer = readDraftState().buffers.get(id);
        return !isProvisional(id) && buffer && !bufferIsClean(buffer);
      });
      if (dirty.length) {
        // Establish both authored sources before installing the merged source.
        // Queue-time lowering must still see each endpoint's original pieces.
        preparingMerge.current = true;
        void Promise.all(
          dirty.map((id) => {
            cancelFlush(id);
            return contentSessionsFor(session).target(ownerRef.current, id).submit();
          }),
        )
          .then(() => {
            preparingMerge.current = false;
            const current = rowsRef.current.find((entry) => entry.block.id === row.block.id);
            if (current)
              editorRef.current.mergeBackward(current, rowsRef.current, textarea, inputMethod);
          })
          .catch((error: unknown) => {
            preparingMerge.current = false;
            notify.failure(message("failure.mergeBlock"), error);
          });
        return;
      }
      const targetContent = {
        markdown: draftOf(target),
        pageReferences: pageReferencesOf(target.block),
      };
      const projectedSource = draftOf(row);
      const projectedReferences = pageReferencesOf(row.block);
      const liveSource = textarea.value;
      const liveReferences =
        liveSource === projectedSource
          ? projectedReferences
          : (planInlineEdit(row.block.id, projectedSource, projectedReferences, liveSource)
              ?.references ?? projectedReferences);
      void flushNow(target.block.id);
      void flushNow(row.block.id);
      mergeSequence.current += 1;
      const operation: PendingMerge = {
        kind: "merge",
        id: `merge-${mergeSequence.current}`,
        sourceId: row.block.id,
        targetId: target.block.id,
        merged: joinInlineContentProjections(targetContent, {
          markdown: liveSource,
          pageReferences: liveReferences,
        }),
        joinCaret: targetContent.markdown.length,
      };
      flushSync(() => {
        dispatchDraft({ type: "enqueue", operation });
        activateBlock(target.block.id, targetContent.markdown.length, inputMethod);
      });
      submitMerge(operation);
    },
    runVimStructure: (kind, row, allRows, count) => {
      if (readonly) return;
      void flushNow(row.block.id);
      const start = rowIndexOf(allRows, row.block.id);
      if (start < 0) return;
      const ids = new Set(
        allRows
          .slice(start, Math.min(allRows.length, start + Math.max(1, count)))
          .map((entry) => entry.block.id),
      );
      const blockIds = selectionRoots(allRows, ids).map((entry) => entry.block.id);
      if (blockIds.length === 0) return;
      if (kind === "delete") {
        const fallback = survivorAfter(allRows, coveredMask(allRows, new Set(blockIds)), start);
        void run(
          { type: "delete_blocks", owner, block_ids: blockIds },
          message("failure.deleteBlocks", { count: blockIds.length }),
        ).then(() => activateBlock(fallback?.block.id ?? null, 0, "programmatic"));
        return;
      }
      void run(
        {
          type: kind === "indent" ? "indent_blocks" : "outdent_blocks",
          owner,
          block_ids: blockIds,
        },
        message(kind === "indent" ? "failure.indentBlock" : "failure.outdentBlock"),
      );
    },
    runVimVisualLine,
    runVimWordMotion,
    insertRootBlock: (index, inputMethod) => {
      void session
        .execute({ type: "insert_block", owner, parent: null, index, markdown: "" })
        .then((result) => {
          if (result.created_block) activateBlock(result.created_block, 0, inputMethod);
        })
        .catch((error: unknown) => notify.failure(message("failure.addBlock"), error));
    },
    menu: {
      addChild: (row) => {
        void flushNow(row.block.id);
        if (collapsedRef.current.has(row.block.id)) {
          setCollapsed((current) => nextCollapsed(current, row.block.id));
        }
        editor.enqueuePendingInsert(row, "child", "context_menu");
      },
      indent,
      outdent,
      move: (row, delta) => {
        void flushNow(row.block.id);
        const command = siblingMove(rowsRef.current, row, delta, owner);
        if (command)
          void run(command, message(delta < 0 ? "failure.moveBlockUp" : "failure.moveBlockDown"));
      },
      remove: (row, allRows) => {
        const previous = rowAbove(allRows, row.block.id)?.block.id ?? null;
        void run(
          { type: "delete_blocks", owner, block_ids: [row.block.id] },
          message("failure.deleteBlock"),
        ).then(() => {
          // On touch, entering the row above would raise the keyboard unasked.
          if (!isTouch()) activateBlock(previous, undefined, "programmatic");
        });
      },
      indentSelection: () => restructureSelection("indent_blocks"),
      outdentSelection: () => restructureSelection("outdent_blocks"),
      moveSelection: (delta) => {
        const roots = selectionRoots(rowsRef.current, selectedRef.current);
        const parentId = roots[0]?.parentId ?? null;
        if (roots.length === 0 || roots.some((root) => root.parentId !== parentId)) return;
        const siblings = parentId
          ? (findBlock(outlineRef.current, parentId)?.children ?? [])
          : outlineRef.current.blocks;
        const first = roots[0].index;
        const last = roots[roots.length - 1].index;
        // Only an unbroken run moves as one; a scattered one has no single place.
        if (last - first + 1 !== roots.length) return;
        if (delta < 0 ? first === 0 : last === siblings.length - 1) return;
        const after = delta < 0 ? (siblings[first - 2]?.id ?? null) : siblings[last + 1].id;
        void run(
          {
            type: "move_blocks",
            block_ids: roots.map((root) => root.block.id),
            owner,
            parent: parentId,
            after,
          },
          message("failure.moveBlocks", { count: roots.length }),
        );
      },
      removeSelection: () => {
        const roots = selectionRoots(rowsRef.current, selectedRef.current);
        if (roots.length === 0) return;
        const fallback = rowAbove(rowsRef.current, roots[0].block.id)?.block.id ?? null;
        clearSelection();
        void run(
          { type: "delete_blocks", owner, block_ids: roots.map((root) => root.block.id) },
          message("failure.deleteBlocks", { count: roots.length }),
        ).then(() => activateBlock(fallback, undefined, "programmatic"));
      },
      copySelection,
    },
  };
  // Event handlers read current actions; render values are ordinary row props.
  const editorRef = useLatest(editor);

  // ── Virtualization ────────────────────────────────────────────────────────
  //
  // The rows are virtualized against the *page* scroller, because an outline
  // scrolls together with everything above it: a title, its properties, and on a
  // tag its defaults and its query results. So "how far has the reader scrolled"
  // is measured from the top of the page, while "where does row 40 sit" is
  // measured from the top of the outline. The virtualizer compares those two
  // numbers to decide which rows exist, so it has to be told the distance
  // between their origins. Left at zero it builds the window that would be right
  // if the outline began at the top of the page — the wrong band of rows by
  // exactly the header's height. It is the same arithmetic that aims
  // `scrollToIndex`, so a revealed block landed off-screen by the same distance.
  //
  // That height is not a constant: a query panel fills in when its results
  // arrive, a disclosure opens, a default is added. So it is measured rather
  // than assumed, and re-measured whenever anything that can push the outline
  // down changes size.
  const [scrollMargin, setScrollMargin] = useState<number | null>(null);
  const populated = rows.length > 0;
  useLayoutEffect(() => {
    const viewport = viewportRef.current;
    if (!scrollElement || !viewport || !scrollElement.contains(viewport)) return;

    const measure = () => {
      const offset =
        viewport.getBoundingClientRect().top -
        scrollElement.getBoundingClientRect().top +
        scrollElement.scrollTop;
      // A fractional layout would otherwise re-render the whole outline on every
      // observation without moving a single row.
      setScrollMargin((current) =>
        current !== null && Math.abs(current - offset) < 1 ? current : offset,
      );
    };
    measure();

    // jsdom (component tests) has no layout and no ResizeObserver: there every
    // rect is 0, which is the right answer for a page with no header to clear.
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    // Everything that can move the outline down: each box between it and the
    // scroller, and everything laid out above each of those. A box that appears
    // or disappears needs no watching of its own — it changes the height of the
    // parent already in this walk.
    for (let node: Element | null = viewport; node; node = node.parentElement) {
      observer.observe(node);
      for (let above = node.previousElementSibling; above; above = above.previousElementSibling) {
        observer.observe(above);
      }
      if (node === scrollElement) break;
    }
    return () => observer.disconnect();
  }, [populated, scrollElement]);

  // Rows are placed only once the outline knows where it sits in the scroller:
  // placed at a guessed margin, they would read as above the reader and every
  // measurement would pull the scroll position.
  const focusedIndexRef = useRef(-1);
  focusedIndexRef.current =
    focusedId === null ? -1 : rows.findIndex((row) => row.block.id === focusedId);
  const virtualizer = useVirtualizer({
    enabled: scrollElement === null || scrollMargin !== null,
    count: rows.length,
    getScrollElement: () => scrollElement,
    estimateSize: () => 30,
    overscan: 10,
    scrollMargin: scrollMargin ?? 0,
    // Attaching to the scroller writes this offset back to it. Several outlines
    // share one scroller in a continuous journal, so a later one must adopt
    // where the reader is rather than return them to the top.
    initialOffset: () => scrollElement?.scrollTop ?? 0,
    // jsdom (component tests) has no layout; the observer corrects this in
    // real browsers.
    initialRect: { width: 800, height: 600 },
    // A row created from a reservation keeps the key it was first shown under,
    // so its textarea, caret and composition survive the block's creation.
    getItemKey: (index) => {
      const id = rows[index].block.id;
      return session.reservationOf(id) ?? id;
    },
    // The row being edited stays mounted while it scrolls away: unmounting its
    // textarea would drop the caret, and on a phone the keyboard with it.
    rangeExtractor: (range) => {
      const indexes = defaultRangeExtractor(range);
      const editing = focusedIndexRef.current;
      if (editing < 0 || editing >= range.count || indexes.includes(editing)) return indexes;
      return [...indexes, editing].sort((left, right) => left - right);
    },
  });

  // ── Navigation ────────────────────────────────────────────────────────────

  const [historyRevealRevision, bumpHistoryReveal] = useReducer(
    (revision: number) => revision + 1,
    0,
  );
  const pendingHistoryReveal = useRef<HistoryRevealRequest | null>(null);
  const revealHistoryTarget = useCallback(
    (request: HistoryRevealRequest) => {
      const allRows = flattenOutline(outlineRef.current, new Set());
      const target = allRows.find((row) => row.block.id === request.blockId);
      if (!target) return false;

      const parents = new Map(allRows.map((row) => [row.block.id, row.parentId]));
      const ancestors = new Set<string>();
      let parentId = target.parentId;
      while (parentId) {
        ancestors.add(parentId);
        parentId = parents.get(parentId) ?? null;
      }
      if (ancestors.size > 0) {
        setCollapsed((current) => {
          const next = new Set(current);
          let changed = false;
          for (const id of ancestors) changed = next.delete(id) || changed;
          return changed ? next : current;
        });
      }

      reveal(new Set([request.blockId]));
      setNavigationHighlight(request);
      pendingHistoryReveal.current = request;
      bumpHistoryReveal();
      return true;
    },
    [outlineRef, reveal, setCollapsed],
  );

  // History owns *what* should be revealed; the mounted outliner owns *how*.
  // Re-register after reconciliation so a cross-page request can be retried as
  // soon as the destination page is present in the authoritative snapshot.
  useEffect(
    () => history.registerRevealer(owner, revealHistoryTarget),
    [history, owner, revealHistoryTarget, state.revision],
  );

  useEffect(() => {
    const request = pendingHistoryReveal.current;
    if (!request) return;
    const index = rowIndexOf(rows, request.blockId);
    if (index < 0) return;
    const block = rows[index].block;
    const caret =
      request.index === undefined
        ? undefined
        : textOffset(
            { markdown: block.markdown, pageReferences: block.page_references },
            request.index,
          );
    if (request.focus && focusedRef.current !== request.blockId) {
      activateBlock(request.blockId, caret, "programmatic");
    } else {
      const textarea = viewportRef.current && blockTextarea(request.blockId, viewportRef.current);
      if (request.focus && caret !== undefined && textarea && textarea === document.activeElement) {
        textarea.setSelectionRange(caret, caret);
        publishSelection(request.blockId, textarea);
      }
      revealNavigationTarget(request.blockId);
    }
    pendingHistoryReveal.current = null;
  }, [activateBlock, historyRevealRevision, publishSelection, revealNavigationTarget, rows]);

  // A navigation arrival asks to be revealed exactly once. Focus itself is a
  // durable editing state and must not imply durable scroll ownership: after a
  // reader starts scrolling, virtualizer renders may continue while that same
  // textarea remains focused.
  //
  // "Bring the focused row into view" is the right behaviour for a row that
  // arrived from the keyboard and the wrong one for a row the pointer just
  // pressed: a block carrying a long query result is taller than the viewport,
  // so aligning it moves the page out from under the caret the user placed.
  // A tall row only needs to intersect the viewport; a normal writing line must
  // fit completely so a keyboard arrival cannot leave its caret under the edge.
  useEffect(() => {
    if (!navigationReveal) return;
    const consume = () =>
      setNavigationReveal((current) =>
        current?.sequence === navigationReveal.sequence ? null : current,
      );
    const index = rowIndexOf(rows, navigationReveal.id);
    if (index < 0) return;
    const behavior = window.matchMedia("(prefers-reduced-motion: reduce)").matches
      ? "auto"
      : "smooth";
    const element = viewportRef.current?.querySelector(
      `[data-block-id="${cssEscape(navigationReveal.id)}"]`,
    );
    if (element && scrollElement) {
      const row = element.getBoundingClientRect();
      const view = scrollElement.getBoundingClientRect();
      const visible =
        row.height > view.height
          ? row.bottom > view.top && row.top < view.bottom
          : row.top >= view.top && row.bottom <= view.bottom;
      if (visible) {
        consume();
        return;
      }
      // A mounted row already has exact geometry. Reveal only the nearest edge,
      // once; focus and later row measurements do not own another scroll.
      if (typeof element.scrollIntoView === "function") {
        element.scrollIntoView({ block: "nearest", inline: "nearest", behavior });
        consume();
        return;
      }
    }
    // The virtualizer owns the whole journey to an unmounted destination,
    // including measurements as it arrives. Do not start a second native scroll.
    // The page owns material below the outline (including its append target).
    // An end alignment to the virtualizer's last item uses the entire page's
    // maximum scroll offset and can push that item's caret above the viewport.
    virtualizer.scrollToIndex(index, { align: "start", behavior });
    consume();
  }, [navigationReveal, rows, scrollElement, virtualizer]);

  // Mod+P means "properties of what is in front of me". While a block is focused
  // that is the block; the shell falls back to the page when this slot is empty.
  // A block still being created opens its picker once it exists.
  useLayoutEffect(() => {
    const targetId = focusedId ?? (selected.size === 1 ? [...selected][0] : null);
    if (!targetId) {
      if (selected.size <= 1) return;
      return commands.registerBlockProperties(() =>
        notify.show({
          tone: "info",
          key: "property-selection-count",
          title: message("properties.selectOne"),
        }),
      );
    }
    return commands.registerBlockProperties((key?: string) => {
      const anchor = blockTextarea(targetId);
      setPropertyRequest({
        blockId: targetId,
        key,
        anchor: anchor ? caretAnchor(anchor, anchor.selectionStart) : null,
        selection: anchor ? { start: anchor.selectionStart, end: anchor.selectionEnd } : undefined,
      });
    });
  }, [commands, focusedId, message, notify, selected, setPropertyRequest]);

  // ── Touch ─────────────────────────────────────────────────────────────────

  // Which thread segments to light: the indices of the focused block's ancestors,
  // outermost first. Each rendered row derives its own count from this, so nothing
  // walks the whole list. See designs/outliner.md § Structural Thread.
  const ancestors = ancestorPath(rows, focusedId);
  const touch = useTouch();
  const appendEndsEdit = useRef(false);
  const editingRow =
    touch && !readonly ? rows.find((row) => row.block.id === focusedId) : undefined;

  // On touch an edit lasts as long as its caret. A surface that will not give
  // the caret back says so, and focus arriving on another control in the row —
  // the status mark a menu returns to — has taken it as well.
  useEffect(() => {
    const section = sectionRef.current;
    if (!section || !touch) return;
    const rowOf = (target: EventTarget | null) =>
      target instanceof Element
        ? target.closest<HTMLElement>("[data-block-id]")?.dataset.blockId
        : undefined;
    const released = (event: Event) => {
      const id = rowOf(event.target);
      if (id) releaseFocus(id);
    };
    const arrived = (event: FocusEvent) => {
      const id = rowOf(event.target);
      if (id && !isTextEntry(event.target as Element)) releaseFocus(id);
    };
    section.addEventListener(CARET_RELEASED, released);
    section.addEventListener("focusin", arrived);
    return () => {
      section.removeEventListener(CARET_RELEASED, released);
      section.removeEventListener("focusin", arrived);
    };
  }, [releaseFocus, touch]);

  /** The bare keys a selection answers to. They only reach here while the tree
   * itself holds focus, which is exactly when no text field can lose them. */
  const onSelectionKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (selected.size === 0 || event.nativeEvent.isComposing) return;
    if (keymap === "vim" && visualLine) {
      const interpretation = vim.interpret(
        {
          value: "",
          selectionStart: 0,
          selectionEnd: 0,
          editable: !readonly,
          supportsVisualLine: BLOCK_SURFACE_POLICY.outline.visualLine,
        },
        vimKeyFromEvent(event),
      );
      if (interpretation.handled) {
        event.preventDefault();
        for (const effect of interpretation.effects) {
          if (effect.kind === "surface" && effect.command.type === "visual-line") {
            editor.runVimVisualLine(effect.command);
          }
        }
        return;
      }
    }
    if (event.key === "Escape") {
      event.preventDefault();
      // Put the caret back where the selection started rather than leaving focus
      // on a container with nothing selected — Escape means "back to writing".
      const roots = selectionRoots(rows, selected);
      clearSelection();
      if (roots[0]) activateBlock(roots[0].block.id, undefined, "keyboard");
      return;
    }
    if (event.key === "Backspace" || event.key === "Delete") {
      event.preventDefault();
      if (!readonly) editor.menu.removeSelection("keyboard");
      return;
    }
    if (event.key === "Tab") {
      event.preventDefault();
      if (readonly) return;
      if (event.shiftKey) editor.menu.outdentSelection("keyboard");
      else editor.menu.indentSelection("keyboard");
      return;
    }
    if (event.altKey && (event.key === "ArrowUp" || event.key === "ArrowDown")) {
      event.preventDefault();
      if (!readonly) editor.menu.moveSelection(event.key === "ArrowUp" ? -1 : 1);
      return;
    }
    if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      // Stepping out of a selection lands the caret at the edge it left from.
      event.preventDefault();
      const roots = selectionRoots(rows, selected);
      const edge = event.key === "ArrowUp" ? roots[0] : roots[roots.length - 1];
      if (edge) activateBlock(edge.block.id, undefined, "keyboard");
    }
  };

  const propertyBlock = propertyRequest ? findBlock(outline, propertyRequest.blockId) : undefined;
  const tagBlock = tagRequest ? findBlock(outline, tagRequest.blockId) : undefined;

  const closePropertyPicker = () => {
    const originalAnchor = propertyRequest?.anchor;
    const blockId = propertyRequest?.blockId;
    const range = propertyRequest?.selection;
    setPropertyRequest(null);
    requestAnimationFrame(() => {
      // A picker opened from a slash command owns a captured box because the
      // command may replace its textarea. Restore focus to the live canonical
      // editor, never to that geometry value or a detached former editor.
      const anchor = originalAnchor?.owner?.isConnected
        ? originalAnchor.owner
        : blockId
          ? blockTextarea(blockId)
          : null;
      if (anchor instanceof HTMLTextAreaElement && isTouch()) {
        focusOverlayOwner(anchor);
      } else if (anchor instanceof HTMLTextAreaElement) {
        keepingPageStill(anchor, () => {
          anchor.focus({ preventScroll: true });
          if (range) anchor.setSelectionRange(range.start, range.end);
        });
      } else {
        anchor?.focus({ preventScroll: true });
      }
    });
  };

  const closeTagPicker = () => {
    const anchor = tagRequest?.anchor?.owner;
    setTagRequest(null);
    requestAnimationFrame(() => focusOverlayOwner(anchor ?? null));
  };

  const chooseFor = (blockId: string) =>
    rowsRef.current.find((entry) => entry.block.id === blockId);

  return (
    <section
      className="outline-section"
      aria-label={message("outline.outline")}
      ref={sectionRef}
      data-dragging={dragging || undefined}
      data-selecting={marqueeing || undefined}
      data-mobile-editing={editingRow ? true : undefined}
    >
      {/* The selection has no visible counter — the highlighted rows are the
          count — so this is how it reaches a screen reader. */}
      <span className="sr-only" aria-live="polite">
        {selectionCount > 0 ? message("outline.selection", { count: selectionCount }) : ""}
      </span>
      {keymap === "vim" && (focusedId || visualLine) && (
        <span
          className="vim-mode-indicator"
          data-mode={vim.state.mode}
          data-testid="vim-mode-indicator"
          role="status"
        >
          {message(VIM_MODE_MESSAGE[vim.state.mode])}
        </span>
      )}
      {rows.length === 0 ? (
        // The first writing action and a short hint disappear once writing starts.
        <button
          className="outline-placeholder"
          onClick={() => {
            if (editor.pressStartedOverOverlay()) {
              editor.dismissTransient();
              return;
            }
            if (touch) holdKeyboard();
            editor.insertRootBlock(0, "pointer");
          }}
          disabled={readonly}
          aria-label={message("outline.addFirstBlock")}
          data-testid="outline-start"
        >
          <span className="dot" aria-hidden />
          {/* An empty outline names its writing entry point before a caret exists. */}
          <span className="outline-placeholder-label">
            <span>{message("outline.addFirstBlock")}</span>
            <span className="outline-placeholder-hint">{message("outline.writingHint")}</span>
          </span>
        </button>
      ) : (
        <div
          className="outline-viewport"
          role="tree"
          aria-label={message("outline.blocks")}
          aria-multiselectable="true"
          aria-activedescendant={
            focusedId ? `row-${focusedId}` : visualLine ? `row-${visualLine.headId}` : undefined
          }
          style={{ height: virtualizer.getTotalSize() }}
          ref={viewportRef}
          tabIndex={-1}
          onKeyDown={onSelectionKeyDown}
          onCopy={onCopySelection}
          onCut={(event) => {
            if (selected.size === 0 || readonly) return;
            onCopySelection(event);
            if (event.defaultPrevented) editor.menu.removeSelection("keyboard");
          }}
          onPointerDownCapture={(event) => {
            const target = event.target;
            if (!(target instanceof HTMLElement)) return;
            const id = target.closest<HTMLElement>("[data-block-id]")?.dataset.blockId;
            const row = id ? chooseFor(id) : undefined;
            if (row) onSurfacePointerDown(row, event);
          }}
        >
          {virtualizer.getVirtualItems().map((item) => {
            const row = rows[item.index];
            return (
              <div
                key={item.key}
                data-index={item.index}
                ref={virtualizer.measureElement}
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  // `item.start` is page-relative; the row is placed inside
                  // the outline, so the header's height comes back off.
                  transform: `translateY(${item.start - (scrollMargin ?? 0)}px)`,
                }}
              >
                <MemoBlockRow
                  row={row}
                  actions={editorRef}
                  touch={touch}
                  retainSource={pressedSourceId === row.block.id}
                  {...blockRowProps(editor, row)}
                  content={contentSessionsFor(session).target(owner, row.block.id)}
                  directory={editorDirectory.current}
                  projection={pendingProjection.content.get(row.block.id)}
                  lit={litFor(ancestors, item.index, row.depth)}
                  ancestor={ancestors.indices.includes(item.index)}
                />
              </div>
            );
          })}
          {menuRow && (
            <BlockMenu
              row={menuRow}
              rows={rows}
              editor={editor}
              latest={editorRef}
              bindings={bindings}
            />
          )}
          {drop && (
            <div
              className="outline-drop"
              data-testid="outline-drop"
              data-after-id={drop.afterId ?? ""}
              style={{ top: drop.top, "--drop-depth": drop.depth } as CSSProperties}
            />
          )}
        </div>
      )}
      {rows.length > 0 && (
        // The region under the last block IS the add-a-block affordance, so no
        // permanent button is needed and the page's dead bottom padding becomes
        // a live target. Hovering it raises the faint bullet of the line it
        // would make. A reader keeps the region, so what follows the writing
        // sits where it does for the writer.
        <button
          className="outline-append"
          disabled={readonly}
          onPointerDown={() => {
            appendEndsEdit.current = touch && focusedId !== null;
          }}
          onClick={() => {
            // On touch, empty space under an edit is where a thumb goes to put
            // the keyboard away, not a request for another block.
            if (appendEndsEdit.current) {
              appendEndsEdit.current = false;
              const active = document.activeElement;
              if (active instanceof HTMLElement) active.blur();
              return;
            }
            // The empty space under the writing is the one target in the product
            // that is both "make a block" and "the nearest place with nothing on
            // it", and the second reading has to win: dismissing a menu by
            // clicking past it must not also append a row nobody asked for.
            if (editor.pressStartedOverOverlay() || selectionCount > 0) {
              // With rows selected, the first click on empty space is the way
              // out of the selection — never also a new block.
              editor.dismissTransient();
              return;
            }
            if (touch) holdKeyboard();
            editor.insertRootBlock(outline.blocks.length, "pointer");
          }}
          aria-label={message("outline.addBlock")}
          data-testid="outline-append"
        />
      )}
      {propertyRequest && propertyBlock && (
        <PropertyPicker
          key={`${propertyRequest.blockId}:${propertyRequest.key ?? "new"}`}
          target={{
            owner: { kind: "block", id: propertyBlock.id, owner },
            bag: propertyBlock.properties,
          }}
          anchor={propertyRequest.anchor}
          initialKey={propertyRequest.key}
          commandPrefix={propertyRequest.commandPrefix}
          onClose={closePropertyPicker}
        />
      )}
      {tagRequest && tagBlock && (
        <TagPicker
          owner={owner}
          block={tagBlock}
          anchor={tagRequest.anchor}
          onClose={closeTagPicker}
        />
      )}
      {slashRequest && (
        <BlockSlashMenu
          request={slashRequest}
          results={slashResults}
          active={slashIndex}
          onHover={(index) => activateCompletion("slash", index)}
          onClose={() => closeCompletion("slash")}
          onChoose={(item: SlashItem) => {
            const row = chooseFor(slashRequest.blockId);
            if (row) editor.acceptSlash(row, item);
          }}
        />
      )}
      {hashRequest && (
        <BlockTagMenu
          request={hashRequest}
          results={hashResults}
          active={hashIndex}
          onHover={(index) => activateCompletion("hash", index)}
          onClose={() => closeCompletion("hash")}
          onChoose={(option) => {
            const row = chooseFor(hashRequest.blockId);
            if (row) editor.acceptHash(row, option);
          }}
        />
      )}
      {pageRequest && (
        <BlockPageMenu
          request={pageRequest}
          results={pageResults}
          active={pageIndex}
          onHover={(index) => activateCompletion("page", index)}
          onClose={() => closeCompletion("page")}
          onChoose={(option) => {
            const row = chooseFor(pageRequest.blockId);
            if (row) editor.acceptPage(row, option);
          }}
        />
      )}
      {editingRow && (
        <MobileEditorToolbar
          blockId={editingRow.block.id}
          canIndent={editingRow.index > 0}
          canOutdent={editingRow.depth > 0}
          canOpenMenu={!isProvisional(editingRow.block.id)}
          onIndent={() => {
            if (!composing.current) editor.menu.indent(editingRow);
          }}
          onOutdent={() => {
            if (!composing.current) editor.menu.outdent(editingRow);
          }}
          onMenu={(trigger) => {
            if (composing.current) return;
            // The menu is a choice, not typing: the keyboard goes down now, and
            // the menu returns focus here rather than raising it again.
            trigger.focus({ preventScroll: true });
            const textarea =
              viewportRef.current && blockTextarea(editingRow.block.id, viewportRef.current);
            editor.openMenu(editingRow.block.id, {
              geometry: { kind: "element", element: trigger },
              owner: textarea ?? trigger,
            });
          }}
          onDone={() => {
            const active = document.activeElement;
            if (active instanceof HTMLElement) active.blur();
            void editor.flushNow(editingRow.block.id);
            editor.dismissTransient();
            editor.activateBlock(null, undefined, "pointer");
          }}
          onBlur={() => editor.releaseFocus(editingRow.block.id)}
        />
      )}
    </section>
  );
}

/** Applies an inline edit and puts the caret after it in the same task. */
function replaceInline(
  target: BlockContentSession,
  textarea: HTMLTextAreaElement,
  selection: { index: number; delete: number },
  content: InlineContent[],
  caret: number,
) {
  flushSync(() => target.splice(selection.index, selection.delete, content));
  textarea.setSelectionRange(caret, caret);
}
