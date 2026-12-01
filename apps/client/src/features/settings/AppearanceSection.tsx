import { useId, useSyncExternalStore } from "react";
import { CheckIcon, MonitorIcon, MoonIcon, SunIcon } from "lucide-react";
import { setTheme, storedTheme, subscribeTheme, type Theme } from "../../ui/theme";
import { useI18n } from "../../i18n";
import { AccentField } from "./AccentField";
import { ThemePreview } from "./ThemePreview";

const THEMES = [
  { value: "light", label: "settings.themeLight", icon: SunIcon },
  { value: "dark", label: "settings.themeDark", icon: MoonIcon },
  { value: "system", label: "settings.themeSystem", icon: MonitorIcon },
] as const;

export function AppearanceSection() {
  const { message } = useI18n();
  const heading = useId();
  const theme = useSyncExternalStore<Theme>(subscribeTheme, storedTheme, storedTheme);
  return (
    <>
      <section className="settings-section">
        <h3 id={heading}>{message("settings.theme")}</h3>
        <p>{message("settings.appearanceDescription")}</p>
        {/* Named by the heading it sits under rather than by a duplicate of it. */}
        <div
          className="settings-themes"
          role="group"
          aria-labelledby={heading}
          data-testid="settings-appearance"
        >
          {THEMES.map((option) => (
            <button
              key={option.value}
              type="button"
              className="settings-theme"
              aria-pressed={theme === option.value}
              onClick={() => setTheme(option.value)}
            >
              <ThemePreview theme={option.value} />
              <span className="settings-theme-label">
                <option.icon aria-hidden />
                {message(option.label)}
                <CheckIcon className="settings-theme-check" aria-hidden />
              </span>
            </button>
          ))}
        </div>
      </section>
      <AccentField />
    </>
  );
}
