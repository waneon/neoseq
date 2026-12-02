// Input an editor still holds when its page goes away. A hidden page may be
// closed or discarded before the worker writes anything, so this record is
// written synchronously and replayed when the graph next opens writable.

import type { Command, InlineContent } from "./commands";
import type { OutlineOwner } from "./snapshot";

export type UnsavedEdit =
  /** A block's text. It applies only from one of the `bases` the editor knew,
   * so an edit that landed after all, or a block changed elsewhere, is left alone. */
  | {
      kind: "content";
      owner: OutlineOwner;
      block_id: string;
      bases: InlineContent[][];
      content: InlineContent[];
    }
  /** A command that states its final value and may be applied again. */
  | { kind: "command"; command: Command };

const VERSION = 1;

function storageKey(repositoryId: string, graphId: string): string {
  return `neoseq.unsaved.${repositoryId}.${graphId}`;
}

export function keepUnsaved(repositoryId: string, graphId: string, edits: UnsavedEdit[]): void {
  try {
    const key = storageKey(repositoryId, graphId);
    if (edits.length === 0) localStorage.removeItem(key);
    else localStorage.setItem(key, JSON.stringify({ version: VERSION, edits }));
  } catch {
    // Storage may be full or blocked; the asynchronous save is still running.
  }
}

export function readUnsaved(repositoryId: string, graphId: string): UnsavedEdit[] {
  try {
    const raw = localStorage.getItem(storageKey(repositoryId, graphId));
    const record = raw ? (JSON.parse(raw) as { version?: number; edits?: UnsavedEdit[] }) : null;
    return record?.version === VERSION && Array.isArray(record.edits) ? record.edits : [];
  } catch {
    return [];
  }
}

export function forgetUnsaved(repositoryId: string, graphId: string): void {
  keepUnsaved(repositoryId, graphId, []);
}

/**
 * One graph's kept input in this tab. Editors register what they hold; while
 * the ledger is attached, a hiding page keeps it, and a page that comes back
 * forgets it again because its editors are still saving it. What a previous
 * page kept is handed out once, the first time this tab may write.
 */
export class UnsavedLedger {
  private readonly sources = new Set<() => UnsavedEdit[]>();
  /** Whether storage holds this page's own input, kept when it last hid. */
  private kept = false;
  private handedOut = false;

  constructor(
    private readonly repositoryId: string,
    private readonly graphId: string,
    /** Whether this tab may change the graph, and so has input of its own. */
    private readonly writable: () => boolean,
  ) {}

  /** Registers a source; it is read synchronously when the page hides. */
  add(source: () => UnsavedEdit[]): () => void {
    this.sources.add(source);
    return () => this.sources.delete(source);
  }

  attach(): void {
    window.addEventListener("pagehide", this.keep);
    document.addEventListener("visibilitychange", this.visibilityChanged);
  }

  detach(): void {
    window.removeEventListener("pagehide", this.keep);
    document.removeEventListener("visibilitychange", this.visibilityChanged);
  }

  /** What a previous page kept, the first time it is asked; nothing after. */
  takeKept(): UnsavedEdit[] {
    if (this.handedOut) return [];
    this.handedOut = true;
    return readUnsaved(this.repositoryId, this.graphId);
  }

  /** Drops kept input once it has been replayed. */
  forgetKept(): void {
    forgetUnsaved(this.repositoryId, this.graphId);
  }

  private keep = (): void => {
    if (!this.writable()) return;
    const edits = [...this.sources].flatMap((source) => source());
    keepUnsaved(this.repositoryId, this.graphId, edits);
    this.kept = edits.length > 0;
  };

  private visibilityChanged = (): void => {
    if (document.visibilityState === "hidden") this.keep();
    else if (this.kept) {
      forgetUnsaved(this.repositoryId, this.graphId);
      this.kept = false;
    }
  };
}
