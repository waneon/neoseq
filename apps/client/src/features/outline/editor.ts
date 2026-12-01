// The outline editor as its rows and key handlers see it: the current
// interaction state and the verbs that change it. One object is rebuilt per
// render; handlers read the latest one through a ref.

import type {
  ClipboardEvent,
  KeyboardEvent,
  PointerEvent as ReactPointerEvent,
  RefObject,
} from "react";
import type { GraphSession } from "../../core-port/session";
import type { InlineContent } from "../../core-port/commands";
import type { OutlineFragment } from "../../core-port/fragment";
import type { BlockSnapshot, OutlineOwner, PageReferenceSpan } from "../../core-port/snapshot";
import type { OutlineRow } from "../../entities/outline";
import type { EditorKeymap } from "../../entities/settings";
import type { MessageFunction } from "../../i18n";
import type { Anchor } from "@/ui/anchored";
import type { Notifier } from "../notify/context";
import type { HistoryRevealRequest } from "../history/context";
import type { PeerPresence } from "../sync/SyncAgent";
import type { AutoCloserMarker } from "../blocks/editor/auto-pair";
import type { BlockActivationEntrance, BlockActivationMethod } from "../blocks/editor/activation";
import type {
  BlockCompletionRequest,
  BlockPageOption,
  BlockTagOption,
} from "../blocks/editor/BlockCompletions";
import type { InlineContentProjection } from "../blocks/editor/inline-content";
import type { SlashItem } from "../blocks/editor/slash-commands";
import type { VimVisualLineCommand, VimWordMotionCommand } from "../blocks/editor/vim/engine";
import type { VimSession } from "../blocks/editor/vim/session";
import type { OutlineClipboardItem } from "./clipboard";
import type { PendingCreation } from "./draft-state";
import type { PropertyRequest, TagRequest } from "./interaction-state";

export const EMPTY_PROJECTION: InlineContentProjection = { markdown: "", pageReferences: [] };

export type InputMethod = "keyboard" | "pointer" | "context_menu";

type SlashRequest = BlockCompletionRequest;
type TagOption = BlockTagOption;
type PageOption = BlockPageOption;

export interface EditorContext {
  session: GraphSession;
  notify: Notifier;
  message: MessageFunction;
  owner: OutlineOwner;
  graphId: string;
  readonly: boolean;
  keymap: EditorKeymap;
  vim: VimSession;
  focusedId: string | null;
  pendingCaret: RefObject<number | null>;
  /**
   * Whether the focus about to arrive belongs to a press. `focus` is delivered
   * by the browser as a press's own default action and says nothing about what
   * caused it, so the shared entrance records the press before focus arrives.
   */
  activationEntrance: BlockActivationEntrance;
  propertyRequest: PropertyRequest | null;
  tagRequest: TagRequest | null;
  slashRequest: SlashRequest | null;
  /** Items the current slash query reaches, best match first. */
  slashResults: SlashItem[];
  /** Index into `slashResults` the keyboard is on. */
  slashActive: number;
  /** The `#` twin of the slash menu: same token scan, tags instead of verbs. */
  hashRequest: SlashRequest | null;
  hashResults: TagOption[];
  hashActive: number;
  pageRequest: SlashRequest | null;
  pageResults: PageOption[];
  pageActive: number;
  menuFor: string | null;
  menuAnchor: Anchor;
  /** Explicit roots plus the descendants their structural action carries. */
  covered: ReadonlySet<string>;
  /** Rows the last expand uncovered. They fade up; nothing else in the list does. */
  revealed: ReadonlySet<string>;
  navigationHighlight: HistoryRevealRequest | null;
  /** Rows the selection covers, passengers included — what a bulk verb will take. */
  selectionCount: number;
  presence: readonly PeerPresence[];
  /** The code block being edited as its Markdown source, fences and all. */
  sourceId: string | null;
  /** The code block whose language list is open. */
  languageFor: string | null;
  toggleSource(row: OutlineRow): void;
  setLanguage(row: OutlineRow, info: string): void;
  openLanguage(id: string | null): void;
  activateBlock(
    id: string | null,
    caret: number | undefined,
    inputMethod: BlockActivationMethod,
  ): void;
  /** Drops the caret when focus genuinely left this row. See `releaseFocus`. */
  releaseFocus(id: string): void;
  /** Ends this row's edit now: on touch a caret a menu took does not come back. */
  endEdit(id: string): void;
  publishSelection(blockId: string, textarea: HTMLTextAreaElement): void;
  takeTreeFocus(): void;
  /** Drops the caret and selects exactly this block (⌘A past the text). */
  selectOnly(row: OutlineRow): void;
  openMenu(id: string | null, anchor?: Anchor): void;
  openProperties(id: string, key?: string, anchor?: HTMLElement | Anchor): void;
  openTags(id: string, anchor?: HTMLElement | Anchor): void;
  closeSlash(): void;
  setSlashActive(index: number): void;
  acceptSlash(row: OutlineRow, item?: SlashItem): void;
  cycleTask(row: OutlineRow): void;
  closeHash(): void;
  setHashActive(index: number): void;
  acceptHash(row: OutlineRow, option?: TagOption): void;
  closePage(): void;
  setPageActive(index: number): void;
  acceptPage(row: OutlineRow, option?: PageOption): void;
  toggleCollapse(id: string): void;
  draftOf(row: OutlineRow): string;
  autoClosersOf(blockId: string): readonly AutoCloserMarker[];
  pageReferencesOf(block: BlockSnapshot): readonly PageReferenceSpan[];
  onInput(
    row: OutlineRow,
    value: string,
    textarea: HTMLTextAreaElement,
    edit?: {
      autoCloser?: AutoCloserMarker;
      preferredStart?: number;
      preferredEnd?: number;
    },
  ): void;
  onCompositionStart(row: OutlineRow): void;
  onCompositionEnd(row: OutlineRow, textarea: HTMLTextAreaElement): void;
  onKeyDown(row: OutlineRow, event: KeyboardEvent<HTMLTextAreaElement>): void;
  flushNow(id: string): void;
  /** Set by Escape: the next Tab leaves the outline instead of indenting. */
  tabLeaves: { current: boolean };
  runHistory(id: string, redo: boolean): void;
  insertRootBlock(index: number, inputMethod: InputMethod): void;
  /** Opens a new empty line beside or under `row` and puts the caret in it. */
  enqueuePendingInsert(
    row: OutlineRow,
    mode: PendingCreation["mode"],
    inputMethod: InputMethod,
  ): void;
  enqueuePendingSplit(
    row: OutlineRow,
    index: number,
    head: InlineContentProjection,
    tail: InlineContentProjection,
    asChild: boolean,
    inputMethod: InputMethod,
  ): void;
  mergeBackward(
    row: OutlineRow,
    rows: OutlineRow[],
    textarea: HTMLTextAreaElement,
    inputMethod: InputMethod,
  ): void;
  runVimStructure(
    kind: "delete" | "indent" | "outdent",
    row: OutlineRow,
    rows: OutlineRow[],
    count: number,
  ): void;
  runVimVisualLine(command: VimVisualLineCommand, row?: OutlineRow, rows?: OutlineRow[]): void;
  runVimWordMotion(
    command: VimWordMotionCommand,
    row: OutlineRow,
    rows: OutlineRow[],
    textarea: HTMLTextAreaElement,
  ): void;
  /** Pointer entry points for the selection strip and the bullet handle. */
  onGripPointerDown(row: OutlineRow, event: ReactPointerEvent): void;
  onSurfacePointerDown(row: OutlineRow, event: ReactPointerEvent): void;
  onBulletPointerDown(row: OutlineRow, event: ReactPointerEvent): void;
  onRowContextMenu(row: OutlineRow, event: React.MouseEvent): void;
  /** True when the press that is being handled began with something floating. */
  pressStartedOverOverlay(): boolean;
  /** Closes what is floating over the outline and drops a selection. */
  dismissTransient(): void;
  pasteOutline(row: OutlineRow, items: OutlineClipboardItem[]): void;
  pasteFragment(row: OutlineRow, fragment: OutlineFragment): void;
  /** Copies or cuts text inside a block, keeping the page references it holds. */
  copyInline(row: OutlineRow, event: ClipboardEvent<HTMLTextAreaElement>, cut: boolean): void;
  pasteInline(row: OutlineRow, textarea: HTMLTextAreaElement, content: InlineContent[]): void;
  menu: {
    addChild(row: OutlineRow): void;
    indent(row: OutlineRow): void;
    outdent(row: OutlineRow): void;
    move(row: OutlineRow, delta: number): void;
    remove(row: OutlineRow, rows: OutlineRow[]): void;
    indentSelection(inputMethod: InputMethod): void;
    outdentSelection(inputMethod: InputMethod): void;
    removeSelection(inputMethod: InputMethod): void;
    /** Moves a run of selected siblings one place, keeping it selected. */
    moveSelection(delta: -1 | 1): void;
    copySelection(inputMethod: InputMethod): void;
  };
}
