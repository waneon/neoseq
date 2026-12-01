// The property picker's stages: choosing a property, naming a new one and its
// type, and editing a value. Each transition is a pure function of the stage
// and the owner's fields, so the picker's component only decides when to take
// one.

import type { PropertyField, PropertyValue, PropertyValueType } from "../../core-port/snapshot";
import { defaultValueFor, valueTypeOf } from "../../entities/properties";
import { storageKeyForQuery } from "./property-display";

export type PickerStage =
  | { kind: "property" }
  | { kind: "type"; name: string; draft?: PropertyValue }
  | {
      kind: "value";
      key: string;
      valueType: PropertyValueType;
      draft: PropertyValue;
      /** The name typed for a property being created, which Back returns to. */
      customName?: string;
    };

/** The property the stage is about, or `null` while one is being chosen. */
export function stageKey(stage: PickerStage): string | null {
  if (stage.kind === "property") return null;
  return stage.kind === "type" ? storageKeyForQuery(stage.name) : stage.key;
}

/** Where the picker opens: on the given property's value, or on the catalog. */
export function initialStage(key: string | null, bag: PropertyField[], today: string): PickerStage {
  if (!key) return { kind: "property" };
  const field = bag.find((item) => item.key === key);
  const valueType = valueTypeOf(key) ?? field?.value_type ?? "string";
  return {
    kind: "value",
    key,
    valueType,
    draft: field?.values[0] ?? defaultValueFor(valueType, today),
  };
}

/** Back: a property being created returns to its name and type, anything else to the catalog. */
export function previousStage(stage: PickerStage): PickerStage {
  return stage.kind === "value" && stage.customName !== undefined
    ? { kind: "type", name: stage.customName, draft: stage.draft }
    : { kind: "property" };
}

/**
 * The stage a chosen property opens: its value when its type is known, from the
 * registry or the field itself, and naming its type when it is not.
 */
export function chosenStage(
  key: string,
  bag: PropertyField[],
  displayName: string,
  today: string,
): PickerStage {
  const field = bag.find((item) => item.key === key);
  const valueType = valueTypeOf(key) ?? field?.value_type;
  if (!valueType) return { kind: "type", name: displayName };
  return {
    kind: "value",
    key,
    valueType,
    draft: field?.values[0] ?? defaultValueFor(valueType, today),
  };
}

/**
 * The value stage for a property being created with `valueType`. A draft typed
 * before the type was revised survives when it still fits.
 */
export function typedStage(
  stage: Extract<PickerStage, { kind: "type" }>,
  valueType: PropertyValueType,
  today: string,
): PickerStage {
  return {
    kind: "value",
    key: storageKeyForQuery(stage.name),
    valueType,
    draft: stage.draft?.type === valueType ? stage.draft : defaultValueFor(valueType, today),
    customName: stage.name,
  };
}
