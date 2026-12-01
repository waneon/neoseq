import { useRef, useState } from "react";
import { Link, useParams } from "react-router";
import {
  ChevronDownIcon,
  ChevronUpIcon,
  MoreHorizontalIcon,
  PlusIcon,
  Settings2Icon,
  StarIcon,
  StarOffIcon,
  Trash2Icon,
} from "lucide-react";
import type { TagSnapshot } from "../../core-port/snapshot";
import { favouriteCommand, isFavourite } from "../../entities/favourites";
import type { SeamSide } from "../../entities/ordering";
import { tagColor } from "../../entities/tag-identity";
import { elementAnchor } from "@/ui/anchored";
import { acceptMove, beginMove, pointerSide } from "@/ui/drag-reorder";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import { Button } from "@/ui/shadcn/button";
import { ConfirmDialog } from "../../ui/components";
import { useI18n } from "../../i18n";
import { LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { graphPath } from "../graphs/routing";
import { useNotify } from "../notify/context";
import { propertyDisplayName } from "../properties/property-display";
import { PropertyPicker } from "../properties/PropertyPicker";
import { useSession } from "../shell/session-context";
import { TagIdentityPicker } from "./TagIdentityPicker";
import { TagMark } from "./TagMark";

/** One tag in the directory: its mark, its name and defaults, its usage, and its verbs. */
export function TagRow({
  tag,
  uses,
  readonly,
  reorderable,
  dragging,
  seam,
  takesTag,
  onDragStart,
  onDragEnd,
  onDragOver,
  onMove,
  canMoveUp,
  canMoveDown,
}: {
  tag: TagSnapshot;
  uses: number | undefined;
  readonly: boolean;
  reorderable: boolean;
  dragging: boolean;
  seam: SeamSide | undefined;
  takesTag: boolean;
  onDragStart: () => void;
  onDragEnd: () => void;
  onDragOver: (side: SeamSide) => void;
  onMove: (delta: -1 | 1) => void;
  canMoveUp: boolean;
  canMoveDown: boolean;
}) {
  const { repositoryId = LOCAL_REPOSITORY_ID, graphId = "" } = useParams();
  const session = useSession();
  const notify = useNotify();
  const { message } = useI18n();
  const [identityAt, setIdentityAt] = useState<HTMLElement | null>(null);
  const [picker, setPicker] = useState<{ key?: string; anchor: HTMLElement | null } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const markRef = useRef<HTMLElement | null>(null);
  const actionsRef = useRef<HTMLButtonElement>(null);

  const starred = isFavourite(tag);
  const summary = tag.defaults.map((field) => propertyDisplayName(field.key, message)).join(" · ");

  return (
    <li
      className="tag-row"
      data-testid="tag-row"
      data-dragging={dragging || undefined}
      data-seam={seam}
      data-hue={tagColor(tag) ?? undefined}
      draggable={!readonly && reorderable}
      onDragStart={(event) => {
        beginMove(event, tag.name);
        onDragStart();
      }}
      onDragEnd={onDragEnd}
      onDragOver={(event) => {
        if (!takesTag) return;
        acceptMove(event);
        event.stopPropagation();
        onDragOver(pointerSide(event));
      }}
    >
      <span
        className="tag-row-mark"
        ref={(node) => {
          markRef.current = node;
        }}
      >
        <TagMark tag={tag} disabled={readonly} onOpen={(anchor) => setIdentityAt(anchor)} />
      </span>
      <div className="tag-row-content">
        <Link
          className="tag-row-name"
          to={graphPath(repositoryId, graphId, `t/${tag.id}`)}
          draggable={false}
          title={tag.name}
          data-testid="tag-row-link"
        >
          <span>{tag.name}</span>
          {starred && <StarIcon aria-hidden />}
        </Link>
        {summary && (
          <span className="tag-row-defaults" title={summary}>
            {summary}
          </span>
        )}
      </div>
      <span
        className="tag-row-uses"
        data-empty={uses ? undefined : "true"}
        title={message("tags.usesLabel", { count: uses ?? 0 })}
      >
        <span aria-hidden>{uses ?? 0}</span>
        <span className="sr-only">{message("tags.usesLabel", { count: uses ?? 0 })}</span>
      </span>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            ref={actionsRef}
            size="icon"
            className="tag-row-actions"
            disabled={readonly}
            aria-label={message("tags.actionsNamed", { name: tag.name })}
            data-testid="tag-row-menu"
          >
            <MoreHorizontalIcon aria-hidden />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem
            data-testid="tag-row-favourite"
            onSelect={() => {
              void session
                .execute(favouriteCommand({ kind: "tag", tag_id: tag.id }, !starred))
                .catch((cause: unknown) =>
                  notify.failure(message("failure.customizeTag", { name: tag.name }), cause),
                );
            }}
          >
            {starred ? <StarOffIcon aria-hidden /> : <StarIcon aria-hidden />}
            {message(starred ? "favourites.remove" : "favourites.add")}
          </DropdownMenuItem>
          <DropdownMenuItem
            data-testid="tag-row-customize"
            onSelect={() => requestAnimationFrame(() => setIdentityAt(markRef.current))}
          >
            <Settings2Icon aria-hidden />
            {message("tags.customize")}
          </DropdownMenuItem>
          <DropdownMenuItem
            onSelect={() => requestAnimationFrame(() => setPicker({ anchor: markRef.current }))}
          >
            <PlusIcon aria-hidden />
            {message("tags.addDefault")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            disabled={!canMoveUp}
            data-testid="tag-row-up"
            onSelect={() => onMove(-1)}
          >
            <ChevronUpIcon aria-hidden />
            {message("common.moveUp")}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={!canMoveDown}
            data-testid="tag-row-down"
            onSelect={() => onMove(1)}
          >
            <ChevronDownIcon aria-hidden />
            {message("common.moveDown")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            variant="destructive"
            data-testid="tag-delete"
            onSelect={() => setConfirmDelete(true)}
          >
            <Trash2Icon aria-hidden />
            {message("tags.deleteAction")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {identityAt && (
        <TagIdentityPicker
          tag={tag}
          anchor={elementAnchor(identityAt)}
          onClose={() => setIdentityAt(null)}
        />
      )}
      {picker && (
        <PropertyPicker
          target={{ owner: { kind: "tag_default", tag_id: tag.id }, bag: tag.defaults }}
          anchor={elementAnchor(picker.anchor)}
          initialKey={picker.key}
          onClose={() => setPicker(null)}
        />
      )}
      {confirmDelete && (
        <ConfirmDialog
          title={message("tags.deleteTitle")}
          cancelLabel={message("common.cancel")}
          confirmLabel={message("tags.deleteAction")}
          testId="confirm-delete-tag"
          returnFocus={() => actionsRef.current}
          onClose={() => setConfirmDelete(false)}
          onConfirm={async () => {
            await session.execute({ type: "delete_tag", tag_id: tag.id });
          }}
          onConfirmError={(cause) =>
            notify.failure(message("failure.deleteTag", { name: tag.name }), cause)
          }
        >
          {message("tags.deleteConfirm", { name: tag.name })}
        </ConfirmDialog>
      )}
    </li>
  );
}
