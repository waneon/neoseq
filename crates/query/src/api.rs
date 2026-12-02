//! The public request, result, and error types of the query boundary.

use crate::index::catalog::CatalogProperty;
use crate::plan::semantics::SubjectVocabulary;
use crate::plan::{BuiltResultColumn, BuiltResultField};
use crate::{LogicalQuery, PlanSubject};
use domain::{MAX_QUERY_SOURCE_BYTES, OutlineOwner};
use oxigraph::store::StorageError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QueryEntityRef {
    Page { id: String },
    Block { owner: OutlineOwner, id: String },
    Tag { id: String },
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RdfTerm {
    Iri {
        value: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        entity: Option<QueryEntityRef>,
    },
    Literal {
        value: String,
        datatype: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        language: Option<String>,
    },
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryBudget {
    pub max_source_bytes: usize,
    pub max_algebra_operators: usize,
    pub max_bindings: usize,
    pub max_rows: usize,
    pub max_values: usize,
    pub max_result_bytes: usize,
}

impl Default for QueryBudget {
    fn default() -> Self {
        Self {
            // A stored query source is never larger than a document may hold.
            max_source_bytes: MAX_QUERY_SOURCE_BYTES,
            max_algebra_operators: 512,
            max_bindings: 64,
            max_rows: 1_000,
            max_values: 100_000,
            max_result_bytes: 8 * 1024 * 1024,
        }
    }
}

impl QueryBudget {
    pub(crate) fn bounded(self) -> Self {
        let ceiling = Self::default();
        Self {
            max_source_bytes: self.max_source_bytes.min(ceiling.max_source_bytes),
            max_algebra_operators: self
                .max_algebra_operators
                .min(ceiling.max_algebra_operators),
            max_bindings: self.max_bindings.min(ceiling.max_bindings),
            max_rows: self.max_rows.min(ceiling.max_rows),
            max_values: self.max_values.min(ceiling.max_values),
            max_result_bytes: self.max_result_bytes.min(ceiling.max_result_bytes),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryRequest {
    pub language: String,
    pub source: String,
    #[serde(default)]
    pub bindings: BTreeMap<String, RdfTerm>,
    #[serde(default)]
    pub budget: QueryBudget,
}

/// A query request whose executable representation is already typed algebra.
///
/// Product query builders should use this path. `QueryRequest` remains the raw
/// SPARQL compatibility boundary and lowers into this request before execution.
#[derive(Debug, Clone, PartialEq)]
pub struct LogicalQueryRequest {
    pub query: LogicalQuery,
    pub bindings: BTreeMap<String, RdfTerm>,
    pub budget: QueryBudget,
}

impl LogicalQueryRequest {
    pub fn new(query: LogicalQuery) -> Self {
        Self {
            query,
            bindings: BTreeMap::new(),
            budget: QueryBudget::default(),
        }
    }
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QueryResult {
    Built {
        subject: PlanSubject,
        columns: Vec<BuiltResultColumn>,
        /// The order fields the request asked for, in its order.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        fields: Option<Vec<BuiltResultField>>,
        rows: Vec<BuiltResultRow>,
        revision: u64,
        frontier: String,
    },
    Select {
        variables: Vec<String>,
        rows: Vec<BTreeMap<String, RdfTerm>>,
        revision: u64,
        frontier: String,
    },
    Ask {
        value: bool,
        revision: u64,
        frontier: String,
    },
    Catalog {
        /// Every stored property key with the types its values have.
        properties: Vec<CatalogProperty>,
        vocabulary: Vec<SubjectVocabulary>,
        revision: u64,
        frontier: String,
    },
}

/// An entity row owns its identity independently of the projected fields.
/// Empty fields remain empty vectors.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltResultRow {
    pub subject: QueryEntityRef,
    pub values: BTreeMap<String, Vec<RdfTerm>>,
    /// Order field values by field id, when the request asked for any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub fields: Option<BTreeMap<String, Vec<RdfTerm>>>,
}

#[derive(Debug, Error)]
pub enum QueryError {
    #[error("unsupported query language: {0}")]
    UnsupportedLanguage(String),
    #[error("query source exceeds the configured budget")]
    SourceBudget,
    #[error("query has too many bound variables")]
    BindingBudget,
    #[error("query algebra exceeds the configured budget")]
    AlgebraBudget,
    #[error("query output exceeds the configured row budget")]
    RowBudget,
    #[error("query result value or byte budget exceeded")]
    ResultBudget,
    #[error("SPARQL syntax error: {0}")]
    Syntax(String),
    #[error("invalid built query plan: {0}")]
    InvalidPlan(String),
    #[error("query form is not allowed: {0}")]
    Disallowed(String),
    #[error("invalid RDF term: {0}")]
    InvalidTerm(String),
    #[error("RDF index failure: {0}")]
    Index(String),
    #[error("SPARQL evaluation failed: {0}")]
    Evaluation(String),
}

impl From<StorageError> for QueryError {
    fn from(error: StorageError) -> Self {
        Self::Index(error.to_string())
    }
}

pub(crate) fn index_error(error: impl std::fmt::Display) -> QueryError {
    QueryError::Index(error.to_string())
}

pub(crate) fn term_error(error: impl std::fmt::Display) -> QueryError {
    QueryError::InvalidTerm(error.to_string())
}
