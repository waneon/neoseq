// The starred documents in the rail, in the order the reader gave them.

import { NavLink } from "react-router";
import { FileTextIcon } from "lucide-react";
import type { GraphSession } from "../../core-port/session";
import type { Command as CoreCommand } from "../../core-port/commands";
import {
  FAVOURITE_ORDER_KEY,
  favouriteKey,
  moveFavourite,
  type Favourite,
} from "../../entities/favourites";
import { nudgeBefore, seamBefore, type SeamSide } from "../../entities/ordering";
import { acceptMove, beginMove, pointerSide, useReorderDrag } from "../../ui/drag-reorder";
import { TagMark } from "../tags/TagIdentity";
import { graphPath } from "../graphs/routing";
import type { Notifier } from "../notify/context";
import type { MessageFunction } from "../../i18n";

/**
 * The starred list, in the reader's own order.
 *
 * Alphabetical was an order nobody chose, and the rail is the one surface a
 * reader scans without reading it: the two places they live in belong at the top,
 * not wherever their initials fell. So the rows are dragged, and the arrangement
 * is graph data (`entities/favourites`).
 *
 * **A drag says where it will land.** The mark is a *seam* — one accent rule in
 * the gap the row is about to occupy — the same answer the tag manager gives, for
 * the same reason: a wash over the row under the pointer answers "which row",
 * which is not the question once a list has an order. Nothing reflows while the
 * pointer travels; rows sliding out from under a drag is the interface guessing,
 * and the guess is wrong on every frame the reader changes their mind.
 *
 * `Alt` with an arrow is the same move from a keyboard, because a rail row is a
 * link and a link has no menu to hang a verb on — and a reorder nobody can reach
 * without a mouse is a reorder half the readers do not have.
 */
export function FavouriteRail({
  repositoryId,
  graphId,
  starred,
  readonly,
  session,
  notify,
  message,
}: {
  repositoryId: string;
  graphId: string;
  starred: Favourite[];
  readonly: boolean;
  session: GraphSession;
  notify: Notifier;
  message: MessageFunction;
}) {
  /** The row in the reader's hand, and the gap it would drop into. */
  const drag = useReorderDrag<string, { key: string; side: SeamSide }>();
  const keys = starred.map(favouriteKey);

  /** Moves a row in front of `before`, read against the list as it is now. */
  const place = (movedKey: string, before: string | null | undefined) => {
    // A row starred elsewhere while the pointer travelled can take the seam's
    // row out from under it; a drop with nowhere to land is no drop.
    const moved = starred.find((entry) => favouriteKey(entry) === movedKey);
    if (!moved || before === undefined) return;
    const landing =
      before === null ? null : starred.find((entry) => favouriteKey(entry) === before);
    if (landing === undefined) return;
    // A row dropped back where it already was is not an edit. Dropping the
    // filter here rather than at every call site is also what keeps a respace
    // from rewriting the positions it would not have changed.
    const writes = moveFavourite(starred, moved, landing).filter(
      (write) => write.order !== write.entry.order,
    );
    if (writes.length === 0) return;
    // Reordering is one gesture. Every affected position commits and undoes as
    // one graph transaction, so the rail never exposes an intermediate order.
    const commands: CoreCommand[] = writes.map((write) => ({
      type: "set_property",
      owner:
        write.entry.kind === "page"
          ? { kind: "page", id: write.entry.id }
          : { kind: "tag", tag_id: write.entry.id },
      key: FAVOURITE_ORDER_KEY,
      value: { type: "number", value: write.order },
    }));
    void session
      .execute(commands.length === 1 ? commands[0] : { type: "batch", commands })
      .catch((cause: unknown) =>
        notify.failure(message("failure.moveFavourite", { name: moved.name }), cause),
      );
  };

  const drop = () =>
    drag.drop((carried, seam) => {
      if (keys.includes(seam.key)) place(carried, seamBefore(keys, seam.key, seam.side));
    });

  return (
    <div className="shell-nav" data-testid="favourite-list">
      {starred.map((entry) => {
        const key = favouriteKey(entry);
        return (
          <NavLink
            key={key}
            className="shell-nav-item"
            to={
              entry.kind === "page"
                ? graphPath(repositoryId, graphId, `p/${entry.id}`)
                : graphPath(repositoryId, graphId, `t/${entry.id}`)
            }
            title={entry.name}
            data-testid="favourite-item"
            data-dragging={drag.carried === key || undefined}
            data-seam={drag.seam?.key === key ? drag.seam.side : undefined}
            draggable={!readonly}
            aria-keyshortcuts={readonly ? undefined : "Alt+ArrowUp Alt+ArrowDown"}
            onDragStart={(event) => {
              if (readonly) return;
              beginMove(event, entry.name);
              drag.start(key);
            }}
            onDragEnd={drag.end}
            onDragOver={(event) => {
              if (drag.carried === null || drag.carried === key) return;
              acceptMove(event);
              drag.aim({ key, side: pointerSide(event) });
            }}
            onDrop={(event) => {
              if (drag.carried === null) return;
              event.preventDefault();
              drop();
            }}
            onKeyDown={(event) => {
              if (readonly || !event.altKey) return;
              if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
              event.preventDefault();
              place(key, nudgeBefore(keys, key, event.key === "ArrowUp" ? -1 : 1));
            }}
          >
            {/* A tag keeps its own mark here, in its own colour, so the list
                reads as the things themselves rather than as rows that happen
                to point at them. */}
            {entry.kind === "page" ? <FileTextIcon aria-hidden /> : <TagMark tag={entry.tag} />}
            <span className="nav-label">{entry.name}</span>
          </NavLink>
        );
      })}
    </div>
  );
}
