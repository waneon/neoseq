// Opens the graph an address names and closes it when the address moves on.

import { useEffect, useState } from "react";
import { useNavigate } from "react-router";
import { clearTestHook, createCoreWorker, injectStorageFault } from "virtual:neoseq-worker-factory";
import { GraphSession } from "../../core-port/session";
import { graphConnection, localGraphExists } from "../../core-port/directory";
import { findRepository, LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { useNotify } from "../notify/context";
import { useI18n } from "../../i18n";
import { useLatest } from "../../lib/react";

declare global {
  interface Window {
    __neoseqTest?: {
      injectStorageFault(fault: string): Promise<void>;
    };
  }
}

/**
 * The session for the graph at this address, or null while it opens. An
 * address for a graph this browser does not hold goes home.
 */
export function useGraphSession(repositoryId: string, graphId: string): GraphSession | null {
  const navigate = useNavigate();
  const notify = useNotify();
  const { message } = useI18n();
  const [createdSession, setCreatedSession] = useState<GraphSession | null>(null);
  const announceMissing = useLatest(() =>
    notify.show({ tone: "info", key: "graph-missing", title: message("graph.missing") }),
  );

  useEffect(() => {
    if (!findRepository(repositoryId)) {
      navigate("/", { replace: true });
      return;
    }
    let cancelled = false;
    let created: GraphSession | undefined;
    void (async () => {
      // Opening storage creates it, so an address for a graph this browser
      // does not hold (deleted, mistyped, from another device) goes home.
      if (repositoryId === LOCAL_REPOSITORY_ID && !(await localGraphExists(graphId))) {
        if (cancelled) return;
        announceMissing.current();
        navigate("/", { replace: true });
        return;
      }
      if (cancelled) return;
      const worker = createCoreWorker();
      if (cancelled) {
        worker.terminate();
        return;
      }
      created = new GraphSession(
        graphId,
        worker,
        graphConnection(repositoryId, graphId),
        repositoryId,
      );
      setCreatedSession(created);
      void created.open();
      const faultInjector = injectStorageFault;
      if (faultInjector) {
        window.__neoseqTest = {
          injectStorageFault: (fault: string) =>
            faultInjector(
              worker,
              repositoryId === LOCAL_REPOSITORY_ID
                ? `local:${graphId}`
                : `local:repository:${JSON.stringify([repositoryId, graphId])}`,
              fault,
            ),
        };
      }
    })();
    return () => {
      cancelled = true;
      clearTestHook();
      setCreatedSession((current) => (current === created ? null : current));
      void created?.close();
    };
  }, [announceMissing, graphId, navigate, repositoryId]);

  return createdSession?.graphId === graphId && createdSession.repositoryId === repositoryId
    ? createdSession
    : null;
}
