import { Trash2Icon } from "lucide-react";
import type { Command } from "../../core-port/commands";
import type { PropertyField, PropertyValue, PropertyValueType } from "../../core-port/snapshot";
import { formatValue, stringChoicesOf } from "../../entities/properties";
import { todayLocalDate } from "../../entities/journal";
import {
  isTaskDateKey,
  offeredChoices,
  TASK_REPEAT_KEY,
  TASK_SCHEDULED_KEY,
  timeKeyFor,
} from "../../entities/tasks";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import type { Cardinality } from "./picker-writes";
import { singleString } from "./picker-writes";
import { propertyDisplayName } from "./property-display";
import { ValueInput } from "./property-value-inputs";
import { TaskMomentPicker } from "./TaskMomentPicker";

/** The verbs a value editor reaches the graph through. */
export interface ValueActions {
  commit(value: PropertyValue): void;
  ensureEmpty(): void;
  removeValue(value: PropertyValue): void;
  clearValues(): void;
  removeField(): void;
  commitMoment(date: string, time: string | null, repeat: string | null | undefined): void;
  clearMoment(): void;
  /** The write a page created from the editor carries, and its landing. */
  createPage(id: string): Command | Command[];
  pageCreated(): void;
  cancel(): void;
}

/**
 * The picker's value stage. A task's date opens its moment editor; any other
 * property shows what it holds, an editor for its type, and the verbs on the
 * field itself.
 */
export function PropertyValueEditor({
  propertyKey,
  valueType,
  draft,
  bag,
  field,
  cardinality,
  writeDisabled,
  committing,
  describe,
  onDraft,
  actions,
}: {
  propertyKey: string;
  valueType: PropertyValueType;
  draft: PropertyValue;
  /** The owner's whole bag, for the refinements a task moment reads. */
  bag: PropertyField[];
  field: PropertyField | undefined;
  cardinality: Cardinality;
  writeDisabled: boolean;
  committing: boolean;
  describe: (value: PropertyValue) => string;
  onDraft: (draft: PropertyValue) => void;
  actions: ValueActions;
}) {
  const { message } = useI18n();
  const values = field?.values ?? [];
  const blocked = writeDisabled || committing;

  if (isTaskDateKey(propertyKey)) {
    return (
      <div className="property-picker-value">
        <TaskMomentPicker
          date={draft.type === "date" ? draft.value : todayLocalDate()}
          time={singleString(bag, timeKeyFor(propertyKey))}
          repeat={singleString(bag, TASK_REPEAT_KEY)}
          hasValue={values.some((value) => value.type === "date")}
          readonly={writeDisabled}
          busy={committing}
          clearLabel={message(
            propertyKey === TASK_SCHEDULED_KEY ? "task.clearScheduled" : "task.clearDeadline",
          )}
          onApply={actions.commitMoment}
          onClear={actions.clearMoment}
          onCancel={actions.cancel}
        />
      </div>
    );
  }

  const choices = offeredChoices(propertyKey, stringChoicesOf(propertyKey));
  const settable =
    valueType !== "page" &&
    valueType !== "date" &&
    valueType !== "checkbox" &&
    valueType !== "document" &&
    propertyKey !== TASK_REPEAT_KEY &&
    choices.length === 0;

  return (
    <div className="property-picker-value">
      {cardinality === "set" && values.length > 0 && (
        <div className="property-picker-members">
          {values.map((value, index) => (
            <div key={`${propertyKey}:${index}`}>
              <span>{formatValue(value)}</span>
              <Button
                variant="ghost"
                size="icon"
                disabled={blocked}
                aria-label={message("properties.removeValue", {
                  key: propertyDisplayName(propertyKey, message),
                })}
                onClick={() => actions.removeValue(value)}
              >
                <Trash2Icon data-icon aria-hidden />
              </Button>
            </div>
          ))}
        </div>
      )}
      {cardinality === "single" &&
        values[0] &&
        (valueType === "page" || valueType === "document") && (
          <p className="property-current-value">{describe(values[0])}</p>
        )}
      {field && values.length === 0 && (
        <p className="property-current-value">{message("properties.noValue")}</p>
      )}
      <ValueInput
        key={`${propertyKey}:${valueType}`}
        entryKey={propertyKey}
        type={valueType}
        value={draft}
        currentValue={values[0]}
        allowed={choices}
        readonly={blocked}
        onChange={onDraft}
        onCommit={actions.commit}
        onCreatePage={actions.createPage}
        onPageCreated={actions.pageCreated}
      />
      <div className="property-picker-actions">
        {!field && (
          <Button variant="ghost" onClick={actions.ensureEmpty} disabled={blocked}>
            {message("properties.addEmpty")}
          </Button>
        )}
        {field && values.length > 0 && valueType !== "document" && (
          <Button variant="ghost" onClick={actions.clearValues} disabled={blocked}>
            {message("properties.clear")}
          </Button>
        )}
        {field && (
          <Button
            variant="ghost"
            className="property-picker-remove"
            onClick={actions.removeField}
            disabled={blocked}
          >
            <Trash2Icon data-icon aria-hidden />
            {message("properties.removeProperty")}
          </Button>
        )}
        {settable && (
          <Button
            onClick={() => actions.commit(draft)}
            disabled={blocked}
            data-testid="property-set"
          >
            {message("properties.set")}
          </Button>
        )}
      </div>
    </div>
  );
}
