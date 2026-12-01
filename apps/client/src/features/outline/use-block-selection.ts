// The structural selection: a set of block ids a bulk command acts on, the
// anchor a Shift gesture extends from, and Vim's Visual Line range over it.

import { useCallback, useEffect, useRef, type RefObject } from "react";
import { findBlock, type BlockSnapshot } from "../../core-port/snapshot";
import { useImmediateState } from "../../lib/react";

export interface VisualLineRange {
  anchorId: string;
  headId: string;
  returnCaret: number;
  returnColumn: number;
}

const NOTHING: ReadonlySet<string> = new Set();

export function useBlockSelection({
  outlineRef,
  revision,
  resetVim,
}: {
  outlineRef: RefObject<{ blocks: BlockSnapshot[] }>;
  /** Advances whenever the authoritative outline may have changed. */
  revision: number;
  resetVim: () => void;
}) {
  // `selected` is the concrete identity set the user saw selected when the
  // gesture completed. It is not derived again from the current hierarchy:
  // undoing a reparent must move rows without changing which rows are selected.
  const [selected, setSelected, selectedRef] = useImmediateState<ReadonlySet<string>>(NOTHING);
  const [visualLine, setVisualLine, visualLineRef] = useImmediateState<VisualLineRange | null>(
    null,
  );
  /** The Shift-click anchor, by id: an index stops meaning anything after an edit. */
  const anchorId = useRef<string | null>(null);

  const clearVisualLineState = useCallback(() => {
    if (visualLineRef.current) setVisualLine(null);
  }, [setVisualLine, visualLineRef]);

  const leaveVisualLine = useCallback(() => {
    if (!visualLineRef.current) return;
    clearVisualLineState();
    resetVim();
  }, [clearVisualLineState, resetVim, visualLineRef]);

  const clearSelection = useCallback(() => {
    anchorId.current = null;
    if (selectedRef.current.size > 0) setSelected(NOTHING);
    leaveVisualLine();
  }, [leaveVisualLine, selectedRef, setSelected]);

  /** Drops the selection without touching the anchor or Vim's mode. */
  const deselect = useCallback(() => {
    if (selectedRef.current.size > 0) setSelected(NOTHING);
  }, [selectedRef, setSelected]);

  // A block that left the page cannot stay selected: a stale id would send the
  // next bulk command at something that is no longer there.
  useEffect(() => {
    const exists = (id: string) => findBlock(outlineRef.current, id) !== undefined;
    const visual = visualLineRef.current;
    if (visual && (!exists(visual.anchorId) || !exists(visual.headId))) {
      setSelected(NOTHING);
      setVisualLine(null);
      anchorId.current = null;
      resetVim();
      return;
    }
    if (selectedRef.current.size === 0) return;
    const live = new Set([...selectedRef.current].filter(exists));
    if (live.size !== selectedRef.current.size) setSelected(live);
  }, [revision]);

  return {
    selected,
    setSelected,
    selectedRef,
    visualLine,
    setVisualLine,
    visualLineRef,
    anchorId,
    clearVisualLineState,
    leaveVisualLine,
    clearSelection,
    deselect,
  };
}

export type BlockSelection = ReturnType<typeof useBlockSelection>;
