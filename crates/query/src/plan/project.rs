//! The predicates a built answer reads each column through.

use super::grammar::{PlanColumnSource, PlanSubject};
use crate::QueryError;
use crate::vocab::{encode_component, named};
use oxigraph::model::NamedNode;

/// The same field meaning drives relational joins and entity projection.
/// A subject has no predicate: its identity already comes from selection.
pub(crate) fn column_predicate(
    source: &PlanColumnSource,
    subject: PlanSubject,
) -> Result<Option<NamedNode>, QueryError> {
    let local = match source {
        PlanColumnSource::Subject => return Ok(None),
        PlanColumnSource::Property { key } => return property_predicate(key).map(Some),
        PlanColumnSource::Content if subject == PlanSubject::Tag => "name",
        PlanColumnSource::Content => "content",
        PlanColumnSource::Tags => "tag",
        PlanColumnSource::Page => "owner",
        PlanColumnSource::Parent => "parent",
        PlanColumnSource::SiblingIndex => "siblingIndex",
    };
    named(&format!("{}{local}", crate::NEO_NS)).map(Some)
}

pub(crate) fn property_predicate(key: &str) -> Result<NamedNode, QueryError> {
    named(&format!("{}{}", crate::PROPERTY_NS, encode_component(key)))
}
