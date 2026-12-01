//! What a field holds, which operators it admits, and how its values order.
//!
//! [`semantics`] is the one answer to those questions. Validation and lowering
//! ask it without a catalog, so a plan's meaning never depends on what the
//! graph happens to store; result descriptors and the builder vocabulary ask it
//! with the index's catalog, so a graph-defined property is offered and ordered
//! as the type its values are stored with.

use super::grammar::{PlanColumnSource, PlanField, PlanOperator, PlanSubject, PlanValue};
use crate::index::catalog::{PropertyCatalog, StoredType};
use domain::{
    MissingRank, PropertyKey, PropertyOrdering, PropertyShape, PropertyTarget, PropertyValueSpec,
    REGISTRY, StringSpec, definition, validate_property_write,
};
use serde::{Deserialize, Serialize};

/// What one value of a field is.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    Text,
    /// Text drawn from declared choices.
    Choice,
    Number,
    Integer,
    Boolean,
    Date,
    Page,
    Tag,
    /// A reference to any entity: a row's own subject or a block's parent.
    Entity,
}

/// Where a field's kind comes from.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldTyping {
    /// A fixed field or a registry property.
    Declared,
    /// A graph-defined property, typed by the values the graph stores.
    Stored,
    /// A graph-defined property with no stored value to type it.
    Untyped,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldCardinality {
    Single,
    Many,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderKind {
    /// The declared choices in their stored order.
    Ranked,
    Number,
    Date,
    Boolean,
    /// Locale collation of the value itself.
    Text,
    /// Locale collation of the name the referenced entity goes by.
    EntityLabel,
}

/// Where a subject without a value sorts.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingOrder {
    /// After every value, in either direction.
    Last,
    /// Below the lowest ranked value, so it reverses with the order.
    Lowest,
}

/// How a field's values order. The client compares by this and supplies only
/// locale collation; it never decides an order from a value's spelling.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderSemantics {
    pub kind: OrderKind,
    /// The ranked domain, lowest first. Empty unless `kind` is ranked.
    pub values: Vec<String>,
    pub missing: MissingOrder,
}

/// The direct block field a result cell writes through.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditTarget {
    Content,
    Property,
    Tags,
}

/// The keys a moment's other halves live under.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MomentCompanions {
    /// The `HH:MM` time of day that refines the date.
    pub time: String,
    /// The task status that decides whether the moment still has urgency.
    pub status: String,
}

/// Everything the product knows about one field of one subject.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSemantics {
    pub value: ValueKind,
    pub typing: FieldTyping,
    pub cardinality: FieldCardinality,
    /// The operators a builder offers, in the order it offers them.
    pub operators: Vec<PlanOperator>,
    pub order: OrderSemantics,
    /// Declared choices in their stored order.
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub editable: Option<EditTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub moment: Option<MomentCompanions>,
}

/// One field of a subject, whether a condition asks about it or a column shows
/// it. Conditions and columns spell some fields differently; they mean the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field<'a> {
    Subject,
    Content,
    Property(&'a str),
    Tags,
    Page,
    Ancestor,
    Parent,
    SiblingIndex,
}

impl<'a> From<&'a PlanField> for Field<'a> {
    fn from(field: &'a PlanField) -> Self {
        match field {
            PlanField::Content => Self::Content,
            PlanField::Property { key } => Self::Property(key),
            PlanField::Tag => Self::Tags,
            PlanField::Page => Self::Page,
            PlanField::Ancestor => Self::Ancestor,
            PlanField::SiblingIndex => Self::SiblingIndex,
        }
    }
}

impl<'a> From<&'a PlanColumnSource> for Field<'a> {
    fn from(source: &'a PlanColumnSource) -> Self {
        match source {
            PlanColumnSource::Subject => Self::Subject,
            PlanColumnSource::Content => Self::Content,
            PlanColumnSource::Property { key } => Self::Property(key),
            PlanColumnSource::Tags => Self::Tags,
            PlanColumnSource::Page => Self::Page,
            PlanColumnSource::Parent => Self::Parent,
            PlanColumnSource::SiblingIndex => Self::SiblingIndex,
        }
    }
}

/// A condition field's stable identity, the one a saved list order names.
pub(crate) fn field_id(field: &PlanField) -> String {
    match field {
        PlanField::Content => "content".into(),
        PlanField::Property { key } => format!("property:{key}"),
        PlanField::Tag => "tag".into(),
        PlanField::Page => "page".into(),
        PlanField::Ancestor => "ancestor".into(),
        PlanField::SiblingIndex => "sibling_index".into(),
    }
}

/// Whether a subject has this field at all. Hierarchy is a block's alone, and a
/// tag carries no tags.
fn available(subject: PlanSubject, field: Field<'_>) -> bool {
    match field {
        Field::Subject | Field::Content | Field::Property(_) => true,
        Field::Tags => subject != PlanSubject::Tag,
        Field::Page | Field::Ancestor | Field::Parent | Field::SiblingIndex => {
            subject == PlanSubject::Block
        }
    }
}

/// The semantics of `field` on `subject`, or `None` when the subject has no
/// such field. An invalid property key has none either.
pub(crate) fn semantics(
    subject: PlanSubject,
    field: Field<'_>,
    catalog: &PropertyCatalog,
) -> Option<FieldSemantics> {
    if !available(subject, field) {
        return None;
    }
    let fixed = |value, cardinality| (value, FieldTyping::Declared, cardinality);
    let (value, typing, cardinality) = match field {
        Field::Subject | Field::Parent => fixed(ValueKind::Entity, FieldCardinality::Single),
        Field::Content => fixed(ValueKind::Text, FieldCardinality::Single),
        Field::Tags => fixed(ValueKind::Tag, FieldCardinality::Many),
        Field::Page => fixed(ValueKind::Page, FieldCardinality::Single),
        Field::Ancestor => fixed(ValueKind::Page, FieldCardinality::Many),
        Field::SiblingIndex => fixed(ValueKind::Integer, FieldCardinality::Single),
        Field::Property(key) => {
            let key = PropertyKey::new(key.to_owned()).ok()?;
            match definition(&key) {
                Some(spec) => (
                    declared_kind(spec.shape.value()),
                    FieldTyping::Declared,
                    match spec.shape {
                        PropertyShape::Single(_) => FieldCardinality::Single,
                        PropertyShape::Set(_) => FieldCardinality::Many,
                    },
                ),
                None => match catalog.dominant_type(key.as_str()) {
                    Some(stored) => (
                        stored_kind(stored),
                        FieldTyping::Stored,
                        FieldCardinality::Many,
                    ),
                    None => (
                        ValueKind::Text,
                        FieldTyping::Untyped,
                        FieldCardinality::Many,
                    ),
                },
            }
        }
    };
    let spec = match field {
        Field::Property(key) => PropertyKey::new(key.to_owned())
            .ok()
            .and_then(|key| definition(&key)),
        _ => None,
    };
    let choices = spec
        .map(|spec| choices_of(spec.shape.value()))
        .unwrap_or_default();
    let order = match spec.and_then(|spec| spec.ordering) {
        Some(PropertyOrdering::ChoiceOrder { missing }) => OrderSemantics {
            kind: OrderKind::Ranked,
            values: choices.clone(),
            missing: match missing {
                MissingRank::Last => MissingOrder::Last,
                MissingRank::Lowest => MissingOrder::Lowest,
            },
        },
        None => OrderSemantics {
            kind: match value {
                ValueKind::Number | ValueKind::Integer => OrderKind::Number,
                ValueKind::Date => OrderKind::Date,
                ValueKind::Boolean => OrderKind::Boolean,
                ValueKind::Page | ValueKind::Tag | ValueKind::Entity => OrderKind::EntityLabel,
                ValueKind::Text | ValueKind::Choice => OrderKind::Text,
            },
            values: Vec::new(),
            missing: MissingOrder::Last,
        },
    };
    Some(FieldSemantics {
        value,
        typing,
        cardinality,
        operators: offered_operators(value).to_vec(),
        order,
        choices,
        editable: editable(subject, field),
        moment: spec
            .and_then(|spec| spec.moment)
            .map(|moment| MomentCompanions {
                time: moment.time.to_owned(),
                status: moment.status.to_owned(),
            }),
    })
}

pub(crate) fn field_semantics(
    subject: PlanSubject,
    field: &PlanField,
    catalog: &PropertyCatalog,
) -> Option<FieldSemantics> {
    semantics(subject, field.into(), catalog)
}

pub(crate) fn column_semantics(
    subject: PlanSubject,
    source: &PlanColumnSource,
    catalog: &PropertyCatalog,
) -> Option<FieldSemantics> {
    semantics(subject, source.into(), catalog)
}

fn declared_kind(value: PropertyValueSpec) -> ValueKind {
    match value {
        PropertyValueSpec::Number => ValueKind::Number,
        PropertyValueSpec::Checkbox => ValueKind::Boolean,
        PropertyValueSpec::Date => ValueKind::Date,
        PropertyValueSpec::Page => ValueKind::Page,
        PropertyValueSpec::String(StringSpec::Suggested(_) | StringSpec::OneOf(_)) => {
            ValueKind::Choice
        }
        // A document is feature configuration, not a scalar graph fact; its
        // field marker still answers presence and its text compares as text.
        PropertyValueSpec::String(StringSpec::Any) | PropertyValueSpec::Document(_) => {
            ValueKind::Text
        }
    }
}

fn stored_kind(stored: StoredType) -> ValueKind {
    match stored {
        StoredType::String => ValueKind::Text,
        StoredType::Number => ValueKind::Number,
        StoredType::Checkbox => ValueKind::Boolean,
        StoredType::Date => ValueKind::Date,
        StoredType::Page => ValueKind::Page,
    }
}

fn choices_of(value: PropertyValueSpec) -> Vec<String> {
    match value {
        PropertyValueSpec::String(StringSpec::Suggested(choices) | StringSpec::OneOf(choices)) => {
            choices.iter().map(|choice| (*choice).to_owned()).collect()
        }
        _ => Vec::new(),
    }
}

fn editable(subject: PlanSubject, field: Field<'_>) -> Option<EditTarget> {
    if subject != PlanSubject::Block {
        return None;
    }
    match field {
        Field::Content => Some(EditTarget::Content),
        Field::Tags => Some(EditTarget::Tags),
        Field::Property(key) => {
            let key = PropertyKey::new(key.to_owned()).ok()?;
            let document = definition(&key)
                .is_some_and(|spec| matches!(spec.shape.value(), PropertyValueSpec::Document(_)));
            (!document && validate_property_write(&key, PropertyTarget::Block).is_ok())
                .then_some(EditTarget::Property)
        }
        _ => None,
    }
}

fn offered_operators(value: ValueKind) -> &'static [PlanOperator] {
    use PlanOperator::{
        AnyOf, Between, Contains, EndsWith, Equals, Gt, Gte, IsEmpty, IsFalse, IsSet, IsTrue, Lt,
        Lte, NotContains, NotEquals, StartsWith,
    };
    match value {
        ValueKind::Boolean => &[IsTrue, IsFalse, IsSet, IsEmpty],
        ValueKind::Number | ValueKind::Integer => {
            &[Equals, NotEquals, Gt, Gte, Lt, Lte, Between, IsSet, IsEmpty]
        }
        ValueKind::Date => &[Equals, NotEquals, Lt, Lte, Gt, Gte, Between, IsSet, IsEmpty],
        ValueKind::Page | ValueKind::Tag | ValueKind::Choice => {
            &[Equals, NotEquals, AnyOf, IsSet, IsEmpty]
        }
        ValueKind::Text => &[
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
        ValueKind::Entity => &[],
    }
}

impl FieldSemantics {
    /// Whether the compiler accepts `op`. A declared field accepts what it
    /// offers. A graph-defined property has no declared type, so the compiler
    /// accepts any operator coherent with its operand: a saved plan keeps
    /// running when the values the graph stores change type.
    pub(crate) fn accepts(&self, op: PlanOperator) -> bool {
        self.typing != FieldTyping::Declared || self.operators.contains(&op)
    }

    /// Whether `value` is an operand this field can compare with `op`.
    pub(crate) fn accepts_value(&self, op: PlanOperator, value: &PlanValue) -> bool {
        use PlanOperator::{
            Between, Contains, EndsWith, Gt, Gte, Lt, Lte, NotContains, StartsWith,
        };
        if self.typing != FieldTyping::Declared {
            // A graph-defined field compares each stored value as its own type,
            // so an operand only has to suit the operator.
            let coherent = match op {
                Contains | NotContains | StartsWith | EndsWith => {
                    matches!(value, PlanValue::Text { .. })
                }
                Gt | Gte | Lt | Lte | Between => matches!(
                    value,
                    PlanValue::Number { .. } | PlanValue::Date { .. } | PlanValue::Relative { .. }
                ),
                _ => true,
            };
            return coherent && !matches!(value, PlanValue::Tag { .. });
        }
        match value {
            PlanValue::List { .. } => matches!(
                self.value,
                ValueKind::Text | ValueKind::Choice | ValueKind::Page | ValueKind::Tag
            ),
            PlanValue::Text { .. } => matches!(self.value, ValueKind::Text | ValueKind::Choice),
            PlanValue::Number { .. } => {
                matches!(self.value, ValueKind::Number | ValueKind::Integer)
            }
            PlanValue::Date { .. } | PlanValue::Relative { .. } => self.value == ValueKind::Date,
            PlanValue::Page { .. } => self.value == ValueKind::Page,
            PlanValue::Tag { .. } => self.value == ValueKind::Tag,
        }
    }

    /// How "is" and "any of" compare an operand with a stored value.
    pub(crate) fn equality(&self) -> Equality {
        match (self.typing, self.value) {
            (FieldTyping::Declared, ValueKind::Number | ValueKind::Integer) => Equality::Value,
            (FieldTyping::Declared, _) => Equality::Term,
            _ => Equality::StoredType,
        }
    }

    /// What a bare `any_of` member names: a page, a tag, or text. A
    /// graph-defined property compares a member the way "is" compares text.
    pub(crate) fn list_member(&self) -> ListMember {
        match (self.typing, self.value) {
            (FieldTyping::Declared, ValueKind::Page) => ListMember::Page,
            (FieldTyping::Declared, ValueKind::Tag) => ListMember::Tag,
            _ => ListMember::Text,
        }
    }
}

/// How "is" compares an operand with a stored value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Equality {
    /// The stored term itself: text exactly as written, a date, a reference.
    Term,
    /// By number, so `3` equals a stored `3.0`.
    Value,
    /// A graph-defined property has no declared type, so each stored value
    /// compares as the type it is stored with, whichever type the operand
    /// carries: text `3` and number `3` both match a stored number `3` and a
    /// stored text `3`.
    StoredType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListMember {
    Text,
    Page,
    Tag,
}

/// The fields and columns a builder may offer for one subject.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubjectVocabulary {
    pub subject: PlanSubject,
    pub fields: Vec<VocabularyField>,
    pub columns: Vec<VocabularyColumn>,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VocabularyField {
    pub field: PlanField,
    pub semantics: FieldSemantics,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VocabularyColumn {
    pub source: PlanColumnSource,
    pub semantics: FieldSemantics,
}

/// Every field each subject can be asked about and shown with: its own fields,
/// then every registry property with a scalar value and every key the graph
/// stores, by key. Which of them a surface shows is presentation.
pub(crate) fn vocabulary(catalog: &PropertyCatalog) -> Vec<SubjectVocabulary> {
    let mut keys = REGISTRY
        .iter()
        .filter(|(_, spec)| !matches!(spec.shape.value(), PropertyValueSpec::Document(_)))
        .map(|(key, _)| (*key).to_owned())
        .chain(catalog.keys().map(str::to_owned))
        .filter(|key| PropertyKey::new(key.clone()).is_ok())
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    [PlanSubject::Block, PlanSubject::Page, PlanSubject::Tag]
        .into_iter()
        .map(|subject| {
            let fields = [
                PlanField::Content,
                PlanField::Tag,
                PlanField::Page,
                PlanField::Ancestor,
                PlanField::SiblingIndex,
            ]
            .into_iter()
            .chain(
                keys.iter()
                    .map(|key| PlanField::Property { key: key.clone() }),
            )
            .filter_map(|field| {
                field_semantics(subject, &field, catalog)
                    .map(|semantics| VocabularyField { field, semantics })
            })
            .collect();
            let columns = [
                PlanColumnSource::Subject,
                PlanColumnSource::Content,
                PlanColumnSource::Tags,
                PlanColumnSource::Page,
                PlanColumnSource::Parent,
                PlanColumnSource::SiblingIndex,
            ]
            .into_iter()
            .chain(
                keys.iter()
                    .map(|key| PlanColumnSource::Property { key: key.clone() }),
            )
            .filter_map(|source| {
                column_semantics(subject, &source, catalog)
                    .map(|semantics| VocabularyColumn { source, semantics })
            })
            .collect();
            SubjectVocabulary {
                subject,
                fields,
                columns,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(key: &str) -> PlanField {
        PlanField::Property { key: key.into() }
    }

    #[test]
    fn registry_properties_are_declared_with_their_ranked_order_and_moment() {
        let catalog = PropertyCatalog::none();
        let status = field_semantics(
            PlanSubject::Block,
            &property("builtin.task-status"),
            catalog,
        )
        .unwrap();
        assert_eq!(status.value, ValueKind::Choice);
        assert_eq!(status.typing, FieldTyping::Declared);
        assert_eq!(status.order.kind, OrderKind::Ranked);
        assert_eq!(status.order.missing, MissingOrder::Last);
        assert_eq!(status.order.values, status.choices);
        assert_eq!(status.editable, Some(EditTarget::Property));

        let priority = field_semantics(
            PlanSubject::Block,
            &property("builtin.task-priority"),
            catalog,
        )
        .unwrap();
        // No priority is weaker than low.
        assert_eq!(priority.order.missing, MissingOrder::Lowest);

        let deadline = field_semantics(
            PlanSubject::Block,
            &property("builtin.task-deadline"),
            catalog,
        )
        .unwrap();
        assert_eq!(deadline.value, ValueKind::Date);
        assert_eq!(
            deadline.moment,
            Some(MomentCompanions {
                time: "builtin.task-deadline-time".into(),
                status: "builtin.task-status".into(),
            })
        );
        // A core-managed key is not a result cell a reader writes.
        let created =
            field_semantics(PlanSubject::Block, &property("builtin.created-at"), catalog).unwrap();
        assert_eq!(created.editable, None);
    }

    #[test]
    fn subjects_only_have_their_own_fields() {
        let catalog = PropertyCatalog::none();
        for (subject, field, available) in [
            (PlanSubject::Block, PlanField::Ancestor, true),
            (PlanSubject::Page, PlanField::Ancestor, false),
            (PlanSubject::Page, PlanField::Tag, true),
            (PlanSubject::Tag, PlanField::Tag, false),
            (PlanSubject::Tag, PlanField::Content, true),
        ] {
            assert_eq!(
                field_semantics(subject, &field, catalog).is_some(),
                available,
                "{subject:?} {field:?}"
            );
        }
        assert!(column_semantics(PlanSubject::Tag, &PlanColumnSource::Subject, catalog).is_some());
        assert!(column_semantics(PlanSubject::Page, &PlanColumnSource::Parent, catalog).is_none());
        assert!(field_semantics(PlanSubject::Block, &property("Not A Key"), catalog).is_none());
    }

    #[test]
    fn graph_properties_offer_their_stored_type_but_accept_any_coherent_operator() {
        let untyped = field_semantics(
            PlanSubject::Block,
            &property("user.estimate"),
            PropertyCatalog::none(),
        )
        .unwrap();
        assert_eq!(untyped.typing, FieldTyping::Untyped);
        assert_eq!(untyped.value, ValueKind::Text);
        // The compiler never depends on what the graph stores.
        assert!(untyped.accepts(PlanOperator::Lt));
        assert!(untyped.accepts_value(PlanOperator::Lt, &PlanValue::Number { value: 1.0 }));
        let text = PlanValue::Text { value: "1".into() };
        assert!(!untyped.accepts_value(PlanOperator::Lt, &text));
        let tag = PlanValue::Tag { value: "t".into() };
        assert!(!untyped.accepts_value(PlanOperator::Equals, &tag));

        let content = field_semantics(
            PlanSubject::Block,
            &PlanField::Content,
            PropertyCatalog::none(),
        )
        .unwrap();
        assert!(!content.accepts(PlanOperator::Lt));
    }
}
