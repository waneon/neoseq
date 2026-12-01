// Deleting a graph, from the graph picker or from a graph's own settings.
//
// Three acts share one confirmation: deleting a local graph, removing this
// browser's copy of a remote graph, and deleting a remote graph from its server
// (and then this browser's copy). The server step happens once: a retry after
// the local step failed does not ask the server again.

import { useRef } from "react";
import { deleteGraph } from "../../core-port/directory";
import { findRepository } from "../../repositories/directory";
import { deleteRemoteGraph, RemoteApiError } from "../../sync/api";
import { readAuthSession } from "../../sync/auth";
import { ConfirmDialog } from "../../ui/components";
import { useI18n } from "../../i18n";
import { useNotify } from "../notify/context";

export interface DeletionCopy {
  title: "graph.deleteServerTitle" | "graph.deleteTitle" | "graph.removeReplicaTitle";
  confirm: "common.deleteForever" | "graph.removeReplicaAction";
  body: "graph.deleteServerConfirm" | "graph.deleteConfirm" | "graph.removeReplicaConfirm";
}

/** What the confirmation says for each act. Only removing a replica is not forever. */
export function deletionCopy({ local, server }: { local: boolean; server: boolean }): DeletionCopy {
  if (server) {
    return {
      title: "graph.deleteServerTitle",
      confirm: "common.deleteForever",
      body: "graph.deleteServerConfirm",
    };
  }
  return local
    ? { title: "graph.deleteTitle", confirm: "common.deleteForever", body: "graph.deleteConfirm" }
    : {
        title: "graph.removeReplicaTitle",
        confirm: "graph.removeReplicaAction",
        body: "graph.removeReplicaConfirm",
      };
}

export function DeleteGraphDialog({
  repositoryId,
  graphId,
  name,
  local,
  server = false,
  testId,
  returnFocus,
  beforeLocalDelete,
  onClose,
  onDeleted,
}: {
  repositoryId: string;
  graphId: string;
  name: string;
  local: boolean;
  /** Delete the graph from its server too. */
  server?: boolean;
  testId: string;
  returnFocus: () => HTMLElement | null;
  /** Runs after any server deletion and before this browser's copy goes. */
  beforeLocalDelete?: () => Promise<void>;
  onClose: () => void;
  onDeleted?: () => void;
}) {
  const { message } = useI18n();
  const notify = useNotify();
  const serverDeleted = useRef(false);
  const copy = deletionCopy({ local, server });

  return (
    <ConfirmDialog
      title={message(copy.title)}
      cancelLabel={message("common.cancel")}
      confirmLabel={message(copy.confirm)}
      testId={testId}
      returnFocus={returnFocus}
      onClose={onClose}
      onConfirm={async () => {
        if (server && !serverDeleted.current) {
          const repository = findRepository(repositoryId);
          const auth = readAuthSession(repositoryId);
          if (repository?.kind !== "remote" || !auth) {
            throw new RemoteApiError(401, "sign in required");
          }
          await deleteRemoteGraph(repository.origin, auth, graphId);
          serverDeleted.current = true;
        }
        await beforeLocalDelete?.();
        await deleteGraph(repositoryId, graphId);
        onDeleted?.();
      }}
      onConfirmError={(cause) => notify.failure(message("failure.deleteGraph", { name }), cause)}
    >
      {message(copy.body, { name })}
    </ConfirmDialog>
  );
}
