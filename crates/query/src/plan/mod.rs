//! The product query grammar, its field semantics, and its direct lowering.
//!
//! [`grammar`] is the versioned plan shape and its structural rules;
//! [`semantics`] says what a field holds and which operators it admits;
//! [`lower`] builds logical algebra from a plan; [`project`] describes the
//! columns a built answer carries; [`date`] resolves relative operands.

mod date;
mod grammar;
mod lower;
pub(crate) mod project;
pub(crate) mod semantics;

pub use domain::{
    PLAN_ANY_OF_MAX, PLAN_LIMIT_MAX, PLAN_MAX_CONDITIONS, PLAN_MAX_DEPTH, QUERY_PLAN_VERSION,
};
pub use grammar::{
    AuthoredQueryRequest, BuiltQueryPlan, BuiltResultColumn, BuiltResultField, PlanColumn,
    PlanColumnSource, PlanField, PlanLimit, PlanMatch, PlanNode, PlanOperator, PlanRelativeDate,
    PlanSubject, PlanValue, QueryGrain, RelativeDateUnit,
};
pub(crate) use lower::SUBJECT_VARIABLE;
pub use lower::derive_plan_source;
pub use semantics::{
    EditTarget, FieldCardinality, FieldSemantics, FieldTyping, MissingOrder, MomentCompanions,
    OrderKind, OrderSemantics, SubjectVocabulary, ValueKind, VocabularyColumn, VocabularyField,
};

pub const DERIVED_SOURCE_PROVENANCE: &str = domain::QUERY_PLAN_SOURCE_PROVENANCE;

pub(crate) fn invalid_plan(error: impl Into<String>) -> crate::QueryError {
    crate::QueryError::InvalidPlan(error.into())
}
