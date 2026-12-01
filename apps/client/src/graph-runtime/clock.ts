/** The source of every timestamp the runtime stores or hands to the core. */
export interface Clock {
  now(): string;
}

export const wallClock: Clock = { now: () => new Date().toISOString() };

/** Deterministic time for tests: one second per reading, wrapping each minute. */
export function steppedClock(): Clock {
  let tick = 0;
  return { now: () => `2026-08-03T13:00:${String(tick++ % 60).padStart(2, "0")}Z` };
}
