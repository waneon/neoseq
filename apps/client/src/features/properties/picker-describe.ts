// How the property picker reads a value back to the reader.

import type { GraphSnapshot, PropertyField, PropertyValue } from "../../core-port/snapshot";
import { TASK_PRIORITY_KEY, TASK_STATUS_KEY } from "../../entities/tasks";
import type { MessageFunction } from "../../i18n";
import { priorityLabel, statusLabel } from "../tasks/labels";
import { pageValueLabel } from "./property-display";

export function describeValue(
  value: PropertyValue,
  snapshot: GraphSnapshot,
  message: MessageFunction,
): string {
  if (value.type === "document") {
    const view = value.value.views.find((item) => item.id === value.value.default_view_id);
    return view?.name ?? value.value.schema;
  }
  if (value.type === "unsupported_document") {
    return `${value.value.schema} v${value.value.version}`;
  }
  if (value.type === "checkbox") {
    return value.value ? message("properties.checked") : message("properties.unchecked");
  }
  if (value.type === "page") return pageValueLabel(snapshot, value.value, message);
  return String(value.value);
}

/** A field's values as one line, with a task's status and priority in words. */
export function describeField(
  field: PropertyField,
  snapshot: GraphSnapshot,
  message: MessageFunction,
): string {
  if (field.values.length === 0) return message("properties.noValue");
  return field.values
    .map((value) =>
      field.key === TASK_STATUS_KEY && value.type === "string"
        ? statusLabel(value.value, message)
        : field.key === TASK_PRIORITY_KEY && value.type === "string"
          ? priorityLabel(value.value, message)
          : describeValue(value, snapshot, message),
    )
    .join(", ");
}
