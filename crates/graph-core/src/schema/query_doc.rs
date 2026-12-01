//! The one codec for stored query documents and graph default queries.
//!
//! [`decode`] reads a document and reports the first way it departs from the
//! storage contract. The contract includes the structure of every live view
//! (name, columns, sort terms, language, plan envelope): each of those is one
//! register a peer validated before writing, so a merge cannot break it and a
//! replica may refuse a document that does. What a merge can produce from
//! valid writes (more views than the limit, no live view, an unavailable
//! default view, a source over its byte budget) is not an issue here; the
//! projection reports it as a conflict.
//!
//! Validation turns an issue into an error and projection quarantines the
//! document, so the server and every client read the same rules.

use super::{
    keys::{query_doc, root, settings},
    raw::{as_map, as_string, as_text, child_map, child_text, map_bool, map_string, map_u32},
};
use crate::core::CoreError;
use domain::{
    DefaultQueryId, PropertyDocument, QUERY_DOCUMENT_SCHEMA, QUERY_DOCUMENT_VERSION,
    QueryDefinition, QueryPlan, QueryView, QueryViewColumn, QueryViewId, QueryViewKind,
    QueryViewOptions,
};
use loro::{LoroDoc, LoroMap, LoroText, LoroValue, ValueOrContainer};

/// Version of the `graph_settings` map layout.
pub(crate) const GRAPH_SETTINGS_SCHEMA_VERSION: u32 = 1;

/// The storage version of the plan-state register's built form.
pub(crate) const QUERY_PLAN_STATE_VERSION: u32 = 1;

/// Atomic authority register for one query definition. The explicit Raw state
/// prevents legacy plan slots from becoming authoritative again after a plan
/// is removed.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum StoredPlanState {
    Raw,
    Built { version: u32, plan: QueryPlan },
}

/// How a stored query document departs from the storage contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QueryDocIssue {
    /// The header is missing or malformed.
    Header,
    /// A well-formed header of a schema or version this build does not read.
    Unsupported {
        schema: String,
        version: u32,
    },
    Invalid(String),
}

impl QueryDocIssue {
    pub(crate) fn describe(&self, label: &str) -> String {
        match self {
            Self::Header => format!("{label} header is missing or unsupported"),
            Self::Unsupported { schema, version } => {
                format!("{label} header is unsupported: {schema} version {version}")
            }
            Self::Invalid(reason) => format!("{label} {reason}"),
        }
    }

    pub(crate) fn into_error(self, label: &str) -> CoreError {
        CoreError::InvalidHierarchy(self.describe(label))
    }
}

fn issue(reason: impl Into<String>) -> QueryDocIssue {
    QueryDocIssue::Invalid(reason.into())
}

/// A decoded query document: every live view, in storage order.
#[derive(Debug, Clone)]
pub(crate) struct StoredQueryDocument {
    pub(crate) default_view_id: QueryViewId,
    /// Live views with their raw source text.
    pub(crate) views: Vec<QueryView>,
}

/// The header of a stored document.
pub(crate) fn header(document: &LoroMap) -> Result<(String, u32), QueryDocIssue> {
    let schema = map_string(document, query_doc::SCHEMA).ok_or(QueryDocIssue::Header)?;
    let version = map_u32(document, query_doc::VERSION).ok_or(QueryDocIssue::Header)?;
    Ok((schema, version))
}

/// Decodes one stored query document.
pub(crate) fn decode(document: &LoroMap) -> Result<StoredQueryDocument, QueryDocIssue> {
    let (schema, version) = header(document)?;
    if schema != QUERY_DOCUMENT_SCHEMA || version != QUERY_DOCUMENT_VERSION {
        return Err(QueryDocIssue::Unsupported { schema, version });
    }
    let default_view_id = map_string(document, query_doc::DEFAULT_VIEW_ID)
        .and_then(|value| QueryViewId::new(value).ok())
        .ok_or_else(|| issue("default view is invalid"))?;
    let views = child_map(document, query_doc::VIEWS)
        .ok_or_else(|| issue("views are missing or not a map"))?;
    let mut decoded = Vec::new();
    for raw_id in views.keys() {
        let value = views
            .get(&raw_id)
            .ok_or_else(|| issue(format!("view {raw_id} disappeared")))?;
        if let Some(view) = decode_view(&raw_id, value)? {
            decoded.push(view);
        }
    }
    Ok(StoredQueryDocument {
        default_view_id,
        views: decoded,
    })
}

/// One view entry; `None` for a removed view.
fn decode_view(raw_id: &str, value: ValueOrContainer) -> Result<Option<QueryView>, QueryDocIssue> {
    let id =
        QueryViewId::new(raw_id).map_err(|_| issue(format!("view id is invalid: {raw_id}")))?;
    let view = as_map(value).ok_or_else(|| issue(format!("view {raw_id} is not a map")))?;
    let deleted = map_bool(&view, query_doc::VIEW_DELETED)
        .ok_or_else(|| issue(format!("view {raw_id} tombstone is invalid")))?;
    if deleted {
        return Ok(None);
    }
    let name = map_string(&view, query_doc::VIEW_NAME)
        .ok_or_else(|| issue(format!("view {raw_id} name is invalid")))?;
    let kind = match map_string(&view, query_doc::VIEW_KIND).as_deref() {
        Some(query_doc::VIEW_KIND_TABLE) => QueryViewKind::Table,
        Some(query_doc::VIEW_KIND_LIST) => QueryViewKind::List,
        _ => return Err(issue(format!("view {raw_id} kind is invalid"))),
    };
    let position = map_u32(&view, query_doc::VIEW_POSITION)
        .ok_or_else(|| issue(format!("view {raw_id} position is invalid")))?;
    let columns = map_string(&view, query_doc::VIEW_COLUMNS)
        .and_then(|value| serde_json::from_str::<Vec<QueryViewColumn>>(&value).ok())
        .ok_or_else(|| issue(format!("view {raw_id} columns are invalid")))?;
    // Presentation switches decode leniently: a view written by a peer that
    // predates them, or by one that added a switch this build does not know,
    // still opens on this build's defaults.
    let options = map_string(&view, query_doc::VIEW_OPTIONS)
        .ok_or_else(|| issue(format!("view {raw_id} options are invalid")))?;
    let options = serde_json::from_str::<QueryViewOptions>(&options).unwrap_or_default();
    let definition = child_map(&view, query_doc::VIEW_DEFINITION)
        .ok_or_else(|| issue(format!("view {raw_id} definition is missing or not a map")))?;
    let definition = decode_definition(&definition, &format!("view {raw_id}"))?;
    let view = QueryView {
        id,
        name,
        definition,
        kind,
        position,
        columns,
        options,
    };
    view.validate_structure()
        .map_err(|error| issue(format!("view {raw_id} is invalid: {error}")))?;
    Ok(Some(view))
}

/// A definition with its raw stored source.
fn decode_definition(definition: &LoroMap, label: &str) -> Result<QueryDefinition, QueryDocIssue> {
    let language = map_string(definition, query_doc::LANGUAGE)
        .ok_or_else(|| issue(format!("{label} query language is invalid")))?;
    let source = child_text(definition, query_doc::SOURCE)
        .ok_or_else(|| issue(format!("{label} query source is missing or not text")))?
        .to_string();
    let plan = decode_plan_state(definition, label)
        .map_err(|error| QueryDocIssue::Invalid(error.to_string()))?;
    Ok(QueryDefinition {
        source,
        language,
        plan,
    })
}

/// Decodes the one authoritative plan-state register, falling back to the
/// legacy two-slot envelope only when that register is absent.
///
/// This is deliberately a storage/domain decoder: it validates the opaque
/// [`QueryPlan`] envelope without asking the query compiler to understand its
/// version, so positive future plan versions remain opaque causal data that
/// the server can relay unchanged.
pub(crate) fn decode_plan_state(
    definition: &LoroMap,
    label: &str,
) -> Result<Option<QueryPlan>, CoreError> {
    let invalid = |message: String| CoreError::InvalidHierarchy(message);
    // The discriminated register is authoritative. Legacy values beside it are
    // inert, including when the canonical state explicitly says Raw.
    if let Some(value) = definition.get(query_doc::PLAN_STATE) {
        let encoded = as_string(value)
            .ok_or_else(|| invalid(format!("{label} query plan state is invalid")))?;
        let state: StoredPlanState = serde_json::from_str(&encoded)
            .map_err(|_| invalid(format!("{label} query plan state is invalid")))?;
        return match state {
            StoredPlanState::Raw => Ok(None),
            StoredPlanState::Built { version, plan } => {
                if version != QUERY_PLAN_STATE_VERSION {
                    return Err(invalid(format!(
                        "{label} query plan storage version is unsupported"
                    )));
                }
                plan.validate()?;
                Ok(Some(plan))
            }
        };
    }

    // Read compatibility for documents written before `plan_state`. Presence
    // is checked separately from type so malformed or partial pairs cannot be
    // mistaken for a Raw definition.
    let version = definition.get(query_doc::LEGACY_PLAN_VERSION);
    let payload = definition.get(query_doc::LEGACY_PLAN);
    match (version, payload) {
        (None, None) => Ok(None),
        (
            Some(ValueOrContainer::Value(LoroValue::I64(version))),
            Some(ValueOrContainer::Value(LoroValue::String(payload))),
        ) => {
            let version = u32::try_from(version)
                .map_err(|_| invalid(format!("{label} query plan version is invalid")))?;
            let plan = QueryPlan {
                version,
                payload: (*payload).clone(),
            };
            plan.validate()?;
            Ok(Some(plan))
        }
        _ => Err(invalid(format!(
            "{label} query plan is incomplete or invalid"
        ))),
    }
}

// Default queries.

/// One live default-query entry.
#[derive(Debug, Clone)]
pub(crate) struct StoredDefaultQuery {
    pub(crate) id: DefaultQueryId,
    pub(crate) title: String,
    pub(crate) position: u32,
    pub(crate) document: LoroMap,
}

/// The default-query map of a graph whose settings this build reads.
pub(crate) fn default_queries(doc: &LoroDoc) -> Result<LoroMap, QueryDocIssue> {
    let settings = doc.get_map(root::GRAPH_SETTINGS);
    if map_u32(&settings, settings::SCHEMA_VERSION) != Some(GRAPH_SETTINGS_SCHEMA_VERSION) {
        return Err(issue("graph settings schema is missing or unsupported"));
    }
    child_map(&settings, settings::DEFAULT_QUERIES)
        .ok_or_else(|| issue("graph default queries map is missing"))
}

/// Every live default query, ordered by position then ID, with its document
/// not yet decoded. The title limit is a register limit, so a merge cannot
/// exceed it.
pub(crate) fn decode_default_queries(
    doc: &LoroDoc,
) -> Result<Vec<StoredDefaultQuery>, QueryDocIssue> {
    let queries = default_queries(doc)?;
    let mut stored = Vec::new();
    for raw_id in queries.keys() {
        let value = queries
            .get(&raw_id)
            .ok_or_else(|| issue(format!("default query {raw_id} disappeared")))?;
        if let Some(query) = decode_default_query(&raw_id, value)? {
            stored.push(query);
        }
    }
    stored.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(stored)
}

fn decode_default_query(
    raw_id: &str,
    value: ValueOrContainer,
) -> Result<Option<StoredDefaultQuery>, QueryDocIssue> {
    let id = DefaultQueryId::new(raw_id)
        .map_err(|_| issue(format!("default query id is invalid: {raw_id}")))?;
    let entry =
        as_map(value).ok_or_else(|| issue(format!("default query {raw_id} is not a map")))?;
    let deleted = map_bool(&entry, settings::ENTRY_DELETED)
        .ok_or_else(|| issue(format!("default query {raw_id} tombstone is invalid")))?;
    if deleted {
        return Ok(None);
    }
    let title = map_string(&entry, settings::ENTRY_TITLE)
        .ok_or_else(|| issue(format!("default query {raw_id} title is invalid")))?;
    if title.chars().count() > crate::policy::MAX_DEFAULT_QUERY_TITLE {
        return Err(issue(format!("default query {raw_id} title is too long")));
    }
    let position = map_u32(&entry, settings::ENTRY_POSITION)
        .ok_or_else(|| issue(format!("default query {raw_id} position is invalid")))?;
    let document = child_map(&entry, settings::ENTRY_DOCUMENT)
        .ok_or_else(|| issue(format!("default query {raw_id} document is missing")))?;
    Ok(Some(StoredDefaultQuery {
        id,
        title,
        position,
        document,
    }))
}

/// The entry of one live default query.
pub(crate) fn default_query(doc: &LoroDoc, id: &DefaultQueryId) -> Option<LoroMap> {
    let entry = child_map(&default_queries(doc).ok()?, id.as_str())?;
    (map_bool(&entry, settings::ENTRY_DELETED) == Some(false)).then_some(entry)
}

// Writers. They write exactly what they are given; command lowering owns the
// policy that decides what may be written.

/// The presentation registers of one view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ViewPresentation {
    pub(crate) id: QueryViewId,
    pub(crate) name: String,
    pub(crate) kind: QueryViewKind,
    pub(crate) position: u32,
    pub(crate) columns: Vec<QueryViewColumn>,
    pub(crate) options: QueryViewOptions,
}

impl From<&QueryView> for ViewPresentation {
    fn from(view: &QueryView) -> Self {
        Self {
            id: view.id.clone(),
            name: view.name.clone(),
            kind: view.kind,
            position: view.position,
            columns: view.columns.clone(),
            options: view.options.clone(),
        }
    }
}

/// Replaces a document's header and views with a snapshot.
pub(crate) fn write_document(
    document: &LoroMap,
    snapshot: &PropertyDocument,
) -> Result<(), CoreError> {
    document.insert(query_doc::SCHEMA, snapshot.schema.as_str())?;
    document.insert(query_doc::VERSION, i64::from(snapshot.version))?;
    document.insert(
        query_doc::DEFAULT_VIEW_ID,
        snapshot.default_view_id.as_str(),
    )?;
    let views = document.ensure_mergeable_map(query_doc::VIEWS)?;
    for view_id in views.keys() {
        views.delete(&view_id)?;
    }
    for view in &snapshot.views {
        put_view(
            document,
            &ViewPresentation::from(view),
            Some(&view.definition),
        )?;
    }
    Ok(())
}

/// Writes a view's presentation, and its definition when given. Editing an
/// existing view never clears its tombstone, so a concurrent remove wins over
/// writes to the view's other fields; recreating a view uses a new stable ID.
pub(crate) fn put_view(
    document: &LoroMap,
    presentation: &ViewPresentation,
    definition: Option<&QueryDefinition>,
) -> Result<(), CoreError> {
    let stored = document
        .ensure_mergeable_map(query_doc::VIEWS)?
        .ensure_mergeable_map(presentation.id.as_str())?;
    stored.insert(query_doc::VIEW_NAME, presentation.name.as_str())?;
    stored.insert(
        query_doc::VIEW_KIND,
        match presentation.kind {
            QueryViewKind::Table => query_doc::VIEW_KIND_TABLE,
            QueryViewKind::List => query_doc::VIEW_KIND_LIST,
        },
    )?;
    stored.insert(query_doc::VIEW_POSITION, i64::from(presentation.position))?;
    stored.insert(
        query_doc::VIEW_COLUMNS,
        serde_json::to_string(&presentation.columns)?,
    )?;
    stored.insert(
        query_doc::VIEW_OPTIONS,
        serde_json::to_string(&presentation.options)?,
    )?;
    if let Some(definition) = definition {
        stored.insert(query_doc::VIEW_DELETED, false)?;
        let target = stored.ensure_mergeable_map(query_doc::VIEW_DEFINITION)?;
        target.insert(query_doc::LANGUAGE, definition.language.as_str())?;
        replace_text(&source_text(&target)?, &definition.source)?;
        write_plan_state(&target, definition.plan.as_ref())?;
    }
    Ok(())
}

/// Marks a view removed.
pub(crate) fn remove_view(document: &LoroMap, view_id: &QueryViewId) -> Result<(), CoreError> {
    child_map(document, query_doc::VIEWS)
        .and_then(|views| child_map(&views, view_id.as_str()))
        .ok_or_else(|| {
            domain::PropertyError::InvalidDocument("query view does not exist".to_owned())
        })?
        .insert(query_doc::VIEW_DELETED, true)?;
    Ok(())
}

pub(crate) fn set_default_view(document: &LoroMap, view_id: &QueryViewId) -> Result<(), CoreError> {
    document.insert(query_doc::DEFAULT_VIEW_ID, view_id.as_str())?;
    Ok(())
}

/// Whether a view entry exists under this ID, removed or not.
pub(crate) fn has_view_entry(document: &LoroMap, view_id: &QueryViewId) -> bool {
    child_map(document, query_doc::VIEWS).is_some_and(|views| views.get(view_id.as_str()).is_some())
}

/// The definition map of a live view.
pub(crate) fn require_definition(
    document: &LoroMap,
    view_id: &QueryViewId,
) -> Result<LoroMap, CoreError> {
    let missing = || domain::PropertyError::InvalidDocument("query view does not exist".to_owned());
    let view = child_map(document, query_doc::VIEWS)
        .and_then(|views| child_map(&views, view_id.as_str()))
        .ok_or_else(missing)?;
    if map_bool(&view, query_doc::VIEW_DELETED) == Some(true) {
        return Err(missing().into());
    }
    child_map(&view, query_doc::VIEW_DEFINITION).ok_or_else(|| {
        domain::PropertyError::InvalidDocument("query view definition is missing".to_owned()).into()
    })
}

/// The collaborative source text of a definition.
pub(crate) fn source_text(definition: &LoroMap) -> Result<LoroText, CoreError> {
    Ok(definition.ensure_mergeable_text(query_doc::SOURCE)?)
}

/// Every stored source text of a document, removed views included.
pub(crate) fn source_texts(document: &LoroMap) -> Vec<LoroText> {
    let Some(views) = child_map(document, query_doc::VIEWS) else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    views.for_each(|_, value| {
        if let Some(source) = as_map(value)
            .and_then(|view| child_map(&view, query_doc::VIEW_DEFINITION))
            .and_then(|definition| definition.get(query_doc::SOURCE))
            .and_then(as_text)
        {
            sources.push(source);
        }
    });
    sources
}

/// Writes the complete query authority with one LWW map operation.
pub(crate) fn write_plan_state(
    definition: &LoroMap,
    plan: Option<&QueryPlan>,
) -> Result<(), CoreError> {
    let state = plan.map_or(StoredPlanState::Raw, |plan| StoredPlanState::Built {
        version: QUERY_PLAN_STATE_VERSION,
        plan: plan.clone(),
    });
    definition.insert(query_doc::PLAN_STATE, serde_json::to_string(&state)?)?;
    Ok(())
}

/// Inserts a default-query entry with its document.
pub(crate) fn insert_default_query(
    doc: &LoroDoc,
    id: &DefaultQueryId,
    title: &str,
    position: u32,
    document: &PropertyDocument,
) -> Result<(), CoreError> {
    let entry = require_default_queries(doc)?.ensure_mergeable_map(id.as_str())?;
    entry.insert(settings::ENTRY_TITLE, title)?;
    entry.insert(settings::ENTRY_POSITION, i64::from(position))?;
    entry.insert(settings::ENTRY_DELETED, false)?;
    write_document(
        &entry.ensure_mergeable_map(settings::ENTRY_DOCUMENT)?,
        document,
    )
}

pub(crate) fn set_default_query_title(entry: &LoroMap, title: &str) -> Result<(), CoreError> {
    entry.insert(settings::ENTRY_TITLE, title)?;
    Ok(())
}

pub(crate) fn set_default_query_position(entry: &LoroMap, position: u32) -> Result<(), CoreError> {
    entry.insert(settings::ENTRY_POSITION, i64::from(position))?;
    Ok(())
}

pub(crate) fn set_default_query_deleted(entry: &LoroMap, deleted: bool) -> Result<(), CoreError> {
    entry.insert(settings::ENTRY_DELETED, deleted)?;
    Ok(())
}

/// The default-query map, for writing.
pub(crate) fn require_default_queries(doc: &LoroDoc) -> Result<LoroMap, CoreError> {
    default_queries(doc).map_err(|issue| match issue {
        QueryDocIssue::Invalid(reason) => CoreError::InvalidHierarchy(reason),
        issue => issue.into_error("graph settings"),
    })
}

/// The entry of a default query of any state, for writing.
pub(crate) fn default_query_entry(doc: &LoroDoc, id: &DefaultQueryId) -> Option<LoroMap> {
    child_map(&default_queries(doc).ok()?, id.as_str())
}

pub(crate) fn replace_text(text: &LoroText, content: &str) -> Result<(), CoreError> {
    if text.len_unicode() > 0 {
        text.delete(0, text.len_unicode())?;
    }
    if !content.is_empty() {
        text.insert(0, content)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::keys::query_doc;

    fn future_plan() -> QueryPlan {
        QueryPlan {
            version: domain::QUERY_PLAN_VERSION + 1,
            payload: r#"{"future":true}"#.to_owned(),
        }
    }

    #[test]
    fn canonical_plan_state_is_the_complete_authority() {
        let doc = LoroDoc::new();
        let definition = doc.get_map("definition");
        definition.insert("plan_version", 0_i64).unwrap();
        definition.insert("plan", "not json").unwrap();
        definition
            .insert(
                query_doc::PLAN_STATE,
                serde_json::to_string(&StoredPlanState::Raw).unwrap(),
            )
            .unwrap();

        assert_eq!(decode_plan_state(&definition, "definition").unwrap(), None);

        let plan = future_plan();
        definition
            .insert(
                query_doc::PLAN_STATE,
                serde_json::to_string(&StoredPlanState::Built {
                    version: QUERY_PLAN_STATE_VERSION,
                    plan: plan.clone(),
                })
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            decode_plan_state(&definition, "definition").unwrap(),
            Some(plan)
        );

        // A present but malformed authority never falls back to a valid legacy
        // pair beside it.
        definition.insert("plan_version", 1_i64).unwrap();
        definition.insert("plan", "{}").unwrap();
        definition.insert(query_doc::PLAN_STATE, "{").unwrap();
        assert!(matches!(
            decode_plan_state(&definition, "definition"),
            Err(CoreError::InvalidHierarchy(message))
                if message == "definition query plan state is invalid"
        ));
    }

    #[test]
    fn legacy_plan_state_requires_one_complete_valid_envelope() {
        let doc = LoroDoc::new();
        let definition = doc.get_map("definition");
        assert_eq!(decode_plan_state(&definition, "definition").unwrap(), None);

        definition.insert("plan_version", 2_i64).unwrap();
        assert!(matches!(
            decode_plan_state(&definition, "definition"),
            Err(CoreError::InvalidHierarchy(message))
                if message == "definition query plan is incomplete or invalid"
        ));

        let plan = future_plan();
        definition
            .insert("plan_version", i64::from(plan.version))
            .unwrap();
        definition.insert("plan", plan.payload.as_str()).unwrap();
        assert_eq!(
            decode_plan_state(&definition, "definition").unwrap(),
            Some(plan)
        );

        definition.insert("plan_version", "2").unwrap();
        assert!(matches!(
            decode_plan_state(&definition, "definition"),
            Err(CoreError::InvalidHierarchy(message))
                if message == "definition query plan is incomplete or invalid"
        ));
    }
}
