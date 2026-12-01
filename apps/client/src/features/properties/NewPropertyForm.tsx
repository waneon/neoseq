import { useId, useRef, type RefObject } from "react";
import { ChevronRightIcon } from "lucide-react";
import { ListBox, ListBoxItem, Text } from "react-aria-components";
import type { PropertyValueType } from "../../core-port/snapshot";
import { VALUE_TYPES } from "../../entities/properties";
import { Input } from "@/ui/shadcn/input";
import { useI18n } from "../../i18n";
import { TypeGlyph } from "./property-display";

/** The picker's naming stage: a new property's name, and the type of value it holds. */
export function NewPropertyForm({
  name,
  nameRef,
  disabled,
  readonly,
  onName,
  onType,
}: {
  name: string;
  nameRef: RefObject<HTMLInputElement | null>;
  /** Neither the name nor the type can change. */
  disabled: boolean;
  readonly: boolean;
  onName: (name: string) => void;
  onType: (valueType: PropertyValueType) => void;
}) {
  const { message } = useI18n();
  const nameId = useId();
  const typesRef = useRef<HTMLDivElement>(null);

  return (
    <div className="property-picker-new">
      <div className="property-picker-name">
        <label htmlFor={nameId}>{message("properties.name")}</label>
        <Input
          id={nameId}
          ref={nameRef}
          autoFocus
          value={name}
          placeholder={message("properties.namePlaceholder")}
          aria-describedby={`${nameId}-hint`}
          disabled={disabled}
          onChange={(event) => onName(event.target.value)}
          onKeyDown={(event) => {
            if (
              (event.key === "Enter" || event.key === "ArrowDown") &&
              !event.nativeEvent.isComposing
            ) {
              event.preventDefault();
              typesRef.current
                ?.querySelector<HTMLElement>('[role="option"]:not([data-disabled])')
                ?.focus();
            }
          }}
        />
        <p id={`${nameId}-hint`}>{message("properties.nameHint")}</p>
      </div>
      <div className="property-picker-section-title">{message("properties.chooseType")}</div>
      <ListBox
        ref={typesRef}
        className="property-picker-list property-picker-types"
        aria-label={message("properties.newType")}
        disabledKeys={readonly || !name.trim() ? VALUE_TYPES : []}
        onAction={(key) => onType(key as PropertyValueType)}
      >
        {VALUE_TYPES.map((valueType) => (
          <ListBoxItem
            id={valueType}
            key={valueType}
            textValue={message(`properties.typeLabel.${valueType}`)}
            className="property-picker-option"
          >
            <TypeGlyph type={valueType} />
            <span className="property-picker-candidate">
              <Text slot="label">{message(`properties.typeLabel.${valueType}`)}</Text>
              {valueType !== "document" && (
                <Text slot="description" className="property-picker-description">
                  {message(`properties.typeHint.${valueType}`)}
                </Text>
              )}
            </span>
            <ChevronRightIcon className="property-picker-chevron" data-icon aria-hidden />
          </ListBoxItem>
        ))}
      </ListBox>
    </div>
  );
}
