import { useMemo } from "react";
import type { AuthoredQueryRequest } from "../../generated/core-port";
import {
  EMPTY_VOCABULARY,
  queryVocabulary,
  type QueryVocabulary,
} from "../../entities/query-vocabulary";
import { useQueryAnswer } from "./execution";

const CATALOG_REQUEST: AuthoredQueryRequest = { kind: "catalog" };
/** One shared execution per graph revision, however many surfaces ask. */
const CATALOG_KEY = "query-vocabulary";

/**
 * The graph's query vocabulary, kept current with the index. Every surface
 * shares one answer, and a newer revision keeps the last one on screen while
 * it is read again, so a builder never flickers back to an empty field list.
 */
export function useQueryVocabulary(): QueryVocabulary {
  const { frame } = useQueryAnswer(CATALOG_KEY, CATALOG_REQUEST);
  const result = frame?.result;
  return useMemo(
    () => (result?.kind === "catalog" ? queryVocabulary(result) : EMPTY_VOCABULARY),
    [result],
  );
}
