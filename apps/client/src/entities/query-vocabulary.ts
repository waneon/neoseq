// The builder's vocabulary, as the Rust core declares it.
//
// Which fields a subject has, what type a field resolves to, which operators it
// admits, and how its values order are facts about the graph's data. The core
// answers them from its property catalog; this module only indexes that answer
// and decides presentation: which of those fields a generic surface offers.

import type {
  CatalogProperty,
  CatalogQueryResult,
  FieldSemantics,
  PlanColumnSource,
  PlanField,
  PlanSubject,
  VocabularyColumn,
  VocabularyField,
} from "../generated/core-port";
import { FAVOURITE_ORDER_KEY } from "./favourites";
import { isGenericProperty } from "./properties";

/** Stable identity shared by the condition picker and saved list ordering. */
export type QueryFieldId = Exclude<PlanField["kind"], "property"> | `property:${string}`;

export function queryFieldId(field: PlanField): QueryFieldId {
  return field.kind === "property" ? `property:${field.key}` : field.kind;
}

const FIELD_KINDS = new Set<string>(["content", "tag", "page", "ancestor", "sibling_index"]);

/** The field a saved list order names, or nothing for an id this build cannot read. */
export function fieldFromId(id: string): PlanField | null {
  if (id.startsWith("property:")) return { kind: "property", key: id.slice("property:".length) };
  return FIELD_KINDS.has(id) ? ({ kind: id } as PlanField) : null;
}

/**
 * A column source as one string: the identity a control toggles by. Two
 * sources that name the same field give the same key.
 */
export function columnSourceKey(source: PlanColumnSource): string {
  return source.kind === "property" ? `property:${source.key}` : source.kind;
}

export interface QueryVocabulary {
  /** Every key the graph stores, with the types its values have. */
  readonly properties: readonly CatalogProperty[];
  /** Every field `subject` has. */
  fields(subject: PlanSubject): readonly VocabularyField[];
  /** Every column `subject` may show. */
  columns(subject: PlanSubject): readonly VocabularyColumn[];
  /** What `field` means on `subject`, or nothing when the subject lacks it. */
  field(subject: PlanSubject, field: PlanField): FieldSemantics | undefined;
}

export const EMPTY_VOCABULARY: QueryVocabulary = {
  properties: [],
  fields: () => [],
  columns: () => [],
  field: () => undefined,
};

export function queryVocabulary(catalog: CatalogQueryResult): QueryVocabulary {
  const bySubject = new Map(
    catalog.vocabulary.map((entry) => [
      entry.subject,
      {
        entry,
        fields: new Map(entry.fields.map((item) => [queryFieldId(item.field), item.semantics])),
      },
    ]),
  );
  return {
    properties: catalog.properties,
    fields: (subject) => bySubject.get(subject)?.entry.fields ?? [],
    columns: (subject) => bySubject.get(subject)?.entry.columns ?? [],
    field: (subject, field) => bySubject.get(subject)?.fields.get(queryFieldId(field)),
  };
}

/** A property a generic surface may offer: not a feature's private bookkeeping. */
function offered(key: string): boolean {
  return isGenericProperty(key) && key !== FAVOURITE_ORDER_KEY;
}

/**
 * The fields a builder offers for `subject`: its own fields, then the graph's
 * reader-facing properties. List ordering offers the same list, so a field can
 * never be filterable but absent from the sort control.
 */
export function offeredFields(vocabulary: QueryVocabulary, subject: PlanSubject): PlanField[] {
  return vocabulary
    .fields(subject)
    .map((item) => item.field)
    .filter((field) => field.kind !== "property" || isGenericProperty(field.key));
}

/**
 * Everything a table of `subject` could show, in the order a reader meets it.
 * A row's own identity, its parent, and its sibling index are query inputs
 * rather than columns a reader reads.
 */
export function offeredColumnSources(
  vocabulary: QueryVocabulary,
  subject: PlanSubject,
): PlanColumnSource[] {
  return vocabulary
    .columns(subject)
    .map((item) => item.source)
    .filter(isDisplayColumnSource);
}

/** Whether the columns panel may offer this source. */
export function isDisplayColumnSource(source: PlanColumnSource): boolean {
  if (source.kind === "subject" || source.kind === "parent" || source.kind === "sibling_index") {
    return false;
  }
  return source.kind !== "property" || offered(source.key);
}
