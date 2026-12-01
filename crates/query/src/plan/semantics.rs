//! What a plan field holds and which operators it admits.

use super::grammar::{PlanColumn, PlanColumnSource, PlanField, PlanOperator, PlanValue};
use domain::{PropertyKey, PropertyValueSpec, StringSpec, definition};

/// A graph-defined property has no declared type; its values are stored
/// typed, so a condition compares as the type its own value carries.
pub(crate) fn graph_value_fits(op: PlanOperator, value: &PlanValue) -> bool {
    use PlanOperator::{Between, Contains, EndsWith, Gt, Gte, Lt, Lte, NotContains, StartsWith};
    match op {
        Contains | NotContains | StartsWith | EndsWith => {
            matches!(value, PlanValue::Text { .. })
        }
        Gt | Gte | Lt | Lte | Between => matches!(
            value,
            PlanValue::Number { .. } | PlanValue::Date { .. } | PlanValue::Relative { .. }
        ),
        _ => true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldType {
    String,
    Choice,
    Number,
    Checkbox,
    Date,
    Page,
    Tag,
    Integer,
    /// A property only the graph defines.
    Graph,
}

pub(crate) fn field_type(field: &PlanField) -> FieldType {
    match field {
        PlanField::Content => FieldType::String,
        PlanField::Tag => FieldType::Tag,
        PlanField::Page | PlanField::Ancestor => FieldType::Page,
        PlanField::SiblingIndex => FieldType::Integer,
        PlanField::Property { key } => PropertyKey::new(key.clone())
            .ok()
            .and_then(|key| definition(&key))
            .map(|spec| match spec.shape.value() {
                PropertyValueSpec::Number => FieldType::Number,
                PropertyValueSpec::Checkbox => FieldType::Checkbox,
                PropertyValueSpec::Date => FieldType::Date,
                PropertyValueSpec::Page => FieldType::Page,
                PropertyValueSpec::String(StringSpec::Suggested(_) | StringSpec::OneOf(_)) => {
                    FieldType::Choice
                }
                PropertyValueSpec::String(StringSpec::Any) | PropertyValueSpec::Document(_) => {
                    FieldType::String
                }
            })
            .unwrap_or(FieldType::Graph),
    }
}

pub(crate) fn operators_for(field: &PlanField) -> &'static [PlanOperator] {
    use PlanOperator::{
        AnyOf, Between, Contains, EndsWith, Equals, Gt, Gte, IsEmpty, IsFalse, IsSet, IsTrue, Lt,
        Lte, NotContains, NotEquals, StartsWith,
    };
    match field_type(field) {
        FieldType::Checkbox => &[IsTrue, IsFalse, IsSet, IsEmpty],
        FieldType::Number | FieldType::Integer => {
            &[Equals, NotEquals, Gt, Gte, Lt, Lte, Between, IsSet, IsEmpty]
        }
        FieldType::Date => &[Equals, NotEquals, Lt, Lte, Gt, Gte, Between, IsSet, IsEmpty],
        FieldType::Page | FieldType::Tag | FieldType::Choice => {
            &[Equals, NotEquals, AnyOf, IsSet, IsEmpty]
        }
        FieldType::Graph => &[
            Contains,
            NotContains,
            Equals,
            NotEquals,
            StartsWith,
            EndsWith,
            AnyOf,
            Gt,
            Gte,
            Lt,
            Lte,
            Between,
            IsTrue,
            IsFalse,
            IsSet,
            IsEmpty,
        ],
        FieldType::String => &[
            Contains,
            NotContains,
            Equals,
            NotEquals,
            StartsWith,
            EndsWith,
            AnyOf,
            IsSet,
            IsEmpty,
        ],
    }
}

pub(crate) fn value_matches_field(field: &PlanField, value: &PlanValue) -> bool {
    if matches!(value, PlanValue::List { .. }) {
        return matches!(
            field_type(field),
            FieldType::String
                | FieldType::Choice
                | FieldType::Page
                | FieldType::Tag
                | FieldType::Graph
        );
    }
    if field_type(field) == FieldType::Graph {
        return !matches!(value, PlanValue::Tag { .. });
    }
    matches!(
        (field_type(field), value),
        (
            FieldType::String | FieldType::Choice,
            PlanValue::Text { .. }
        ) | (
            FieldType::Number | FieldType::Integer,
            PlanValue::Number { .. }
        ) | (
            FieldType::Date,
            PlanValue::Date { .. } | PlanValue::Relative { .. }
        ) | (FieldType::Page, PlanValue::Page { .. })
            | (FieldType::Tag, PlanValue::Tag { .. })
    )
}

pub(crate) fn equals_by_term(field: &PlanField, value: &PlanValue) -> bool {
    match field_type(field) {
        FieldType::Number | FieldType::Integer => false,
        FieldType::Graph => !matches!(value, PlanValue::Number { .. }),
        _ => true,
    }
}

pub(crate) fn moment_time_key(column: &PlanColumn) -> Option<&'static str> {
    match &column.source {
        PlanColumnSource::Property { key } if key == "builtin.task-scheduled" => {
            Some("builtin.task-scheduled-time")
        }
        PlanColumnSource::Property { key } if key == "builtin.task-deadline" => {
            Some("builtin.task-deadline-time")
        }
        _ => None,
    }
}
