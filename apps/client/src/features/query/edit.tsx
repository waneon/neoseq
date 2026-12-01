// Editing a query result without making the query engine a write path.
//
// A result descriptor tells us which columns are direct fields of the row's
// stable subject. This hook turns only those into edits, hydrates the canonical
// block on demand, and sends the same semantic commands as the outline. RDF
// terms remain display data; they are never mutated in place. The edit's
// states and transitions live in `edit-session.ts`; the field it draws in
// `QueryMarkdownField.tsx`; the cells in `EditableCells.tsx`.

import { useCallback, useEffect, useMemo, useRef } from "react";
import type { QueryEntityRef } from "../../generated/core-port";
import type { GraphSession, SessionState } from "../../core-port/session";
import type { Command } from "../../core-port/commands";
import type { BlockSnapshot, PageDirectoryEntry } from "../../core-port/snapshot";
import { outlineOwnerKey } from "../../core-port/snapshot";
import { canUserWrite, valueTypeOf } from "../../entities/properties";
import { type MessageFunction } from "../../i18n";
import { useImmediateState, useLatest } from "../../lib/react";
import { caretAnchor, elementAnchor, snapshotAnchor, type Anchor } from "@/ui/anchored";
import { useCommands } from "../commands/context";
import { useHistoryActions } from "../history/context";
import { PropertyPicker } from "../properties/PropertyPicker";
import { TagPicker } from "../properties/TagPicker";
import { cycleTaskCommand } from "../tasks/commands";
import { failureReason } from "../notify/errors";
import { useNotify } from "../notify/context";
import { createQueryCommand } from "./commands";
import { transformAutoClosers } from "../blocks/editor/auto-pair";
import { type BlockTextEdit } from "../blocks/editor/BlockTextArea";
import { useEditorKeymap } from "../settings/preferences";
import { useVimSession } from "../blocks/editor/vim/session";
import {
  completionAnchor,
  tagOptionCommand,
  removeCompletionToken,
  type BlockCompletionRequest,
  type BlockPageOption,
  type BlockTagOption,
} from "../blocks/editor/BlockCompletions";
import { preparePageCompletion } from "../blocks/editor/completion-edit";
import { contentSessionsFor, useContentBuffer } from "../blocks/editor/content-session";
import {
  bufferCommand,
  bufferIsClean,
  editBuffer,
  projectBuffer,
  type ContentBuffer,
} from "../blocks/editor/content-buffer";
import { type SlashItem } from "../blocks/editor/slash-commands";
import { fencedSource } from "../code/fence";
import { type ResultColumn, type ResultViewRow } from "./cells";
import {
  bindingKey,
  blockFrom,
  canAcceptCompletion,
  isTaskChoiceKey,
  saveFailed,
  saveSettled,
  saveStarted,
  sameEditTarget,
  type ActiveEdit,
  type DirectBlockField,
  type PrepareSave,
  type QueryEditBinding,
  type QueryResultEditor,
} from "./edit-session";

export type { DirectBlockField, QueryEditBinding, QueryResultEditor } from "./edit-session";
export {
  EditableBlockContent,
  EditableBlockTaskMark,
  EditableCellValue,
  EditableStatusValue,
} from "./EditableCells";

const EDIT_DEBOUNCE_MS = 400;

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
      let finishCommit!: (saved: boolean) => void;
      const pending = new Promise<boolean>((resolve) => {
        finishCommit = resolve;
      });
      pendingCommit.current = pending;
      let saved = false;
      setActive(saveStarted(current, close));
      try {
        const settled = await current.content.submit(actions);
        setActive((latest) =>
          sameEditTarget(latest, current) ? saveSettled(latest, settled.newerInput) : latest,
        );
        saved = true;
        return true;
      } catch (cause) {
        setActive((latest) =>
          sameEditTarget(latest, current)
            ? saveFailed(latest, failureReason(cause, message))
            : latest,
        );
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
        if (!sameEditTarget(latest, current)) return false;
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
