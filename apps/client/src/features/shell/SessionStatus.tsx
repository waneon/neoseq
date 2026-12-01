// The save and collaboration slots of the top bar, bound to the open session.

import { useSession, useSessionSelector } from "./session-context";
import { SaveStatus } from "./SaveStatus";
import { CollaborationStatus } from "./CollaborationStatus";

export function SessionSaveStatus() {
  const session = useSession();
  const save = useSessionSelector((state) => state.save);
  return <SaveStatus save={save} onRetry={() => void session.retry()} />;
}

export function SessionCollaborationStatus() {
  const sync = useSessionSelector((state) => state.sync);
  const live = useSessionSelector((state) => state.live);
  return <CollaborationStatus sync={sync} live={live} />;
}
