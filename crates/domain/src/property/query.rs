//! What makes one query view well-formed: its definition (source, language,
//! and plan envelope), name, column selection, and sort terms. The view types
//! themselves are part of the graph model.

use super::PropertyError;
use crate::{QUERY_LANGUAGE, QUERY_VIEW_SORT_LIMIT, QueryDefinition, QueryView};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const QUERY_PLAN_LIMIT: usize = 32_768;
/// Maximum source accepted by a local query edit or raw-query execution.
/// Concurrent text may merge beyond it and is then projected as a conflict.
pub const MAX_QUERY_SOURCE_BYTES: usize = 65_536;

const VIEW_NAME_LIMIT: usize = 128;
const VIEW_COLUMN_LIMIT: usize = 128;
const VARIABLE_LIMIT: usize = 128;
/// A property key may itself occupy 128 bytes; its stable `property:` field
/// prefix still has to fit.
const LIST_FIELD_LIMIT: usize = 256;

/// The builder's structured description of a query.
///
/// A present plan is the sole execution authority; `source` is its derived,
/// ejectable explanation and is never an implicit raw fallback. A query with no
/// plan executes its source directly. The plan's `payload` grammar belongs to
/// the query layer, while the domain owns only what makes the envelope
/// well-formed: a JSON object, within bounds, carrying its own version.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryPlan {
    pub version: u32,
    pub payload: String,
}

impl QueryPlan {
    pub fn validate(&self) -> Result<(), PropertyError> {
        if self.version == 0 {
            return Err(PropertyError::InvalidDocument(
                "query plan version must be positive".to_owned(),
            ));
        }
        if self.payload.len() > QUERY_PLAN_LIMIT {
            return Err(PropertyError::StringTooLong);
        }
        let parsed = serde_json::from_str::<serde_json::Value>(&self.payload)
            .map_err(|_| PropertyError::InvalidDocument("query plan is not JSON".to_owned()))?;
        if !parsed.is_object() {
            return Err(PropertyError::InvalidDocument(
                "query plan must be a JSON object".to_owned(),
            ));
        }
        Ok(())
    }
}

impl QueryDefinition {
    /// The local edit budget. Merged text may exceed it, so structure
    /// validation leaves it out.
    pub(super) fn validate_source_budget(&self) -> Result<(), PropertyError> {
        if self.source.len() > MAX_QUERY_SOURCE_BYTES {
            return Err(PropertyError::StringTooLong);
        }
        Ok(())
    }
}

impl QueryView {
    /// Validates one independently stored view for a local write.
    pub fn validate(&self) -> Result<(), PropertyError> {
        self.validate_structure()?;
        self.definition.validate_source_budget()
    }

    /// Validates the atomic view fields while leaving the mergeable source
    /// byte budget to projection and execution policy.
    pub fn validate_structure(&self) -> Result<(), PropertyError> {
        if self.definition.language != QUERY_LANGUAGE {
            return Err(invalid("unsupported query language"));
        }
        if let Some(plan) = &self.definition.plan {
            plan.validate()?;
        }
        if self.name.is_empty() || self.name.len() > VIEW_NAME_LIMIT {
            return Err(invalid("invalid query view name"));
        }
        if self.columns.len() > VIEW_COLUMN_LIMIT
            || self
                .columns
                .iter()
                .any(|column| !bounded_name(&column.variable, VARIABLE_LIMIT))
        {
            return Err(invalid("invalid query view column selection"));
        }
        let mut variables = BTreeSet::new();
        if self
            .columns
            .iter()
            .any(|column| !variables.insert(column.variable.as_str()))
        {
            return Err(invalid("duplicate query view column"));
        }
        // A sort names a result variable, and each term is bounded exactly
        // as a column selection is. A term is not required to name a
        // variable the view lists: a query that has since dropped a column
        // keeps the order it had, and simply stops applying it. One variable
        // may appear once — ordering by the same column twice says nothing
        // the first term did not already say.
        if self.options.sort.len() > QUERY_VIEW_SORT_LIMIT {
            return Err(invalid("too many query view sort terms"));
        }
        let mut sorted = BTreeSet::new();
        for sort in &self.options.sort {
            if !bounded_name(&sort.variable, VARIABLE_LIMIT) {
                return Err(invalid("invalid query view sort variable"));
            }
            if !sorted.insert(sort.variable.as_str()) {
                return Err(invalid("duplicate query view sort variable"));
            }
        }
        if self.options.list_sort.len() > QUERY_VIEW_SORT_LIMIT {
            return Err(invalid("too many query list sort terms"));
        }
        let mut sorted_fields = BTreeSet::new();
        for sort in &self.options.list_sort {
            if !bounded_name(&sort.field, LIST_FIELD_LIMIT) {
                return Err(invalid("invalid query list sort field"));
            }
            if !sorted_fields.insert(sort.field.as_str()) {
                return Err(invalid("duplicate query list sort field"));
            }
        }
        Ok(())
    }
}

/// A name a view refers to: present, bounded, and free of control characters.
fn bounded_name(name: &str, limit: usize) -> bool {
    !name.is_empty() && name.len() <= limit && !name.chars().any(char::is_control)
}

fn invalid(reason: &str) -> PropertyError {
    PropertyError::InvalidDocument(reason.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PropertyDocument, QueryViewColumn, QueryViewFieldSort, QueryViewOptions, QueryViewSort,
    };

    #[test]
    fn query_conditions_disclosure_distinguishes_legacy_options_from_closed() {
        let mut options: QueryViewOptions =
            serde_json::from_str(r#"{"compact":true,"wrap":false}"#).unwrap();
        assert_eq!(options.conditions_open, None);
        assert!(
            serde_json::to_value(&options)
                .unwrap()
                .get("conditions_open")
                .is_none()
        );

        for open in [false, true] {
            options.conditions_open = Some(open);
            let encoded = serde_json::to_value(&options).unwrap();
            assert_eq!(encoded["conditions_open"], open);
            assert_eq!(
                serde_json::from_value::<QueryViewOptions>(encoded).unwrap(),
                options
            );
        }
    }

    #[test]
    fn query_view_columns_are_unique_and_bounded() {
        let mut document = PropertyDocument::default_query("SELECT * WHERE {}".to_owned());
        document.views[0].columns = vec![
            QueryViewColumn {
                variable: "task".to_owned(),
                hidden: false,
                width: Some(220),
            },
            QueryViewColumn {
                variable: "status".to_owned(),
                hidden: true,
                width: None,
            },
        ];
        assert!(document.validate().is_ok());
        document.views[0].columns[1].variable = "task".to_owned();
        assert!(document.validate().is_err());
    }

    #[test]
    fn query_view_sort_is_a_bounded_list_of_distinct_variables() {
        let mut document = PropertyDocument::default_query("SELECT * WHERE {}".to_owned());
        document.views[0].options.sort = vec![
            QueryViewSort {
                variable: "status".to_owned(),
                descending: true,
            },
            QueryViewSort {
                variable: "task".to_owned(),
                descending: false,
            },
        ];
        assert!(document.validate().is_ok());
        // Ordering by one column twice says nothing the first term did not.
        document.views[0].options.sort[1].variable = "status".to_owned();
        assert!(document.validate().is_err());
        document.views[0].options.sort = (0..=QUERY_VIEW_SORT_LIMIT)
            .map(|index| QueryViewSort {
                variable: format!("v{index}"),
                descending: false,
            })
            .collect();
        assert!(document.validate().is_err());
    }

    #[test]
    fn query_list_sort_is_a_bounded_list_of_distinct_fields() {
        let mut document = PropertyDocument::default_query("SELECT * WHERE {}".to_owned());
        document.views[0].options.list_sort = vec![
            QueryViewFieldSort {
                field: "content".to_owned(),
                descending: false,
            },
            QueryViewFieldSort {
                field: "property:builtin.task-priority".to_owned(),
                descending: true,
            },
        ];
        assert!(document.validate().is_ok());
        document.views[0].options.list_sort[1].field = "content".to_owned();
        assert!(document.validate().is_err());
        document.views[0].options.list_sort = (0..=QUERY_VIEW_SORT_LIMIT)
            .map(|index| QueryViewFieldSort {
                field: format!("property:user.field-{index}"),
                descending: false,
            })
            .collect();
        assert!(document.validate().is_err());
    }

    #[test]
    fn query_plan_accepts_a_bounded_json_object_only() {
        let mut document = PropertyDocument::default_query("SELECT * WHERE {}".to_owned());
        document.views[0].definition.plan = Some(QueryPlan {
            version: 1,
            payload: "{\"subject\":\"block\"}".to_owned(),
        });
        assert!(document.validate().is_ok());
        document.views[0].definition.plan = Some(QueryPlan {
            version: 1,
            payload: "[1,2]".to_owned(),
        });
        assert!(document.validate().is_err());
        document.views[0].definition.plan = Some(QueryPlan {
            version: 0,
            payload: "{}".to_owned(),
        });
        assert!(document.validate().is_err());
        document.views[0].definition.plan = Some(QueryPlan {
            version: 1,
            payload: format!("{{\"a\":\"{}\"}}", "x".repeat(QUERY_PLAN_LIMIT)),
        });
        assert!(document.validate().is_err());
    }
}
