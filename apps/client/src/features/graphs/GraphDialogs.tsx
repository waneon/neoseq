import { useState } from "react";
import { CloudIcon, HardDriveIcon } from "lucide-react";
import { deleteGraph, listGraphs, renameGraph, type GraphSummary } from "../../core-port/directory";
import {
  removeRemoteRepository,
  repositoryLabel,
  type RemoteRepository,
  type Repository,
} from "../../repositories/directory";
import { signOut } from "../../sync/auth";
import { ConfirmDialog, Dialog } from "../../ui/components";
import { Input } from "@/ui/shadcn/input";
import { Button } from "@/ui/shadcn/button";
import { Field, FieldGroup, FieldLabel } from "@/ui/shadcn/field";
import { useI18n } from "../../i18n";
import { useNotify } from "../notify/context";

/** Names a new graph and says which repository it will live in. */
export function CreateGraphDialog({
  repository,
  creating,
  onCreate,
  onClose,
}: {
  repository: Repository;
  creating: boolean;
  onCreate: (name: string) => void;
  onClose: () => void;
}) {
  const { message } = useI18n();
  const [name, setName] = useState("");
  return (
    <Dialog title={message("startup.newGraph")} onClose={onClose} dismissible={!creating}>
      <form
        className="picker-create-form"
        onSubmit={(event) => {
          event.preventDefault();
          onCreate(name.trim() || message("graph.defaultName"));
        }}
        aria-busy={creating}
      >
        <FieldGroup>
          <Field>
            <FieldLabel htmlFor="new-graph-name">{message("graph.graphName")}</FieldLabel>
            <Input
              id="new-graph-name"
              placeholder={message("graph.nameExample")}
              aria-label={message("graph.newName")}
              value={name}
              disabled={creating}
              onChange={(event) => setName(event.target.value)}
              data-testid="new-graph-name"
            />
          </Field>
        </FieldGroup>
        <p className="picker-create-location">
          {repository.kind === "remote" ? <CloudIcon aria-hidden /> : <HardDriveIcon aria-hidden />}
          {message("startup.createLocation", {
            location: repositoryLabel(repository, message("startup.thisBrowser")),
          })}
        </p>
        <div className="dialog-actions">
          <Button variant="secondary" disabled={creating} onClick={onClose}>
            {message("common.cancel")}
          </Button>
          <Button type="submit" disabled={creating} data-testid="create-graph">
            {creating ? message("repository.creating") : message("common.create")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export function RenameGraphDialog({
  graph,
  onClose,
  onRenamed,
}: {
  graph: GraphSummary;
  onClose: () => void;
  onRenamed: () => void;
}) {
  const { message } = useI18n();
  const [name, setName] = useState(graph.name);
  return (
    <Dialog title={message("graph.rename")} onClose={onClose}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (name.trim()) {
            renameGraph(graph.repository_id, graph.id, name);
            onRenamed();
          }
        }}
      >
        <FieldGroup>
          <Field>
            <FieldLabel htmlFor="rename-graph-input">{message("graph.graphName")}</FieldLabel>
            <Input
              id="rename-graph-input"
              value={name}
              onChange={(event) => setName(event.target.value)}
              data-testid="rename-graph-name"
            />
          </Field>
        </FieldGroup>
        <div className="dialog-actions">
          <Button variant="secondary" onClick={onClose}>
            {message("common.cancel")}
          </Button>
          <Button type="submit" disabled={!name.trim()} data-testid="rename-graph-submit">
            {message("common.rename")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/** Forgets a server account: its cached copies first, then its session and its entry. */
export function ForgetRepositoryDialog({
  repository,
  onClose,
  onForgotten,
}: {
  repository: RemoteRepository;
  onClose: () => void;
  onForgotten: () => void;
}) {
  const { message } = useI18n();
  const notify = useNotify();
  const host = new URL(repository.origin).host;
  return (
    <ConfirmDialog
      title={message("repository.forgetTitle")}
      cancelLabel={message("common.cancel")}
      confirmLabel={message("repository.forgetAction")}
      testId="confirm-forget-repository"
      returnFocus={() =>
        document.querySelector<HTMLButtonElement>("[data-testid=repository-actions]")
      }
      onClose={onClose}
      onConfirm={async () => {
        // Replicas first: a directory entry that outlives its account is
        // recoverable by reconnecting, a replica without its directory is not.
        const replicas = (await listGraphs(repository.id)).filter((graph) => graph.cached);
        for (const replica of replicas) await deleteGraph(repository.id, replica.id);
        signOut(repository.id, repository.origin);
        removeRemoteRepository(repository.id);
        onForgotten();
      }}
      onConfirmError={(cause) =>
        notify.failure(message("failure.forgetRepository", { host }), cause)
      }
    >
      {message("repository.forgetConfirm", { account: repository.username, host })}
    </ConfirmDialog>
  );
}
