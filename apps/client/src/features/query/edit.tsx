// Editing a query result without making the query engine a write path.
//
// A builder plan tells us which result columns are direct fields of the row's
// stable subject. This module turns only those columns into controls, hydrates
// the canonical block on demand, and sends the same semantic commands as the
// outline. RDF terms remain display data; they are never mutated in place.

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { QueryEntityRef, RdfTerm } from "../../generated/core-port";
import type { GraphSession, SessionState } from "../../core-port/session";
import type { Command } from "../../core-port/commands";
import type { BlockSnapshot, PageDirectoryEntry } from "../../core-port/snapshot";
import { findBlock, findOutline, outlineOwnerKey } from "../../core-port/snapshot";
import { canUserWrite, valueTypeOf } from "../../entities/properties";
import { useI18n, type MessageFunction } from "../../i18n";
import { useImmediateState, useLatest } from "../../lib/react";
import { cn } from "../../lib/utils";
import { caretAnchor, elementAnchor, snapshotAnchor, type Anchor } from "@/ui/anchored";
import { DropdownMenu, DropdownMenuTrigger } from "@/ui/shadcn/dropdown-menu";
import { TASK_PRIORITY_KEY, TASK_STATUS_KEY } from "../../entities/tasks";
import { useCommands } from "../commands/context";
import { bindingMatches, useShortcutBindings } from "../commands/shortcuts";
import { useHistoryActions } from "../history/context";
import { PropertyPicker } from "../properties/PropertyPicker";
import { TagPicker } from "../properties/TagPicker";
import { PriorityGlyph, TaskStatusGlyph } from "../tasks/glyphs";
import { TaskStatusMenu } from "../tasks/StatusControl";
import { TaskPriorityMenu } from "../tasks/PriorityControl";
import { cycleTaskCommand, isTaskCycleKey } from "../tasks/commands";
import { failureReason } from "../notify/errors";
import { useNotify } from "../notify/context";
import { createQueryCommand } from "./commands";
import { transformAutoClosers, type AutoCloserMarker } from "../blocks/editor/auto-pair";
import { BlockTextArea, type BlockTextEdit } from "../blocks/editor/BlockTextArea";
import { useTextAreaSize } from "@/ui/textarea-size";
import type { EditorKeymap } from "../../entities/settings";
import { useEditorKeymap } from "../settings/preferences";
import { applyVimTextEffect, vimKeyFromEvent } from "../blocks/editor/vim/dom";
import { useVimSession, type VimSession } from "../blocks/editor/vim/session";
import {
  useBlockActivationEntrance,
  vimModeForActivation,
  type BlockActivationMethod,
} from "../blocks/editor/activation";
import { BLOCK_SURFACE_POLICY } from "../blocks/editor/surface-policy";
import {
  BlockPageMenu,
  BlockSlashMenu,
  BlockTagMenu,
  NO_BLOCK_COMPLETION,
  blockCompletionReducer,
  completionAnchor,
  detectHash,
  detectPage,
  detectSlash,
  filterPageOptions,
  filterTagOptions,
  tagOptionCommand,
  removeCompletionToken,
  type BlockCompletionRequest,
  type BlockPageOption,
  type BlockTagOption,
} from "../blocks/editor/BlockCompletions";
import { preparePageCompletion } from "../blocks/editor/completion-edit";
import {
  contentSessionsFor,
  useContentBuffer,
  type BlockContentSession,
} from "../blocks/editor/content-session";
import {
  bufferCommand,
  bufferIsClean,
  editBuffer,
  projectBuffer,
  type ContentBuffer,
} from "../blocks/editor/content-buffer";
import { buildSlashItems, filterSlashItems, type SlashItem } from "../blocks/editor/slash-commands";
import { fencedSource } from "../code/fence";
import { BlockMarkdown } from "../markdown/BlockMarkdown";
import { hasMarkdownSyntax } from "../markdown/profile";
import { priorityLabel, statusLabel } from "../tasks/labels";
import { useSessionSelector } from "../shell/session-context";
import { CellValue, type CellContext, type ResultColumn, type ResultViewRow } from "./cells";

const EDIT_DEBOUNCE_MS = 400;

type BlockRef = Extract<QueryEntityRef, { kind: "block" }>;

export type QueryEditBinding =
  | { kind: "markdown"; block: BlockRef }
  | { kind: "property"; block: BlockRef; key: string }
  | { kind: "tags"; block: BlockRef };

export type DirectBlockField =
  { kind: "content" } | { kind: "property"; key: string } | { kind: "tags" };

interface EditOrigin {
  row: ResultViewRow;
}

interface PreparedSave {
  buffer: ContentBuffer;
  actions: Command[];
}

type ActiveEdit =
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

type PrepareSave = (current: Extract<ActiveEdit, { phase: "markdown" }>) => PreparedSave;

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

function bindingKey(binding: QueryEditBinding): string {
  const owner = `${outlineOwnerKey(binding.block.owner)}:${binding.block.id}`;
  return binding.kind === "property"
    ? `${owner}:property:${binding.key}`
    : `${owner}:${binding.kind}`;
}

function canAcceptCompletion(
  current: ActiveEdit | null,
): current is Extract<ActiveEdit, { phase: "markdown" }> {
  return current?.phase === "markdown" && !current.saving && !current.error;
}

function blockFrom(state: SessionState, block: BlockRef): BlockSnapshot | undefined {
  const outline = findOutline(state.snapshot, block.owner);
  return outline ? findBlock(outline, block.id) : undefined;
}

/** A frozen box, for an anchor whose result row may disappear while loading. */
function capturedElementAnchor(element: HTMLElement): Anchor {
  return snapshotAnchor(elementAnchor(element));
}

/**
 * One coordinator lives above both result renderers. A view switch therefore
 * replaces presentation without replacing the draft or its canonical target.
 */
export function useQueryResultEditor({
  session,
  state,
  enabled,
  message,
}: {
  session: GraphSession;
  state: SessionState;
  enabled: boolean;
  message: MessageFunction;
}): QueryResultEditor {
  const commands = useCommands();
  const history = useHistoryActions();
  const contentSessions = contentSessionsFor(session);
  const notify = useNotify();
  const keymap = useEditorKeymap();
  const vim = useVimSession(keymap === "vim");
  const [active, setActive, activeRef] = useImmediateState<ActiveEdit | null>(null);
  // Re-render for the block being edited here, not for typing anywhere else in
  // the graph: every visible query owns one of these editors.
  const activeBuffer = useContentBuffer(active?.phase === "markdown" ? active.content : null);
  const request = useRef(0);
  const preserveOnNextBlur = useRef(false);
  const mounted = useRef(true);
  const pendingCommit = useRef<Promise<boolean> | null>(null);
  const editorDirectory = useRef<readonly PageDirectoryEntry[]>([]);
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

  if (active?.phase !== "markdown" || (!active.composing && !active.completing)) {
    editorDirectory.current = pageDirectory;
  }
  const project = useCallback(
    (current: Extract<ActiveEdit, { phase: "markdown" }>) =>
      projectBuffer(current.content.buffer, editorDirectory.current),
    [],
  );
  const replaceBuffer = useCallback(
    (current: Extract<ActiveEdit, { phase: "markdown" }>, buffer: ContentBuffer) => {
      current.content.replace(buffer);
      return current;
    },
    [],
  );
  const withDraft = useCallback(
    (current: Extract<ActiveEdit, { phase: "markdown" }>, value: string) =>
      editBuffer(current.content.buffer, project(current), value),
    [project],
  );

  const cancel = useCallback(() => {
    request.current += 1;
    preserveOnNextBlur.current = false;
    setActive(null);
  }, [setActive]);

  useEffect(() => {
    if (!enabled && activeRef.current) cancel();
  }, [cancel, enabled]);

  const bindingForDirect = useCallback(
    (subject: QueryEntityRef | undefined, field: DirectBlockField): QueryEditBinding | null => {
      if (subject?.kind !== "block") return null;
      if (field.kind === "content") {
        return { kind: "markdown", block: subject };
      }
      if (field.kind === "property") {
        if (valueTypeOf(field.key) === "document") return null;
        if (!canUserWrite(field.key, "block")) return null;
        return { kind: "property", block: subject, key: field.key };
      }
      if (field.kind === "tags") {
        return { kind: "tags", block: subject };
      }
      return null;
    },
    [],
  );

  // A column is editable only when its descriptor names a direct block field.
  const bindingFor = useCallback(
    (subject: QueryEntityRef | undefined, column: ResultColumn): QueryEditBinding | null => {
      if (subject?.kind !== "block" || !column.editable || !column.source) return null;
      if (column.editable === "content") return { kind: "markdown", block: subject };
      if (column.editable === "tags") return { kind: "tags", block: subject };
      return column.source.kind === "property"
        ? { kind: "property", block: subject, key: column.source.key }
        : null;
    },
    [],
  );

  // Every write, including semantic completion, has one settlement path. Its
  // prepared commands are retained on rejection so Retry preserves the action
  // as well as the visible text.
  const save = useCallback(
    async (prepare: PrepareSave, close: boolean): Promise<boolean> => {
      const current = activeRef.current;
      if (current?.phase !== "markdown" || current.saving) return false;
      const prepared = prepare(current);
      const { buffer, actions } = prepared;
      if (bufferIsClean(buffer) && actions.length === 0 && !current.content.hasPendingActions) {
        setActive({ ...current, error: null });
        return true;
      }
      current.content.replace(buffer);
      const targetKey = bindingKey(current.binding);
      let finishCommit!: (saved: boolean) => void;
      const pending = new Promise<boolean>((resolve) => {
        finishCommit = resolve;
      });
      pendingCommit.current = pending;
      let saved = false;
      setActive({
        ...current,
        saving: true,
        closeAfterSave: close || current.closeAfterSave,
        error: null,
      });
      try {
        const settled = await current.content.submit(actions);
        setActive((latest) => {
          if (
            latest?.phase !== "markdown" ||
            latest.origin !== current.origin ||
            bindingKey(latest.binding) !== targetKey
          )
            return latest;
          if (!settled.newerInput) {
            if (latest.closeAfterSave) return null;
            return {
              ...latest,
              saving: false,
            };
          }
          return { ...latest, saving: false };
        });
        saved = true;
        return true;
      } catch (cause) {
        setActive((latest) => {
          if (
            latest?.phase !== "markdown" ||
            latest.origin !== current.origin ||
            bindingKey(latest.binding) !== targetKey
          )
            return latest;
          return {
            ...latest,
            saving: false,
            closeAfterSave: false,
            error: failureReason(cause, message),
          };
        });
        if (!mounted.current) notify.failure(message("failure.lastEdit"), cause);
        return false;
      } finally {
        if (pendingCommit.current === pending) pendingCommit.current = null;
        finishCommit(saved);
      }
    },
    [message, notify, session, setActive],
  );

  const commit = useCallback(
    async (
      close: boolean,
      draftOverride?: string,
      action?: Command,
      source: "explicit" | "debounce" = "explicit",
    ): Promise<boolean> => {
      const current = activeRef.current;
      if (!current || current.phase !== "markdown" || current.composing) return false;
      // Background writes leave incomplete tokens to their completion. Explicit
      // blur, navigation and history requests still drain the complete draft.
      if (source === "debounce" && current.completing) return true;
      if (current.saving) {
        // Blur, history, navigation and result switching all drain newer input
        // after the current write establishes its canonical baseline.
        const pending = pendingCommit.current;
        if (!pending || !(await pending)) return false;
        const latest = activeRef.current;
        if (!latest) return true;
        if (
          latest.phase !== "markdown" ||
          latest.origin !== current.origin ||
          bindingKey(latest.binding) !== bindingKey(current.binding)
        )
          return false;
        return commit(close, draftOverride, action, source);
      }
      const buffer =
        draftOverride === undefined ? current.content.buffer : withDraft(current, draftOverride);
      const command = bufferCommand(buffer, current.binding.block.owner, current.binding.block.id);
      if (!command && !action && !current.content.hasPendingActions) {
        if (close) setActive(null);
        return true;
      }
      if (
        !(await save((latest) => {
          const buffer =
            draftOverride === undefined ? latest.content.buffer : withDraft(latest, draftOverride);
          return { buffer, actions: action ? [action] : [] };
        }, close))
      )
        return false;
      const latest = activeRef.current;
      if (
        latest?.phase === "markdown" &&
        latest.origin === current.origin &&
        !bufferIsClean(latest.content.buffer)
      ) {
        return commit(close, undefined, undefined, source);
      }
      return true;
    },
    [save, setActive],
  );

  const begin = useCallback(
    (binding: QueryEditBinding, row: ResultViewRow, anchor: Anchor, taskMenu = true) => {
      if (!enabled) return;
      const sequence = ++request.current;
      const origin = { row };
      const open = (block: BlockSnapshot) => {
        if (binding.kind === "markdown") {
          setActive({
            phase: "markdown",
            binding,
            origin,
            anchor,
            content: contentSessions.open(binding.block.owner, binding.block.id, block.content),
            composing: false,
            completing: false,
            autoClosers: [],
            saving: false,
            closeAfterSave: false,
            error: null,
          });
        } else {
          setActive({
            phase: "picker",
            binding,
            origin,
            anchor,
            taskMenu: taskMenu && binding.kind === "property" && isTaskChoiceKey(binding.key),
          });
        }
      };

      const activate = () => {
        // A resident result is already canonical. Open it in the focus event so
        // the textarea that received the press stays the editor and keeps the
        // browser's native caret. Only cross-page results pay the async hydrate
        // transition.
        const resident = blockFrom(session.getState(), binding.block);
        if (resident) {
          open(resident);
          return;
        }

        setActive({ phase: "loading", binding, origin, anchor });
        void (async () => {
          try {
            if (!session.getState().hydratedOutlines.has(outlineOwnerKey(binding.block.owner))) {
              await session.hydrateOutline(binding.block.owner);
            }
            if (sequence !== request.current) return;
            const block = blockFrom(session.getState(), binding.block);
            if (!block) throw new Error("query result block no longer exists");
            open(block);
          } catch (cause) {
            if (sequence !== request.current) return;
            setActive({
              phase: "error",
              binding,
              origin,
              anchor,
              error: failureReason(cause, message),
            });
          }
        })();
      };
      const previous = activeRef.current;
      if (previous?.phase !== "markdown" && pendingCommit.current) {
        // Cancel can remove an editor while its already-submitted command is
        // finishing. A new editor must hydrate from the settled baseline.
        void pendingCommit.current.then(() => {
          if (mounted.current && sequence === request.current) activate();
        });
        return;
      }
      if (previous?.phase === "markdown") {
        // A rejected write must remain available for explicit Retry or Cancel.
        // Opening a different cell must never erase its only copy of the draft.
        if (previous.error || previous.composing) return;
        if (previous.saving || !bufferIsClean(previous.content.buffer)) {
          void commit(false).then((saved) => {
            if (saved && mounted.current && sequence === request.current) activate();
          });
          return;
        }
      }
      activate();
    },
    [commit, enabled, message, session, setActive],
  );

  const commitRef = useLatest(commit);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      request.current += 1;
      const current = activeRef.current;
      // Removing a focused DOM node does not emit blur. The query coordinator
      // therefore owns the final debounce flush just as the outline does.
      if (current?.phase === "markdown" && !current.error) void commitRef.current(false);
    };
  }, [commitRef]);

  useEffect(() => {
    if (
      !active ||
      active.phase !== "markdown" ||
      active.composing ||
      active.completing ||
      active.saving ||
      active.error ||
      bufferIsClean(active.content.buffer)
    )
      return;
    const timer = window.setTimeout(
      () => void commit(false, undefined, undefined, "debounce"),
      EDIT_DEBOUNCE_MS,
    );
    return () => window.clearTimeout(timer);
  }, [active, commit]);

  const setDraft = useCallback(
    (value: string, edit?: BlockTextEdit) => {
      setActive((current) => {
        if (current?.phase !== "markdown") return current;
        let autoClosers = transformAutoClosers(
          project(current).markdown,
          value,
          current.autoClosers,
          edit?.preferredStart,
          edit?.preferredEnd,
        );
        if (edit?.autoCloser) {
          autoClosers = [
            ...autoClosers.filter(
              (marker) =>
                marker.offset !== edit.autoCloser?.offset ||
                marker.closer !== edit.autoCloser.closer,
            ),
            edit.autoCloser,
          ];
        }
        return { ...replaceBuffer(current, withDraft(current, value)), autoClosers, error: null };
      });
    },
    [setActive],
  );

  const setComposing = useCallback(
    (composing: boolean) => {
      setActive((current) => (current?.phase === "markdown" ? { ...current, composing } : current));
    },
    [setActive],
  );

  const setCompleting = useCallback(
    (completing: boolean) => {
      setActive((current) =>
        current?.phase === "markdown" ? { ...current, completing } : current,
      );
    },
    [setActive],
  );

  const acceptSlash = useCallback(
    (completion: BlockCompletionRequest, item: SlashItem) => {
      const current = activeRef.current;
      // Choosing a completion consumes its token. An earlier rejected write
      // must not discard that intent before this action can own its own save.
      if (!canAcceptCompletion(current)) return false;
      const next = removeCompletionToken(project(current).markdown, completion).value;
      setActive({
        ...replaceBuffer(current, withDraft(current, next)),
        autoClosers: [],
        completing: false,
        error: null,
      });

      void (async () => {
        const owner = {
          kind: "block",
          owner: current.binding.block.owner,
          id: current.binding.block.id,
        } as const;
        if (item.action.kind === "set") {
          await commit(false, next, {
            type: "set_property",
            owner,
            key: item.action.key,
            value: item.action.value,
          });
          return;
        }
        if (item.action.kind === "query") {
          await commit(false, next, createQueryCommand(owner));
          return;
        }
        if (item.action.kind === "code") {
          // A result row edits prose; the code block itself is edited in its outline.
          await commit(true, fencedSource(next));
          return;
        }
        const commandPrefix =
          bufferCommand(
            withDraft(current, next),
            current.binding.block.owner,
            current.binding.block.id,
          ) ?? undefined;
        setActive({
          phase: "picker",
          binding: {
            kind: "property",
            block: current.binding.block,
            key: item.action.key ?? "",
          },
          origin: current.origin,
          anchor: snapshotAnchor(completionAnchor(completion)),
          taskMenu: false,
          commandPrefix,
        });
      })();
      return true;
    },
    [commit, setActive],
  );

  const acceptTag = useCallback(
    (completion: BlockCompletionRequest, option: BlockTagOption) => {
      const current = activeRef.current;
      if (!canAcceptCompletion(current)) return false;
      const next = removeCompletionToken(project(current).markdown, completion).value;
      setActive({
        ...replaceBuffer(current, withDraft(current, next)),
        autoClosers: [],
        completing: false,
        error: null,
      });
      void (async () => {
        await commit(
          false,
          next,
          tagOptionCommand(option, {
            kind: "block",
            owner: current.binding.block.owner,
            id: current.binding.block.id,
          }) ?? undefined,
        );
      })();
      return true;
    },
    [commit, setActive],
  );

  const acceptPage = useCallback(
    (completion: BlockCompletionRequest, option: BlockPageOption): number | null => {
      const current = activeRef.current;
      if (!canAcceptCompletion(current)) return null;
      const { buffer, actions, caret } = preparePageCompletion(
        current.content.buffer,
        session.getState().snapshot.page_directory,
        completion,
        option,
      );
      setActive({
        ...replaceBuffer(current, buffer),
        autoClosers: [],
        completing: false,
        error: null,
      });
      // The prepared semantic edit owns the accepted PageId across retry; its
      // displayed title and the completion's original offsets are not replayed.
      void save(() => ({ buffer, actions }), false);
      return caret;
    },
    [save, setActive],
  );

  const runHistory = useCallback(
    (redo: boolean) => {
      void (async () => {
        if (!(await commit(false))) return;
        await history.run(redo ? "redo" : "undo", { kind: "global-shortcut" });
      })();
    },
    [commit, history],
  );

  const preserveDraftForPresentationChange = useCallback(() => {
    preserveOnNextBlur.current = true;
    window.setTimeout(() => {
      preserveOnNextBlur.current = false;
    }, 0);
  }, []);

  const consumePresentationChangeIntent = useCallback(() => {
    const preserve = preserveOnNextBlur.current;
    preserveOnNextBlur.current = false;
    return preserve;
  }, []);

  const retry = useCallback(() => {
    const current = activeRef.current;
    if (!current) return;
    if (current.phase === "error") {
      begin(current.binding, current.origin.row, current.anchor);
      return;
    }
    if (current.phase === "markdown") {
      void commit(false);
    }
  }, [begin, commit]);

  const isActive = useCallback((binding: QueryEditBinding, row: ResultViewRow) => {
    const current = activeRef.current;
    return Boolean(
      current &&
      bindingKey(current.binding) === bindingKey(binding) &&
      current.origin.row.key === row.key,
    );
  }, []);

  const activeBlock = useMemo(
    () => (active ? blockFrom(state, active.binding.block) : undefined),
    [active, state],
  );

  const activeBlockKey =
    activeBlock && active
      ? `${outlineOwnerKey(active.binding.block.owner)}:${active.binding.block.id}`
      : null;
  useEffect(() => {
    if (!activeBlockKey) return;
    return commands.registerBlockProperties((key?: string) => {
      const current = activeRef.current;
      if (!current) return;
      const focused = document.activeElement;
      const focusedAnchor =
        focused instanceof HTMLTextAreaElement
          ? caretAnchor(focused, focused.selectionStart)
          : focused instanceof HTMLElement
            ? elementAnchor(focused)
            : current.anchor;
      begin(
        { kind: "property", block: current.binding.block, key: key ?? "" },
        current.origin.row,
        snapshotAnchor(focusedAnchor) ?? current.anchor,
        false,
      );
    });
  }, [activeBlockKey, begin, commands]);

  const presentedActive = useMemo(
    () =>
      active?.phase === "markdown"
        ? { ...active, draft: project(active).markdown, references: project(active).pageReferences }
        : active,
    // The draft is projected from the buffer, which undo and remote edits move.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [active, project, activeBuffer],
  );
  const cycleTask = useCallback(() => {
    const current = activeRef.current;
    if (current?.phase !== "markdown" || current.saving) return;
    const block = blockFrom(session.getState(), current.binding.block);
    if (block) {
      void commit(false, undefined, cycleTaskCommand(current.binding.block.owner, block));
    }
  }, [activeRef, commit, session]);
  // Result views are memoized on this object, so it changes only with them.
  return useMemo(
    () => ({
      active: presentedActive,
      activeBlock,
      message,
      keymap,
      vim,
      writable: enabled,
      bindingFor,
      bindingForDirect,
      isActive,
      begin,
      setDraft,
      setComposing,
      setCompleting,
      preserveDraftForPresentationChange,
      consumePresentationChangeIntent,
      commit,
      cycleTask,
      acceptSlash,
      acceptTag,
      acceptPage,
      runHistory,
      retry,
      cancel,
    }),
    [
      enabled,
      presentedActive,
      activeBlock,
      message,
      keymap,
      vim,
      bindingFor,
      bindingForDirect,
      isActive,
      begin,
      setDraft,
      setComposing,
      setCompleting,
      preserveDraftForPresentationChange,
      consumePresentationChangeIntent,
      commit,
      cycleTask,
      acceptSlash,
      acceptTag,
      acceptPage,
      runHistory,
      retry,
      cancel,
    ],
  );
}

export function QueryEditPortals({ editor }: { editor: QueryResultEditor }) {
  const active = editor.active;
  const block = editor.activeBlock;
  if (!active || active.phase !== "picker" || !block) return null;
  // A task choice draws its own menu in the cell it belongs to; the generic
  // picker must not open on top of it (see `TaskChoiceCell`).
  if (active.taskMenu) return null;
  if (active.binding.kind === "property") {
    return (
      <PropertyPicker
        target={{
          owner: { kind: "block", id: block.id, owner: active.binding.block.owner },
          bag: block.properties,
        }}
        anchor={active.anchor}
        initialKey={active.binding.key || undefined}
        commandPrefix={active.commandPrefix}
        onClose={editor.cancel}
      />
    );
  }
  return (
    <TagPicker
      owner={active.binding.block.owner}
      block={block}
      anchor={active.anchor}
      onClose={editor.cancel}
    />
  );
}

function QueryMarkdownField({
  editor,
  binding,
  row,
  value,
  className,
  label,
  editLabel,
  column,
  surface,
  wrap = true,
}: {
  editor: QueryResultEditor;
  binding: Extract<QueryEditBinding, { kind: "markdown" }>;
  row: ResultViewRow;
  value: string;
  className?: string;
  label: string;
  editLabel?: string;
  column?: ResultColumn;
  surface: "queryList" | "queryTable";
  wrap?: boolean;
}) {
  const state = useSessionSelector(
    (current) => current,
    (left, right) => left.snapshot === right.snapshot && left.mode === right.mode,
  );
  const { compare } = useI18n();
  const bindings = useShortcutBindings();
  const textarea = useRef<HTMLTextAreaElement>(null);
  const pendingCaret = useRef<number | null>(null);
  const composing = useRef(false);
  const current = editor.isActive(binding, row) ? editor.active : null;
  const markdown = current?.phase === "markdown" ? current : null;
  const block = blockFrom(state, binding.block);
  const blockId = binding.block.id;
  const policy = BLOCK_SURFACE_POLICY[surface];
  const projected = markdown?.draft ?? value;
  const pageReferences =
    markdown?.references ?? (block?.markdown === projected ? block.page_references : []);
  const previewMarkdown = Boolean(
    !current && hasMarkdownSyntax(projected, pageReferences.length > 0),
  );
  const error = markdown?.error ?? (current?.phase === "error" ? current.error : null);
  const completionUnavailable = markdown?.saving
    ? editor.message("save.saving")
    : markdown?.error
      ? editor.message("save.notSaved")
      : undefined;
  const slashItems = useMemo(() => buildSlashItems(editor.message), [editor.message]);
  const [completion, dispatchCompletion] = useReducer(blockCompletionReducer, NO_BLOCK_COMPLETION);
  const closeCompletion = useCallback(() => {
    dispatchCompletion({ type: "set", completion: null });
    editor.setCompleting(false);
  }, [editor]);
  const activationEntrance = useBlockActivationEntrance();
  const activateVim = (inputMethod: BlockActivationMethod) => {
    const mode = vimModeForActivation(editor.keymap, false, inputMethod);
    if (mode) editor.vim.reset(mode);
  };
  const slashRequest = completion.kind === "slash" ? completion.request : null;
  const hashRequest = completion.kind === "hash" ? completion.request : null;
  const pageRequest = completion.kind === "page" ? completion.request : null;
  /** Whether the box is hiding part of the value rather than scrolling it. */
  const [clipped, setClipped] = useState(false);
  const slashResults = useMemo(
    () => (slashRequest ? filterSlashItems(slashItems, slashRequest.query) : []),
    [slashItems, slashRequest],
  );
  const hashResults = useMemo(
    () =>
      hashRequest
        ? filterTagOptions(
            state.snapshot.tags,
            hashRequest.query,
            new Set(block?.tags ?? []),
            compare,
            state.snapshot.page_directory,
          )
        : [],
    [block?.tags, compare, hashRequest, state.snapshot.tags, state.snapshot.page_directory],
  );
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
  const pageResults = useMemo(
    () => (pageRequest ? filterPageOptions(pageDirectory, pageRequest.query, compare) : []),
    [compare, pageDirectory, pageRequest],
  );
  const slashIndex = Math.min(
    completion.kind === "slash" ? completion.active : 0,
    Math.max(slashResults.length - 1, 0),
  );
  const hashIndex = Math.min(
    completion.kind === "hash" ? completion.active : 0,
    Math.max(hashResults.length - 1, 0),
  );
  const pageIndex = Math.min(
    completion.kind === "page" ? completion.active : 0,
    Math.max(pageResults.length - 1, 0),
  );

  const updateCompletions = useCallback(
    (value: string, element: HTMLTextAreaElement) => {
      const page = detectPage(value, element.selectionStart, element.selectionEnd);
      if (page) {
        const available = filterPageOptions(pageDirectory, page.query, compare).length > 0;
        dispatchCompletion({
          type: "set",
          completion: available
            ? { kind: "page", request: { blockId, ...page, anchor: element }, active: 0 }
            : null,
        });
        editor.setCompleting(available);
        return;
      }
      const slash = detectSlash(value, element.selectionStart, element.selectionEnd);
      if (slash) {
        const available = filterSlashItems(slashItems, slash.query).length > 0;
        dispatchCompletion({
          type: "set",
          completion: available
            ? { kind: "slash", request: { blockId, ...slash, anchor: element }, active: 0 }
            : null,
        });
        editor.setCompleting(available);
        return;
      }

      const hash = detectHash(value, element.selectionStart, element.selectionEnd);
      const available =
        hash &&
        filterTagOptions(
          state.snapshot.tags,
          hash.query,
          new Set(block?.tags ?? []),
          compare,
          state.snapshot.page_directory,
        ).length > 0;
      dispatchCompletion({
        type: "set",
        completion:
          hash && available
            ? { kind: "hash", request: { blockId, ...hash, anchor: element }, active: 0 }
            : null,
      });
      editor.setCompleting(Boolean(available));
    },
    [block?.tags, blockId, compare, editor, pageDirectory, slashItems, state.snapshot.tags],
  );

  const textLayout = current ? "editing" : wrap ? "wrapped" : "single-line";
  useTextAreaSize(
    textarea,
    projected,
    previewMarkdown,
    (element) => {
      const style = getComputedStyle(element);
      setClipped(
        (style.overflowX === "hidden" && element.scrollWidth > element.clientWidth) ||
          (style.overflowY === "hidden" && element.scrollHeight > element.clientHeight),
      );
    },
    textLayout,
  );

  useLayoutEffect(() => {
    if (surface !== "queryTable" || current || !textarea.current) return;
    // Reset the inactive caret with the reading position so keyboard re-entry
    // cannot inherit an offscreen selection from the previous edit.
    textarea.current.setSelectionRange(0, 0);
    textarea.current.scrollTop = 0;
    textarea.current.scrollLeft = 0;
  }, [current, surface, projected]);

  const editing = Boolean(markdown);
  useLayoutEffect(() => {
    const element = textarea.current;
    if (!element || !editing || document.activeElement === element) return;
    element.focus({ preventScroll: true });
    const caret = Math.min(pendingCaret.current ?? element.value.length, element.value.length);
    element.setSelectionRange(caret, caret);
    pendingCaret.current = null;
  }, [editing]);

  const Root = policy.markdown === "block" ? "div" : "span";
  // An open cell wraps and grows to its height limit; only then does it scroll
  // vertically to follow the caret. The ellipsis belongs to the reading state.
  const cut = clipped && !current && !previewMarkdown;
  return (
    <Root
      className={cn("query-result-editor", className)}
      data-active={current ? true : undefined}
      data-clipped={cut ? true : undefined}
      data-saving={markdown?.saving || undefined}
    >
      <BlockTextArea
        ref={textarea}
        rows={1}
        wrap={textLayout === "single-line" ? "off" : "soft"}
        className="query-result-input"
        value={projected}
        autoClosers={markdown?.autoClosers ?? []}
        contentSession={markdown?.content}
        data-block-editor
        data-query-column={column?.variable}
        dir="auto"
        spellCheck={false}
        readOnly={!markdown}
        acceptsTextInput={editor.keymap !== "vim" || editor.vim.state.mode === "insert"}
        aria-readonly={!markdown ? true : undefined}
        data-vim-mode={markdown && editor.keymap === "vim" ? editor.vim.state.mode : undefined}
        hidden={previewMarkdown}
        tabIndex={previewMarkdown ? -1 : undefined}
        aria-label={label}
        aria-busy={current?.phase === "loading" || markdown?.saving || undefined}
        aria-invalid={Boolean(error) || undefined}
        aria-controls={
          slashRequest
            ? "slash-command-menu"
            : hashRequest
              ? "tag-suggest-menu"
              : pageRequest
                ? "page-reference-menu"
                : undefined
        }
        aria-activedescendant={
          slashRequest && slashResults[slashIndex]
            ? `slash-opt-${slashResults[slashIndex].id}`
            : hashRequest && hashResults[hashIndex]
              ? `tag-opt-${hashIndex}`
              : pageRequest && pageResults[pageIndex]
                ? `page-reference-opt-${pageIndex}`
                : undefined
        }
        data-testid={
          markdown ? "query-markdown-editor" : `query-edit-${column?.variable ?? "text"}`
        }
        title={editor.message("query.editResult", { column: editLabel ?? column?.label ?? label })}
        onPointerDown={activationEntrance.beginPointer}
        onPointerUp={activationEntrance.completePointer}
        onPointerCancel={activationEntrance.completePointer}
        onFocus={(event) => {
          if (!current) {
            activateVim(activationEntrance.focusMethod());
            editor.begin(binding, row, elementAnchor(event.currentTarget));
          }
        }}
        onClick={() => {
          activationEntrance.completePointer();
          activateVim("pointer");
        }}
        onValueChange={(value, element, edit) => {
          if (!markdown) return;
          editor.setDraft(value, edit);
          if (!composing.current) updateCompletions(value, element);
        }}
        onCompositionStart={() => {
          composing.current = true;
          editor.setComposing(true);
        }}
        onCompositionEnd={(event) => {
          composing.current = false;
          editor.setComposing(false);
          updateCompletions(event.currentTarget.value, event.currentTarget);
        }}
        onBlur={(event) => {
          // Opening the saved-view menu is a presentation change. Keep the
          // query-level draft alive so the other renderer adopts it. The menu
          // may focus the menu item directly, so the toolbar marks the intent
          // on pointer down before this blur runs.
          const changingPresentation =
            editor.consumePresentationChangeIntent() ||
            (event.relatedTarget instanceof Element &&
              event.relatedTarget.closest('[data-testid="query-view-trigger"]') !== null);
          if (changingPresentation) return;
          if (markdown) void editor.commit(true);
          else if (current) editor.cancel();
        }}
        onKeyDown={(event) => {
          if (!markdown) return;
          if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
          if (isTaskCycleKey(event)) {
            event.preventDefault();
            editor.cycleTask();
            return;
          }
          if (slashRequest) {
            if (event.key === "Escape") {
              event.preventDefault();
              closeCompletion();
              return;
            }
            if ((event.key === "Enter" && !event.shiftKey) || event.key === "Tab") {
              event.preventDefault();
              const chosen = slashResults[slashIndex];
              if (chosen) {
                const caret = removeCompletionToken(markdown.draft, slashRequest).caret;
                if (!editor.acceptSlash(slashRequest, chosen)) return;
                queueMicrotask(() => textarea.current?.setSelectionRange(caret, caret));
              }
              closeCompletion();
              return;
            }
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              dispatchCompletion({
                type: "activate",
                kind: "slash",
                index:
                  event.key === "ArrowDown"
                    ? Math.min(slashIndex + 1, slashResults.length - 1)
                    : Math.max(slashIndex - 1, 0),
              });
              return;
            }
          }
          if (hashRequest) {
            if (event.key === "Escape") {
              event.preventDefault();
              closeCompletion();
              return;
            }
            if ((event.key === "Enter" && !event.shiftKey) || event.key === "Tab") {
              event.preventDefault();
              const chosen = hashResults[hashIndex];
              if (chosen) {
                const caret = removeCompletionToken(markdown.draft, hashRequest).caret;
                if (!editor.acceptTag(hashRequest, chosen)) return;
                queueMicrotask(() => textarea.current?.setSelectionRange(caret, caret));
              }
              closeCompletion();
              return;
            }
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              dispatchCompletion({
                type: "activate",
                kind: "hash",
                index:
                  event.key === "ArrowDown"
                    ? Math.min(hashIndex + 1, hashResults.length - 1)
                    : Math.max(hashIndex - 1, 0),
              });
              return;
            }
          }
          if (pageRequest) {
            if (event.key === "Escape") {
              event.preventDefault();
              closeCompletion();
              return;
            }
            if ((event.key === "Enter" && !event.shiftKey) || event.key === "Tab") {
              event.preventDefault();
              const chosen = pageResults[pageIndex];
              if (chosen) {
                const caret = editor.acceptPage(pageRequest, chosen);
                if (caret === null) return;
                queueMicrotask(() => textarea.current?.setSelectionRange(caret, caret));
              }
              closeCompletion();
              return;
            }
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              dispatchCompletion({
                type: "activate",
                kind: "page",
                index:
                  event.key === "ArrowDown"
                    ? Math.min(pageIndex + 1, pageResults.length - 1)
                    : Math.max(pageIndex - 1, 0),
              });
              return;
            }
          }
          if (editor.keymap === "vim") {
            const interpretation = editor.vim.interpret(
              {
                value: event.currentTarget.value,
                selectionStart: event.currentTarget.selectionStart,
                selectionEnd: event.currentTarget.selectionEnd,
                editable: true,
                supportsVisualLine: policy.visualLine,
                supportsCrossBlockWords: policy.crossBlockWords,
              },
              vimKeyFromEvent(event),
            );
            if (interpretation.handled) {
              event.preventDefault();
              for (const effect of interpretation.effects) {
                if (effect.kind === "surface") {
                  if (effect.command.type === "history") {
                    editor.runHistory(effect.command.redo);
                  } else if (effect.command.type === "open") {
                    // `o`/`O` enter Insert only when a host can create the
                    // requested unit. A query cell has no structural unit to
                    // open, so keep the command local and remain in Normal.
                    editor.vim.reset();
                  }
                  continue;
                }
                applyVimTextEffect(event.currentTarget, effect, (value, _element, edit) => {
                  editor.setDraft(value, edit);
                  closeCompletion();
                });
              }
              return;
            }
          }
          const isUndo = bindingMatches(event, bindings.undo);
          const isRedo = bindingMatches(event, bindings.redo);
          if (isUndo || isRedo) {
            event.preventDefault();
            editor.runHistory(isRedo);
            return;
          }
          if (event.key === "Escape") {
            event.preventDefault();
            editor.cancel();
            event.currentTarget.blur();
          } else if (event.key === "Enter" && !event.shiftKey && policy.enter === "commit") {
            event.preventDefault();
            void editor.commit(true).then((saved) => {
              if (saved) textarea.current?.blur();
            });
          }
        }}
      />
      {cut && (
        // The ellipsis the cell could not draw for itself. It is a glyph beside
        // the line rather than a patch over its last characters, so it needs no
        // opaque fill to match a row that changes colour under the pointer — and
        // it hands a press on to the writing surface it stands next to, because
        // the whole of a query cell opens it.
        <span
          className="query-result-clip"
          aria-hidden
          onClick={() => {
            activateVim("pointer");
            textarea.current?.focus();
          }}
        >
          …
        </span>
      )}
      {previewMarkdown && (
        <BlockMarkdown
          markdown={projected}
          pageReferences={pageReferences}
          graphId={state.snapshot.graph_id}
          variant={policy.markdown}
          className={cn(
            "query-markdown-preview",
            policy.markdown === "block" && "outline-markdown",
          )}
          onActivate={(caret, anchor, inputMethod) => {
            pendingCaret.current = caret ?? projected.length;
            activateVim(inputMethod);
            editor.begin(binding, row, elementAnchor(anchor));
          }}
        />
      )}
      {slashRequest && (
        <BlockSlashMenu
          request={slashRequest}
          results={slashResults}
          active={slashIndex}
          disabledReason={completionUnavailable}
          onHover={(index) => dispatchCompletion({ type: "activate", kind: "slash", index })}
          onClose={closeCompletion}
          onChoose={(item) => {
            if (!markdown) return;
            const caret = removeCompletionToken(markdown.draft, slashRequest).caret;
            if (!editor.acceptSlash(slashRequest, item)) return;
            closeCompletion();
            queueMicrotask(() => textarea.current?.setSelectionRange(caret, caret));
          }}
        />
      )}
      {hashRequest && (
        <BlockTagMenu
          request={hashRequest}
          results={hashResults}
          active={hashIndex}
          disabledReason={completionUnavailable}
          onHover={(index) => dispatchCompletion({ type: "activate", kind: "hash", index })}
          onClose={closeCompletion}
          onChoose={(option) => {
            if (!markdown) return;
            const caret = removeCompletionToken(markdown.draft, hashRequest).caret;
            if (!editor.acceptTag(hashRequest, option)) return;
            closeCompletion();
            queueMicrotask(() => textarea.current?.setSelectionRange(caret, caret));
          }}
        />
      )}
      {pageRequest && (
        <BlockPageMenu
          request={pageRequest}
          results={pageResults}
          active={pageIndex}
          disabledReason={completionUnavailable}
          onHover={(index) => dispatchCompletion({ type: "activate", kind: "page", index })}
          onClose={closeCompletion}
          onChoose={(option) => {
            const caret = editor.acceptPage(pageRequest, option);
            if (caret === null) return;
            closeCompletion();
            queueMicrotask(() => textarea.current?.setSelectionRange(caret, caret));
          }}
        />
      )}
      {error && (
        <span className="query-result-edit-error" role="alert">
          <span>{error}</span>
          <button
            type="button"
            onMouseDown={(event) => event.preventDefault()}
            onClick={editor.retry}
          >
            {editor.message("common.retryShort")}
          </button>
          <button
            type="button"
            onMouseDown={(event) => event.preventDefault()}
            onClick={editor.cancel}
          >
            {editor.message("common.cancel")}
          </button>
        </span>
      )}
    </Root>
  );
}

/**
 * A closed enumeration edits in place, from the same menu the outline opens.
 *
 * Status and priority used to route through the generic property picker like
 * every other bound cell, which meant one value had two popups: four radio rows
 * when the reader pressed the mark on a line, and a two-stage key/value panel
 * when they pressed the same value in a table. designs/interaction.md § Choice forbids two look-alike
 * controls that open different popups; a single value with two of them is the
 * same defect from the other end.
 *
 * `null` when this is not one of the two, or when the block is not hydrated yet —
 * the caller falls back to its own trigger and the picker.
 */
function TaskMenuFor({
  binding,
  block,
  value,
}: {
  binding: Extract<QueryEditBinding, { kind: "property" }>;
  block: BlockSnapshot;
  value: string;
}): ReactNode {
  if (binding.key === TASK_STATUS_KEY) {
    return <TaskStatusMenu owner={binding.block.owner} block={block} status={value} />;
  }
  if (binding.key === TASK_PRIORITY_KEY) {
    return <TaskPriorityMenu owner={binding.block.owner} block={block} priority={value} />;
  }
  return null;
}

/** Whether a property key is one of the two the menu above serves. A key rather
 *  than a binding, so narrowing a binding stays the caller's own `kind` check:
 *  a guard that says "one of these two properties" also says "not any other
 *  property" on its false branch, which is not true. */
function isTaskChoiceKey(key: string): boolean {
  return key === TASK_STATUS_KEY || key === TASK_PRIORITY_KEY;
}

/**
 * The cell for one of those two, and the reason it is a component rather than a
 * branch: the menu needs the canonical block, and the canonical block is not
 * there yet.
 *
 * A query result names blocks on pages this client has never loaded, so reading
 * one out of the snapshot answers `undefined` for most rows in a real graph. The
 * first version treated that as "not a task choice" and quietly fell through to
 * the generic property picker — which meant the same value opened four radio rows
 * on a one-page graph and a two-stage key/value panel on a real one. designs/interaction.md § Choice
 * forbids two look-alike controls that open different popups; one value with two
 * of them, chosen by whether a page happens to be resident, is worse.
 *
 * So the menu is *controlled*, and the press runs the editor's own hydrate step
 * first. That step already exists, already reports its failures, and already
 * marks the trigger while it is in flight; the menu simply opens on the far side
 * of it, when there is a block for it to be about.
 */
function TaskChoiceCell({
  binding,
  row,
  column,
  context,
  editor,
  className,
  value,
  current,
  ariaLabel,
}: {
  binding: Extract<QueryEditBinding, { kind: "property" }>;
  row: ResultViewRow;
  column: ResultColumn;
  context: CellContext;
  editor: QueryResultEditor;
  className?: string;
  value: ReactNode;
  current: string;
  ariaLabel?: string;
}) {
  const active = editor.isActive(binding, row) ? editor.active : null;
  const block = active?.phase === "picker" ? editor.activeBlock : undefined;
  const trigger = useRef<HTMLButtonElement>(null);
  return (
    <DropdownMenu
      modal={false}
      open={block !== undefined}
      onOpenChange={(next) => {
        if (next) editor.begin(binding, row, elementAnchor(trigger.current));
        else editor.cancel();
      }}
    >
      <DropdownMenuTrigger asChild>
        <button
          ref={trigger}
          type="button"
          className={cn("query-edit-trigger", className)}
          disabled={!editor.writable}
          data-query-column={column.variable}
          data-active={active ? true : undefined}
          data-testid={`query-edit-${column.variable}`}
          aria-busy={active?.phase === "loading" || undefined}
          aria-label={ariaLabel}
          title={context.message("query.editResult", { column: column.label })}
        >
          {value}
        </button>
      </DropdownMenuTrigger>
      {block && <TaskMenuFor binding={binding} block={block} value={current} />}
    </DropdownMenu>
  );
}

/**
 * A canonical block's content in an entity-style query row.
 *
 * The settled projection is the outline's full Markdown renderer, not the
 * compact phrasing renderer used inside a table cell. Only the edit controller
 * differs: Enter commits this reference edit instead of splitting structure.
 */
export function EditableBlockContent({
  markdown,
  row,
  context,
  editor,
}: {
  markdown: string;
  row: ResultViewRow;
  context: CellContext;
  editor: QueryResultEditor;
}) {
  const state = useSessionSelector(
    (current) => current,
    (left, right) => left.snapshot === right.snapshot && left.mode === right.mode,
  );
  const binding = editor.bindingForDirect(row.subject, { kind: "content" });
  const block = binding?.kind === "markdown" ? blockFrom(state, binding.block) : undefined;
  const pageReferences = block?.page_references ?? [];
  const current = binding && editor.isActive(binding, row) ? editor.active : null;
  if (binding?.kind === "markdown") {
    return (
      <QueryMarkdownField
        editor={editor}
        binding={binding}
        row={row}
        value={markdown}
        className="block-line query-block-content"
        label={context.message("outline.blockText")}
        editLabel={context.message("query.field.text")}
        surface="queryList"
      />
    );
  }

  const content = hasMarkdownSyntax(markdown, pageReferences.length > 0) ? (
    <BlockMarkdown
      markdown={markdown}
      pageReferences={pageReferences}
      graphId={state.snapshot.graph_id}
      className="block-line outline-markdown query-block-content"
    />
  ) : (
    <span className="block-line query-block-content" dir="auto">
      {markdown}
    </span>
  );

  if (current?.phase !== "error") return content;
  return (
    <span className="query-result-edit-problem query-block-content-problem">
      {content}
      <span role="alert">{current.error}</span>
      <button type="button" onClick={editor.retry}>
        {context.message("common.retryShort")}
      </button>
      <button type="button" onClick={editor.cancel}>
        {context.message("common.cancel")}
      </button>
    </span>
  );
}

/** Status and priority occupy the same hanging-indent controls as the outline. */
export function EditableBlockTaskMark({
  kind,
  value,
  row,
  column,
  context,
  editor,
}: {
  kind: "status" | "priority";
  value: string;
  row: ResultViewRow;
  column?: ResultColumn;
  context: CellContext;
  editor: QueryResultEditor;
}) {
  const key = kind === "status" ? TASK_STATUS_KEY : TASK_PRIORITY_KEY;
  const fallbackLabel = context.message(kind === "status" ? "task.statusLabel" : "task.priority");
  const model: ResultColumn = column ?? {
    variable: `block-${kind}`,
    label: fallbackLabel,
    source: { kind: "property", key },
    // A mark draws one value; it never orders rows.
    ordering: { kind: "text", values: [], missing: "last" },
    sortable: true,
    numeric: false,
    width: null,
  };
  const binding = editor.bindingForDirect(row.subject, { kind: "property", key });
  const glyph =
    kind === "status" ? <TaskStatusGlyph status={value} /> : <PriorityGlyph priority={value} />;
  const label =
    kind === "status"
      ? context.message("task.statusIs", { status: statusLabel(value, context.message) })
      : context.message("task.priorityIs", { priority: priorityLabel(value, context.message) });
  if (!binding) {
    return (
      <span
        className={kind === "status" ? "task-status-toggle" : "task-priority-toggle"}
        role="img"
        aria-label={label}
      >
        {glyph}
      </span>
    );
  }
  return (
    <TaskChoiceCell
      binding={binding as Extract<QueryEditBinding, { kind: "property" }>}
      row={row}
      column={model}
      context={context}
      editor={editor}
      className={kind === "status" ? "task-status-toggle" : "task-priority-toggle"}
      value={glyph}
      current={value}
      ariaLabel={label}
    />
  );
}

export function EditableCellValue({
  terms,
  column,
  context,
  row,
  editor,
  className,
  wrap = true,
}: {
  terms: RdfTerm[] | undefined;
  column: ResultColumn;
  context: CellContext;
  row: ResultViewRow;
  editor: QueryResultEditor;
  className?: string;
  wrap?: boolean;
}): ReactNode {
  const term = terms?.[0];
  const binding = editor.bindingFor(row.subject, column);
  const current = binding && editor.isActive(binding, row) ? editor.active : null;
  if (binding?.kind === "markdown") {
    return (
      <QueryMarkdownField
        editor={editor}
        binding={binding}
        row={row}
        value={term?.kind === "literal" ? term.value : ""}
        className={className}
        label={context.message("outline.blockText")}
        column={column}
        surface="queryTable"
        wrap={wrap}
      />
    );
  }
  const displayContext = binding ? { ...context, onOpen: undefined } : context;
  const value = (
    <CellValue
      terms={terms}
      column={column}
      context={displayContext}
      subject={row.subject}
      row={row.values}
    />
  );
  if (!binding) return className ? <span className={className}>{value}</span> : value;

  if (current?.phase === "error") {
    return (
      <span className={cn("query-result-edit-problem", className)}>
        {value}
        <span role="alert">{current.error}</span>
        <button type="button" onClick={editor.retry}>
          {context.message("common.retryShort")}
        </button>
        <button type="button" onClick={editor.cancel}>
          {context.message("common.cancel")}
        </button>
      </span>
    );
  }

  // A closed enumeration opens its own menu from the cell (see `TaskChoiceCell`).
  if (binding.kind === "property" && isTaskChoiceKey(binding.key)) {
    return (
      <TaskChoiceCell
        binding={binding}
        row={row}
        column={column}
        context={context}
        editor={editor}
        className={className}
        value={value}
        current={term?.kind === "literal" ? term.value : ""}
      />
    );
  }

  const trigger = (
    <button
      type="button"
      className={cn("query-edit-trigger", className)}
      disabled={!editor.writable}
      data-query-column={column.variable}
      data-active={current ? true : undefined}
      data-testid={`query-edit-${column.variable}`}
      dir="auto"
      aria-busy={current?.phase === "loading" || undefined}
      title={context.message("query.editResult", { column: column.label })}
      // The *box* the press happened in, not the element it happened on.
      // Beginning an edit hydrates the block this row names, hydrating rebuilds
      // the result, and this button is gone before the panel it opens has
      // measured anything — so the panel would place itself from nothing and
      // land in the middle of the window's top edge. The press had a place on
      // screen; that is the anchor (`ui/anchored` § Anchor).
      onClick={(event) => editor.begin(binding, row, capturedElementAnchor(event.currentTarget))}
    >
      {value}
    </button>
  );
  return trigger;
}

export function EditableStatusValue({
  terms,
  column,
  context,
  row,
  editor,
}: {
  terms: RdfTerm[] | undefined;
  column: ResultColumn;
  context: CellContext;
  row: ResultViewRow;
  editor: QueryResultEditor;
}) {
  const term = terms?.[0];
  const binding = editor.bindingFor(row.subject, column);
  if (term?.kind !== "literal" && !binding) return null;
  const status = term?.kind === "literal" ? term.value : "";
  if (!binding) {
    return (
      <span className="query-list-status">
        <TaskStatusGlyph status={status} />
      </span>
    );
  }
  const current = editor.isActive(binding, row) ? editor.active : null;
  // The same menu the outline's own mark opens — a list result is a row of
  // blocks, so pressing the mark on one has to do what pressing it on a line
  // does (see `TaskChoiceCell`).
  if (binding.kind === "property" && isTaskChoiceKey(binding.key)) {
    return (
      <TaskChoiceCell
        binding={binding}
        row={row}
        column={column}
        context={context}
        editor={editor}
        className="query-list-status"
        value={<TaskStatusGlyph status={status} />}
        current={status}
      />
    );
  }
  return (
    <button
      type="button"
      className="query-list-status query-edit-trigger"
      disabled={!editor.writable}
      data-query-column={column.variable}
      data-active={current ? true : undefined}
      aria-busy={current?.phase === "loading" || undefined}
      title={context.message("query.editResult", { column: column.label })}
      onClick={(event) => editor.begin(binding, row, elementAnchor(event.currentTarget))}
    >
      <TaskStatusGlyph status={status} />
    </button>
  );
}
