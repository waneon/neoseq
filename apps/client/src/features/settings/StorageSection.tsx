import { useEffect } from "react";
import { CheckIcon } from "lucide-react";
import { Callout } from "../../ui/components";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import { useNotify } from "../notify/context";
import { useSession, useSessionState } from "../shell/session-context";

/**
 * Persistence permission and quota belong to the browser origin. Usage is the
 * logical Base+Tail/outbox/quarantine allocation of the currently open graph.
 *
 * Whether storage is persistent is read from the session's storage
 * capabilities alone, refreshed as the section opens and again after asking the
 * browser, so the line on screen and the session never disagree.
 */
export function StorageSection() {
  const session = useSession();
  const state = useSessionState();
  const notify = useNotify();
  const { message, formatBytes } = useI18n();
  const capabilities = state.capabilities;
  const persisted = capabilities?.persisted ?? null;

  useEffect(() => {
    void session.refreshCapabilities().catch(() => undefined);
  }, [session]);

  const bytes = (value: number | null | undefined) =>
    typeof value === "number" ? formatBytes(value) : message("common.unknown");

  // `persist()` resolves `false` when the browser declines, which changes
  // nothing on screen: the callout that prompted the request just stays put.
  const requestPersistence = () => {
    void navigator.storage
      ?.persist?.()
      .then(async (granted) => {
        await session.refreshCapabilities().catch(() => undefined);
        if (granted) return;
        notify.show({
          tone: "danger",
          key: "persist-declined",
          title: message("settings.persistDeclinedTitle"),
          detail: message("settings.persistDeclinedDetail"),
        });
      })
      .catch((error: unknown) => {
        notify.failure(message("failure.requestPersistence"), error);
      });
  };

  return (
    <>
      <section className="settings-section">
        <h3>{message("settings.persistentStorage")}</h3>
        <p className="settings-storage-status" data-testid="settings-persisted">
          {persisted && <CheckIcon aria-hidden />}
          {persisted === null
            ? message("settings.persistUnknown")
            : persisted
              ? message("settings.persistGranted")
              : message("settings.persistNotGranted")}
        </p>
        {persisted === false && (
          <Callout>
            {message("settings.storageEviction")}
            <Button variant="secondary" onClick={requestPersistence}>
              {message("settings.requestPersistence")}
            </Button>
          </Callout>
        )}
      </section>
      <section className="settings-section">
        <div className="settings-storage-stats">
          <div>
            <span>{message("settings.usage")}</span>
            <strong>{bytes(capabilities?.usage_bytes)}</strong>
            <p>{message("settings.storageUsageDescription")}</p>
          </div>
          <div>
            <span>{message("settings.quota")}</span>
            <strong>{bytes(capabilities?.quota_bytes)}</strong>
            <p>{message("settings.storageQuotaDescription")}</p>
          </div>
        </div>
        <dl className="settings-grid">
          <div>
            <dt>{message("settings.backend")}</dt>
            <dd>{capabilities?.durable ? "IndexedDB" : message("common.unavailable")}</dd>
          </div>
        </dl>
      </section>
    </>
  );
}
