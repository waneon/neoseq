import type { ReadonlyReason } from "../../core-port/session";

// Three reasons a graph opens read-only, each with its own remedy. Saying
// "open in another tab" to a viewer would send them to close a tab that
// does not exist.
export const READONLY_COPY = {
  lease: { label: "shell.readonly", title: "shell.readonlyTitle", detail: "shell.readonlyDetail" },
  viewer: {
    label: "shell.readonlyViewer",
    title: "shell.readonlyViewerTitle",
    detail: "shell.readonlyViewerDetail",
  },
  awaiting_base: {
    label: "shell.readonlyAwaiting",
    title: "shell.readonlyAwaitingTitle",
    detail: "shell.readonlyAwaitingDetail",
  },
} as const satisfies Record<ReadonlyReason, unknown>;
