import { useEffect, useId, useState, useSyncExternalStore } from "react";
import { CheckIcon, CopyIcon } from "lucide-react";
import { graphName, renameGraph, subscribeGraphDirectory } from "../../core-port/directory";
import { LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { Callout } from "../../ui/components";
import { Input } from "@/ui/shadcn/input";
import { useI18n } from "../../i18n";
import { writeClipboardText } from "@/lib/clipboard";
import { useNotify } from "../notify/context";
import { useSessionState } from "../shell/session-context";

export function GraphSection({ repositoryId, graphId }: { repositoryId: string; graphId: string }) {
  const state = useSessionState();
  const notify = useNotify();
  const { message } = useI18n();
  const nameId = useId();
  const authoritativeName = useSyncExternalStore(
    subscribeGraphDirectory,
    () => graphName(repositoryId, graphId),
    () => graphName(repositoryId, graphId),
  );
  const [draftName, setDraftName] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  // The copy acknowledgement is a plain label swap on a timer — no animation,
  // because this surface is audited the instant it mounts.
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);

  // A blocked clipboard costs the shortcut, not the value: the id stays on
  // screen and selectable. The button going nowhere still needs explaining.
  const copyGraphId = () => {
    void writeClipboardText(graphId)
      .then(() => setCopied(true))
      .catch((error: unknown) => {
        notify.failure(message("failure.copyGraphId"), error);
      });
  };

  return (
    <section className="settings-section">
      <div className="field">
        <label className="settings-field-label" htmlFor={nameId}>
          {message("graph.graphName")}
        </label>
        <Input
          id={nameId}
          aria-label={message("graph.graphName")}
          value={draftName ?? authoritativeName}
          disabled={repositoryId !== LOCAL_REPOSITORY_ID}
          data-testid="settings-graph-name"

          onChange={(event) => setDraftName(event.target.value)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter") {
              event.preventDefault();
              event.currentTarget.blur();
            } else if (event.key === "Escape" && draftName !== null) {
              event.preventDefault();
              event.stopPropagation();
              setDraftName(null);
            }
          }}
          onBlur={() => {
            const next = draftName?.trim();
            if (next) renameGraph(repositoryId, graphId, next);
            setDraftName(null);
          }}
        />
      </div>
      {repositoryId !== LOCAL_REPOSITORY_ID && <p>{message("settings.graphNameRemote")}</p>}
      <dl className="settings-grid">
        <div>
          <dt>{message("settings.saveState")}</dt>
          <dd data-testid="settings-save-state">
            {state.save.kind === "saved"
              ? message("settings.saveStateSaved")
              : state.save.kind === "saving"
                ? message("settings.saveStateSaving")
                : message("settings.saveStateUnsaved")}
          </dd>
        </div>
        <div>
          <dt>{message("settings.graphId")}</dt>
          <dd>
            <button type="button" aria-label={message("settings.graphId")} onClick={copyGraphId}>
              <span aria-live="polite">{copied ? message("common.copied") : graphId}</span>
              {copied ? <CheckIcon aria-hidden /> : <CopyIcon aria-hidden />}
            </button>
          </dd>
        </div>
      </dl>
      {state.recovery && state.recovery.quarantined_records.length > 0 && (
        <Callout tone="danger">
          {message("settings.quarantined", {
            records: state.recovery.quarantined_records.join(", "),
          })}
        </Callout>
      )}
    </section>
  );
}
