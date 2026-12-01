// What the graph picker does to the graphs in a repository: open one, create
// one, import a `.neoseq` copy as a new one, and export a copy.

import { useState } from "react";
import { useNavigate } from "react-router";
import {
  exportGraphArchive,
  installPreparedGraph,
  prepareGraphArchive,
  registerGraph,
  registerRemoteGraph,
  type GraphSummary,
} from "../../core-port/directory";
import type { RemoteRepository, Repository } from "../../repositories/directory";
import { createRemoteGraph, createSeededRemoteGraph } from "../../sync/api";
import { readAuthSession } from "../../sync/auth";
import { randomUUID } from "@/lib/crypto";
import { useI18n } from "../../i18n";
import { useNotify } from "../notify/context";
import { downloadArchive } from "./archive-file";
import { graphPath } from "./routing";

export interface GraphLibrary {
  creating: boolean;
  importing: boolean;
  /** The graph whose copy is being written, if any. */
  exporting: string | null;
  open(graph: GraphSummary): void;
  /**
   * Creates a graph named `name` in `repository` and opens it. Resolves to the
   * remote repository that needs a sign-in first, or `null`.
   */
  create(repository: Repository, name: string): Promise<RemoteRepository | null>;
  importArchive(repository: Repository, file: File): Promise<void>;
  exportCopy(graph: GraphSummary): void;
}

export function useGraphLibrary(): GraphLibrary {
  const { message } = useI18n();
  const notify = useNotify();
  const navigate = useNavigate();
  const [creating, setCreating] = useState(false);
  const [importing, setImporting] = useState(false);
  const [exporting, setExporting] = useState<string | null>(null);

  const open = (graph: GraphSummary) => {
    if (graph.kind === "remote") {
      registerRemoteGraph(graph.repository_id, graph.id, graph.name, graph.created_at, {
        role: graph.role,
        status: graph.status,
      });
    }
    navigate(graphPath(graph.repository_id, graph.id));
  };

  const create = async (repository: Repository, name: string) => {
    if (importing || creating) return null;
    if (repository.kind === "local") {
      open(registerGraph(name));
      return null;
    }
    const auth = readAuthSession(repository.id);
    if (!auth) return repository;
    setCreating(true);
    try {
      const { graph_id } = await createRemoteGraph(repository.origin, auth, name);
      open(
        registerRemoteGraph(repository.id, graph_id, name, new Date().toISOString(), {
          role: "owner",
          status: "active",
        }),
      );
    } catch (cause) {
      notify.failure(message("graph.createRemoteFailed"), cause);
    } finally {
      setCreating(false);
    }
    return null;
  };

  const importArchive = async (repository: Repository, file: File) => {
    setImporting(true);
    const graphId = `g-${randomUUID()}`;
    try {
      const bytes = await file.arrayBuffer();
      const prepared = await prepareGraphArchive(
        bytes,
        message("graph.importedName"),
        repository.id,
        graphId,
      );
      let ready;
      if (repository.kind === "remote") {
        const auth = readAuthSession(repository.id);
        if (!auth) throw new Error("remote authentication required");
        const created = await createSeededRemoteGraph(
          repository.origin,
          auth,
          graphId,
          prepared.name,
          prepared.checkpoint,
          prepared.checkpoint_checksum,
        );
        if (created.checkpoint_checksum !== prepared.checkpoint_checksum) {
          throw new Error("remote checkpoint checksum mismatch");
        }
        ready = await installPreparedGraph(prepared, {
          history_epoch: created.history_epoch,
          role: "owner",
          status: "active",
        });
      } else {
        ready = await installPreparedGraph(prepared);
      }
      open(ready);
    } catch (cause) {
      notify.failure(message("failure.importGraph"), cause);
    } finally {
      setImporting(false);
    }
  };

  const exportCopy = (graph: GraphSummary) => {
    setExporting(graph.id);
    void exportGraphArchive(graph.repository_id, graph.id, graph.name)
      .then((bytes) => downloadArchive(bytes, graph.name))
      .catch((cause: unknown) =>
        notify.failure(message("failure.exportGraph", { name: graph.name }), cause),
      )
      .finally(() => setExporting(null));
  };

  return { creating, importing, exporting, open, create, importArchive, exportCopy };
}
