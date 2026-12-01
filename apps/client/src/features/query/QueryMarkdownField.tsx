// The markdown field a query result edits in place: the outline's editing
// kernel (pairing, completions, Vim, IME) bound to one result cell.

import { useCallback, useLayoutEffect, useMemo, useReducer, useRef, useState } from "react";
import { useI18n } from "../../i18n";
import { cn } from "../../lib/utils";
import { elementAnchor } from "@/ui/anchored";
import { bindingMatches, useShortcutBindings } from "../commands/shortcuts";
import { isTaskCycleKey } from "../tasks/commands";
import { BlockTextArea } from "../blocks/editor/BlockTextArea";
import { useTextAreaSize } from "@/ui/textarea-size";
import { applyVimTextEffect, vimKeyFromEvent } from "../blocks/editor/vim/dom";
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
  detectHash,
  detectPage,
  detectSlash,
  filterPageOptions,
  filterTagOptions,
  removeCompletionToken,
} from "../blocks/editor/BlockCompletions";
import { buildSlashItems, filterSlashItems } from "../blocks/editor/slash-commands";
import { BlockMarkdown } from "../markdown/BlockMarkdown";
import { hasMarkdownSyntax } from "../markdown/profile";
import { useSessionSelector } from "../shell/session-context";
import { type ResultColumn, type ResultViewRow } from "./cells";
import { blockFrom, type QueryEditBinding, type QueryResultEditor } from "./edit-session";

export function QueryMarkdownField({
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
    (left, right) =>
      left.snapshot === right.snapshot && left.readonlyReason === right.readonlyReason,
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
