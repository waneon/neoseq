//! Reproducible RDF projection and read-only logical query execution.
//!
//! The crate is layered from data to answers: [`vocab`] names the RDF terms,
//! [`projection`] maps a page or tag to triples, [`index`] keeps them with their
//! postings, [`sandbox`] decides what a query may contain, [`accel`] narrows the
//! work, and [`exec`] evaluates it. [`plan`] is the product's typed query
//! grammar, its field semantics, and its direct lowering to [`logical`] algebra.

mod accel;
mod api;
mod entity_identity;
mod exec;
mod index;
pub mod logical;
pub mod plan;
mod projection;
mod result;
mod sandbox;
#[cfg(test)]
mod tests;
mod vocab;

pub use api::{
    BuiltResultRow, LogicalQueryRequest, QueryBudget, QueryEntityRef, QueryError, QueryRequest,
    QueryResult, RdfTerm,
};
pub use index::catalog::{CatalogProperty, PropertyCatalog, StoredType, StoredTypeCount};
pub use index::text::normalize_text;
pub use index::{GraphIndex, IndexChange, IndexDelta, IndexUnit, IndexUnitId};
pub use logical::{LogicalQuery, LogicalSelect};
pub use plan::{
    AuthoredQueryRequest, BuiltQueryPlan, BuiltResultColumn, BuiltResultField,
    DERIVED_SOURCE_PROVENANCE, FieldSemantics, PlanColumn, PlanColumnSource, PlanField, PlanLimit,
    PlanMatch, PlanNode, PlanOperator, PlanRelativeDate, PlanSubject, PlanValue, QueryGrain,
    RelativeDateUnit, derive_plan_source,
};
pub use vocab::{
    DEFAULT_PROPERTY_NS, ENDS_WITH_TEXT, ENTITY_NS, MATCHES_TEXT, NEO_NS, PROPERTY_KEY_NS,
    PROPERTY_NS, QUERY_LANGUAGE, STARTS_WITH_TEXT, entity_iri,
};
