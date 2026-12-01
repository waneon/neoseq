// Component tests run the browser's own graph runtime (src/graph-runtime) over
// the real Rust/Wasm core, with an in-memory repository in place of IndexedDB.
// This port only stands in for the Worker boundary and adds the fault and
// query-answer injection a test asks for.

import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { initSync } from "../../src/wasm/neoseq_core.js";
import type {
  BuiltResultColumn,
  CatalogQueryResult,
  CloseGraphRequest,
  CloseGraphResponse,
  CorePortError,
  ExecuteRequest,
  ExecuteResponse,
  OpenGraphRequest,
  OpenGraphResponse,
  QueryRequest,
  QueryResponse,
  QueryResult,
  ReadOutlineRequest,
  ReadOutlineResponse,
  ReadRequest,
  ReadResponse,
  SubscribeRequest,
  SubscribeResponse,
} from "../../src/generated/core-port";
import { CorePortFailure, type SavedReceipt, type RemoteReceipt } from "../../src/core-port/port";
import type { Command } from "../../src/core-port/commands";
import type { SessionPort } from "../../src/core-port/session";
import { steppedClock } from "../../src/graph-runtime/clock";
import { normalizeError } from "../../src/graph-runtime/errors";
import { GraphRuntimeHost } from "../../src/graph-runtime/host";
import { MemoryGraphRepository, MemoryGraphStore } from "../../src/graph-runtime/memory-repository";
import { StorageError } from "../../src/graph-runtime/repository";
import type { GraphRuntime } from "../../src/graph-runtime/runtime";

export { MemoryGraphStore };

// `wasm-bindgen --target web` defaults to fetch, which cannot read a file URL
// in Node. Vitest loads the same generated module synchronously from its bytes.
// initSync is idempotent within each Vitest worker.
const wasmCandidates = [
  resolve(process.cwd(), "src/wasm/neoseq_core_bg.wasm"),
  resolve(process.cwd(), "apps/client/src/wasm/neoseq_core_bg.wasm"),
];
const wasmPath = wasmCandidates.find(existsSync);
if (!wasmPath) throw new Error("Wasm test binding is missing; run the wasm:build-dev task");
initSync({
  module: readFileSync(wasmPath),
});

function clone<T>(value: T): T {
  return structuredClone(value);
}

/**
 * An injected answer. A fixture names a built column by its source; the port
 * reads that source's semantics from the real core, so a test never restates
 * how a field is typed or ordered.
 */
export type QueryResultFixture =
  | Exclude<QueryResult, { kind: "built" }>
  | (Omit<Extract<QueryResult, { kind: "built" }>, "columns"> & {
      columns: (Omit<BuiltResultColumn, "semantics"> & Partial<BuiltResultColumn>)[];
    });

/**
 * One simulated tab: a runtime host of its own over a shared store, as each
 * browser tab runs its own Worker over one IndexedDB database.
 */
export class WasmTestPort implements SessionPort {
  private readonly host: GraphRuntimeHost;
  private handle: string | null = null;
  private saveFault: CorePortError | null = null;

  /** Answers every question in place of the core. The vocabulary still comes from it. */
  queryResult: QueryResultFixture | null = null;
  queryFailure: CorePortError | null = null;
  /** The questions asked, without the vocabulary reads surfaces make beside them. */
  readonly queryRequests: QueryRequest[] = [];
  catalogRequests = 0;

  /** Optional pre-dispatch barrier/observer for deterministic ordering tests. */
  beforeExecute: ((command: Command) => void | Promise<void>) | null = null;

  constructor(store = new MemoryGraphStore()) {
    const repository = new MemoryGraphRepository(store, {
      before: (operation) => {
        const fault = this.saveFault;
        if (operation !== "append" || !fault) return;
        this.saveFault = null;
        throw new StorageError(fault.code, fault.message, fault.retryable);
      },
    });
    this.host = new GraphRuntimeHost({ repository: () => repository, clock: steppedClock() });
  }

  /** Set to reject the next append to storage, after the core has applied the
   * command; the runtime then holds the exact bytes until a retry. */
  get failNextSave(): CorePortError | null {
    return this.saveFault;
  }

  set failNextSave(fault: CorePortError | null) {
    this.saveFault = fault;
  }

  get graphHandle(): string {
    return this.requireHandle();
  }

  async openGraph(request: OpenGraphRequest): Promise<OpenGraphResponse> {
    return this.call(async () => {
      const opened = await this.host.open(request);
      this.handle = opened.graph_handle;
      const capabilities = await this.host.run(opened.graph_handle, (runtime) =>
        runtime.capabilities(),
      );
      return { ...opened, capabilities };
    });
  }

  async execute(request: ExecuteRequest): Promise<ExecuteResponse> {
    return this.call(async () => {
      await this.beforeExecute?.(request.command.command);
      return this.host.run(request.graph_handle, (runtime) => runtime.execute(request));
    });
  }

  async read(request: ReadRequest): Promise<ReadResponse> {
    return this.call(() => this.host.run(request.graph_handle, (runtime) => runtime.read()));
  }

  async readOutline(request: ReadOutlineRequest): Promise<ReadOutlineResponse> {
    return this.call(() =>
      this.host.run(request.graph_handle, (runtime) => runtime.readOutline(request)),
    );
  }

  async query(request: QueryRequest): Promise<QueryResponse> {
    return this.call(() =>
      this.host.run(request.graph_handle, (runtime) => {
        runtime.requireClean("retry pending update before querying");
        if (request.query.kind === "catalog") {
          this.catalogRequests += 1;
        } else {
          this.queryRequests.push(clone(request));
          if (this.queryFailure) throw new CorePortFailure(this.queryFailure);
          if (this.queryResult) {
            return {
              result: this.completeFixture(runtime, request.query, clone(this.queryResult)),
            };
          }
        }
        return runtime.query(request);
      }),
    );
  }

  /**
   * Fills what an injected answer leaves to the core: each column's semantics
   * and, when the question asks for order fields, the values the core projects
   * for the answer's own subjects.
   */
  private completeFixture(
    runtime: GraphRuntime,
    query: QueryRequest["query"],
    fixture: QueryResultFixture,
  ): QueryResult {
    if (fixture.kind !== "built") return fixture;
    const catalog = JSON.parse(
      runtime.core.queryJson(JSON.stringify({ kind: "catalog" })),
    ) as CatalogQueryResult;
    const columns = catalog.vocabulary.find((entry) => entry.subject === fixture.subject)?.columns;
    let projected: Extract<QueryResult, { kind: "built" }> | null = null;
    if (query.kind === "built" && query.order_fields?.length) {
      const everything = {
        ...query,
        plan: {
          ...query.plan,
          subject: fixture.subject,
          where: { id: "all", kind: "group", match: "all", children: [] },
          limit: 1000,
        },
      };
      projected = JSON.parse(runtime.core.queryJson(JSON.stringify(everything)));
    }
    const projectedFields = new Map(
      (projected?.rows ?? []).map((row) => [JSON.stringify(row.subject), row.fields ?? {}]),
    );
    return {
      ...fixture,
      ...(projected ? { fields: projected.fields } : {}),
      rows: projected
        ? fixture.rows.map((row) => ({
            ...row,
            fields: projectedFields.get(JSON.stringify(row.subject)) ?? {},
          }))
        : fixture.rows,
      columns: fixture.columns.map((column) => {
        if (column.semantics) return column as BuiltResultColumn;
        const known = columns?.find(
          (item) => JSON.stringify(item.source) === JSON.stringify(column.source),
        );
        if (!known) throw new Error(`fixture column ${column.id} has no ${fixture.subject} source`);
        return { ...column, semantics: known.semantics };
      }),
    };
  }

  async subscribe(request: SubscribeRequest): Promise<SubscribeResponse> {
    return this.call(() =>
      this.host.run(request.graph_handle, (runtime) => clone(runtime.subscribe(request))),
    );
  }

  async closeGraph(request: CloseGraphRequest): Promise<CloseGraphResponse> {
    return this.call(async () => {
      const closed = await this.host.close(request.graph_handle);
      if (this.handle === request.graph_handle) this.handle = null;
      return closed;
    });
  }

  async releaseGraph(graphHandle: string): Promise<void> {
    return this.call(async () => {
      await this.host.release(graphHandle);
      if (this.handle === graphHandle) this.handle = null;
    });
  }

  /** The open graph's current document, for building a simulated peer. */
  exportSnapshot(): Uint8Array<ArrayBuffer> {
    return new Uint8Array(this.host.peek(this.requireHandle()).core.exportSnapshot());
  }

  async importRemote(graphHandle: string, bytes: number[] | ArrayBuffer): Promise<RemoteReceipt> {
    return this.call(() =>
      this.host.run(graphHandle, (runtime) => runtime.importRemote(new Uint8Array(bytes))),
    );
  }

  async retryPending(graphHandle: string): Promise<SavedReceipt> {
    return this.call(() => this.host.run(graphHandle, (runtime) => runtime.retryPending()));
  }

  terminate(): void {
    this.host.dispose();
    this.handle = null;
  }

  private requireHandle(): string {
    if (!this.handle) {
      throw new CorePortFailure({
        code: "graph_not_open",
        message: "graph is not open",
        retryable: false,
      });
    }
    return this.handle;
  }

  /** Errors cross this port as they cross the Worker: as CorePort errors. */
  private async call<T>(operation: () => Promise<T>): Promise<T> {
    try {
      return await operation();
    } catch (error) {
      if (error instanceof CorePortFailure) throw error;
      throw new CorePortFailure(normalizeError(error));
    }
  }
}

/** Convenience: an already-open session backed by the real Wasm core. */
export async function openWasmSession(graphId = "test-graph", store = new MemoryGraphStore()) {
  const { GraphSession } = await import("../../src/core-port/session");
  const port = new WasmTestPort(store);
  const session = new GraphSession(graphId, port);
  await session.open();
  return { session, port, graphHandle: port.graphHandle };
}
