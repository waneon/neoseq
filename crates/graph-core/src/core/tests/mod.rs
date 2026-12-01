//! Behavioral tests of `GraphCore`, one file per topic.

mod admission;
mod batch;
mod content;
mod entities;
mod entity_kind;
mod fragments;
mod history;
mod projection;
mod properties;
mod queries;
mod structure;

use super::*;
use crate::schema::raw::as_text;
use domain::{
    BlockContentSplice, CommandId, ContentRangeChange, InlineContent, LocalDate, MarkdownSplice,
    PropertyChange, QueryView, QueryViewColumn, QueryViewFieldSort, QueryViewKind,
    QueryViewOptions, QueryViewSort, SplitPlacement,
};

fn graph() -> GraphId {
    GraphId::new("test-graph").unwrap()
}
fn envelope(id: &str, command: Command) -> CommandEnvelope {
    CommandEnvelope {
        graph_id: graph(),
        command_id: CommandId::new(id).unwrap(),
        command,
    }
}
fn page() -> PageId {
    PageId::new("home").unwrap()
}
fn query_definition(source: &str) -> QueryDefinition {
    QueryDefinition {
        source: source.to_owned(),
        language: domain::QUERY_LANGUAGE.to_owned(),
        plan: None,
    }
}
fn query_plan(subject: &str) -> QueryPlan {
    QueryPlan {
        version: domain::QUERY_PLAN_VERSION,
        payload: serde_json::json!({
            "version": domain::QUERY_PLAN_VERSION,
            "grain": "entity",
            "subject": subject,
            "where": {
                "kind": "group",
                "id": "root",
                "match": "all",
                "children": [],
            },
            "columns": [{
                "id": "subject",
                "source": { "kind": "subject" },
            }],
            "limit": 100,
        })
        .to_string(),
    }
}
fn insert_root(
    core: &mut GraphCore,
    command_id: &str,
    page_id: &PageId,
    index: usize,
    markdown: &str,
) -> BlockId {
    core.execute(
        envelope(
            command_id,
            Command::InsertBlock {
                owner: OutlineOwner::Page {
                    id: page_id.clone(),
                },
                parent: None,
                index,
                markdown: markdown.into(),
            },
        ),
        "t2",
    )
    .unwrap()
    .result
    .created_block
    .unwrap()
}

fn ensure_regular_page(core: &mut GraphCore, command_id: &str, page_id: &PageId) {
    core.execute(
        envelope(
            command_id,
            Command::EnsurePage {
                page_id: page_id.clone(),
                title: page_id.as_str().into(),
            },
        ),
        "t1",
    )
    .unwrap();
}

fn property_bag(fields: Vec<PropertyField>) -> PropertyBag {
    PropertyBag::try_from(fields).unwrap()
}

fn property_string<'a>(bag: &'a PropertyBag, raw_key: &str) -> Option<&'a str> {
    match bag.get(raw_key)?.values.first()? {
        PropertyValue::String(value) => Some(value.as_str()),
        _ => None,
    }
}

fn property_date<'a>(bag: &'a PropertyBag, raw_key: &str) -> Option<&'a str> {
    match bag.get(raw_key)?.values.first()? {
        PropertyValue::Date(value) => Some(value.as_str()),
        _ => None,
    }
}
