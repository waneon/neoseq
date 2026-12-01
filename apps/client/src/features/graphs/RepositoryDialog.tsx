import { useState, type FormEvent } from "react";
import { listRemoteGraphs } from "../../sync/api";
import {
  createRepositoryId,
  normalizeServerOrigin,
  registerRemoteRepository,
  type RemoteRepository,
} from "../../repositories/directory";
import { clearAuthSession, signIn, signOut, writeAuthSession } from "../../sync/auth";
import { Callout, Dialog } from "../../ui/components";
import { Input } from "@/ui/shadcn/input";
import { Button } from "@/ui/shadcn/button";
import { Field, FieldDescription, FieldGroup, FieldLabel } from "@/ui/shadcn/field";
import { useI18n } from "../../i18n";
import type { AsyncRequestState } from "../../lib/async";
import { ACCOUNT_CHANGED, connectFailure } from "./connect-failure";

/** Connects a new server account, or signs an existing one in again. */
export function RepositoryDialog({
  repository,
  onClose,
  onConnected,
}: {
  repository?: RemoteRepository;
  onClose: () => void;
  onConnected: (repository: RemoteRepository) => void;
}) {
  const { message } = useI18n();
  const [serverUrl, setServerUrl] = useState(repository?.origin ?? window.location.origin);
  const [username, setUsername] = useState(repository?.username ?? "");
  const [password, setPassword] = useState("");
  const [persistent, setPersistent] = useState(true);
  const [request, setRequest] = useState<AsyncRequestState>({ status: "idle" });
  const busy = request.status === "busy";

  const describe = (error: unknown): string => {
    const failure = connectFailure(error, serverUrl, window.location.origin);
    switch (failure.kind) {
      case "url":
        return message(
          failure.mixedContent ? "repository.urlMixedContent" : "repository.urlInvalid",
        );
      case "credentials":
        return message("graph.signInFailed");
      case "unreachable":
        return message("repository.unreachable", { host: failure.host });
    }
  };

  const connect = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !username.trim() || !password) return;
    setRequest({ status: "busy" });
    const repositoryId = repository?.id ?? createRepositoryId();
    try {
      const origin = normalizeServerOrigin(serverUrl);
      const auth = await signIn(repositoryId, origin, username, password, persistent);
      if (repository && auth.principal !== repository.account_id) {
        signOut(repositoryId, origin);
        throw new Error(ACCOUNT_CHANGED);
      }
      await listRemoteGraphs(origin, auth);
      const connected = repository ?? registerRemoteRepository(repositoryId, origin, auth);
      if (connected.id !== repositoryId) {
        writeAuthSession(connected.id, auth);
        clearAuthSession(repositoryId);
      }
      onConnected(connected);
    } catch (error) {
      setRequest({ status: "failed", message: describe(error) });
    }
  };

  return (
    <Dialog
      title={message(repository ? "repository.reconnectTitle" : "startup.connectServer")}
      onClose={onClose}
      dismissible={!busy}
    >
      <p className="dialog-lede">{message("repository.addDetail")}</p>
      {request.status === "failed" && <Callout tone="danger">{request.message}</Callout>}
      <form aria-busy={busy} onSubmit={(event) => void connect(event)}>
        <FieldGroup>
          <Field>
            <FieldLabel htmlFor="repository-server-url">{message("graph.serverUrl")}</FieldLabel>
            <Input
              id="repository-server-url"
              type="url"
              value={serverUrl}
              disabled={busy || Boolean(repository)}
              onChange={(event) => setServerUrl(event.target.value)}
            />
            <FieldDescription>{message("repository.urlDetail")}</FieldDescription>
          </Field>
          <Field>
            <FieldLabel htmlFor="repository-username">{message("graph.username")}</FieldLabel>
            <Input
              id="repository-username"
              autoComplete="username"
              value={username}
              disabled={busy || Boolean(repository)}
              onChange={(event) => setUsername(event.target.value)}
            />
          </Field>
          <Field>
            <FieldLabel htmlFor="repository-password">{message("graph.password")}</FieldLabel>
            <Input
              id="repository-password"
              type="password"
              autoComplete="current-password"
              disabled={busy}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
            <FieldDescription>{message("repository.passwordDetail")}</FieldDescription>
          </Field>
          <Field className="repository-session-field">
            <FieldLabel htmlFor="repository-persistent-session">
              <input
                id="repository-persistent-session"
                type="checkbox"
                disabled={busy}
                checked={persistent}
                onChange={(event) => setPersistent(event.target.checked)}
              />
              <span>{message("repository.keepSignedIn")}</span>
            </FieldLabel>
            <FieldDescription>{message("repository.keepSignedInDetail")}</FieldDescription>
          </Field>
        </FieldGroup>
        <div className="dialog-actions">
          <Button variant="secondary" onClick={onClose} disabled={busy}>
            {message("common.cancel")}
          </Button>
          <Button type="submit" disabled={busy || !username.trim() || !password}>
            {message("graph.signIn")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
