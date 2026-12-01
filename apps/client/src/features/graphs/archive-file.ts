// A `.neoseq` copy as a file the browser saves.

const ARCHIVE_TYPE = "application/vnd.neoseq.graph+zip";

/** A file name the common file systems accept, from a graph's display name. */
export function safeFilename(value: string): string {
  const cleaned = value
    .trim()
    .replace(/[\\/:*?"<>|]+/gu, "-")
    .replace(/\s+/gu, " ");
  return cleaned || "graph";
}

export function downloadArchive(bytes: ArrayBuffer, graphName: string): void {
  const blob = new Blob([bytes], { type: ARCHIVE_TYPE });
  const href = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = href;
  anchor.download = `${safeFilename(graphName)}.neoseq`;
  anchor.click();
  window.setTimeout(() => URL.revokeObjectURL(href), 0);
}
