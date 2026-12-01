/**
 * Runs jobs one at a time in arrival order. A failed job rejects only its own
 * caller; the next job still runs.
 */
export class Mailbox {
  private tail: Promise<unknown> = Promise.resolve();

  run<T>(job: () => T | Promise<T>): Promise<T> {
    const result = this.tail.then(job);
    this.tail = result.catch(() => undefined);
    return result;
  }
}
