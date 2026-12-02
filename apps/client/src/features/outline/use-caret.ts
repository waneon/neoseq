// The caret: which block's text has focus, the one entrance every move to a
// caret goes through, and how a caret ends. A caret and a block selection are
// two answers to "what does the next command act on", so taking one clears
// the other.

import { useCallback, useRef, useState, type RefObject } from "react";
import type { EditorKeymap } from "../../entities/settings";
import { useImmediateState } from "../../lib/react";
import { isTouch } from "@/ui/input-modality";
import { isTextEntry } from "@/ui/overlay-focus";
import { vimModeForActivation, type BlockActivationMethod } from "../blocks/editor/activation";
import type { VimSession } from "../blocks/editor/vim/session";
import { cssEscape, FLOATING_OVERLAY_SELECTOR } from "./dom";
import type { OutlineDraftAction } from "./draft-state";
import type { BlockSelection } from "./use-block-selection";
import type { NavigationRevealRequest } from "./use-outline-viewport";

export function useCaret({
  keymap,
  readonly,
  vim,
  selection,
  viewportRef,
  pendingCaret,
  dispatchDraft,
}: {
  keymap: EditorKeymap;
  readonly: boolean;
  vim: VimSession;
  selection: BlockSelection;
  viewportRef: RefObject<HTMLDivElement | null>;
  /** Where the next focused textarea puts its caret. */
  pendingCaret: RefObject<number | null>;
  dispatchDraft: (action: OutlineDraftAction) => void;
}) {
  const { deselect, clearVisualLineState, visualLineRef } = selection;
  const [focusedId, setFocusedId, focusedRef] = useImmediateState<string | null>(null);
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

  return {
    focusedId,
    setFocusedId,
    focusedRef,
    navigationReveal,
    setNavigationReveal,
    revealNavigationTarget,
    activateBlock,
    endEdit,
    releaseFocus,
    takeTreeFocus,
  };
}
