import { useState } from "react";
import { CalendarIcon } from "lucide-react";
import { addDays } from "../../entities/calendar";
import { todayLocalDate } from "../../entities/journal";
import {
  DEFAULT_DUE_TIERS,
  MAX_DUE_DAYS,
  updateDueTiers,
  type DueTierSettings,
  type ToneValue,
} from "../../entities/settings";
import { DUE_TIERS, type DueTier } from "../../entities/tasks";
import { Button } from "@/ui/shadcn/button";
import { useI18n, type MessageKey } from "../../i18n";
import { tonePresentation } from "../tasks/tone-presentation";
import { useDueTiers } from "./preferences";
import { ToneChoice } from "./ToneChoice";

const DUE_TIER_MESSAGE = {
  overdue: "task.due.overdue",
  today: "task.due.today",
  soon: "task.due.soon",
  upcoming: "task.due.upcoming",
  later: "task.due.later",
} as const satisfies Record<DueTier, MessageKey>;

/** Which stored tone field each tier reads, so the row and the chip agree. */
const DUE_TONE_FIELD = {
  overdue: "overdueTone",
  today: "todayTone",
  soon: "soonTone",
  upcoming: "upcomingTone",
  later: "laterTone",
} as const satisfies Record<DueTier, keyof DueTierSettings>;

/** The two tiers whose reach the user sets, and the field each threshold is. */
const DUE_DAYS_FIELD = {
  soon: "soonDays",
  upcoming: "upcomingDays",
} as const satisfies Partial<Record<DueTier, keyof DueTierSettings>>;

/**
 * How far off a date has to be to read as urgent, and what urgent looks like.
 *
 * Both halves are the user's because neither is knowable from here: "soon" is a
 * week for someone planning a quarter and an hour for someone shipping today,
 * and which tone means "act now" is a habit people bring with them from whatever
 * they used before. What is *not* theirs is the shape — five ordered steps,
 * `overdue` first — because the ordering is what makes the tint readable at all.
 *
 * Each row previews itself with the real chip, in the real tone, at the real
 * size. A colour setting whose result you cannot see until you close the dialog
 * is a setting people change twice and then leave wrong.
 */
export function TasksSection() {
  const { message, formatJournalDate } = useI18n();
  const tiers = useDueTiers();
  const today = todayLocalDate();
  // Preview each threshold's inclusive calendar end. A zero-width tier has no
  // future date of its own and keeps tomorrow's legible example.
  const exampleDay: Record<DueTier, number> = {
    overdue: -1,
    today: 0,
    soon: Math.max(tiers.soonDays, 1),
    upcoming: Math.max(tiers.upcomingDays, 1),
    later: tiers.upcomingDays + 7,
  };

  return (
    <section className="settings-section">
      <h3>{message("settings.dueSchedule")}</h3>
      <div className="due-tiers" data-testid="settings-due-tiers">
        <div className="due-tiers-heading" aria-hidden>
          <span>{message("settings.dueRange")}</span>
          <span>{message("settings.duePreview")}</span>
          <span>{message("settings.dueColor")}</span>
        </div>
        {DUE_TIERS.map((tier) => {
          const tone = tiers[DUE_TONE_FIELD[tier]] as ToneValue;
          const daysField = DUE_DAYS_FIELD[tier as keyof typeof DUE_DAYS_FIELD];
          return (
            <div className="due-tier" key={tier}>
              <div className="due-tier-detail">
                <span className="due-tier-name">{message(DUE_TIER_MESSAGE[tier])}</span>
                {!daysField && (
                  <span className="due-tier-range">
                    {message(
                      tier === "overdue"
                        ? "settings.dueBeforeToday"
                        : tier === "today"
                          ? "task.due.today"
                          : "settings.dueAfterUpcoming",
                    )}
                  </span>
                )}
                {daysField && (
                  <label className="due-tier-days">
                    {message("settings.dueWithinLead")}
                    <DueDaysInput
                      label={message("settings.dueWithinDays", {
                        tier: message(DUE_TIER_MESSAGE[tier]),
                      })}
                      testId={`due-days-${tier}`}
                      value={tiers[daysField]}
                      onChange={(days) => updateDueTiers({ [daysField]: days })}
                    />
                    {message("settings.dueWithinTrail")}
                  </label>
                )}
              </div>
              {/* Not a control — the row's own controls follow it — so it is a
                  span carrying the chip's appearance and nothing of its verbs. */}
              <span
                className="task-chip"
                data-preview
                data-due={tier}
                {...tonePresentation(tone)}
                data-testid={`due-preview-${tier}`}
                // The preview is the column that gives when four tracks do not fit, so
                // it carries the whole of itself for a reader who lost the end of
                // it (designs/accessibility.md § Perception).
                title={formatJournalDate(addDays(today, exampleDay[tier]))}
              >
                <CalendarIcon aria-hidden />
                <span className="task-chip-value">
                  {formatJournalDate(addDays(today, exampleDay[tier]))}
                </span>
              </span>
              {/* The adjacent date previews the tone at its actual product size. */}
              <ToneChoice
                value={tone}
                defaultValue={DEFAULT_DUE_TIERS[DUE_TONE_FIELD[tier]] as ToneValue}
                onChange={(next) => updateDueTiers({ [DUE_TONE_FIELD[tier]]: next })}
                label={message("settings.dueToneFor", {
                  tier: message(DUE_TIER_MESSAGE[tier]),
                })}
                previewLabel={message(DUE_TIER_MESSAGE[tier])}
                tier={tier}
                testId={`due-tone-${tier}`}
              />
            </div>
          );
        })}
      </div>
      <Button
        variant="secondary"
        className="self-start"
        data-testid="due-tiers-reset"
        onClick={() => updateDueTiers(DEFAULT_DUE_TIERS)}
      >
        {message("settings.restoreDefaults")}
      </Button>
    </section>
  );
}

/** Keep incomplete typing local while valid thresholds continue to preview live. */
function DueDaysInput({
  value,
  onChange,
  label,
  testId,
}: {
  value: number;
  onChange: (value: number) => void;
  label: string;
  testId: string;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <input
      className="due-tier-input"
      type="number"
      min={0}
      max={MAX_DUE_DAYS}
      inputMode="numeric"
      aria-label={label}
      data-testid={testId}
      value={draft ?? String(value)}
      onChange={(event) => {
        const next = event.target.value;
        setDraft(next);
        const days = Number(next);
        if (next !== "" && Number.isInteger(days) && days >= 0 && days <= MAX_DUE_DAYS) {
          onChange(days);
        }
      }}
      onBlur={() => setDraft(null)}
      onKeyDown={(event) => {
        if (event.key === "Enter" && !event.nativeEvent.isComposing) {
          event.preventDefault();
          event.currentTarget.blur();
        }
      }}
    />
  );
}
