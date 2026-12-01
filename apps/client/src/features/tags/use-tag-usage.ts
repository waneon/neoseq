// How many things carry each tag, from the derived index.

import { useEffect, useMemo } from "react";
import { useSession, useSessionSelector } from "../shell/session-context";
import {
  queryExecutionSignature,
  queryExecutionStore,
  type AnswerFrame,
  useQueryExecution,
} from "../query/execution";

const USAGE_SOURCE = `PREFIX neo: <urn:neoseq:vocab:v1:>

SELECT ?tag (COUNT(DISTINCT ?node) AS ?uses) WHERE {
  ?node neo:tag ?tag .
}
GROUP BY ?tag`;
const USAGE_OWNER = "tags:usage";
const LANGUAGE = "sparql-1.1/neoseq-v1" as const;

/** One graph-wide count per tag id, read out of the usage query's rows. */
export function usageCounts(result: AnswerFrame["result"] | undefined): Map<string, number> {
  const counts = new Map<string, number>();
  if (result?.kind !== "select") return counts;
  for (const row of result.rows) {
    const tag = row.tag;
    const uses = row.uses;
    if (tag?.kind !== "iri" || tag.entity?.kind !== "tag" || uses?.kind !== "literal") continue;
    const count = Number.parseInt(uses.value, 10);
    if (Number.isFinite(count)) counts.set(tag.entity.id, count);
  }
  return counts;
}

/** Tag usage, rerun whenever the graph's canonical state moves. */
export function useTagUsage(): Map<string, number> {
  const session = useSession();
  const canonicalRevision = useSessionSelector((state) => state.canonicalRevision);
  const store = queryExecutionStore(session);
  const request = useMemo(
    () => ({ kind: "raw_sparql" as const, language: LANGUAGE, source: USAGE_SOURCE, bindings: {} }),
    [],
  );
  const signature = useMemo(() => queryExecutionSignature(request), [request]);
  const execution = useQueryExecution(store, USAGE_OWNER, signature, canonicalRevision);

  useEffect(() => {
    void store.run(USAGE_OWNER, signature, canonicalRevision, request);
  }, [canonicalRevision, request, signature, store]);

  return useMemo(() => usageCounts(execution.frame?.result), [execution.frame]);
}
