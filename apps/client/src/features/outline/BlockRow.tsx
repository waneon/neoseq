// One row of the outline: its gutter, its marks, and the text that edits it.
// A row renders what it is given and reports what happened to it; every
// decision about the outline is made by the editor behind `actions`.

import { memo, useLayoutEffect, useMemo, useRef, type CSSProperties, type RefObject } from "react";
import { mergeProps, useLongPress, usePress } from "react-aria";
import { ChevronDownIcon } from "lucide-react";
import { isProvisional } from "../../core-port/provisional";
import {
  queryDocument,
  stringValue,
  type OutlineOwner,
  type PageDirectoryEntry,
} from "../../core-port/snapshot";
import type { OutlineRow } from "../../entities/outline";
import type { EditorKeymap } from "../../entities/settings";
import { TASK_PRIORITY_KEY, TASK_STATUS_KEY } from "../../entities/tasks";
import { useI18n } from "../../i18n";
import { isTouch } from "@/ui/input-modality";
import { useTextAreaSize } from "@/ui/textarea-size";
import { BlockChips } from "../properties/BlockChips";
import { TagChips } from "../properties/TagChips";
import { QueryBlock } from "../query/QueryBlock";
import { TaskPriorityControl } from "../tasks/PriorityControl";
import { TaskStatusControl } from "../tasks/StatusControl";
import { BlockMarkdown } from "../markdown/BlockMarkdown";
import { hasMarkdownSyntax } from "../markdown/profile";
import { CodeLanguagePicker } from "../code/CodeLanguagePicker";
import { CodeView } from "../code/CodeView";
import { codeFence, lengthenFence } from "../code/fence";
import { BlockBody, BlockRowFrame } from "../blocks/BlockPresentation";
import { BlockTextArea } from "../blocks/editor/BlockTextArea";
import type { AutoCloserMarker } from "../blocks/editor/auto-pair";
import { projectBuffer } from "../blocks/editor/content-buffer";
import { useContentBuffer, type BlockContentSession } from "../blocks/editor/content-session";
import { readInlineClipboard } from "../blocks/editor/inline-clipboard";
import type { InlineContentProjection } from "../blocks/editor/inline-content";
import { replaceTextRange } from "../blocks/editor/scripted-text";
import type { VimMode } from "../blocks/editor/vim/engine";
import { decodeOutlineClipboard } from "./clipboard";
import { FLOATING_OVERLAY_SELECTOR, keepingPageStill } from "./dom";
import type { EditorContext } from "./editor";

export type BlockRowActions = Pick<
  EditorContext,
  | "activateBlock"
  | "activationEntrance"
  | "copyInline"
  | "flushNow"
  | "onBulletPointerDown"
  | "onCompositionEnd"
  | "onCompositionStart"
  | "onGripPointerDown"
  | "onInput"
  | "onKeyDown"
  | "onRowContextMenu"
  | "openProperties"
  | "openMenu"
  | "pasteFragment"
  | "pasteInline"
  | "pasteOutline"
  | "pendingCaret"
  | "publishSelection"
  | "releaseFocus"
  | "toggleCollapse"
  | "setLanguage"
  | "openLanguage"
>;

interface BlockRowProps {
  /** A coarse pointer: the touch handle replaces the fold and bullet. */
  touch: boolean;
  content: BlockContentSession;
  directory: readonly PageDirectoryEntry[];
  projection?: InlineContentProjection;
  row: OutlineRow;
  actions: RefObject<BlockRowActions>;
  lit: number;
  ancestor: boolean;
  autoClosers: readonly AutoCloserMarker[];
  focused: boolean;
  retainSource: boolean;
  /** A code block opened as its Markdown source. */
  sourceMode: boolean;
  languageOpen: boolean;
  selected: boolean;
  revealed: boolean;
  highlightToken?: string;
  readonly: boolean;
  keymap: EditorKeymap;
  vimMode: VimMode;
  owner: OutlineOwner;
  graphId: string;
  peerNames: string;
  controls?: string;
  activeDescendant?: string;
}

export function blockRowProps(
  editor: EditorContext,
  row: OutlineRow,
): Omit<
  BlockRowProps,
  | "row"
  | "actions"
  | "lit"
  | "ancestor"
  | "content"
  | "directory"
  | "projection"
  | "retainSource"
  | "touch"
> {
  const focused = editor.focusedId === row.block.id;
  const slash = editor.slashRequest?.blockId === row.block.id;
  const hash = editor.hashRequest?.blockId === row.block.id;
  const page = editor.pageRequest?.blockId === row.block.id;
  return {
    autoClosers: editor.autoClosersOf(row.block.id),
    focused,
    sourceMode: editor.sourceId === row.block.id,
    languageOpen: editor.languageFor === row.block.id,
    selected: editor.covered.has(row.block.id),
    revealed: editor.revealed.has(row.block.id),
    highlightToken:
      editor.navigationHighlight?.blockId === row.block.id
        ? editor.navigationHighlight.token
        : undefined,
    readonly: editor.readonly,
    keymap: editor.keymap,
    vimMode: editor.vim.state.mode,
    owner: editor.owner,
    graphId: editor.graphId,
    peerNames: editor.presence
      .filter((peer) => peer.block_id === row.block.id)
      .map((peer) => peer.username ?? peer.principal)
      .join(", "),
    controls: slash
      ? "slash-command-menu"
      : hash
        ? "tag-suggest-menu"
        : page
          ? "page-reference-menu"
          : undefined,
    activeDescendant:
      slash && editor.slashResults[editor.slashActive]
        ? `slash-opt-${editor.slashResults[editor.slashActive].id}`
        : hash && editor.hashResults[editor.hashActive]
          ? `tag-opt-${editor.hashActive}`
          : page && editor.pageResults[editor.pageActive]
            ? `page-reference-opt-${editor.pageActive}`
            : undefined,
  };
}

function BlockRow({
  touch,
  row,
  actions,
  lit,
  ancestor,
  content,
  directory,
  projection,
  ...view
}: BlockRowProps) {
  const buffer = useContentBuffer(content);
  const draft = projection ?? (buffer && projectBuffer(buffer, directory));
  const { message } = useI18n();
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const isFocused = view.focused;
  const pending = isProvisional(row.block.id);
  const value = draft?.markdown ?? row.block.markdown;
  const pageReferences = draft?.pageReferences ?? row.block.page_references;
  const taskStatus = stringValue(row.block.properties, TASK_STATUS_KEY);
  const taskPriority = stringValue(row.block.properties, TASK_PRIORITY_KEY);
  const tags = row.block.tags;
  const selected = view.selected;
  const fence = useMemo(
    () => (view.sourceMode ? null : codeFence(value)),
    [value, view.sourceMode],
  );
  const codeMode = fence !== null;
  /** The caret's offset into the code, kept for focus returning from the language list. */
  const codeCaret = useRef<number | null>(null);
  const previewMarkdown =
    !codeMode &&
    !isFocused &&
    !view.retainSource &&
    !pending &&
    hasMarkdownSyntax(value, pageReferences.length > 0);
  // A row whose block is still being created has no properties to mark.
  const marks = pending ? 0 : Number(taskStatus !== undefined) + Number(taskPriority !== undefined);

  // A code editor takes its height from the lines it covers.
  useTextAreaSize(textareaRef, value, previewMarkdown || codeMode);

  useLayoutEffect(() => {
    if (!isFocused) return;
    const textarea = textareaRef.current;
    if (!textarea || document.activeElement === textarea) return;
    // On touch the caret never goes back to a field the reader left for a menu
    // or picker (overlay-focus § focusOverlayOwner), so a row remounted under
    // one — moved by the menu's own action — must not take it either.
    if (isTouch() && document.activeElement?.closest(FLOATING_OVERLAY_SELECTOR)) return;
    // `preventScroll`, like every other focus call in this file. A block carrying
    // a long body or a query result is routinely taller than the window, and the
    // browser's own "reveal the focused element" — followed here by a
    // setSelectionRange that reveals the caret as well — will happily scroll a
    // row that is already on screen until one of its edges is aligned. That is
    // the page moving out from under the caret the reader just placed, which is
    // exactly what designs/outliner.md § Virtualization and Stability forbids;
    // whether it fired at all depended on the row's height against the
    // viewport's, so it was a bug that came and went with the type metrics.
    keepingPageStill(textarea, () => {
      textarea.focus({ preventScroll: true });
      const caret = actions.current.pendingCaret.current;
      actions.current.pendingCaret.current = null;
      let offset = Math.min(caret ?? textarea.value.length, textarea.value.length);
      // Switching between code and source remounts the editor in place.
      const code = codeMode ? codeFence(textarea.value) : null;
      if (code) offset = Math.min(Math.max(offset, code.bodyStart), code.bodyEnd);
      textarea.setSelectionRange(offset, offset);
    });
  }, [isFocused, actions.current.pendingCaret, codeMode]);

  /** Keeps a code block's selection inside the code, off its hidden fence lines. */
  const keepInCode = (textarea: HTMLTextAreaElement) => {
    const code = codeFence(textarea.value);
    if (!code) return;
    const clamp = (offset: number) => Math.min(Math.max(offset, code.bodyStart), code.bodyEnd);
    const start = clamp(textarea.selectionStart);
    const end = clamp(textarea.selectionEnd);
    if (start !== textarea.selectionStart || end !== textarea.selectionEnd) {
      textarea.setSelectionRange(start, end, textarea.selectionDirection);
    }
    codeCaret.current = textarea.selectionStart - code.bodyStart;
  };

  const textArea = (
    <BlockTextArea
      ref={textareaRef}
      className={codeMode ? "outline-input code-input" : "block-line outline-input"}
      rows={1}
      value={value}
      placeholder={
        !codeMode && value === "" && queryDocument(row.block.properties) !== undefined
          ? message("query.caption")
          : undefined
      }
      autoClosers={view.autoClosers}
      contentSession={content}
      data-block-editor
      hidden={previewMarkdown}
      // The browser's spell checker has no idea what a graph is. It underlines
      // page names, tags, property keys and code as mistakes, which in a
      // document made of short lines means a page of red — and it cannot be
      // right about text this product has no language for. The implementation
      // boundary in DESIGN.md cuts the other way here: this is native where
      // native is wrong.
      spellCheck={false}
      tabIndex={previewMarkdown ? -1 : undefined}
      readOnly={view.readonly}
      acceptsTextInput={view.keymap !== "vim" || view.vimMode === "insert"}
      pairing={codeMode ? "code" : "prose"}
      aria-readonly={view.readonly ? true : undefined}
      data-vim-mode={view.keymap === "vim" ? view.vimMode : undefined}
      aria-label={message("outline.blockText")}
      aria-controls={view.controls}
      aria-activedescendant={view.activeDescendant}
      dir="auto"
      // A press marks itself before the browser focuses what it landed on,
      // so the entrance below is read rather than guessed. Both readers of
      // the mark clear it: the gesture it belongs to is over by then, and a
      // mark left standing would tell the next keyboard arrival it was a
      // press.
      onPointerDown={actions.current.activationEntrance.beginPointer}
      onPointerUp={actions.current.activationEntrance.completePointer}
      onPointerCancel={actions.current.activationEntrance.completePointer}
      onFocus={() => {
        const method = actions.current.activationEntrance.focusMethod();
        if (!isFocused) {
          actions.current.activateBlock(row.block.id, -1, method);
        }
        if (textareaRef.current)
          actions.current.publishSelection(row.block.id, textareaRef.current);
      }}
      onClick={() => {
        actions.current.activationEntrance.completePointer();
        actions.current.activateBlock(row.block.id, undefined, "pointer");
      }}
      onSelect={(event) => {
        if (codeMode) keepInCode(event.currentTarget);
        actions.current.publishSelection(row.block.id, event.currentTarget);
      }}
      onBlur={() => {
        actions.current.flushNow(row.block.id);
        actions.current.releaseFocus(row.block.id);
      }}
      onValueChange={(next, textarea, edit) => {
        // A line that would close the fence lengthens both fences instead.
        const grown = codeMode ? lengthenFence(next) : null;
        if (!grown) {
          actions.current.onInput(row, next, textarea, edit);
          return;
        }
        const { selectionStart, selectionEnd } = textarea;
        textarea.value = grown.source;
        textarea.setSelectionRange(selectionStart + grown.added, selectionEnd + grown.added);
        actions.current.onInput(row, grown.source, textarea);
      }}
      onPairSelection={(textarea) => actions.current.publishSelection(row.block.id, textarea)}
      onCompositionStart={() => actions.current.onCompositionStart(row)}
      onCompositionEnd={(event) => actions.current.onCompositionEnd(row, event.currentTarget)}
      onKeyDown={(event) => actions.current.onKeyDown(row, event)}
      onCopy={(event) => {
        if (!codeMode) actions.current.copyInline(row, event, false);
      }}
      onCut={(event) => {
        if (!codeMode) actions.current.copyInline(row, event, true);
      }}
      onPaste={(event) => {
        const inline = readInlineClipboard(event.clipboardData, view.graphId);
        if (inline && !view.readonly && !codeMode) {
          event.preventDefault();
          actions.current.pasteInline(row, event.currentTarget, inline);
          return;
        }
        const decoded = decodeOutlineClipboard(event.clipboardData);
        if (decoded.kind === "text" || view.readonly || codeMode) return;
        event.preventDefault();
        // The pasted blocks take the place of selected text; a block whose
        // whole text was selected is then empty, and the paste replaces it.
        const textarea = event.currentTarget;
        if (textarea.selectionStart !== textarea.selectionEnd) {
          replaceTextRange(textarea, "", textarea.selectionStart, textarea.selectionEnd, "end");
          actions.current.onInput(row, textarea.value, textarea);
        }
        if (decoded.kind === "fragment") {
          actions.current.pasteFragment(row, decoded.fragment);
        } else {
          actions.current.pasteOutline(row, decoded.items);
        }
      }}
    />
  );

  return (
    <BlockRowFrame
      id={`row-${row.block.id}`}
      className="outline-row"
      role="treeitem"
      aria-level={row.depth + 1}
      aria-expanded={row.hasChildren ? !row.collapsed : undefined}
      aria-selected={selected ? true : isFocused}
      data-focused={isFocused}
      data-selected={selected}
      data-empty={value.length === 0}
      data-collapsed={row.collapsed}
      data-revealed={view.revealed || undefined}
      data-navigation-highlight={view.highlightToken ? true : undefined}
      data-has-children={row.hasChildren}
      data-ancestor={ancestor || undefined}
      data-block-id={row.block.id}
      data-testid="outline-row"
      // Depth drives the indent AND the thread gradient; `lit` drives how much
      // of it is on the active path. Custom properties rather than a paddingLeft
      // shorthand, which silently overrode the row's own padding.
      style={{ "--depth": row.depth, "--lit": lit } as CSSProperties}
      gutterClassName="outline-gutter"
      prefix={
        /* Everything left of the bullet. Dragging here selects rows; right-click
           opens the same menu the bullet does. */
        <span
          className="outline-grip"
          data-testid="row-grip"
          aria-hidden
          onPointerDown={(event) => actions.current.onGripPointerDown(row, event)}
          onContextMenu={(event) => actions.current.onRowContextMenu(row, event)}
        />
      }
      gutter={
        <>
          {!touch && (
            <>
              <button
                className="outline-toggle"
                aria-label={row.collapsed ? message("outline.expand") : message("outline.collapse")}
                tabIndex={-1}
                onClick={() => actions.current.toggleCollapse(row.block.id)}
              >
                {/* One glyph, rotated by the row's `data-collapsed` state rather than
              two glyphs swapped on it. A swap changes the mark with no indication
              of which way it went; a turn IS the direction, which is the whole
              content of this control. app.css § .outline-toggle svg. */}
                <ChevronDownIcon />
              </button>
              {/* The bullet is a row handle. One outline-level menu is anchored to the
            active bullet or pointer, so closed rows carry no menu subtree. */}
              <button
                className="outline-bullet"
                data-testid="block-bullet"
                tabIndex={-1}
                aria-label={message("outline.blockActions")}
                onPointerDown={(event) => actions.current.onBulletPointerDown(row, event)}
                onClick={(event) => {
                  if (
                    event.detail === 0 ||
                    ("pointerType" in event.nativeEvent &&
                      event.nativeEvent.pointerType === "touch")
                  ) {
                    actions.current.activateBlock(row.block.id, undefined, "pointer");
                  }
                }}
                onContextMenu={(event) => actions.current.onRowContextMenu(row, event)}
              />
            </>
          )}
          {touch && (
            <TouchHandle
              row={row}
              disabled={pending}
              onToggle={() => actions.current.toggleCollapse(row.block.id)}
              onMenu={(element) =>
                actions.current.openMenu(row.block.id, {
                  geometry: { kind: "element", element },
                  owner: textareaRef.current,
                })
              }
            />
          )}
        </>
      }
    >
      {view.highlightToken && (
        <span key={view.highlightToken} className="outline-navigation-highlight" aria-hidden />
      )}
      <BlockBody
        className="outline-text"
        taskStatus={taskStatus}
        // How many marks stand before the writing. It drives the text's hanging
        // indent, so a wrapped line still aligns with the first one and adding a
        // priority never leaves the glyph sitting on top of the sentence.
        markCount={marks}
      >
        {marks > 0 && (
          <span className="task-marks">
            {taskStatus !== undefined && (
              <TaskStatusControl owner={view.owner} block={row.block} status={taskStatus} />
            )}
            {taskPriority !== undefined && (
              <TaskPriorityControl owner={view.owner} block={row.block} priority={taskPriority} />
            )}
          </span>
        )}
        {fence ? (
          <div className="block-line outline-code">
            <CodeView
              code={fence.body}
              info={fence.info}
              editor={textArea}
              language={
                <CodeLanguagePicker
                  info={fence.info}
                  disabled={view.readonly}
                  open={view.languageOpen}
                  onOpenChange={(open) => actions.current.openLanguage(open ? row.block.id : null)}
                  returnFocus={() => (isFocused ? textareaRef.current : null)}
                  onChange={(info) => {
                    actions.current.setLanguage(row, info);
                    if (!isFocused) return;
                    // The caret returns to where it was in the code, which the
                    // rewritten opening line moved.
                    requestAnimationFrame(() => {
                      const textarea = textareaRef.current;
                      const code = textarea && codeFence(textarea.value);
                      if (!textarea || !code) return;
                      const offset =
                        code.bodyStart + Math.min(codeCaret.current ?? Infinity, code.body.length);
                      textarea.setSelectionRange(offset, offset);
                    });
                  }}
                />
              }
            />
          </div>
        ) : (
          textArea
        )}
        {previewMarkdown && (
          <BlockMarkdown
            markdown={value}
            pageReferences={pageReferences}
            graphId={view.graphId}
            className="block-line outline-markdown"
            // Read-only blocks hand over too: the textarea is the row's tab stop
            // and its arrow-key navigation, and `readOnly` is what refuses the
            // edit — not the absence of a way in.
            onActivate={(caret, _anchor, inputMethod) => {
              actions.current.activateBlock(row.block.id, caret, inputMethod);
            }}
          />
        )}
        {view.peerNames.length > 0 && <span className="remote-presence">{view.peerNames}</span>}
        {tags.length > 0 && (
          <div className="outline-tags">
            {/* A reference, not a delete button: the chip goes to the tag, which
                now has a place of its own. Writing tags stays on the bullet's
                menu, where a destructive verb belongs. */}
            <TagChips owner={view.owner} block={row.block} variant="reference" />
          </div>
        )}
        {!pending && (
          <BlockChips
            block={row.block}
            onEdit={(key, anchor) => actions.current.openProperties(row.block.id, key, anchor)}
          />
        )}
        {!pending && queryDocument(row.block.properties) !== undefined && (
          <QueryBlock owner={view.owner} block={row.block} />
        )}
      </BlockBody>
    </BlockRowFrame>
  );
}

export const MemoBlockRow = memo(BlockRow);

/**
 * The gutter's one touch target. A tap folds a parent and opens a leaf's menu;
 * a long press opens the menu on any row, so a parent's menu needs no editing
 * session and iOS, which never reports a long press as a context menu, has one.
 */
function TouchHandle({
  row,
  disabled,
  onToggle,
  onMenu,
}: {
  row: OutlineRow;
  disabled: boolean;
  onToggle: () => void;
  onMenu: (element: HTMLElement) => void;
}) {
  const { message } = useI18n();
  const { pressProps } = usePress({
    isDisabled: disabled,
    onPress: (event) => {
      if (row.hasChildren) onToggle();
      else onMenu(event.target as HTMLElement);
    },
  });
  const { longPressProps } = useLongPress({
    isDisabled: disabled,
    accessibilityDescription: message("outline.longPressForActions"),
    onLongPress: (event) => onMenu(event.target as HTMLElement),
  });
  return (
    <button
      {...mergeProps(pressProps, longPressProps)}
      type="button"
      className="outline-touch-handle"
      data-testid="mobile-block-handle"
      tabIndex={-1}
      aria-label={
        row.hasChildren
          ? message(row.collapsed ? "outline.expand" : "outline.collapse")
          : message("outline.blockActions")
      }
      aria-expanded={row.hasChildren ? !row.collapsed : undefined}
      aria-haspopup={row.hasChildren ? undefined : "menu"}
      disabled={disabled}
    >
      {row.hasChildren ? <ChevronDownIcon aria-hidden /> : <span aria-hidden />}
    </button>
  );
}
