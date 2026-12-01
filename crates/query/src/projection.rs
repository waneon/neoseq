//! Loro-to-RDF projection of one page or tag publication unit.

use crate::vocab::{
    DEFAULT_PROPERTY_NS, NEO_NS, PROPERTY_KEY_NS, PROPERTY_NS, encode_component, entity_iri, named,
    named_ref,
};
use crate::{QueryEntityRef, QueryError};
use domain::{
    BlockSnapshot, GraphId, OutlineOwner, PageSnapshot, PropertyBag, PropertyValue, TagId,
    TagSnapshot,
};
use oxigraph::model::{
    Literal, NamedNode, Term, Triple,
    vocab::{rdf, xsd},
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Default)]
pub(crate) struct Projection {
    pub(crate) entities: BTreeMap<String, HashSet<Triple>>,
    pub(crate) entity_refs: BTreeMap<String, QueryEntityRef>,
    pub(crate) owner_entities: BTreeMap<OutlineOwner, BTreeSet<String>>,
    pub(crate) entity_text: BTreeMap<String, String>,
}

pub(crate) fn project_page(
    projection: &mut Projection,
    graph_id: &GraphId,
    page: &PageSnapshot,
) -> Result<(), QueryError> {
    let page_iri = entity_iri(graph_id, "page", page.id.as_str())?;
    let key = page_iri.as_str().to_owned();
    projection.entity_refs.insert(
        key.clone(),
        QueryEntityRef::Page {
            id: page.id.to_string(),
        },
    );
    let mut triples = HashSet::new();
    triples.insert(Triple::new(
        page_iri.clone(),
        rdf::TYPE,
        named(&format!("{NEO_NS}Page"))?,
    ));
    triples.insert(Triple::new(
        page_iri.clone(),
        named_ref("content")?,
        Literal::new_simple_literal(&page.title),
    ));
    add_properties(
        &mut triples,
        &page_iri,
        &page.properties,
        PROPERTY_NS,
        graph_id,
    )?;
    add_tags(&mut triples, &page_iri, &page.tags, graph_id)?;
    projection
        .owner_entities
        .entry(OutlineOwner::Page {
            id: page.id.clone(),
        })
        .or_default()
        .insert(key.clone());
    projection
        .entity_text
        .insert(key.clone(), page.title.clone());
    projection.entities.insert(key, triples);
    let owner = OutlineOwner::Page {
        id: page.id.clone(),
    };
    for (index, block) in page.blocks.iter().enumerate() {
        project_block(projection, graph_id, &owner, &page_iri, block, index)?;
    }
    Ok(())
}

pub(crate) fn project_tag(
    projection: &mut Projection,
    graph_id: &GraphId,
    tag: &TagSnapshot,
) -> Result<(), QueryError> {
    let tag_iri = entity_iri(graph_id, "tag", tag.id.as_str())?;
    let key = tag_iri.as_str().to_owned();
    projection.entity_refs.insert(
        key.clone(),
        QueryEntityRef::Tag {
            id: tag.id.to_string(),
        },
    );
    let mut triples = HashSet::new();
    triples.insert(Triple::new(
        tag_iri.clone(),
        rdf::TYPE,
        named(&format!("{NEO_NS}Tag"))?,
    ));
    triples.insert(Triple::new(
        tag_iri.clone(),
        named_ref("name")?,
        Literal::new_simple_literal(&tag.name),
    ));
    add_properties(
        &mut triples,
        &tag_iri,
        &tag.properties,
        PROPERTY_NS,
        graph_id,
    )?;
    add_properties(
        &mut triples,
        &tag_iri,
        &tag.defaults,
        DEFAULT_PROPERTY_NS,
        graph_id,
    )?;
    projection
        .owner_entities
        .entry(OutlineOwner::Tag { id: tag.id.clone() })
        .or_default()
        .insert(key.clone());
    projection.entity_text.insert(key.clone(), tag.name.clone());
    projection.entities.insert(key, triples);
    let owner = OutlineOwner::Tag { id: tag.id.clone() };
    for (index, block) in tag.blocks.iter().enumerate() {
        project_block(projection, graph_id, &owner, &tag_iri, block, index)?;
    }
    Ok(())
}

pub(crate) fn project_block(
    projection: &mut Projection,
    graph_id: &GraphId,
    owner: &OutlineOwner,
    parent: &NamedNode,
    block: &BlockSnapshot,
    sibling_index: usize,
) -> Result<(), QueryError> {
    let block_iri = entity_iri(graph_id, "block", block.id.as_str())?;
    let owner_iri = match owner {
        OutlineOwner::Page { id } => entity_iri(graph_id, "page", id.as_str())?,
        OutlineOwner::Tag { id } => entity_iri(graph_id, "tag", id.as_str())?,
    };
    let key = block_iri.as_str().to_owned();
    projection.entity_refs.insert(
        key.clone(),
        QueryEntityRef::Block {
            owner: owner.clone(),
            id: block.id.to_string(),
        },
    );
    let mut triples = HashSet::new();
    triples.insert(Triple::new(
        block_iri.clone(),
        rdf::TYPE,
        named(&format!("{NEO_NS}Block"))?,
    ));
    triples.insert(Triple::new(
        block_iri.clone(),
        named_ref("content")?,
        Literal::new_simple_literal(&block.markdown),
    ));
    for reference in &block.page_references {
        triples.insert(Triple::new(
            block_iri.clone(),
            named_ref("references")?,
            entity_iri(graph_id, "page", reference.page_id.as_str())?,
        ));
    }
    triples.insert(Triple::new(
        block_iri.clone(),
        named_ref("owner")?,
        owner_iri.clone(),
    ));
    if matches!(owner, OutlineOwner::Page { .. }) {
        triples.insert(Triple::new(
            block_iri.clone(),
            named_ref("page")?,
            owner_iri,
        ));
    }
    triples.insert(Triple::new(
        block_iri.clone(),
        named_ref("parent")?,
        parent.clone(),
    ));
    triples.insert(Triple::new(
        block_iri.clone(),
        named_ref("siblingIndex")?,
        Literal::from(sibling_index as i64),
    ));
    add_properties(
        &mut triples,
        &block_iri,
        &block.properties,
        PROPERTY_NS,
        graph_id,
    )?;
    add_tags(&mut triples, &block_iri, &block.tags, graph_id)?;
    projection
        .owner_entities
        .entry(owner.clone())
        .or_default()
        .insert(key.clone());
    projection
        .entity_text
        .insert(key.clone(), block.markdown.clone());
    projection.entities.insert(key, triples);
    for (index, child) in block.children.iter().enumerate() {
        project_block(projection, graph_id, owner, &block_iri, child, index)?;
    }
    Ok(())
}

pub(crate) fn add_tags(
    triples: &mut HashSet<Triple>,
    subject: &NamedNode,
    tags: &[TagId],
    graph_id: &GraphId,
) -> Result<(), QueryError> {
    for tag in tags {
        triples.insert(Triple::new(
            subject.clone(),
            named_ref("tag")?,
            entity_iri(graph_id, "tag", tag.as_str())?,
        ));
    }
    Ok(())
}

pub(crate) fn add_properties(
    triples: &mut HashSet<Triple>,
    subject: &NamedNode,
    bag: &PropertyBag,
    namespace: &str,
    graph_id: &GraphId,
) -> Result<(), QueryError> {
    let presence = if namespace == DEFAULT_PROPERTY_NS {
        named_ref("hasDefaultProperty")?
    } else {
        named_ref("hasProperty")?
    };
    for field in bag {
        triples.insert(Triple::new(
            subject.clone(),
            presence.clone(),
            named(&format!(
                "{PROPERTY_KEY_NS}{}",
                encode_component(field.key.as_str())
            ))?,
        ));
        let predicate = named(&format!(
            "{namespace}{}",
            encode_component(field.key.as_str())
        ))?;
        for property_value in &field.values {
            let value: Term = match property_value {
                PropertyValue::Number(value) => Literal::from(*value).into(),
                PropertyValue::String(value) => Literal::new_simple_literal(value).into(),
                PropertyValue::Page(page_id) => {
                    entity_iri(graph_id, "page", page_id.as_str())?.into()
                }
                PropertyValue::Checkbox(value) => Literal::from(*value).into(),
                PropertyValue::Date(value) => {
                    Literal::new_typed_literal(value.as_str(), xsd::DATE).into()
                }
                // Document properties are canonical feature configuration, not
                // scalar graph facts. Their field marker above remains
                // queryable, while each schema owns any future semantic
                // projection explicitly.
                PropertyValue::Document(_) | PropertyValue::UnsupportedDocument(_) => continue,
            };
            triples.insert(Triple::new(subject.clone(), predicate.clone(), value));
        }
    }
    Ok(())
}
