// What the command palette finds beyond its fixed catalog: a date typed as a
// journal day, a page to create when nothing matches, and blocks by their text.

import type { GraphSnapshot } from "../../core-port/snapshot";
import { useCallback } from "react";
import { useNavigate } from "react-router";
import { CalendarDaysIcon, PlusIcon, TextIcon } from "lucide-react";
import { GraphSession } from "../../core-port/session";
import { findTag, journalDate, pageTitle } from "../../core-port/snapshot";
import { graphPath } from "../graphs/routing";
import { useToday } from "../time/use-local-clock";
import { canonicalEntityName, namedDocuments } from "../../entities/names";
import type { RdfTerm } from "../../generated/core-port";
import type { Command as PaletteCommand } from "../commands/registry";
import { useI18n } from "../../i18n";
import { useHistoryActions } from "../history/context";

export function usePaletteSources({
  session,
  snapshot,
  repositoryId,
  graphId,
  readonly,
  createPage,
}: {
  session: GraphSession;
  snapshot: GraphSnapshot;
  repositoryId: string;
  graphId: string;
  readonly: boolean;
  createPage: (title?: string) => Promise<void>;
}) {
  const navigate = useNavigate();
  const history = useHistoryActions();
  const { message, temporal, formatJournalDate } = useI18n();
  const today = useToday();
  // Query-dependent rows: a date the user typed, and — when nothing matches — a
  // page to create, so the list is never a dead end.
  const dynamic = useCallback(
    (query: string): PaletteCommand[] => {
      if (query.length === 0) return [];
      const rows: PaletteCommand[] = [];
      const dateResult = temporal.parseDate(query, { today });
      const date = dateResult.kind === "match" ? dateResult.value : null;
      if (date) {
        rows.push({
          id: `journal-${date}`,
          group: "Journal",
          label: formatJournalDate(date),
          hint: date === today ? message("commands.hintToday") : message("commands.hintJournal"),
          icon: <CalendarDaysIcon aria-hidden />,
          pointerRoute: message("shortcuts.nextPrevDayRoute"),
          run: () => navigate(graphPath(repositoryId, graphId, `journal/${date}`)),
        });
      }
      const exists = namedDocuments(snapshot).some(
        (entry) =>
          !entry.deleted && canonicalEntityName(entry.title) === canonicalEntityName(query),
      );
      if (!date && !exists && !readonly) {
        rows.push({
          id: "create-page",
          group: "Pages",
          label: message("commands.createPage", { title: query }),
          icon: <PlusIcon aria-hidden />,
          pointerRoute: message("shortcuts.newPageRoute"),
          run: () => createPage(query),
        });
      }
      return rows;
    },
    [
      createPage,
      snapshot,
      formatJournalDate,
      graphId,
      message,
      navigate,
      readonly,
      repositoryId,
      temporal,
      today,
    ],
  );

  // Page and tag names are already matched by the palette's own catalog, so
  // the graph search contributes the blocks, each placed by its document.
  const searchGraph = useCallback(
    async (needle: string, signal: AbortSignal): Promise<PaletteCommand[]> => {
      const result = await session.query(
        {
          kind: "raw_sparql",
          language: "sparql-1.1/neoseq-v1",
          source: `PREFIX neo: <urn:neoseq:vocab:v1:>
SELECT ?entity ?content ?owner WHERE {
  ?entity a neo:Block; neo:content ?content.
  OPTIONAL { ?entity neo:owner ?owner }
  FILTER(neo:matchesText(?content, ?needle))
} ORDER BY ?content LIMIT 20`,
          bindings: {
            needle: {
              kind: "literal",
              value: needle,
              datatype: "http://www.w3.org/2001/XMLSchema#string",
            },
          },
        },
        signal,
      );
      if (result.kind !== "select") return [];
      const placeName = (owner: { kind: string; id: string }): string => {
        if (owner.kind === "tag") return `#${findTag(snapshot, owner.id)?.name ?? owner.id}`;
        const page = snapshot.pages.find((candidate) => candidate.id === owner.id);
        if (!page) return owner.id;
        const day = journalDate(page);
        return day ? formatJournalDate(day) : pageTitle(page);
      };
      return result.rows.flatMap((row, index) => {
        const entity = row.entity;
        const content = literalText(row.content);
        if (entity?.kind !== "iri" || !entity.entity) return [];
        const owner = row.owner?.kind === "iri" ? row.owner.entity : undefined;
        return [
          {
            id: `search-${index}-${entity.value}`,
            group: "Search" as const,
            label: content || entity.entity.id,
            hint: owner ? placeName(owner) : undefined,
            icon: <TextIcon aria-hidden />,
            pointerRoute: message("shell.search"),
            run: () => history.open(entity.entity!),
          },
        ];
      });
    },
    [formatJournalDate, history, message, session, snapshot],
  );

  return { today, dynamic, searchGraph };
}

function literalText(term: RdfTerm | undefined): string {
  return term?.kind === "literal" ? term.value : "";
}
