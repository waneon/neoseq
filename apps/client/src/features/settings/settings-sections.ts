// Which sections Settings has, how they are grouped by scope, and which one a
// URL names. Navigation, page identity, and scope share this one definition.

import {
  CalendarIcon,
  CircleCheckIcon,
  DatabaseIcon,
  HardDriveIcon,
  KeyboardIcon,
  LanguagesIcon,
  ListFilterIcon,
  PaletteIcon,
  Trash2Icon,
} from "lucide-react";

/**
 * Where the open section lives. Any surface that has settings of its own points
 * at them through this one parameter, so there is one way in and Back is always
 * the way out.
 */
export const SETTINGS_PARAM = "settings";

/** Navigation, page identity, and scope share one definition. URL ids stay stable. */
export const SETTINGS_GROUPS = [
  {
    label: "settings.scopeApp",
    sections: [
      {
        id: "appearance",
        label: "settings.appearance",
        mobileDescription: "settings.mobileAppearance",
        icon: PaletteIcon,
      },
      {
        id: "language",
        label: "language.label",
        mobileDescription: "settings.mobileLanguage",
        icon: LanguagesIcon,
      },
      {
        id: "journal",
        label: "settings.journal",
        mobileDescription: "settings.mobileJournal",
        icon: CalendarIcon,
      },
      {
        id: "tasks",
        label: "settings.tasks",
        description: "settings.dueTonesDescription",
        mobileDescription: "settings.mobileTasks",
        icon: CircleCheckIcon,
      },
      {
        id: "keyboard",
        label: "settings.keyboard",
        mobileDescription: "settings.mobileKeyboard",
        icon: KeyboardIcon,
      },
      {
        id: "storage",
        label: "settings.storage",
        mobileDescription: "settings.mobileStorage",
        icon: HardDriveIcon,
      },
    ],
  },
  {
    label: "settings.scopeGraph",
    sections: [
      {
        id: "graph",
        label: "settings.graph",
        mobileDescription: "settings.mobileGraph",
        icon: DatabaseIcon,
      },
      {
        id: "queries",
        label: "settings.defaultQueries",
        description: "settings.defaultQueriesDescription",
        mobileDescription: "settings.mobileQueries",
        icon: ListFilterIcon,
      },
      {
        id: "danger",
        label: "settings.danger",
        mobileDescription: "settings.mobileDanger",
        icon: Trash2Icon,
      },
    ],
  },
] as const;

export const SETTINGS_SECTIONS = SETTINGS_GROUPS.flatMap((group) => [...group.sections]);
export type SettingsSection = "index" | (typeof SETTINGS_SECTIONS)[number]["id"];

export function isSettingsSection(value: string | null): value is SettingsSection {
  return value === "index" || SETTINGS_SECTIONS.some((section) => section.id === value);
}
