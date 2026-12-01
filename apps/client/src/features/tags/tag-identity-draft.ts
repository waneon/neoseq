// The identity panel's edits, as an overlay on the tag the graph holds.
//
// The panel shows the tag's current mark, colour, and group, and the reader's
// changes over them. Only a field the reader touched is a draft; every other
// field keeps reading the graph, so an undo or another replica's change while
// the panel is open shows up in it, and Done writes exactly the fields whose
// shown value differs from what the graph holds.

import type { Command } from "../../core-port/commands";
import type { TagSnapshot } from "../../core-port/snapshot";
import { canonicalEntityName } from "../../entities/names";
import {
  normalizeTagIcon,
  TAG_COLOR_KEY,
  TAG_GROUP_KEY,
  TAG_ICON_KEY,
  tagColor,
  tagGroup,
  tagIcon,
  type TagColor,
} from "../../entities/tag-identity";

/** The fields the reader has touched. `mark` and `group` are the text as typed. */
export interface IdentityDraft {
  mark?: string;
  color?: TagColor | null;
  group?: string | null;
}

/** What the panel shows: the graph's identity with the draft laid over it. */
export interface ShownIdentity {
  /** The mark field's text. */
  mark: string;
  /** The mark it stands for, or `""` for the default `#`. */
  icon: string;
  color: TagColor | null;
  group: string | null;
}

export function shownIdentity(tag: TagSnapshot, draft: IdentityDraft): ShownIdentity {
  const mark = draft.mark ?? tagIcon(tag) ?? "";
  return {
    mark,
    icon: normalizeTagIcon(mark),
    color: draft.color !== undefined ? draft.color : tagColor(tag),
    group: draft.group !== undefined ? draft.group : tagGroup(tag),
  };
}

/** The writes that make the graph hold what the panel shows for the touched fields. */
export function identityCommands(tag: TagSnapshot, draft: IdentityDraft): Command[] {
  const owner = { kind: "tag", tag_id: tag.id } as const;
  const changes: [string, string | null, string | null][] = [];
  if (draft.mark !== undefined) {
    changes.push([TAG_ICON_KEY, normalizeTagIcon(draft.mark) || null, tagIcon(tag)]);
  }
  if (draft.color !== undefined) changes.push([TAG_COLOR_KEY, draft.color, tagColor(tag)]);
  if (draft.group !== undefined) {
    changes.push([TAG_GROUP_KEY, draft.group?.trim() || null, tagGroup(tag)]);
  }
  return changes.flatMap<Command>(([key, value, current]) =>
    value === current
      ? []
      : value === null
        ? [{ type: "remove_property", owner, key }]
        : [{ type: "set_property", owner, key, value: { type: "string", value } }],
  );
}

/** One row of the group field's list. */
export interface GroupOption {
  value: string | null;
  label: string;
  create?: boolean;
}

/**
 * The groups the field offers for what is typed: the matching groups in use,
 * "ungrouped" while nothing is typed, and creating the typed name when no group
 * already answers to it.
 */
export function groupOptions(
  names: readonly string[],
  typed: string | null,
  labels: { ungrouped: string; create: (name: string) => string },
): GroupOption[] {
  const term = canonicalEntityName(typed ?? "");
  const rows: GroupOption[] = names
    .filter((name) => !term || canonicalEntityName(name).includes(term))
    .map((name) => ({ value: name, label: name }));
  if (!term) rows.unshift({ value: null, label: labels.ungrouped });
  if (term && !names.some((name) => canonicalEntityName(name) === term)) {
    rows.push({
      value: typed?.trim() || null,
      label: labels.create(typed?.trim() ?? ""),
      create: true,
    });
  }
  return rows;
}

/** Typing an existing group's name, in any case, chooses that group. */
export function typedGroup(names: readonly string[], typed: string): string | null {
  const existing = names.find((name) => canonicalEntityName(name) === canonicalEntityName(typed));
  return existing ?? (typed || null);
}
