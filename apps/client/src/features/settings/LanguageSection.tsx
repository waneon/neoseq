import { MenuSelect } from "@/ui/menu-select";
import { LOCALE_DEFINITIONS, useI18n, type LocalePreference } from "../../i18n";

export function LanguageSection() {
  const { message, preference, setPreference } = useI18n();
  return (
    <section className="settings-section">
      <h3>{message("language.label")}</h3>
      <div className="field">
        <MenuSelect
          label={message("language.label")}
          testId="settings-language"
          value={preference}
          options={[
            { value: "system", label: message("language.system") },
            ...LOCALE_DEFINITIONS.map((locale) => ({
              value: locale.tag,
              label: message(locale.labelKey),
            })),
          ]}
          onValueChange={(value) => setPreference(value as LocalePreference)}
        />
      </div>
      {preference === "system" && <p>{message("settings.languageSystemDescription")}</p>}
    </section>
  );
}
