import {
  availableTimezones,
  setConfiguredTimezone,
  setJournalDateFormat,
  todayLocalDate,
} from "../../entities/journal";
import { JOURNAL_DATE_FORMATS, type JournalDateFormat } from "../../entities/settings";
import { MenuSelect } from "@/ui/menu-select";
import { journalDateOptions, useI18n, type MessageKey } from "../../i18n";
import { useConfiguredTimezone } from "./preferences";

const DATE_FORMAT_MESSAGE = {
  full: "settings.dateFormatFull",
  long: "settings.dateFormatLong",
  medium: "settings.dateFormatMedium",
  short: "settings.dateFormatShort",
  iso: "settings.dateFormatIso",
} as const satisfies Record<JournalDateFormat, MessageKey>;

/**
 * Timezone decides which day "today" is; the format decides how that day is
 * written. They are one section because a user who came here for either is
 * thinking about the same thing, and each option carries a live example so the
 * choice is made by reading it rather than by decoding its name.
 */
export function JournalSection() {
  const { message, compare, formatLocalDate, journalDateFormat } = useI18n();
  const timezone = useConfiguredTimezone();
  const today = todayLocalDate();

  const example = (format: JournalDateFormat) => {
    const options = journalDateOptions(format);
    return options ? formatLocalDate(today, options) : today;
  };

  return (
    <>
      <section className="settings-section">
        <h3>{message("settings.dateFormat")}</h3>
        <div className="field">
          <MenuSelect
            label={message("settings.dateFormat")}
            testId="settings-date-format"
            value={journalDateFormat}
            options={JOURNAL_DATE_FORMATS.map((format) => ({
              value: format,
              label: message("settings.dateFormatOption", {
                label: message(DATE_FORMAT_MESSAGE[format]),
                example: example(format),
              }),
            }))}
            onValueChange={(value) => setJournalDateFormat(value as JournalDateFormat)}
          />
        </div>
      </section>
      <section className="settings-section">
        <h3>{message("settings.timezone")}</h3>
        <p>{message("settings.timezoneDescription")}</p>
        <div className="field">
          <MenuSelect
            label={message("settings.timezone")}
            testId="settings-timezone"
            value={timezone}
            options={[...availableTimezones()]
              .sort(compare)
              .map((zone) => ({ value: zone, label: zone }))}
            onValueChange={setConfiguredTimezone}
          />
        </div>
      </section>
    </>
  );
}
