// The tags directory: every tag, grouped and in the reader's order, with one
// graph-wide usage count each, and the one place a tag is created.
//
// The view composes. What a search and a group filter leave and what each gesture
// writes live in `tag-directory`; the drag in hand is `ui/drag-reorder`; usage
// comes from `use-tag-usage`; each group and row presents itself.

import { useMemo, useRef, useState } from "react";
import { PlusIcon } from "lucide-react";
import { canonicalEntityName } from "../../entities/names";
import { groupedTags } from "../../entities/tag-identity";
import { SearchField } from "../../ui/SearchField";
import { useReorderDrag } from "../../ui/drag-reorder";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import { DocumentChrome } from "../shell/document-chrome";
import { useSessionSelector } from "../shell/session-context";
import { NewTagDialog } from "./NewTagDialog";
import {
  activeTagGroup,
  namedGroups,
  placeGroupCommands,
  placeTagCommands,
  visibleTagGroups,
  type TagCarried,
  type TagSeam,
} from "./tag-directory";
import { TagGroupSection } from "./TagGroupSection";
import { useTagCommands } from "./use-tag-commands";
import { useTagUsage } from "./use-tag-usage";

export function TagsView() {
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.snapshot === right.snapshot && left.readonlyReason === right.readonlyReason,
  );
  const run = useTagCommands();
  const { message, compare, formatNumber } = useI18n();
  const readonly = state.readonlyReason !== null;
  const [creatingIn, setCreatingIn] = useState<{ group: string | null; name?: string } | null>(
    null,
  );
  const [search, setSearch] = useState("");
  const [selectedGroup, setSelectedGroup] = useState<string | null | undefined>(undefined);
  const createRef = useRef<HTMLButtonElement>(null);
  const drag = useReorderDrag<TagCarried, TagSeam>();

  const tags = state.snapshot.tags;
  const groups = useMemo(() => groupedTags(tags, compare), [tags, compare]);
  const groupNames = namedGroups(groups).map((group) => group.name as string);
  const uses = useTagUsage();
  const activeGroup = activeTagGroup(groups, selectedGroup);
  const term = canonicalEntityName(search);
  const filtering = term.length > 0 || activeGroup !== undefined;
  const visibleGroups = visibleTagGroups(groups, term, activeGroup);
  const visibleCount = visibleGroups.reduce((count, group) => count + group.tags.length, 0);
  const clearFilters = () => {
    setSearch("");
    setSelectedGroup(undefined);
  };

  // A drag carries ids, never the tag: the tag it files is the one the graph
  // holds when it lands, not the one it was when the pointer picked it up.
  const placeTag = (tagId: string, group: string | null, before: string | null) => {
    const tag = tags.find((item) => item.id === tagId);
    if (!tag) return;
    run(
      placeTagCommands(groups, tag, group, before),
      message("failure.fileTag", { name: tag.name }),
    );
  };

  const placeGroup = (name: string, before: string | null) =>
    run(placeGroupCommands(groups, name, before), message("failure.fileTag", { name }));

  /** A seam is only aimed at by what it can take: a tag's by a tag, a group's by a group. */
  const aim = (seam: TagSeam) => {
    if (drag.carried?.kind === seam.kind) drag.aim(seam);
  };

  const drop = () =>
    drag.drop((carried, seam) => {
      if (carried.kind === "tag" && seam.kind === "tag") {
        placeTag(carried.id, seam.group, seam.before);
      } else if (carried.kind === "group" && seam.kind === "group") {
        placeGroup(carried.name, seam.before);
      }
    });

  const sections =
    drag.carried?.kind === "tag" && !visibleGroups.some((group) => group.name === null)
      ? [...visibleGroups, { name: null, tags: [] }]
      : visibleGroups;

  return (
    <div className="page-scroll">
      <article
        className="page-body directory tags-directory enter-fade-view"
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) drag.lose();
        }}
      >
        <DocumentChrome>
          <Button
            ref={createRef}
            variant="ghost"
            className="chrome-action"
            disabled={readonly}
            data-testid="new-tag"
            onClick={() => setCreatingIn({ group: activeGroup ?? null })}
          >
            <PlusIcon aria-hidden />
            <span>{message("tags.new")}</span>
          </Button>
        </DocumentChrome>
        <header className="document-header" data-scroll-title={message("tags.title")}>
          <div className="title-row">
            <h1>{message("tags.title")}</h1>
            <span className="directory-total">{formatNumber(tags.length)}</span>
          </div>
        </header>

        {tags.length > 0 && (
          <div className="tags-browser-tools">
            <SearchField
              value={search}
              onChange={(next) => {
                setSearch(next);
                drag.end();
              }}
              label={message("tags.findTag")}
              placeholder={message("tags.findTag")}
              testId="tag-search"
            />
            {groupNames.length > 0 && (
              <div className="tags-filters" role="group" aria-label={message("tags.filterGroup")}>
                <button
                  type="button"
                  aria-pressed={activeGroup === undefined}
                  onClick={() => {
                    setSelectedGroup(undefined);
                    drag.end();
                  }}
                >
                  {message("tags.all")}
                  <span>{tags.length}</span>
                </button>
                {groups.map((group) => (
                  <button
                    type="button"
                    key={group.name ?? " ungrouped"}
                    aria-pressed={activeGroup === group.name}
                    title={group.name ?? message("tags.ungrouped")}
                    onClick={() => {
                      setSelectedGroup(group.name);
                      drag.end();
                    }}
                  >
                    <span className="tags-filter-label">
                      {group.name ?? message("tags.ungrouped")}
                    </span>
                    <span>{group.tags.length}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}

        {tags.length === 0 ? (
          <div className="tags-empty-state" data-testid="tags-empty">
            <p>{message("tags.emptyHint")}</p>
            <Button
              variant="secondary"
              disabled={readonly}
              onClick={() => setCreatingIn({ group: null })}
            >
              <PlusIcon aria-hidden />
              {message("tags.createFirst")}
            </Button>
          </div>
        ) : visibleCount === 0 ? (
          <div className="tags-empty-state" data-testid="tags-no-results">
            <p>{message("tags.noResults")}</p>
            <div className="tags-empty-actions">
              <Button variant="secondary" onClick={clearFilters}>
                {message("tags.clearFilters")}
              </Button>
              {term && (
                <Button
                  disabled={readonly}
                  onClick={() => setCreatingIn({ group: activeGroup ?? null, name: search.trim() })}
                >
                  <PlusIcon aria-hidden />
                  {message("tags.new")}
                </Button>
              )}
            </div>
          </div>
        ) : (
          <>
            <div className="tags-list-caption">
              <span role="status">{message("tags.listCount", { count: visibleCount })}</span>
              <span>{message("tags.usage")}</span>
            </div>
            <div className="tag-groups" data-testid="tag-list">
              {sections.map((group) => (
                <TagGroupSection
                  key={group.name ?? " ungrouped"}
                  name={group.name}
                  headed={group.name !== null || sections.length > 1}
                  groupNames={groupNames}
                  tags={group.tags}
                  uses={uses}
                  readonly={readonly}
                  reorderable={!filtering}
                  drag={drag}
                  onCreateHere={() => setCreatingIn({ group: group.name })}
                  onAim={aim}
                  onDrop={drop}
                  onPlaceTag={placeTag}
                  onPlaceGroup={placeGroup}
                />
              ))}
            </div>
          </>
        )}
      </article>
      {creatingIn && (
        <NewTagDialog
          group={creatingIn.group}
          initialName={creatingIn.name ?? ""}
          returnFocus={() => createRef.current}
          onCancel={() => setCreatingIn(null)}
          onCreated={() => {
            clearFilters();
            setCreatingIn(null);
          }}
        />
      )}
    </div>
  );
}
