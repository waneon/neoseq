// What a query *says*, in the vocabulary the product already uses.
//
// A built plan is both the authoring representation and the CorePort input. Its
// generated SPARQL is a readable explanation artifact, never a
// second executable authority. Everything here is pure plan data and edits to
// it. What a field means (its type, operators, and order) is the Rust core's
// answer, carried in `FieldSemantics`; see `query-vocabulary.ts`.

import type {
  BuiltQueryPlan,
  FieldSemantics,
  PlanColumn,
  PlanColumnSource,
  PlanCondition,
  PlanField,
  PlanGroup,
  PlanMatch,
  PlanNode,
  PlanOperator,
  PlanSubject,
  PlanValue,
} from "../generated/core-port";
import { QUERY_PLAN_VERSION } from "../generated/core-port";
export {
  PLAN_ANY_OF_MAX,
  PLAN_LIMIT_MAX,
  PLAN_MAX_CONDITIONS,
  PLAN_MAX_DEPTH,
  QUERY_PLAN_VERSION,
} from "../generated/core-port";
export type {
  PlanColumn,
  PlanColumnSource,
  PlanCondition,
  PlanField,
  PlanGroup,
  PlanMatch,
  PlanNode,
  PlanOperator,
  PlanRelativeDate,
  PlanScalar,
  PlanSubject,
  PlanValue,
} from "../generated/core-port";
import { startingChoice } from "./tasks";

export const PLAN_SUBJECTS: PlanSubject[] = ["block", "page", "tag"];

export type PlanFieldKind = PlanField["kind"];

/** The generated CorePort contract is the cross-language plan grammar. */
export type QueryPlan = BuiltQueryPlan;

let sequence = 0;

/** Ids only have to be unique inside one plan, and stable while it is edited. */
function planId(prefix: string): string {
  sequence += 1;
  return `${prefix}${sequence.toString(36)}`;
}

export function emptyGroup(match: PlanMatch = "all"): PlanGroup {
  return { id: planId("g"), kind: "group", match, children: [] };
}

/**
 * The query a `/` command creates: every one of them, showing the one thing they
 * all have. It runs immediately, so the builder opens on a result rather than on
 * an empty frame.
 *
 * There is deliberately no identity column. Which thing a row *is* travels
 * beside the columns (the compiler always selects the subject), and the text
 * column is the route to it — a column of block ids would be a column nobody
 * reads.
 */
export function defaultPlan(subject: PlanSubject = "block"): QueryPlan {
  const columns: PlanColumn[] = [{ id: "text", source: { kind: "content" } }];
  if (subject === "block") columns.push({ id: "page", source: { kind: "page" } });
  return {
    version: QUERY_PLAN_VERSION,
    grain: "entity",
    subject,
    where: emptyGroup("all"),
    columns,
    limit: 100,
  };
}

/**
 * The query a tag opens on: everything the tag names, most recent structure
 * first. It is a plan like any other — seeded, not fixed — so a reader who wants
 * the pages carrying the tag rather than its blocks edits the same builder every
 * other query uses instead of asking for a second kind of query.
 */
export function tagPlan(tagId: string): QueryPlan {
  return {
    ...defaultPlan("block"),
    where: {
      id: planId("g"),
      kind: "group",
      match: "all",
      children: [
        {
          id: planId("c"),
          kind: "condition",
          field: { kind: "tag" },
          op: "equals",
          value: { type: "tag", value: tagId },
        },
      ],
    },
  };
}

// ── Operands ──────────────────────────────────────────────────────────────────

/** Operators that stand alone: the field's presence *is* the whole condition. */
export function operatorTakesValue(op: PlanOperator): boolean {
  return op !== "is_set" && op !== "is_empty" && op !== "is_true" && op !== "is_false";
}

export function operatorTakesRange(op: PlanOperator): boolean {
  return op === "between";
}

export function operatorTakesList(op: PlanOperator): boolean {
  return op === "any_of";
}

/**
 * What a condition starts on, in the shape the field's declared value kind
 * takes. A date starts *relative* (today, not the day the condition was
 * written) because that is what a saved query almost always means.
 */
export function defaultValueForField(
  field: PlanField,
  semantics: FieldSemantics | undefined,
): PlanValue {
  switch (semantics?.value) {
    case "number":
    case "integer":
      return { type: "number", value: 0 };
    case "date":
      return { type: "relative", value: { unit: "day", offset: 0 } };
    case "page":
      return { type: "page", value: "" };
    case "tag":
      return { type: "tag", value: "" };
    default: {
      if (field.kind !== "property" || !semantics) return { type: "text", value: "" };
      return { type: "text", value: startingChoice(field.key, semantics.choices) ?? "" };
    }
  }
}

/**
 * The value `op` takes for `field`, carried over from `value` where it can be:
 * a chosen value becomes the first member of an `is any of` list, and a list
 * gives its first member back. Operators without a value take none.
 */
export function valueForOperator(
  op: PlanOperator,
  field: PlanField,
  value: PlanValue | undefined,
  semantics: FieldSemantics | undefined,
): PlanValue | undefined {
  if (!operatorTakesValue(op)) return undefined;
  if (operatorTakesList(op)) {
    if (value?.type === "list") return value;
    const member =
      value?.type === "text" || value?.type === "tag" || value?.type === "page" ? value.value : "";
    return { type: "list", values: member ? [member] : [] };
  }
  if (value?.type !== "list") return value ?? defaultValueForField(field, semantics);
  const [first] = value.values;
  if (first === undefined) return defaultValueForField(field, semantics);
  const kind = semantics?.value;
  return kind === "tag" || kind === "page"
    ? { type: kind, value: first }
    : { type: "text", value: first };
}

// ── Structure edits ───────────────────────────────────────────────────────────

/** A new condition on `field`, in its first offered comparison and that comparison's default. */
export function newCondition(field: PlanField, semantics: FieldSemantics): PlanCondition {
  const op = semantics.operators[0] ?? "is_set";
  return {
    id: planId("c"),
    kind: "condition",
    field,
    op,
    value: valueForOperator(op, field, undefined, semantics),
  };
}

export function countConditions(node: PlanNode): number {
  if (node.kind === "condition") return 1;
  return node.children.reduce((total, child) => total + countConditions(child), 0);
}

export function groupDepth(node: PlanNode): number {
  if (node.kind === "condition") return 0;
  return 1 + node.children.reduce((deepest, child) => Math.max(deepest, groupDepth(child)), 0);
}

/** Replace one node inside the tree, returning a new tree. */
export function replaceNode(root: PlanGroup, id: string, next: PlanNode | null): PlanGroup {
  const children: PlanNode[] = [];
  for (const child of root.children) {
    if (child.id === id) {
      if (next) children.push(next);
      continue;
    }
    children.push(child.kind === "group" ? replaceNode(child, id, next) : child);
  }
  return { ...root, children };
}

export function appendNode(root: PlanGroup, groupId: string, node: PlanNode): PlanGroup {
  if (root.id === groupId) return { ...root, children: [...root.children, node] };
  return {
    ...root,
    children: root.children.map((child) =>
      child.kind === "group" ? appendNode(child, groupId, node) : child,
    ),
  };
}

export function nextColumnId(plan: QueryPlan, base: string): string {
  const taken = new Set(plan.columns.map((column) => column.id));
  if (!taken.has(base)) return base;
  let index = 2;
  while (taken.has(`${base}${index}`)) index += 1;
  return `${base}${index}`;
}

export function columnBaseId(source: PlanColumnSource): string {
  switch (source.kind) {
    case "subject":
      return "item";
    case "content":
      return "text";
    case "page":
      return "page";
    case "parent":
      return "parent";
    case "tags":
      return "tags";
    case "sibling_index":
      return "order";
    case "property":
      return source.key.split(".")[1]?.replace(/-/g, "_") ?? "value";
  }
}

// ── Column edits ──────────────────────────────────────────────────────────────

/**
 * Adding an entity field changes what each result shows, never which entities
 * the query selected or how many rows they occupy.
 */
export function withColumn(plan: QueryPlan, source: PlanColumnSource): QueryPlan {
  return {
    ...plan,
    columns: [
      ...plan.columns,
      {
        id: nextColumnId(plan, columnBaseId(source)),
        source,
      },
    ],
  };
}

/** The plan with one column gone. The last one standing is never dropped. */
export function withoutColumn(plan: QueryPlan, id: string): QueryPlan {
  if (plan.columns.length <= 1) return plan;
  return { ...plan, columns: plan.columns.filter((column) => column.id !== id) };
}

// ── Serialization ─────────────────────────────────────────────────────────────

export function encodePlan(plan: QueryPlan): string {
  return JSON.stringify(plan);
}

/**
 * A plan is only usable when this build understands its version and it has the
 * shape the builder renders. Anything else keeps the query on its SPARQL, which
 * still runs. The Rust core is the plan's validator: a well-shaped plan it
 * rejects runs and reports why instead of reading as unsupported here.
 */
export function decodePlan(payload: string, version: number): QueryPlan | null {
  if (version !== QUERY_PLAN_VERSION) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(payload);
  } catch {
    return null;
  }
  if (!renderablePlan(parsed)) return null;
  return {
    version: QUERY_PLAN_VERSION,
    grain: parsed.grain,
    subject: parsed.subject,
    where: parsed.where,
    columns: parsed.columns,
    limit: parsed.limit,
  };
}

function renderablePlan(value: unknown): value is QueryPlan {
  if (typeof value !== "object" || value === null) return false;
  const plan = value as Partial<QueryPlan>;
  if (plan.version !== QUERY_PLAN_VERSION) return false;
  // A stored summary no longer reads; its query shows as unsupported.
  if (plan.grain !== "entity") return false;
  if (!PLAN_SUBJECTS.includes(plan.subject as PlanSubject)) return false;
  if (!plan.where || !renderableNode(plan.where) || plan.where.kind !== "group") return false;
  if (!Array.isArray(plan.columns) || !plan.columns.every(renderableColumn)) return false;
  return typeof plan.limit === "number";
}

function renderableNode(value: unknown): value is PlanNode {
  if (typeof value !== "object" || value === null) return false;
  const node = value as { kind?: string; id?: unknown };
  if (typeof node.id !== "string") return false;
  if (node.kind === "group") {
    const group = value as PlanGroup;
    return Array.isArray(group.children) && group.children.every(renderableNode);
  }
  if (node.kind !== "condition") return false;
  const condition = value as PlanCondition;
  return (
    typeof condition.op === "string" &&
    typeof condition.field === "object" &&
    condition.field !== null &&
    (condition.field.kind !== "property" || typeof condition.field.key === "string")
  );
}

function renderableColumn(value: unknown): value is PlanColumn {
  if (typeof value !== "object" || value === null) return false;
  const column = value as PlanColumn;
  return (
    typeof column.id === "string" && typeof column.source === "object" && column.source !== null
  );
}
