//! The query document: the one structured property value, stored under
//! `builtin.query`, holding a set of views over one question.

use super::PropertyError;
use crate::{
    QUERY_LANGUAGE, QueryDefinition, QueryView, QueryViewId, QueryViewKind, QueryViewOptions,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const QUERY_PROPERTY_KEY: &str = "builtin.query";
pub const QUERY_DOCUMENT_SCHEMA: &str = "neoseq.query";
/// Public query-document shape version. Current storage writers encode query
/// authority in an atomic discriminated `plan_state` register; readers retain
/// compatibility with the earlier v2 `plan_version` + `plan` pair.
pub const QUERY_DOCUMENT_VERSION: u32 = 2;
/// Maximum number of query views published from one collaborative document.
/// Concurrent overflow remains canonical data and is projected as a conflict.
pub const MAX_QUERY_VIEWS: usize = 32;

#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyDocument {
    pub schema: String,
    pub version: u32,
    pub views: Vec<QueryView>,
    pub default_view_id: QueryViewId,
}

impl PropertyDocument {
    pub fn default_query(source: String) -> Self {
        Self {
            schema: QUERY_DOCUMENT_SCHEMA.to_owned(),
            version: QUERY_DOCUMENT_VERSION,
            // One view, named for what it shows rather than for how it is drawn.
            // A document used to be born with a `Table` and a `List` holding the
            // same rows under two names for their own shapes, which is chrome
            // rather than information: the layout is a *property* of a view, and
            // a second view is what a reader makes when they mean a second
            // question — not something the product guesses on their behalf.
            views: vec![QueryView {
                id: QueryViewId::new("all").expect("static query view id"),
                name: "All".to_owned(),
                definition: QueryDefinition {
                    source,
                    language: QUERY_LANGUAGE.to_owned(),
                    plan: None,
                },
                kind: QueryViewKind::Table,
                position: 0,
                columns: Vec::new(),
                options: QueryViewOptions::default(),
            }],
            default_view_id: QueryViewId::new("all").expect("static query view id"),
        }
    }

    /// Validates a document for a local write: its structure, and every
    /// view's source within the edit budget.
    pub fn validate(&self) -> Result<(), PropertyError> {
        self.validate_structure()?;
        for view in &self.views {
            view.definition.validate_source_budget()?;
        }
        Ok(())
    }

    /// Validates the bounded document exposed at command and projection
    /// boundaries. The raw collaborative map is totalized into this shape
    /// before calling this method.
    pub fn validate_structure(&self) -> Result<(), PropertyError> {
        if self.schema != QUERY_DOCUMENT_SCHEMA || self.version != QUERY_DOCUMENT_VERSION {
            return Err(PropertyError::UnsupportedDocument {
                schema: self.schema.clone(),
                version: self.version,
            });
        }
        if self.views.is_empty() || self.views.len() > MAX_QUERY_VIEWS {
            return Err(PropertyError::InvalidDocument(format!(
                "query document must contain between 1 and {MAX_QUERY_VIEWS} views"
            )));
        }
        let mut ids = BTreeSet::new();
        for view in &self.views {
            view.validate_structure()?;
            if !ids.insert(&view.id) {
                return Err(PropertyError::InvalidDocument(
                    "duplicate query view id".to_owned(),
                ));
            }
        }
        if !ids.contains(&self.default_view_id) {
            return Err(PropertyError::InvalidDocument(
                "default query view does not exist".to_owned(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_document_has_stable_views_and_validates_its_default() {
        let mut document = PropertyDocument::default_query("SELECT * WHERE {}".to_owned());
        assert!(document.validate().is_ok());
        document.default_view_id = QueryViewId::new("missing").unwrap();
        assert!(document.validate().is_err());
    }
}
