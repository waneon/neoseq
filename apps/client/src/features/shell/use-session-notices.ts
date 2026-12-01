// Conditions of the open graph that are reported once rather than pinned.

import type { RecoveryDto } from "../../generated/core-port";
import { useEffect, useRef } from "react";
import { type ReadonlyReason } from "../../core-port/session";
import { useNotify } from "../notify/context";
import { type SettingsSection } from "../settings/settings-sections";
import { useI18n } from "../../i18n";
import { READONLY_COPY } from "./readonly-copy";

export function useSessionNotices(
  readonlyReason: ReadonlyReason | null,
  recovery: RecoveryDto | null,
  openSettings: (section: SettingsSection) => void,
): void {
  const notify = useNotify();
  const { message } = useI18n();
  const readonlyAnnounced = useRef<ReadonlyReason | null>(null);
  const readonlyNotice = useRef<string | null>(null);
  const recoveryAnnounced = useRef(false);

  // Read-only is a state a second tab lands in without asking for it, and the
  // 12px label beside the save slot is easy to miss when the first thing you do
  // is start typing. Say it once, plainly — the permanent label in the top bar is
  // what carries the condition after the report has expired. Once really means
  // once: a remount must not reopen a notice the user already closed. The notice
  // describes a present condition, so it leaves as soon as the condition does:
  // a replica's first wait for the server's copy usually ends in moments, and a
  // stale notice would sit over the page's controls for its whole duration.
  useEffect(() => {
    if (!readonlyReason || readonlyAnnounced.current === readonlyReason) return;
    readonlyAnnounced.current = readonlyReason;
    const copy = READONLY_COPY[readonlyReason];
    const notice = notify.show({
      tone: "info",
      key: `readonly-${readonlyReason}`,
      duration: 12000,
      title: message(copy.title),
      detail: message(copy.detail),
    });
    readonlyNotice.current = notice;
  }, [message, notify, readonlyReason]);
  useEffect(() => {
    if (readonlyReason || !readonlyNotice.current) return;
    notify.dismiss(readonlyNotice.current);
    readonlyNotice.current = null;
  }, [notify, readonlyReason]);

  // Quarantined records are a fact about data the user cannot see from here, so
  // they are reported once rather than pinned above the writing surface. The
  // durable copy lives in Settings → This graph, which the report names.
  useEffect(() => {
    const quarantined = recovery?.quarantined_records.length ?? 0;
    if (quarantined === 0 || recoveryAnnounced.current) return;
    recoveryAnnounced.current = true;
    notify.show({
      tone: "danger",
      key: "quarantined-records",
      title: message("shell.recoveryTitle"),
      detail: message("shell.recovery", { count: quarantined }),
      action: {
        label: message("settings.title"),
        run: () => openSettings("graph"),
      },
    });
  }, [message, notify, openSettings, recovery]);
}
