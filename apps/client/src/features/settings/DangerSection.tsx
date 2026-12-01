import { useRef, useState } from "react";
import { useNavigate } from "react-router";
import { graphConnection, graphName } from "../../core-port/directory";
import { LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { readAuthSession } from "../../sync/auth";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import { DeleteGraphDialog } from "../graphs/DeleteGraphDialog";
import { useSession, useSessionSelector } from "../shell/session-context";

/** The open graph's irreversible acts: deleting it here, and deleting it from its server. */
export function DangerSection({
  repositoryId,
  graphId,
}: {
  repositoryId: string;
  graphId: string;
}) {
  const navigate = useNavigate();
  const session = useSession();
  const { message } = useI18n();
  const [confirmDelete, setConfirmDelete] = useState<"device" | "server" | null>(null);
  const deleteButtonRef = useRef<HTMLButtonElement>(null);
  const serverDeleteButtonRef = useRef<HTMLButtonElement>(null);
  const deleteStarted = useRef(false);
  // Another tab holds the graph; deleting needs it closed there first.
  const leased = useSessionSelector((state) => state.readonlyReason === "lease");
  const local = repositoryId === LOCAL_REPOSITORY_ID;
  const connection = graphConnection(repositoryId, graphId);
  const server = confirmDelete === "server";

  const closeConfirmation = () => {
    setConfirmDelete(null);
    // Once deletion has retired the owning session, the old graph surface is
    // no longer a safe place to return to, whether the storage deletion
    // succeeded or the user abandons a failed attempt.
    if (deleteStarted.current) navigate("/");
  };

  return (
    <section className="settings-section">
      {/* Each irreversible act is one row: what it does on the left, the act on
          the right. The confirmation names the graph again before anything goes. */}
      <div className="settings-danger">
        <div className="settings-danger-action">
          <div className="settings-danger-text">
            <h3>{message(local ? "graph.deleteTitle" : "graph.removeReplicaTitle")}</h3>
            <p>
              {message(local ? "settings.deleteDescription" : "settings.removeReplicaDescription")}
            </p>
          </div>
          <Button
            ref={deleteButtonRef}
            variant="destructive"
            data-testid="settings-delete-graph"
            disabled={leased}
            onClick={() => setConfirmDelete("device")}
          >
            {message(local ? "settings.deleteGraph" : "settings.removeReplica")}
          </Button>
        </div>
        {connection?.role === "owner" && (
          <div className="settings-danger-action">
            <div className="settings-danger-text">
              <h3>{message("graph.deleteServerTitle")}</h3>
              <p>{message("settings.deleteServerDescription")}</p>
            </div>
            <Button
              ref={serverDeleteButtonRef}
              variant="destructive"
              data-testid="settings-delete-server-graph"
              disabled={leased || !readAuthSession(repositoryId)}
              onClick={() => setConfirmDelete("server")}
            >
              {message("settings.deleteGraph")}
            </Button>
          </div>
        )}
      </div>
      {confirmDelete && (
        <DeleteGraphDialog
          repositoryId={repositoryId}
          graphId={graphId}
          name={graphName(repositoryId, graphId)}
          local={local}
          server={server}
          testId="settings-confirm-delete"
          returnFocus={() => (server ? serverDeleteButtonRef.current : deleteButtonRef.current)}
          // Release the current graph's lease first, then perform the same
          // durable deletion the graph picker uses. The confirmation stays
          // pending across both and closes only after success.
          beforeLocalDelete={async () => {
            deleteStarted.current = true;
            await session.close();
          }}
          onClose={closeConfirmation}
        />
      )}
    </section>
  );
}
