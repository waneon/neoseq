// The open graphs of one adapter (one Worker, or one component-test port) and
// the operations that need no open graph. Every request for one graph runs
// through that graph's mailbox, so the host orders them whatever the caller:
// a session's queue and its sync agent cannot interleave inside the runtime.

import type {
  CloseGraphResponse,
  GraphLocatorDto,
  OpenGraphRequest,
  OpenGraphResponse,
} from "../generated/core-port";
import type { GraphMetadata, ImportedGraphArchive, PreparedGraphArchive } from "../core-worker";
import type { Clock } from "./clock";
import {
  importArchive,
  installArchive,
  prepareArchive,
  type ArchiveInstall,
  type ArchiveSource,
} from "./archive";
import { failure } from "./errors";
import { Mailbox } from "./mailbox";
import { graphStorageKey, type GraphRepository } from "./repository";
import { GraphRuntime } from "./runtime";

export interface RuntimeEnvironment {
  /** A repository for one open graph or one graph-less operation. */
  repository(): GraphRepository;
  clock: Clock;
}

export class GraphRuntimeHost {
  private readonly runtimes = new Map<string, GraphRuntime>();
  /** Kept after close, so a reopen still queues behind earlier requests. */
  private readonly mailboxes = new Map<string, Mailbox>();

  constructor(private readonly environment: RuntimeEnvironment) {}

  async open(request: OpenGraphRequest): Promise<OpenGraphResponse> {
    const handle = handleFor(request.locator);
    return this.schedule(handle, async () => {
      if (this.runtimes.has(handle)) {
        throw failure("graph_already_open", "graph is already open", false);
      }
      const { runtime, opened } = await GraphRuntime.open(
        request,
        this.environment.repository(),
        this.environment.clock,
      );
      this.runtimes.set(handle, runtime);
      return { graph_handle: handle, ...opened };
    });
  }

  /** Runs a job against one open graph. */
  run<T>(handle: string, job: (runtime: GraphRuntime) => T | Promise<T>): Promise<T> {
    return this.schedule(handle, () => job(this.require(handle)));
  }

  close(handle: string): Promise<CloseGraphResponse> {
    return this.run(handle, async (runtime) => {
      const closed = await runtime.close();
      this.runtimes.delete(handle);
      return closed;
    });
  }

  release(handle: string): Promise<void> {
    return this.run(handle, (runtime) => {
      runtime.release();
      this.runtimes.delete(handle);
    });
  }

  /** The open runtime itself, for synchronous test inspection only. */
  peek(handle: string): GraphRuntime {
    return this.require(handle);
  }

  listGraphs(): Promise<GraphMetadata[]> {
    return this.environment.repository().allMetadata();
  }

  deleteGraph(locator: GraphLocatorDto): Promise<void> {
    const handle = handleFor(locator);
    return this.schedule(handle, async () => {
      if (this.runtimes.has(handle)) {
        throw failure("invalid_request", "close the graph before deleting it", false);
      }
      await this.environment.repository().deleteLocal(graphStorageKey(locator));
    });
  }

  prepareArchive(source: ArchiveSource): Promise<PreparedGraphArchive> {
    return prepareArchive(source, this.environment.clock);
  }

  installArchive(install: ArchiveInstall): Promise<void> {
    return installArchive(install, this.environment.repository());
  }

  importArchive(source: ArchiveSource): Promise<ImportedGraphArchive> {
    return importArchive(source, this.environment.repository(), this.environment.clock);
  }

  /** Frees every open core without maintenance, as terminating a Worker does. */
  dispose(): void {
    for (const runtime of this.runtimes.values()) runtime.release();
    this.runtimes.clear();
  }

  private require(handle: string): GraphRuntime {
    const runtime = this.runtimes.get(handle);
    if (!runtime) throw failure("graph_not_open", "graph handle is not open", false);
    return runtime;
  }

  private schedule<T>(handle: string, job: () => T | Promise<T>): Promise<T> {
    let mailbox = this.mailboxes.get(handle);
    if (!mailbox) {
      mailbox = new Mailbox();
      this.mailboxes.set(handle, mailbox);
    }
    return mailbox.run(job);
  }
}

function handleFor(locator: GraphLocatorDto): string {
  return `local:${graphStorageKey(locator)}`;
}
