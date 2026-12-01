//! The versioned plan shape crossing CorePort and its structural rules.

use super::invalid_plan;
use super::semantics::{FieldSemantics, column_semantics, field_semantics};
use crate::index::catalog::PropertyCatalog;
use crate::{QueryBudget, QueryError, RdfTerm};
use domain::{
    LocalDate, PLAN_ANY_OF_MAX, PLAN_LIMIT_MAX, PLAN_MAX_CONDITIONS, PLAN_MAX_DEPTH, PropertyKey,
    QUERY_PLAN_VERSION,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::collections::{BTreeMap, HashSet};

const PLAN_MAX_NODES: usize = 256;
const PLAN_MAX_COLUMNS: usize = 128;

/// A builder result bound that is valid by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanLimit(u16);

impl PlanLimit {
    pub fn new(value: usize) -> Result<Self, QueryError> {
        if !(1..=PLAN_LIMIT_MAX).contains(&value) {
            return Err(invalid_plan("plan limit is out of range"));
        }
        Ok(Self(value as u16))
    }

    pub const fn get(self) -> usize {
        self.0 as usize
    }
}

impl Serialize for PlanLimit {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for PlanLimit {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = usize::deserialize(deserializer)?;
        Self::new(value).map_err(de::Error::custom)
    }
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanSubject {
    Block,
    Page,
    Tag,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanField {
    Content,
    Property { key: String },
    Tag,
    Page,
    Ancestor,
    SiblingIndex,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanOperator {
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    Equals,
    NotEquals,
    AnyOf,
    Lt,
    Lte,
    Gt,
    Gte,
    Between,
    IsTrue,
    IsFalse,
    IsSet,
    IsEmpty,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelativeDateUnit {
    Day,
    Week,
    Month,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRelativeDate {
    pub unit: RelativeDateUnit,
    pub offset: i32,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PlanValue {
    Text { value: String },
    Number { value: f64 },
    Date { value: String },
    Relative { value: PlanRelativeDate },
    Page { value: String },
    Tag { value: String },
    List { values: Vec<String> },
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanMatch {
    All,
    Any,
    None,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanNode {
    Condition {
        id: String,
        field: PlanField,
        op: PlanOperator,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        value: Option<PlanValue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        value2: Option<PlanValue>,
    },
    Group {
        id: String,
        #[serde(rename = "match")]
        mode: PlanMatch,
        children: Vec<PlanNode>,
    },
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanColumnSource {
    Subject,
    Content,
    Page,
    Property { key: String },
    Tags,
    Parent,
    SiblingIndex,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanColumn {
    pub id: String,
    pub source: PlanColumnSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub label: Option<String>,
}

/// The single persisted authoring representation used by the product builder.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltQueryPlan {
    pub version: u32,
    pub grain: QueryGrain,
    pub subject: PlanSubject,
    #[serde(rename = "where")]
    // Validation requires the root to be a group.
    #[cfg_attr(
        feature = "typescript",
        ts(type = "Extract<PlanNode, { kind: \"group\" }>")
    )]
    pub where_clause: PlanNode,
    pub columns: Vec<PlanColumn>,
    #[cfg_attr(feature = "typescript", ts(type = "number"))]
    pub limit: PlanLimit,
}

/// A plan lists entities. The stored payload keeps this one-value field so
/// builds that also read summaries still accept every plan written today; a
/// stored summary no longer reads and shows as unsupported.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryGrain {
    Entity,
}

/// The authored identity and provenance of a result column. Compiler variables
/// are deliberately absent: a renderer reads values by the stable column id.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltResultColumn {
    pub id: String,
    pub source: PlanColumnSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub label: Option<String>,
    /// How this column's values are typed, ordered, and edited.
    pub semantics: FieldSemantics,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub time_column: Option<String>,
    /// A moment's task status, which decides whether it still has urgency.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub status_column: Option<String>,
}

/// A condition field projected beside the columns so a renderer can order by
/// it. It is keyed by its field id (`content`, `property:<key>`), never by a
/// column, so a list orders by the builder's whole field vocabulary.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltResultField {
    pub id: String,
    pub field: PlanField,
    pub semantics: FieldSemantics,
    /// The key in a row's fields that holds a moment's time of day.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub time_field: Option<String>,
}

/// The authored query crossing CorePort.
///
/// A built query carries its plan as authority. Raw SPARQL remains an explicit
/// escape hatch rather than an alternative field that can disagree with it.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthoredQueryRequest {
    Built {
        plan: BuiltQueryPlan,
        today: LocalDate,
        /// Fields to project for ordering. They read the selected entities and
        /// never change which entities the plan selects.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        order_fields: Option<Vec<PlanField>>,
        // A resource limit the host sets; the client does not choose it.
        #[serde(default)]
        #[cfg_attr(feature = "typescript", ts(skip))]
        budget: QueryBudget,
    },
    /// Asks the index for its property catalog and the builder vocabulary it
    /// implies: every field each subject has and what it means.
    Catalog,
    RawSparql {
        language: String,
        source: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        bindings: Option<BTreeMap<String, RdfTerm>>,
        // A resource limit the host sets; the client does not choose it.
        #[serde(default)]
        #[cfg_attr(feature = "typescript", ts(skip))]
        budget: QueryBudget,
    },
}

impl BuiltQueryPlan {
    pub(crate) fn validate(&self) -> Result<(), QueryError> {
        if self.version != QUERY_PLAN_VERSION {
            return Err(invalid_plan(format!(
                "unsupported plan version: {}",
                self.version
            )));
        }
        if self.columns.is_empty() || self.columns.len() > PLAN_MAX_COLUMNS {
            return Err(invalid_plan("plan column count is out of range"));
        }
        let mut ids = HashSet::new();
        for column in &self.columns {
            if column.id.is_empty() {
                return Err(invalid_plan("column id must not be empty"));
            }
            validate_column_source(self.subject, &column.source)?;
            if !ids.insert(&column.id) {
                return Err(invalid_plan("column ids must be unique"));
            }
        }
        let PlanNode::Group { .. } = &self.where_clause else {
            return Err(invalid_plan("the root where node must be a group"));
        };
        let mut nodes = 0;
        let mut conditions = 0;
        validate_node(
            &self.where_clause,
            self.subject,
            0,
            &mut nodes,
            &mut conditions,
        )
    }
}

fn validate_node(
    node: &PlanNode,
    subject: PlanSubject,
    depth: usize,
    nodes: &mut usize,
    conditions: &mut usize,
) -> Result<(), QueryError> {
    *nodes += 1;
    if *nodes > PLAN_MAX_NODES {
        return Err(invalid_plan("plan has too many nodes"));
    }
    match node {
        PlanNode::Condition {
            id,
            field,
            op,
            value,
            value2,
        } => {
            if id.is_empty() {
                return Err(invalid_plan("condition id must not be empty"));
            }
            *conditions += 1;
            if *conditions > PLAN_MAX_CONDITIONS {
                return Err(invalid_plan("plan has too many conditions"));
            }
            let semantics = validate_field(subject, field)?;
            if !semantics.accepts(*op) {
                return Err(invalid_plan("operator is not valid for its field"));
            }
            let takes_value = !matches!(
                op,
                PlanOperator::IsSet
                    | PlanOperator::IsEmpty
                    | PlanOperator::IsTrue
                    | PlanOperator::IsFalse
            );
            if takes_value != value.is_some() {
                return Err(invalid_plan("operator and value shape disagree"));
            }
            if matches!(op, PlanOperator::Between) != value2.is_some() {
                return Err(invalid_plan("between requires exactly two values"));
            }
            if matches!(op, PlanOperator::AnyOf) != matches!(value, Some(PlanValue::List { .. })) {
                return Err(invalid_plan("any_of requires a list value"));
            }
            if !matches!(op, PlanOperator::AnyOf) && matches!(value, Some(PlanValue::List { .. })) {
                return Err(invalid_plan("only any_of accepts a list value"));
            }
            if let Some(PlanValue::List { values }) = value
                && values.len() > PLAN_ANY_OF_MAX
            {
                return Err(invalid_plan("any_of has too many values"));
            }
            if matches!(value2, Some(PlanValue::List { .. })) {
                return Err(invalid_plan("a range bound must be a scalar"));
            }
            if [value, value2]
                .into_iter()
                .flatten()
                .any(|value| !semantics.accepts_value(*op, value))
            {
                return Err(invalid_plan("value type is not valid for its field"));
            }
            if value.as_ref().is_some_and(invalid_scalar)
                || value2.as_ref().is_some_and(invalid_scalar)
            {
                return Err(invalid_plan("plan contains an invalid scalar"));
            }
        }
        PlanNode::Group { id, children, .. } => {
            if id.is_empty() {
                return Err(invalid_plan("group id must not be empty"));
            }
            if depth >= PLAN_MAX_DEPTH {
                return Err(invalid_plan("plan groups are nested too deeply"));
            }
            for child in children {
                validate_node(child, subject, depth + 1, nodes, conditions)?;
            }
        }
    }
    Ok(())
}

fn invalid_scalar(value: &PlanValue) -> bool {
    match value {
        PlanValue::Number { value } => !value.is_finite(),
        PlanValue::Date { value } => LocalDate::new(value.clone()).is_err(),
        PlanValue::List { .. }
        | PlanValue::Text { .. }
        | PlanValue::Relative { .. }
        | PlanValue::Page { .. }
        | PlanValue::Tag { .. } => false,
    }
}

/// A plan's meaning never depends on what the graph stores, so validation asks
/// the field's semantics without a catalog.
fn validate_field(subject: PlanSubject, field: &PlanField) -> Result<FieldSemantics, QueryError> {
    if let PlanField::Property { key } = field {
        PropertyKey::new(key.clone()).map_err(|error| invalid_plan(error.to_string()))?;
    }
    field_semantics(subject, field, PropertyCatalog::none())
        .ok_or_else(|| invalid_plan("field is not available for the plan subject"))
}

fn validate_column_source(
    subject: PlanSubject,
    source: &PlanColumnSource,
) -> Result<(), QueryError> {
    if let PlanColumnSource::Property { key } = source {
        PropertyKey::new(key.clone()).map_err(|error| invalid_plan(error.to_string()))?;
    }
    column_semantics(subject, source, PropertyCatalog::none())
        .map(|_| ())
        .ok_or_else(|| invalid_plan("column source is not available for the plan subject"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plans_list_entities_and_old_or_summary_plans_never_read() {
        let base = json!({
            "version": QUERY_PLAN_VERSION, "grain": "entity", "subject": "block",
            "where": { "id": "root", "kind": "group", "match": "all", "children": [] },
            "columns": [{ "id": "text", "source": { "kind": "content" } }],
            "limit": 100
        });
        let parse = |value| serde_json::from_value::<BuiltQueryPlan>(value).unwrap();
        assert!(parse(base.clone()).validate().is_ok());
        let mut old = base.clone();
        old["version"] = json!(1);
        assert!(parse(old.clone()).validate().is_err());
        old.as_object_mut().unwrap().remove("grain");
        assert!(serde_json::from_value::<BuiltQueryPlan>(old).is_err());
        let mut summary = base;
        summary["grain"] = json!("summary");
        summary["columns"][0]["aggregate"] = json!("count");
        assert!(serde_json::from_value::<BuiltQueryPlan>(summary).is_err());
    }

    #[test]
    fn plan_limit_rejects_fractional_zero_and_excessive_values_at_the_boundary() {
        for value in [json!(0), json!(1.5), json!(1001)] {
            assert!(serde_json::from_value::<PlanLimit>(value).is_err());
        }
        assert_eq!(
            serde_json::from_value::<PlanLimit>(json!(1)).unwrap().get(),
            1
        );
        assert_eq!(
            serde_json::from_value::<PlanLimit>(json!(1000))
                .unwrap()
                .get(),
            1000
        );
    }
}
