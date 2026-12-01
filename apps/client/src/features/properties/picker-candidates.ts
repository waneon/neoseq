// What the property catalog offers for a search: the owner's own properties,
// the registry's writable ones, and a new user property for a bare name.

import type { PropertyOwnerRef } from "../../core-port/commands";
import type { PropertyField } from "../../core-port/snapshot";
import {
  canUserWrite,
  isGenericProperty,
  REGISTRY,
  validateKey,
  validateWriteTarget,
  type WritableTarget,
} from "../../entities/properties";
import {
  TASK_DEADLINE_KEY,
  TASK_PRIORITY_KEY,
  TASK_REPEAT_KEY,
  TASK_SCHEDULED_KEY,
  TASK_STATUS_KEY,
} from "../../entities/tasks";
import type { MessageFunction } from "../../i18n";
import { storageKeyForQuery } from "./property-display";

export interface Candidate {
  key: string;
  /** The owner already has this property. */
  existing: boolean;
  /** Choosing it creates a new user property. */
  create: boolean;
}

export type CandidateGroupId = "existing" | "available" | "create";

/** The order the registry's own properties are offered in before any name. */
const PROPERTY_ORDER = [
  TASK_STATUS_KEY,
  TASK_PRIORITY_KEY,
  TASK_SCHEDULED_KEY,
  TASK_DEADLINE_KEY,
  TASK_REPEAT_KEY,
  "builtin.query",
];

/** The placement a picker on `owner` writes into. */
export function writeTargetOf(owner: PropertyOwnerRef): WritableTarget {
  return owner.kind === "tag" ? "tag_metadata" : owner.kind;
}

/** The owner's fields the generic picker shows and edits. */
export function genericFields(bag: PropertyField[]): PropertyField[] {
  return bag.filter((entry) => isGenericProperty(entry.key));
}

/**
 * The candidates for `query`: what the owner has first, then the registry's
 * writable properties in their offered order, then by name; and a new user
 * property when the query is a valid name nothing else answers to.
 */
export function propertyCandidates({
  bag,
  query,
  writeTarget,
  displayName,
  compare,
}: {
  bag: PropertyField[];
  query: string;
  writeTarget: WritableTarget;
  displayName: (key: string) => string;
  compare: (left: string, right: string) => number;
}): Candidate[] {
  const visible = genericFields(bag);
  const normalized = query.trim().toLocaleLowerCase();
  const present = new Set(visible.map((entry) => entry.key));
  const known = Object.keys(REGISTRY).filter(
    (key) =>
      (isGenericProperty(key) ||
        (key === "builtin.query" && !bag.some((field) => field.key === key))) &&
      canUserWrite(key, writeTarget),
  );
  // A query reaches a key through its storage name OR the name it goes by on
  // screen, so "예정" finds builtin.task-scheduled and "effort" finds
  // user.effort alike.
  const keys = [...new Set([...visible.map((entry) => entry.key), ...known])]
    .filter(
      (item) =>
        !normalized ||
        item.toLocaleLowerCase().includes(normalized) ||
        displayName(item).toLocaleLowerCase().includes(normalized),
    )
    .sort((left, right) => {
      const existing = Number(present.has(right)) - Number(present.has(left));
      return (
        existing ||
        (!present.has(left) && !present.has(right)
          ? PROPERTY_ORDER.indexOf(left) - PROPERTY_ORDER.indexOf(right)
          : 0) ||
        compare(displayName(left), displayName(right))
      );
    });
  const result = keys.map((item) => ({ key: item, existing: present.has(item), create: false }));
  // A bare name is a user property waiting to exist: typing `effort` offers
  // to create `user.effort`. The prefix is storage routing, not something the
  // user should have to type or read.
  const storageKey = storageKeyForQuery(query);
  const exact = keys.some((item) => item === storageKey);
  if (
    normalized &&
    !exact &&
    !validateKey(storageKey) &&
    !validateWriteTarget(storageKey, writeTarget)
  ) {
    result.push({ key: storageKey, existing: false, create: true });
  }
  return result;
}

/** The catalog's sections, in order, leaving out any with nothing in it. */
export function candidateGroups(
  candidates: Candidate[],
): { id: CandidateGroupId; items: Candidate[] }[] {
  return [
    { id: "existing" as const, items: candidates.filter((candidate) => candidate.existing) },
    {
      id: "available" as const,
      items: candidates.filter((candidate) => !candidate.existing && !candidate.create),
    },
    { id: "create" as const, items: candidates.filter((candidate) => candidate.create) },
  ].filter((group) => group.items.length > 0);
}

/** The candidates a reader cannot choose: everything while a write is in flight, and anything that writes while read-only. */
export function unavailableCandidates(
  candidates: Candidate[],
  { committing, readonly }: { committing: boolean; readonly: boolean },
): string[] {
  if (committing) return candidates.map((candidate) => candidate.key);
  if (!readonly) return [];
  return candidates
    .filter((candidate) => candidate.create || candidate.key === "builtin.query")
    .map((candidate) => candidate.key);
}

/** The line that says what a registry property is for, before the owner has it. */
export function candidateDescription(key: string, message: MessageFunction): string | undefined {
  switch (key) {
    case TASK_STATUS_KEY:
      return message("properties.description.status");
    case TASK_PRIORITY_KEY:
      return message("properties.description.priority");
    case TASK_SCHEDULED_KEY:
      return message("properties.description.scheduled");
    case TASK_DEADLINE_KEY:
      return message("properties.description.deadline");
    case TASK_REPEAT_KEY:
      return message("properties.description.repeat");
    case "builtin.query":
      return message("properties.description.query");
    default:
      return undefined;
  }
}
