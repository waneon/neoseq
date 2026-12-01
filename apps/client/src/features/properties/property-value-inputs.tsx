// The value editors the property picker offers, one per kind of value: a page
// search, a list of allowed choices, a checkbox, a recurrence, a date, a
// number, and text.

import { useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { CalendarIcon, CheckIcon, SquareCheckIcon, SquareIcon } from "lucide-react";
import {
  Autocomplete,
  Input as AriaInput,
  ListBox,
  ListBoxItem,
  SearchField,
} from "react-aria-components";
import type { Command } from "../../core-port/commands";
import type { PropertyValue, PropertyValueType } from "../../core-port/snapshot";
import { addDays } from "../../entities/calendar";
import { todayLocalDate } from "../../entities/journal";
import {
  DEFAULT_REPEAT,
  formatRepeat,
  parseRepeat,
  REPEAT_UNITS,
  TASK_PRIORITY_KEY,
  TASK_REPEAT_KEY,
  TASK_STATUS_KEY,
  type RepeatUnit,
} from "../../entities/tasks";
import { useTouch } from "@/ui/input-modality";
import { MenuSelect } from "@/ui/menu-select";
import { NumberField } from "@/ui/NumberField";
import { Button } from "@/ui/shadcn/button";
import { Input } from "@/ui/shadcn/input";
import { useI18n } from "../../i18n";
import { PriorityGlyph, TaskStatusGlyph } from "../tasks/glyphs";
import { priorityLabel, repeatLabel, repeatUnitLabel, statusLabel } from "../tasks/labels";
import { PageAutocomplete } from "./PageAutocomplete";
import { propertyDisplayName } from "./property-display";

export function ValueInput({
  entryKey,
  type,
  value,
  currentValue,
  allowed,
  readonly,
  onChange,
  onCommit,
  onCreatePage,
  onPageCreated,
}: {
  entryKey: string;
  type: PropertyValueType;
  value: PropertyValue;
  currentValue: PropertyValue | undefined;
  allowed: string[];
  readonly: boolean;
  onChange: (value: PropertyValue) => void;
  onCommit: (value: PropertyValue) => void;
  onCreatePage: (id: string) => Command | Command[];
  onPageCreated: () => void;
}) {
  const { message } = useI18n();
  const touch = useTouch();
  const label = message("properties.value", { key: propertyDisplayName(entryKey, message) });
  if (type === "page") {
    if (readonly) return <Input aria-label={label} value={String(value.value)} readOnly />;
    return (
      <PageAutocomplete
        autoFocus={!touch}
        placeholder={message("properties.pickPage")}
        allowCreate
        onPick={(id) => onCommit({ type: "page", value: id })}
        onCreate={onCreatePage}
        onCreated={onPageCreated}
      />
    );
  }
  if (allowed.length > 0) {
    // A stored value outside the offered set stays listed — opening the editor
    // can never silently rewrite it.
    const current = value.type === "string" ? value.value : "";
    const options = !current || allowed.includes(current) ? allowed : [current, ...allowed];
    const glyphFor = (option: string) =>
      entryKey === TASK_STATUS_KEY ? (
        <TaskStatusGlyph status={option} />
      ) : entryKey === TASK_PRIORITY_KEY ? (
        <PriorityGlyph priority={option} />
      ) : null;
    const labelFor = (option: string) =>
      entryKey === TASK_STATUS_KEY
        ? statusLabel(option, message)
        : entryKey === TASK_PRIORITY_KEY
          ? priorityLabel(option, message)
          : option;
    return (
      <ListBox className="property-picker-list" aria-label={label}>
        {options.map((option) => (
          <ListBoxItem
            id={option}
            textValue={labelFor(option)}
            key={option}
            aria-selected={currentValue?.type === "string" && currentValue.value === option}
            className="property-picker-option"
            isDisabled={readonly}
            onAction={() => onCommit({ type: "string", value: option })}
          >
            {glyphFor(option)}
            <span className="property-picker-candidate">
              <span>{labelFor(option)}</span>
            </span>
            {currentValue?.type === "string" && currentValue.value === option && (
              <CheckIcon data-icon aria-hidden />
            )}
          </ListBoxItem>
        ))}
      </ListBox>
    );
  }
  if (type === "checkbox") {
    return (
      <ListBox className="property-picker-list" aria-label={label}>
        {[true, false].map((checked) => (
          <ListBoxItem
            id={String(checked)}
            textValue={checked ? message("properties.checked") : message("properties.unchecked")}
            key={String(checked)}
            aria-selected={currentValue?.type === "checkbox" && currentValue.value === checked}
            className="property-picker-option"
            isDisabled={readonly}
            onAction={() => onCommit({ type: "checkbox", value: checked })}
          >
            {checked ? (
              <SquareCheckIcon data-type-glyph aria-hidden />
            ) : (
              <SquareIcon data-type-glyph aria-hidden />
            )}
            <span className="property-picker-candidate">
              {checked ? message("properties.checked") : message("properties.unchecked")}
            </span>
            {currentValue?.type === "checkbox" && currentValue.value === checked && (
              <CheckIcon data-icon aria-hidden />
            )}
          </ListBoxItem>
        ))}
      </ListBox>
    );
  }
  if (entryKey === TASK_REPEAT_KEY) {
    return <RepeatValueInput value={value} readonly={readonly} onCommit={onCommit} />;
  }
  if (type === "date") {
    return (
      <DateValueInput
        label={label}
        value={value}
        readonly={readonly}
        onChange={onChange}
        onCommit={onCommit}
      />
    );
  }
  const commitOnEnter = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter" && !event.nativeEvent.isComposing) onCommit(value);
  };
  if (type === "number") {
    return (
      <NumberField
        autoFocus
        aria-label={label}
        value={value.type === "number" ? value.value : 0}
        readOnly={readonly}
        onValue={(next) => onChange({ type: "number", value: next })}
        onKeyDown={commitOnEnter}
      />
    );
  }
  return (
    <Input
      autoFocus
      type="text"
      aria-label={label}
      value={String(value.value)}
      readOnly={readonly}
      onChange={(event) => onChange({ type: "string", value: event.target.value })}
      onKeyDown={commitOnEnter}
    />
  );
}

/**
 * Dates commit the way the palette navigates to them: the same words. The text
 * field accepts natural language ("tomorrow", "aug 15", "다음 월요일") and
 * shows the day it resolved to as a pressable row; quick rows cover the three
 * most common answers, and a native date input stays at the bottom because the
 * platform's own picker is the better precision tool
 * (designs/interaction.md § Choice).
 */
function DateValueInput({
  label,
  value,
  readonly,
  onChange,
  onCommit,
}: {
  label: string;
  value: PropertyValue;
  readonly: boolean;
  onChange: (value: PropertyValue) => void;
  onCommit: (value: PropertyValue) => void;
}) {
  const { message, temporal, formatJournalDate } = useI18n();
  const touch = useTouch();
  const [text, setText] = useState("");
  const today = todayLocalDate();
  const parsedResult = text.trim()
    ? temporal.parseDate(text, { today })
    : { kind: "none" as const };
  const parsed = parsedResult.kind === "match" ? parsedResult.value : null;
  const commitDate = (date: string) => onCommit({ type: "date", value: date });
  const quick: { id: string; label: string; date: string }[] = [
    { id: "today", label: message("properties.today"), date: today },
    { id: "tomorrow", label: message("properties.tomorrow"), date: addDays(today, 1) },
    { id: "next-week", label: message("properties.nextWeek"), date: addDays(today, 7) },
  ];
  const rows = text.trim()
    ? parsed
      ? [
          {
            id: "parsed",
            date: parsed,
            label: message("properties.dateOn", { date: formatJournalDate(parsed) }),
          },
        ]
      : []
    : quick;

  return (
    <div className="property-date-editor">
      <Autocomplete inputValue={text} onInputChange={setText}>
        <SearchField aria-label={message("properties.dateText")} isReadOnly={readonly}>
          <AriaInput
            render={(props) => <Input {...props} />}
            autoFocus={!touch}
            placeholder={message("properties.datePlaceholder")}
          />
        </SearchField>
        <ListBox
          className="property-picker-list"
          aria-label={label}
          items={rows}
          disabledKeys={readonly ? rows.map((row) => row.id) : []}
          onAction={(id) => {
            const row = rows.find((row) => row.id === id);
            if (row) commitDate(row.date);
          }}
          renderEmptyState={() => <p className="ac-hint">{message("properties.noKeys")}</p>}
        >
          {(option) => (
            <ListBoxItem
              id={option.id}
              textValue={option.label}
              className="property-picker-option"
              data-testid={option.id === "parsed" ? "date-parsed" : undefined}
            >
              <CalendarIcon data-type-glyph aria-hidden />
              <span className="property-picker-candidate">
                <span>{option.label}</span>
                <small>
                  {option.id === "parsed" ? option.date : formatJournalDate(option.date)}
                </small>
              </span>
            </ListBoxItem>
          )}
        </ListBox>
      </Autocomplete>
      <div className="property-date-native">
        <Input
          type="date"
          aria-label={message("properties.pickDate")}
          value={value.type === "date" ? value.value : ""}
          readOnly={readonly}
          onChange={(event) => {
            const next = event.target.value;
            if (!next) return;
            onChange({ type: "date", value: next });
            onCommit({ type: "date", value: next });
          }}
        />
      </div>
    </div>
  );
}

/**
 * The recurrence interval: a count and a unit, which is the whole grammar this
 * product's repeats have. It is deliberately not a cron field or an RRULE — a
 * task that repeats every N days, weeks, months or years covers what an outliner
 * is asked for, and anything past that is a calendar's job.
 */
function RepeatValueInput({
  value,
  readonly,
  onCommit,
}: {
  value: PropertyValue;
  readonly: boolean;
  onCommit: (value: PropertyValue) => void;
}) {
  const { message } = useI18n();
  const stored = value.type === "string" ? parseRepeat(value.value) : null;
  const [interval, setInterval] = useState(stored ?? DEFAULT_REPEAT);
  const commit = (next: typeof interval) => onCommit({ type: "string", value: formatRepeat(next) });

  return (
    <div className="property-repeat-editor">
      <NumberField
        autoFocus
        min={1}
        max={999}
        inputMode="numeric"
        aria-label={message("task.repeatCount")}
        data-testid="repeat-count"
        value={interval.count}
        readOnly={readonly}
        valid={(count) => Number.isInteger(count) && count >= 1 && count <= 999}
        onValue={(count) => setInterval({ ...interval, count })}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.nativeEvent.isComposing) commit(interval);
        }}
      />
      <MenuSelect
        label={message("task.repeatUnitLabel")}
        testId="repeat-unit"
        value={interval.unit}
        options={REPEAT_UNITS.map((unit) => ({
          value: unit,
          label: repeatUnitLabel(unit, message),
        }))}
        onValueChange={(next) => setInterval({ ...interval, unit: next as RepeatUnit })}
      />
      <Button disabled={readonly} data-testid="repeat-set" onClick={() => commit(interval)}>
        {message("properties.set")}
      </Button>
      {/* The interval in words, so the choice is confirmed by reading it rather
          than by decoding a count and a unit noun in two separate controls. */}
      <p className="property-repeat-preview">{repeatLabel(interval, message)}</p>
    </div>
  );
}
