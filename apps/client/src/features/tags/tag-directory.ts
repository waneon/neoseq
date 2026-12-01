// What the tags directory shows and the commands its gestures send.
//
// Pure functions over the graph's tags: which rows a search and a group filter
// leave, and how filing, ordering, regrouping, and creating a tag become graph
// commands. The view only decides when to call them.

import type { Command } from "../../core-port/commands";
import type { TagSnapshot } from "../../core-port/snapshot";
import { canonicalEntityName } from "../../entities/names";
import { liftBefore, type Placement } from "../../entities/ordering";
import {
  TAG_GROUP_KEY,
  TAG_ORDER_KEY,
  groupOrderWrites,
  nextTagOrder,
  orderWrites,
  tagGroup,
  type TagGroupView,
} from "../../entities/tag-identity";

/** What a drag in the directory carries: one tag, or a whole named group. */
export type TagCarried = { kind: "tag"; id: string } | { kind: "group"; name: string };

/**
 * Where it would land. A tag lands in a group in front of a tag, or last there;
 * a group lands in front of another named group, or after all of them.
 */
export type TagSeam =
  | { kind: "tag"; group: string | null; before: string | null }
  | { kind: "group"; before: string | null };

/**
 * The group filter still in force. A group has no independent lifetime, so a
 * filter naming a group whose last tag left reads as no filter at all.
 */
export function activeTagGroup(
  groups: readonly TagGroupView[],
  selected: string | null | undefined,
): string | null | undefined {
  return groups.some((group) => group.name === selected) ? selected : undefined;
}

/**
 * The sections a search and a group filter leave. A tag matches by its own name
 * or by its group's; a section left with nothing is not shown.
 */
export function visibleTagGroups(
  groups: readonly TagGroupView[],
  term: string,
  activeGroup: string | null | undefined,
): TagGroupView[] {
  return groups
    .filter((group) => activeGroup === undefined || group.name === activeGroup)
    .map((group) => ({
      ...group,
      tags: group.tags.filter(
        (tag) =>
          !term ||
          canonicalEntityName(tag.name).includes(term) ||
          canonicalEntityName(group.name ?? "").includes(term),
      ),
    }))
    .filter((group) => group.tags.length > 0);
}

/** The groups that have a name, and so a place of their own among the others. */
export function namedGroups(groups: readonly TagGroupView[]): TagGroupView[] {
  return groups.filter((group) => group.name !== null);
}

/** Files one tag under `group`, or takes it out of every group. */
export function fileTagCommand(tagId: string, group: string | null): Command {
  const owner = { kind: "tag", tag_id: tagId } as const;
  return group === null
    ? { type: "remove_property", owner, key: TAG_GROUP_KEY }
    : { type: "set_property", owner, key: TAG_GROUP_KEY, value: { type: "string", value: group } };
}

export function tagOrderCommands(writes: readonly Placement[]): Command[] {
  return writes.map((write) => ({
    type: "set_property",
    owner: { kind: "tag", tag_id: write.id },
    key: TAG_ORDER_KEY,
    value: { type: "number", value: write.order },
  }));
}

/**
 * The commands that put `tag` in `group` in front of `before`, or last there.
 * Filing and ordering are one gesture even when both change. Empty when the tag
 * would land where it already is.
 */
export function placeTagCommands(
  groups: readonly TagGroupView[],
  tag: TagSnapshot,
  group: string | null,
  before: string | null,
): Command[] {
  const members = groups.find((item) => item.name === group)?.tags ?? [];
  const ordered = liftBefore(members, tag, before, (item) => item.id);
  if (ordered === null) return [];
  const commands: Command[] = [];
  if (tagGroup(tag) !== group) commands.push(fileTagCommand(tag.id, group));
  commands.push(...tagOrderCommands(orderWrites(ordered, tag.id)));
  return commands;
}

/**
 * The commands that put the named group in front of the group named `before`,
 * or after every named group. Empty when it would land where it already is.
 */
export function placeGroupCommands(
  groups: readonly TagGroupView[],
  name: string,
  before: string | null,
): Command[] {
  const named = namedGroups(groups);
  const moved = named.find((group) => group.name === name);
  if (!moved) return [];
  const ordered = liftBefore(named, moved, before, (group) => group.name ?? "");
  if (ordered === null) return [];
  return tagOrderCommands(groupOrderWrites(ordered, ordered.indexOf(moved)));
}

/** Refiles every member of the group `from` under `to`: renaming or dissolving it. */
export function refileGroupCommands(
  tags: readonly TagSnapshot[],
  from: string | null,
  to: string | null,
): Command[] {
  return tags.filter((tag) => tagGroup(tag) === from).map((tag) => fileTagCommand(tag.id, to));
}

/**
 * Creating a tag: a new one, or a page that already carries the name becoming
 * one. It is filed where asked and placed after everything already in that group.
 */
export function newTagCommands({
  tagId,
  name,
  convertsPage,
  group,
  existing,
}: {
  tagId: string;
  name: string;
  convertsPage: boolean;
  group: string | null;
  existing: readonly TagSnapshot[];
}): Command[] {
  const owner = { kind: "tag", tag_id: tagId } as const;
  const siblings = existing.filter((tag) => tagGroup(tag) === group);
  const commands: Command[] = [
    convertsPage
      ? { type: "set_entity_kind", id: tagId, kind: "tag" }
      : { type: "ensure_tag", tag_id: tagId, name },
  ];
  if (group !== null) commands.push(fileTagCommand(tagId, group));
  commands.push({
    type: "set_property",
    owner,
    key: TAG_ORDER_KEY,
    value: { type: "number", value: nextTagOrder(siblings) },
  });
  return commands;
}
