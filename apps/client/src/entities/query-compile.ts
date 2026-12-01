// UI metadata for typed query plans.
//
// Plan semantics deliberately do not live here. Rust is the sole compiler from
// QueryPlan to logical algebra and the sole producer of compatibility SPARQL,
// including the provenance marker that ties an artifact to its plan payload.

import { QUERY_PLAN_SOURCE_PROVENANCE } from "../generated/core-port";

export { QUERY_LANGUAGE } from "../generated/core-port";

export const DERIVED_SOURCE_PROVENANCE = QUERY_PLAN_SOURCE_PROVENANCE;
