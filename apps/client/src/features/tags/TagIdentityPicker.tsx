import { useId, useRef, useState } from "react";
import { CheckIcon, XIcon } from "lucide-react";
import type { TagSnapshot } from "../../core-port/snapshot";
import { normalizeTagIcon, TAG_COLORS } from "../../entities/tag-identity";
import type { Anchor } from "@/ui/anchored";
import { AnchoredPanel } from "@/ui/anchored-panel";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import { useNotify } from "../notify/context";
import { useSession } from "../shell/session-context";
import { identityCommands, shownIdentity, type IdentityDraft } from "./tag-identity-draft";
import { TagGroupField } from "./TagGroupField";
import { TAG_COLOR_MESSAGE } from "./TagMark";

const QUICK_MARKS = ["📌", "🎯", "💡", "⭐️", "✅", "📚", "✍️", "🎨", "🧪", "🔧", "🌱", "🚀", "🏠"];

/**
 * The one editor of a tag's mark, colour, and group, opened from its mark
 * wherever the mark appears. Choices are a draft over the tag the graph holds
 * until Done writes them as one change.
 */
export function TagIdentityPicker({
  tag,
  anchor,
  onClose,
}: {
  tag: TagSnapshot;
  anchor: Anchor;
  onClose: () => void;
}) {
  const session = useSession();
  const notify = useNotify();
  const { message } = useI18n();
  const panelRef = useRef<HTMLDivElement>(null);
  const [draft, setDraft] = useState<IdentityDraft>({});
  const [groupOpen, setGroupOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const submitting = useRef(false);
  const markInputId = useId();
  const markHintId = useId();
  const shown = shownIdentity(tag, draft);
  const edit = (change: IdentityDraft) => setDraft((current) => ({ ...current, ...change }));

  const save = async () => {
    if (submitting.current) return;
    const commands = identityCommands(tag, draft);
    if (commands.length === 0) {
      onClose();
      return;
    }
    submitting.current = true;
    setPending(true);
    try {
      await session.execute({ type: "batch", commands });
      onClose();
    } catch (cause) {
      notify.failure(message("failure.customizeTag", { name: tag.name }), cause);
    } finally {
      submitting.current = false;
      setPending(false);
    }
  };

  return (
    <AnchoredPanel
      anchor={anchor}
      label={message("tags.customizeNamed", { name: tag.name })}
      className="tag-identity tag-identity-editor"
      options={{ width: 344, minWidth: 280, maxHeight: 640 }}
      surfaceRef={panelRef}
      dismissOnExternalScroll
      trapFocus
      initialFocus={() =>
        panelRef.current?.querySelector<HTMLElement>('[data-testid="tag-mark-field"]') ?? null
      }
      testId="tag-identity"
      onClose={() => {
        if (!submitting.current) onClose();
      }}
      onEscapeKeyDown={(event) => {
        if (submitting.current || groupOpen) event.preventDefault();
        if (groupOpen) setGroupOpen(false);
      }}
    >
      <header className="tag-identity-head">
        <strong>{message("tags.customize")}</strong>
        <Button
          variant="ghost"
          size="icon"
          aria-label={message("common.close")}
          disabled={pending}
          onClick={onClose}
        >
          <XIcon aria-hidden />
        </Button>
      </header>
      <div className="tag-identity-body">
        <div className="tag-identity-preview" data-hue={shown.color ?? undefined}>
          <span className="tag-identity-preview-mark" aria-hidden>
            {shown.icon || "#"}
          </span>
          <div>
            <strong>{tag.name}</strong>
            <span>{shown.group?.trim() || message("tags.ungrouped")}</span>
          </div>
        </div>
        <section className="tag-identity-section">
          <h3>{message("tags.mark")}</h3>
          <div className="tag-mark-grid" role="group" aria-label={message("tags.mark")}>
            <button
              type="button"
              className="tag-mark-option tag-mark-default"
              aria-label={message("tags.markClear")}
              title={message("tags.markClear")}
              aria-pressed={!shown.icon}
              disabled={pending}
              onClick={() => edit({ mark: "" })}
            >
              #
            </button>
            {QUICK_MARKS.map((option) => (
              <button
                key={option}
                type="button"
                className="tag-mark-option"
                aria-pressed={shown.icon === option}
                aria-label={option}
                disabled={pending}
                onClick={() => edit({ mark: option })}
              >
                {option}
              </button>
            ))}
          </div>
          <div className="tag-identity-custom-mark">
            <input
              id={markInputId}
              className="tag-mark-field"
              data-hue={shown.color ?? undefined}
              data-icon={shown.icon ? "true" : undefined}
              data-testid="tag-mark-field"
              aria-describedby={markHintId}
              value={shown.mark}
              placeholder="#"
              disabled={pending}
              autoComplete="off"
              onFocus={(event) => event.currentTarget.select()}
              onChange={(event) => edit({ mark: event.target.value })}
              onBlur={() => {
                if (draft.mark !== undefined) edit({ mark: shown.icon });
              }}
              onCompositionEnd={(event) =>
                edit({ mark: normalizeTagIcon(event.currentTarget.value) })
              }
            />
            <div>
              <label htmlFor={markInputId}>{message("tags.customMark")}</label>
              <p id={markHintId}>{message("tags.customMarkHint")}</p>
            </div>
          </div>
        </section>
        <section className="tag-identity-section">
          <div className="tag-identity-section-heading">
            <h3>{message("tags.colour")}</h3>
            <span>
              {shown.color ? message(TAG_COLOR_MESSAGE[shown.color]) : message("tags.colourNone")}
            </span>
          </div>
          <div
            className="color-choice"
            data-kind="tag"
            role="group"
            aria-label={message("tags.colour")}
            data-testid="tag-colour-choice"
          >
            <button
              type="button"
              className="color-swatch"
              data-kind="none"
              aria-pressed={shown.color === null}
              aria-label={message("tags.colourNone")}
              title={message("tags.colourNone")}
              disabled={pending}
              onClick={() => edit({ color: null })}
            >
              <CheckIcon aria-hidden />
            </button>
            {TAG_COLORS.map((option) => (
              <button
                key={option}
                type="button"
                className="color-swatch"
                data-hue={option}
                aria-pressed={shown.color === option}
                aria-label={message(TAG_COLOR_MESSAGE[option])}
                title={message(TAG_COLOR_MESSAGE[option])}
                data-testid={`tag-colour-${option}`}
                disabled={pending}
                onClick={() => edit({ color: option })}
              >
                <CheckIcon aria-hidden />
              </button>
            ))}
          </div>
        </section>
        <section className="tag-identity-section">
          <h3>{message("tags.group")}</h3>
          <TagGroupField
            value={shown.group}
            onChange={(group) => edit({ group })}
            disabled={pending}
            open={groupOpen}
            onOpenChange={setGroupOpen}
          />
        </section>
      </div>
      <footer className="tag-identity-footer">
        <Button variant="ghost" disabled={pending} onClick={onClose}>
          {message("common.cancel")}
        </Button>
        <Button
          onClick={() => void save()}
          disabled={pending}
          aria-busy={pending}
          data-testid="tag-identity-done"
        >
          {message("common.done")}
        </Button>
      </footer>
    </AnchoredPanel>
  );
}
