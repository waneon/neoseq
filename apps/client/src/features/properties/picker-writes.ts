// What the property picker writes, and whether it may.
//
// One field and one cardinality per key, read from the owner's whole bag, so
// the editor, the value it commits, a page it creates, and an empty field it
// ensures all agree on whether a property holds one value or a set.

import type { Command, PropertyChange, PropertyOwnerRef } from "../../core-port/commands";
import type { PropertyField, PropertyValue, PropertyValueType } from "../../core-port/snapshot";
import {
  cardinalityOf,
  REGISTRY,
  validateKey,
  validateValue,
  validateWriteTarget,
  type ValidationIssue,
  type WritableTarget,
} from "../../entities/properties";
import {
  TASK_DATE_KEYS,
  TASK_REPEAT_KEY,
  TASK_STATUS_KEY,
  timeKeyFor,
  type TaskDateKey,
} from "../../entities/tasks";

export type Cardinality = "single" | "set";

/** The owner's field for `key`, if it has one. */
export function fieldOf(bag: PropertyField[], key: string | null): PropertyField | undefined {
  return key === null ? undefined : bag.find((field) => field.key === key);
}

/** Whether `key` holds one value or a set: the field's own say, else the registry's. */
export function cardinalityIn(bag: PropertyField[], key: string): Cardinality {
  return fieldOf(bag, key)?.cardinality ?? cardinalityOf(key);
}

/** A field holding a document version this build cannot read is left alone. */
export function holdsUnsupported(bag: PropertyField[], key: string | null): boolean {
  return fieldOf(bag, key)?.values.some((value) => value.type === "unsupported_document") ?? false;
}

/** Adds `value` to a set, or makes it the single value. */
export function valueCommand(
  owner: PropertyOwnerRef,
  key: string,
  value: PropertyValue,
  cardinality: Cardinality,
): Command {
  return cardinality === "set"
    ? { type: "add_repeated_property", owner, key, value }
    : { type: "set_property", owner, key, value };
}

export function ensureFieldCommand(
  owner: PropertyOwnerRef,
  key: string,
  valueType: PropertyValueType,
  cardinality: Cardinality,
): Command {
  return { type: "ensure_property", owner, key, value_type: valueType, cardinality };
}

/** Why `value` cannot be written to `key` here, or `null` when it can. */
export function valueIssue(
  key: string,
  value: PropertyValue,
  cardinality: Cardinality,
  writeTarget: WritableTarget,
): ValidationIssue | null {
  return (
    validateKey(key) ??
    validateWriteTarget(key, writeTarget) ??
    validateValue(key, value, cardinality)
  );
}

/**
 * Why a new property cannot take `key`: an invalid name, a placement it cannot
 * be written to, or a name the registry or the owner already uses.
 */
export function newKeyIssue(
  key: string,
  bag: PropertyField[],
  writeTarget: WritableTarget,
): ValidationIssue | "taken" | null {
  const issue = validateKey(key) ?? validateWriteTarget(key, writeTarget);
  if (issue) return issue;
  if (Object.hasOwn(REGISTRY, key) || bag.some((field) => field.key === key)) return "taken";
  return null;
}

/**
 * Whether a first date makes `bag`'s block an open task. A dated block without
 * a status cannot be settled: its chip stays overdue, its recurrence has no
 * occurrence to complete, and a query for open work does not list it. A block
 * that already carries a date without a status keeps that choice, and a page
 * or a tag's defaults can be dated without becoming work.
 */
function opensTask(bag: PropertyField[], writeTarget: WritableTarget): boolean {
  const holds = (key: string) => (fieldOf(bag, key)?.values.length ?? 0) > 0;
  return writeTarget === "block" && !holds(TASK_STATUS_KEY) && !TASK_DATE_KEYS.some(holds);
}

/**
 * A task moment as one write: the date, its time of day (or none), and, when
 * the moment editor touched it, the recurrence. `repeat` is `undefined` when the
 * recurrence is left as it is. A block's first date also gives it the `todo`
 * status, in the same write so that one undo takes both back.
 */
export function momentWrite({
  owner,
  bag,
  key,
  date,
  time,
  repeat,
  writeTarget,
}: {
  owner: PropertyOwnerRef;
  /** The owner's properties before this write. */
  bag: PropertyField[];
  key: TaskDateKey;
  date: string;
  time: string | null;
  repeat: string | null | undefined;
  writeTarget: WritableTarget;
}): { issue: ValidationIssue } | { command: Command } {
  const timeKey = timeKeyFor(key);
  const dateValue = { type: "date", value: date } as const;
  const timeValue = time === null ? null : ({ type: "string", value: time } as const);
  const repeatValue =
    repeat === null
      ? null
      : repeat === undefined
        ? undefined
        : ({ type: "string", value: repeat } as const);
  const issue =
    validateWriteTarget(key, writeTarget) ??
    validateValue(key, dateValue, "single") ??
    (timeValue ? validateValue(timeKey, timeValue, "single") : null) ??
    validateWriteTarget(timeKey, writeTarget) ??
    (repeatValue === undefined ? null : validateWriteTarget(TASK_REPEAT_KEY, writeTarget)) ??
    (repeatValue ? validateValue(TASK_REPEAT_KEY, repeatValue, "single") : null);
  if (issue) return { issue };
  const changes: PropertyChange[] = [
    { key, value: dateValue },
    { key: timeKey, value: timeValue },
  ];
  if (repeatValue !== undefined) changes.push({ key: TASK_REPEAT_KEY, value: repeatValue });
  if (opensTask(bag, writeTarget)) {
    changes.push({ key: TASK_STATUS_KEY, value: { type: "string", value: "todo" } });
  }
  return { command: { type: "set_properties", owner, changes } };
}

/** Clears a task moment's date and its time of day together. */
export function clearMomentCommand(owner: PropertyOwnerRef, key: TaskDateKey): Command {
  return {
    type: "set_properties",
    owner,
    changes: [
      { key, value: null },
      { key: timeKeyFor(key), value: null },
    ],
  };
}

/** The single string a key holds, for reading a refinement out of the same bag. */
export function singleString(bag: PropertyField[], key: string): string | undefined {
  const value = fieldOf(bag, key)?.values[0];
  return value?.type === "string" ? value.value : undefined;
}
