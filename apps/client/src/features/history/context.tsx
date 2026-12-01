import { createContext, useCallback, useContext, useMemo, useRef, type ReactNode } from "react";
import { useNavigate } from "react-router";
import type { CommandResult, EntityRef } from "../../core-port/commands";
import type { QueryEntityRef } from "../../generated/core-port";
import type { GraphSession } from "../../core-port/session";
import { graphPath } from "../graphs/routing";
import {
  findPage,
  journalDate,
  outlineOwnerKey,
  pageKind,
  type OutlineOwner,
} from "../../core-port/snapshot";
import { randomUUID } from "@/lib/crypto";

export type HistoryInvocation =
  | { kind: "outline"; owner: OutlineOwner; blockId: string }
  | { kind: "global-shortcut" }
  | { kind: "palette" };

export interface HistoryRevealRequest {
  token: string;
  blockId: string;
  focus: boolean;
  /** The content position a history step changed, where the caret belongs. */
  index?: number;
}

type RevealHandler = (request: HistoryRevealRequest) => boolean;

interface RegisteredRevealer {
  owner: OutlineOwner;
  handler: RevealHandler;
}

interface PendingReveal {
  owner: OutlineOwner;
  request: HistoryRevealRequest;
}

export interface HistoryActions {
  run(direction: "undo" | "redo", invocation: HistoryInvocation): Promise<CommandResult>;
  registerRevealer(owner: OutlineOwner, handler: RevealHandler): () => void;
  /**
   * Opens one entity, wherever it lives: the page it is on, then the block
   * itself. Undo/redo is one caller; following a query result is another, and
   * both need the same "navigate, then let the mounted outliner reveal" order.
   */
  reveal(target: EntityRef, focus?: boolean, index?: number): void;
  /**
   * Opens anything the graph can name, including the one kind that is not an
   * entity in the outline's sense: a tag, which has a place of its own rather
   * than a line to be scrolled to.
   */
  open(target: QueryEntityRef): void;
}

const HistoryContext = createContext<HistoryActions | null>(null);

export function HistoryProvider({
  session,
  graphId,
  children,
}: {
  session: GraphSession;
  graphId: string;
  children: ReactNode;
}) {
  const navigate = useNavigate();
  // Every mounted outline registers; a continuous journal mounts several.
  const revealers = useRef(new Map<string, RegisteredRevealer>());
  const pending = useRef<PendingReveal | null>(null);

  const registerRevealer = useCallback((owner: OutlineOwner, handler: RevealHandler) => {
    const registration = { owner, handler };
    const key = outlineOwnerKey(owner);
    revealers.current.set(key, registration);
    const request = pending.current;
    if (
      request &&
      outlineOwnerKey(request.owner) === outlineOwnerKey(owner) &&
      handler(request.request)
    ) {
      pending.current = null;
    }
    return () => {
      if (revealers.current.get(key) === registration) revealers.current.delete(key);
    };
  }, []);

  const routeForOwner = useCallback(
    (owner: OutlineOwner) => {
      if (owner.kind === "tag") {
        return graphPath(session.repositoryId, graphId, `t/${owner.id}`);
      }
      const page = findPage(session.getState().snapshot, owner.id);
      const date = page && pageKind(page) === "journal" ? journalDate(page) : undefined;
      return date
        ? graphPath(session.repositoryId, graphId, `journal/${date}`)
        : graphPath(session.repositoryId, graphId, `p/${owner.id}`);
    },
    [graphId, session],
  );

  const reveal = useCallback(
    (target: EntityRef, focus = false, index?: number) => {
      const owner: OutlineOwner =
        target.kind === "page" ? { kind: "page", id: target.id } : target.owner;
      const current = revealers.current.get(outlineOwnerKey(owner));
      if (target.kind === "page") {
        if (!current) navigate(routeForOwner(owner));
        return;
      }
      const request: HistoryRevealRequest = {
        token: randomUUID(),
        blockId: target.id,
        focus,
        index,
      };
      if (current?.handler(request)) return;
      pending.current = { owner, request };
      if (!current) navigate(routeForOwner(owner));
    },
    [navigate, routeForOwner],
  );

  const open = useCallback(
    (target: QueryEntityRef) => {
      if (target.kind === "tag") {
        navigate(graphPath(session.repositoryId, graphId, `t/${target.id}`));
        return;
      }
      reveal(
        target.kind === "page"
          ? { kind: "page", id: target.id }
          : { kind: "block", owner: target.owner, id: target.id },
      );
    },
    [graphId, navigate, reveal, session.repositoryId],
  );

  const run = useCallback(
    async (direction: "undo" | "redo", invocation: HistoryInvocation): Promise<CommandResult> => {
      const result = await session.execute({ type: direction });
      const effect = result.history_effect;
      if (!effect || effect.scope === "graph" || !effect.reveal) return result;
      const publication = session.getState().publication;
      const target = effect.reveal;
      const mapping =
        target.kind === "block" && publication?.commandId === result.command_id
          ? publication.changes?.blocks.find(
              (update) =>
                update.block_id === target.id &&
                outlineOwnerKey(update.owner) === outlineOwnerKey(target.owner),
            )?.mapping
          : undefined;
      const last = mapping?.at(-1);
      reveal(target, invocation.kind === "outline", last && last.index + last.insert);
      return result;
    },
    [reveal, session],
  );

  const actions = useMemo<HistoryActions>(
    () => ({ run, registerRevealer, reveal, open }),
    [open, registerRevealer, reveal, run],
  );
  return <HistoryContext.Provider value={actions}>{children}</HistoryContext.Provider>;
}

export function useHistoryActions(): HistoryActions {
  const actions = useContext(HistoryContext);
  if (!actions) throw new Error("useHistoryActions requires a HistoryProvider ancestor");
  return actions;
}
