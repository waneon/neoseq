// The one contextual menu an outline owns, anchored to its active row or to
// the pointer that opened it. A selection of several rows gets the bulk verbs.

import { useRef, type RefObject } from "react";
import {
  ArrowDownIcon,
  ArrowUpIcon,
  CodeXmlIcon,
  CopyIcon,
  CornerDownRightIcon,
  FileCodeIcon,
  HashIcon,
  IndentDecreaseIcon,
  IndentIncreaseIcon,
  Settings2Icon,
  Trash2Icon,
} from "lucide-react";
import {
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  PointMenu,
} from "@/ui/shadcn/dropdown-menu";
import { Kbd } from "@/ui/kbd";
import { measureAnchor } from "@/ui/anchored";
import { isTouch } from "@/ui/input-modality";
import { holdKeyboard } from "@/ui/keyboard-bridge";
import { isTextEntry, restoreOverlayFocus } from "@/ui/overlay-focus";
import type { OutlineRow } from "../../entities/outline";
import { useI18n } from "../../i18n";
import { Shortcut } from "../commands/Shortcut";
import type { useShortcutBindings } from "../commands/shortcuts";
import { codeFence } from "../code/fence";
import { blockTextarea, FLOATING_OVERLAY_SELECTOR } from "./dom";
import type { EditorContext } from "./editor";

export function BlockMenu({
  row,
  rows,
  editor,
  latest,
  bindings,
}: {
  row: OutlineRow;
  rows: OutlineRow[];
  editor: EditorContext;
  /** The editor as it is after the menu has closed, not as it was when it last rendered. */
  latest: RefObject<EditorContext>;
  bindings: ReturnType<typeof useShortcutBindings>;
}) {
  const { message } = useI18n();
  const caretAtOpen = useRef(editor.focusedId);
  const selected = editor.covered.has(row.block.id);
  const selectionCount = editor.selectionCount;
  const geometry = editor.menuAnchor?.geometry;
  // A control keeps its live box: the toolbar it sits in drops with the
  // keyboard as the menu takes focus. A point stays where it was pressed.
  const rect = geometry?.kind === "element" ? null : measureAnchor(editor.menuAnchor);
  const focusOwner = editor.menuAnchor?.owner;
  const textarea = () =>
    focusOwner instanceof HTMLTextAreaElement
      ? focusOwner
      : document.querySelector<HTMLTextAreaElement>(`#row-${CSS.escape(row.block.id)} textarea`);

  return (
    <PointMenu
      at={
        geometry?.kind === "element" ? geometry.element : { x: rect?.left ?? 0, y: rect?.top ?? 0 }
      }
      label={message("outline.blockActions")}
      owner={textarea}
      onClose={() => editor.openMenu(null)}
      onClosed={() => {
        if (selected && selectionCount > 1) {
          editor.takeTreeFocus();
          return;
        }
        const caret = latest.current.focusedId;
        if (caret !== null && caret !== caretAtOpen.current) {
          // The action put the caret in another row, a new child for one. That
          // row could not take focus while the menu held it, so it takes it now.
          blockTextarea(caret)?.focus({ preventScroll: true });
          return;
        }
        if (editor.focusedId !== null && editor.focusedId !== row.block.id) return;
        // On touch the edit the menu interrupted is over (overlay-focus §
        // focusOverlayOwner), unless an action handed focus on: to another
        // field, or to a picker, which ends the edit itself when it closes.
        if (isTouch()) {
          const active = document.activeElement;
          if (!isTextEntry(active) && !active?.closest(FLOATING_OVERLAY_SELECTOR)) {
            editor.endEdit(row.block.id);
          }
          return;
        }
        restoreOverlayFocus(null, textarea());
      }}
    >
      {selected && selectionCount > 1 ? (
        <>
          <DropdownMenuItem
            data-testid="menu-copy-selection"
            onSelect={() => editor.menu.copySelection("context_menu")}
          >
            <CopyIcon aria-hidden />
            {message("outline.copySelection", { count: selectionCount })}
            <DropdownMenuShortcut>
              <Kbd parts={["⌘", "C"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            disabled={editor.readonly}
            onSelect={() => editor.menu.indentSelection("context_menu")}
          >
            <IndentIncreaseIcon aria-hidden />
            {message("outline.indent")}
            <DropdownMenuShortcut>
              <Kbd parts={["⇥"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={editor.readonly}
            onSelect={() => editor.menu.outdentSelection("context_menu")}
          >
            <IndentDecreaseIcon aria-hidden />
            {message("outline.outdent")}
            <DropdownMenuShortcut>
              <Kbd parts={["⇧", "⇥"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            data-testid="menu-delete-selection"
            variant="destructive"
            disabled={editor.readonly}
            onSelect={() => editor.menu.removeSelection("context_menu")}
          >
            <Trash2Icon aria-hidden />
            {message("outline.deleteSelection", { count: selectionCount })}
            <DropdownMenuShortcut>
              <Kbd parts={["⌫"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
        </>
      ) : (
        <>
          <DropdownMenuItem
            data-testid="menu-properties"
            onSelect={() => editor.openProperties(row.block.id, undefined, editor.menuAnchor)}
          >
            <Settings2Icon aria-hidden />
            {message("properties.addOrChange")}
            <DropdownMenuShortcut>
              <Shortcut binding={bindings.properties} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuItem
            data-testid="menu-tags"
            onSelect={() => editor.openTags(row.block.id, editor.menuAnchor)}
          >
            <HashIcon aria-hidden />
            {message("outline.tags")}
          </DropdownMenuItem>
          {codeFence(editor.draftOf(row)) && (
            <>
              <DropdownMenuSeparator />
              {editor.sourceId !== row.block.id && (
                <DropdownMenuItem
                  data-testid="menu-code-language"
                  disabled={editor.readonly}
                  onSelect={() => editor.openLanguage(row.block.id)}
                >
                  <CodeXmlIcon aria-hidden />
                  {message("code.changeLanguage")}
                </DropdownMenuItem>
              )}
              <DropdownMenuItem
                data-testid="menu-code-source"
                onSelect={() => editor.toggleSource(row)}
              >
                <FileCodeIcon aria-hidden />
                {message(
                  editor.sourceId === row.block.id ? "code.editAsCode" : "code.editAsMarkdown",
                )}
              </DropdownMenuItem>
            </>
          )}
          <DropdownMenuSeparator />
          <DropdownMenuItem
            disabled={editor.readonly}
            onSelect={() => {
              if (isTouch()) holdKeyboard();
              editor.menu.addChild(row);
            }}
          >
            <CornerDownRightIcon aria-hidden />
            {message("outline.addChild")}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={editor.readonly || row.index === 0}
            onSelect={() => editor.menu.indent(row)}
          >
            <IndentIncreaseIcon aria-hidden />
            {message("outline.indent")}
            <DropdownMenuShortcut>
              <Kbd parts={["⇥"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={editor.readonly || row.depth === 0}
            onSelect={() => editor.menu.outdent(row)}
          >
            <IndentDecreaseIcon aria-hidden />
            {message("outline.outdent")}
            <DropdownMenuShortcut>
              <Kbd parts={["⇧", "⇥"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuItem
            data-testid="menu-move-up"
            disabled={editor.readonly || row.index === 0}
            onSelect={() => editor.menu.move(row, -1)}
          >
            <ArrowUpIcon aria-hidden />
            {message("outline.moveUp")}
            <DropdownMenuShortcut>
              <Kbd parts={["⌥", "↑"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuItem
            data-testid="menu-move-down"
            disabled={editor.readonly || row.index >= row.siblingCount - 1}
            onSelect={() => editor.menu.move(row, 1)}
          >
            <ArrowDownIcon aria-hidden />
            {message("outline.moveDown")}
            <DropdownMenuShortcut>
              <Kbd parts={["⌥", "↓"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            data-testid="menu-delete"
            variant="destructive"
            disabled={editor.readonly}
            onSelect={() => editor.menu.remove(row, rows)}
          >
            <Trash2Icon aria-hidden />
            {message("outline.deleteBlock")}
            <DropdownMenuShortcut>
              <Kbd parts={["⌫"]} plain />
            </DropdownMenuShortcut>
          </DropdownMenuItem>
        </>
      )}
    </PointMenu>
  );
}
