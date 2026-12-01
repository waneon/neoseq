import { useEffect, useRef, useState } from "react";
import {
  ChevronDownIcon,
  ChevronUpIcon,
  FolderIcon,
  MoreHorizontalIcon,
  PencilLineIcon,
  PlusIcon,
  Trash2Icon,
} from "lucide-react";
import type { TagSnapshot } from "../../core-port/snapshot";
import { nudgeBefore, seamBefore } from "../../entities/ordering";
import { acceptMove, beginMove, pointerSide, type ReorderDrag } from "@/ui/drag-reorder";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import { useProgressiveItems } from "../../lib/progressive";
import { useSessionSelector } from "../shell/session-context";
import { refileGroupCommands, type TagCarried, type TagSeam } from "./tag-directory";
import { TagRow } from "./TagRow";
import { useTagCommands } from "./use-tag-commands";

/**
 * One group of the directory: its heading and verbs, and its rows. Drags over it
 * are aimed here; what a drop does is the directory's.
 */
export function TagGroupSection({
  name,
  headed,
  groupNames,
  tags,
  uses,
  readonly,
  drag,
  reorderable,
  onCreateHere,
  onAim,
  onDrop,
  onPlaceTag,
  onPlaceGroup,
}: {
  name: string | null;
  headed: boolean;
  /** Every named group, in order: the list a group is moved within. */
  groupNames: string[];
  tags: TagSnapshot[];
  uses: Map<string, number>;
  readonly: boolean;
  drag: ReorderDrag<TagCarried, TagSeam>;
  reorderable: boolean;
  onCreateHere: () => void;
  onAim: (seam: TagSeam) => void;
  onDrop: () => void;
  onPlaceTag: (tagId: string, group: string | null, before: string | null) => void;
  onPlaceGroup: (name: string, before: string | null) => void;
}) {
  const allTags = useSessionSelector((state) => state.snapshot.tags);
  const run = useTagCommands();
  const { message } = useI18n();
  const [renaming, setRenaming] = useState(false);
  const tagWindow = useProgressiveItems(tags, (tag) => tag.id, 100);
  const tagIds = tags.map((tag) => tag.id);
  const index = name === null ? -1 : groupNames.indexOf(name);
  const last = index === groupNames.length - 1;

  const refile = (group: string | null) =>
    run(
      refileGroupCommands(allTags, name, group),
      message("failure.fileTag", { name: name ?? tags[0]?.name ?? "" }),
    );

  const renameGroup = (next: string) => {
    setRenaming(false);
    const trimmed = next.trim();
    if (!trimmed || trimmed === name) return;
    refile(trimmed);
  };

  const carried = drag.carried;
  const movingGroup = carried?.kind === "group" ? carried : null;
  const takesTag = carried?.kind === "tag";
  const groupSeam = drag.seam?.kind === "group" ? drag.seam : null;
  const tagSeam = drag.seam?.kind === "tag" && drag.seam.group === name ? drag.seam : null;
  const seamOfGroup =
    movingGroup && groupSeam && index >= 0
      ? groupSeam.before === name
        ? "before"
        : groupSeam.before === null && last
          ? "after"
          : undefined
      : undefined;
  const nudgeGroup = (delta: -1 | 1) => {
    if (name === null) return;
    const before = nudgeBefore(groupNames, name, delta);
    if (before !== undefined) onPlaceGroup(name, before);
  };

  return (
    <section
      className="tag-group"
      data-seam={seamOfGroup}
      data-dragging={(movingGroup && movingGroup.name === name) || undefined}
      onDragOver={(event) => {
        if (!movingGroup || name === null || index < 0 || movingGroup.name === name) return;
        acceptMove(event);
        onAim({ kind: "group", before: seamBefore(groupNames, name, pointerSide(event)) });
      }}
      onDrop={(event) => {
        if (!carried) return;
        event.preventDefault();
        onDrop();
      }}
    >
      {headed && (
        <div
          className="tag-group-head"
          draggable={!readonly && reorderable && name !== null && !renaming}
          onDragStart={(event) => {
            if (name === null) return;
            beginMove(event, name);
            drag.start({ kind: "group", name });
          }}
          onDragEnd={drag.end}
          onDragOver={(event) => {
            if (!takesTag) return;
            acceptMove(event);
            event.stopPropagation();
            // Dropped on the heading is dropped at the top of what it names.
            onAim({ kind: "tag", group: name, before: tags[0]?.id ?? null });
          }}
        >
          {renaming ? (
            <GroupNameField
              initial={name ?? ""}
              onCommit={renameGroup}
              onCancel={() => setRenaming(false)}
            />
          ) : (
            <h2 data-testid="tag-group-name">
              <FolderIcon aria-hidden />
              {name ?? message("tags.ungrouped")}
            </h2>
          )}
          <span className="tag-group-count">{tags.length}</span>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                size="icon"
                className="tag-group-actions"
                disabled={readonly}
                aria-label={message("tags.groupActions", {
                  name: name ?? message("tags.ungrouped"),
                })}
                data-testid="tag-group-menu"
              >
                <MoreHorizontalIcon aria-hidden />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem onSelect={onCreateHere}>
                <PlusIcon aria-hidden />
                {message("tags.newHere")}
              </DropdownMenuItem>
              {name !== null && (
                <>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem
                    disabled={!reorderable || index <= 0}
                    data-testid="tag-group-up"
                    onSelect={() => nudgeGroup(-1)}
                  >
                    <ChevronUpIcon aria-hidden />
                    {message("common.moveUp")}
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    disabled={!reorderable || last}
                    data-testid="tag-group-down"
                    onSelect={() => nudgeGroup(1)}
                  >
                    <ChevronDownIcon aria-hidden />
                    {message("common.moveDown")}
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem
                    data-testid="tag-group-rename"
                    onSelect={() => requestAnimationFrame(() => setRenaming(true))}
                  >
                    <PencilLineIcon aria-hidden />
                    {message("tags.renameGroup")}
                  </DropdownMenuItem>
                  <DropdownMenuItem data-testid="tag-group-ungroup" onSelect={() => refile(null)}>
                    <Trash2Icon aria-hidden />
                    {message("tags.ungroupAll")}
                  </DropdownMenuItem>
                </>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      )}
      <ul
        className="tag-rows"
        onDragOver={(event) => {
          // Only the gap below the rows reaches this: a row stops the event where
          // it can answer more precisely than "somewhere in this group".
          if (!takesTag || event.target !== event.currentTarget) return;
          acceptMove(event);
          onAim({ kind: "tag", group: name, before: null });
        }}
      >
        {tagWindow.items.map((tag, position) => (
          <TagRow
            key={tag.id}
            tag={tag}
            uses={uses.get(tag.id)}
            readonly={readonly}
            reorderable={reorderable}
            dragging={carried?.kind === "tag" && carried.id === tag.id}
            seam={
              tagSeam?.before === tag.id
                ? "before"
                : tagSeam && tagSeam.before === null && position === tags.length - 1
                  ? "after"
                  : undefined
            }
            takesTag={takesTag}
            onDragStart={() => drag.start({ kind: "tag", id: tag.id })}
            onDragEnd={drag.end}
            onDragOver={(side) =>
              onAim({ kind: "tag", group: name, before: seamBefore(tagIds, tag.id, side) })
            }
            canMoveUp={reorderable && position > 0}
            canMoveDown={reorderable && position < tags.length - 1}
            onMove={(delta) => {
              const before = nudgeBefore(tagIds, tag.id, delta);
              if (before !== undefined) onPlaceTag(tag.id, name, before);
            }}
          />
        ))}
        {tagWindow.remaining > 0 && (
          <li>
            <button type="button" className="tag-more" onClick={tagWindow.showMore}>
              {message("tags.showMore", {
                count: Math.min(tagWindow.remaining, 100),
              })}
            </button>
          </li>
        )}
        {tags.length === 0 && (
          <li
            className="tag-group-drop"
            data-seam={tagSeam ? "into" : undefined}
            onDragOver={(event) => {
              if (!takesTag) return;
              acceptMove(event);
              event.stopPropagation();
              onAim({ kind: "tag", group: name, before: null });
            }}
          >
            {message("tags.dropHere")}
          </li>
        )}
      </ul>
    </section>
  );
}

function GroupNameField({
  initial,
  onCommit,
  onCancel,
}: {
  initial: string;
  onCommit: (name: string) => void;
  onCancel: () => void;
}) {
  const { message } = useI18n();
  const [draft, setDraft] = useState(initial);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.select();
  }, []);

  return (
    <input
      ref={inputRef}
      className="tag-group-rename-input"
      value={draft}
      aria-label={message("tags.renameGroup")}
      data-testid="tag-group-rename-field"
      maxLength={64}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={() => onCommit(draft)}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Enter") {
          event.preventDefault();
          onCommit(draft);
        } else if (event.key === "Escape") {
          event.preventDefault();
          onCancel();
        }
      }}
    />
  );
}
