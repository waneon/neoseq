import { useEffect, useId, useMemo, useRef, useState } from "react";
import { CheckIcon, FolderIcon, PlusIcon, XIcon } from "lucide-react";
import { tagGroupNames } from "../../entities/tag-identity";
import { elementAnchor } from "@/ui/anchored";
import { AnchoredPanel } from "@/ui/anchored-panel";
import { useI18n } from "../../i18n";
import { useSessionSelector } from "../shell/session-context";
import { groupOptions, typedGroup } from "./tag-identity-draft";

/**
 * A combobox over the groups in use that also names a new one. Its list is open
 * either by its own say or, when `open` is given, by its owner's alone.
 */
export function TagGroupField({
  value,
  onChange,
  disabled = false,
  id,
  open: controlledOpen,
  onOpenChange,
  testId = "tag-group-field",
}: {
  value: string | null;
  onChange: (group: string | null) => void;
  disabled?: boolean;
  id?: string;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  testId?: string;
}) {
  const tags = useSessionSelector((state) => state.snapshot.tags);
  const { message, compare } = useI18n();
  const [localOpen, setLocalOpen] = useState(false);
  const open = controlledOpen ?? localOpen;
  const setOpen = (next: boolean) => {
    if (controlledOpen === undefined) setLocalOpen(next);
    onOpenChange?.(next);
  };
  const [active, setActive] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listId = useId();
  const names = useMemo(() => tagGroupNames(tags, compare), [tags, compare]);
  const options = useMemo(
    () =>
      groupOptions(names, value, {
        ungrouped: message("tags.ungrouped"),
        create: (name) => message("tags.groupCreate", { name }),
      }),
    [names, value, message],
  );
  const selectedIndex = Math.max(0, Math.min(active, options.length - 1));

  useEffect(() => {
    if (open)
      listRef.current
        ?.querySelector<HTMLElement>('[data-active="true"]')
        ?.scrollIntoView?.({ block: "nearest" });
  }, [selectedIndex, open]);

  const choose = (group: string | null) => {
    onChange(group);
    setOpen(false);
  };

  return (
    <div className="tag-group-field">
      <div className="tag-group-input">
        <FolderIcon aria-hidden />
        <input
          ref={inputRef}
          id={id}
          role="combobox"
          aria-expanded={open}
          aria-controls={open ? listId : undefined}
          aria-autocomplete="list"
          aria-activedescendant={
            open && options[selectedIndex] ? `${listId}-${selectedIndex}` : undefined
          }
          aria-label={message("tags.group")}
          placeholder={message("tags.findGroup")}
          value={value ?? ""}
          disabled={disabled}
          data-testid={testId}
          onChange={(event) => {
            onChange(typedGroup(names, event.target.value));
            setOpen(true);
            setActive(0);
          }}
          onFocus={(event) => {
            event.currentTarget.select();
            setOpen(true);
            setActive(0);
          }}
          onBlur={() => setOpen(false)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              const direction = event.key === "ArrowDown" ? 1 : -1;
              setActive(
                open
                  ? (selectedIndex + direction + options.length) % Math.max(1, options.length)
                  : 0,
              );
              setOpen(true);
            } else if (event.key === "Enter" && open) {
              event.preventDefault();
              const option = options[selectedIndex];
              if (option) choose(option.value);
            }
          }}
        />
        {value && !disabled && (
          <button
            type="button"
            className="tag-group-reset"
            aria-label={message("tags.ungrouped")}
            onClick={() => choose(null)}
          >
            <XIcon aria-hidden />
          </button>
        )}
      </div>
      {open && inputRef.current && (
        <AnchoredPanel
          anchor={elementAnchor(inputRef.current.parentElement ?? inputRef.current)}
          id={listId}
          role="listbox"
          label={message("tags.group")}
          className="tag-group-options tag-group-popover"
          options={{ side: "top", matchAnchorWidth: true, maxHeight: 180 }}
          surfaceRef={listRef}
          returnFocus={() => inputRef.current}
          preserveAnchorFocus
          dismissOnExternalScroll
          onClose={() => setOpen(false)}
        >
          {options.map((option, index) => (
            <button
              key={option.value ?? "__ungrouped"}
              type="button"
              role="option"
              id={`${listId}-${index}`}
              aria-selected={!option.create && option.value === value}
              data-active={index === selectedIndex}
              tabIndex={-1}
              onPointerMove={() => setActive(index)}
              onPointerDown={(event) => event.preventDefault()}
              onClick={() => choose(option.value)}
            >
              {option.create ? <PlusIcon aria-hidden /> : <FolderIcon aria-hidden />}
              <span>{option.label}</span>
              {!option.create && option.value === value && <CheckIcon aria-hidden />}
            </button>
          ))}
        </AnchoredPanel>
      )}
    </div>
  );
}
