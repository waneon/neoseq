// The order in which a session's work reaches the core. Work runs one item at
// a time in two lanes: queued graph work (commands, remote imports, outline
// reads) runs before queued queries, so a slow query delays no edit queued
// after it. Each lane is first in, first out.

import { trackActivity } from "../lib/activity";

export type Lane = "graph" | "query";

type Job = () => Promise<void>;

export class JobQueue {
  private readonly lanes: Record<Lane, Job[]> = { graph: [], query: [] };
  private drained: Promise<void> = Promise.resolve();
  private draining = false;

  /**
   * Queues work and settles with its outcome. The work counts as application
   * activity until it settles; a failure does not stall the queue. Work whose
   * signal aborts while it waits is dropped and rejects with the abort reason.
   */
  run<T>(work: () => Promise<T>, lane: Lane = "graph", signal?: AbortSignal): Promise<T> {
    if (signal?.aborted) return Promise.reject(abortReason(signal));
    const run = new Promise<T>((resolve, reject) => {
      const jobs = this.lanes[lane];
      const drop = () => {
        const index = jobs.indexOf(job);
        if (index < 0) return;
        jobs.splice(index, 1);
        reject(abortReason(signal!));
      };
      const job: Job = () => {
        signal?.removeEventListener("abort", drop);
        return work().then(resolve, reject);
      };
      jobs.push(job);
      signal?.addEventListener("abort", drop, { once: true });
    });
    this.drain();
    return trackActivity(run);
  }

  /** Settles once every job queued so far, and any job they queue, has run. */
  idle(): Promise<void> {
    return this.drained;
  }

  private drain(): void {
    if (this.draining) return;
    this.draining = true;
    this.drained = (async () => {
      for (;;) {
        const job = this.lanes.graph.shift() ?? this.lanes.query.shift();
        if (!job) break;
        await job();
      }
      this.draining = false;
    })();
  }
}

function abortReason(signal: AbortSignal): unknown {
  return signal.reason ?? new DOMException("The operation was aborted.", "AbortError");
}
