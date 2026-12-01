//! Outline fragment paste within and across graphs.

use super::*;

#[test]
fn outline_fragment_v2_restores_semantic_page_reference_atoms() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "home", &page());
    let target = PageId::new("target").unwrap();
    ensure_regular_page(&mut core, "target", &target);
    core.execute(
        envelope(
            "paste-reference",
            Command::PasteOutline {
                owner: OutlineOwner::Page { id: page() },
                parent: None,
                index: 0,
                replace: None,
                fragment: OutlineFragment {
                    kind: OUTLINE_FRAGMENT_KIND.into(),
                    version: OUTLINE_FRAGMENT_VERSION,
                    source_graph_id: graph(),
                    items: vec![OutlineFragmentItem {
                        depth: 0,
                        markdown: "See [[target]]".into(),
                        page_references: vec![PageReferenceSpan {
                            start: 4,
                            end: 14,
                            index: 4,
                            page_id: target.clone(),
                        }],
                        properties: PropertyBag::new(),
                        tags: Vec::new(),
                    }],
                    tags: Vec::new(),
                    pages: vec![OutlineFragmentPage {
                        id: target.clone(),
                        title: "target".into(),
                        journal_date: None,
                    }],
                },
            },
        ),
        "t3",
    )
    .unwrap();

    let pasted = core.page_snapshot(&page()).unwrap();
    assert_eq!(pasted.blocks[0].markdown, "See [[target]]");
    assert_eq!(pasted.blocks[0].page_references[0].page_id, target);
}

#[test]
fn outline_fragment_paste_preserves_properties_tags_and_empty_fields() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let empty = insert_root(&mut core, "empty", &page(), 0, "");
    let tag_id = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: tag_id.clone(),
                name: "Project".into(),
            },
        ),
        "t2",
    )
    .unwrap();

    core.execute(
        envelope(
            "paste-rich-outline",
            Command::PasteOutline {
                owner: OutlineOwner::Page { id: page() },
                parent: None,
                index: 0,
                replace: Some(empty),
                fragment: OutlineFragment {
                    kind: OUTLINE_FRAGMENT_KIND.into(),
                    version: OUTLINE_FRAGMENT_VERSION,
                    source_graph_id: graph(),
                    items: vec![domain::OutlineFragmentItem {
                        depth: 0,
                        markdown: "ship it".into(),
                        page_references: Vec::new(),
                        properties: property_bag(vec![
                            PropertyField {
                                key: key("builtin.task-status"),
                                value_type: PropertyType::String,
                                cardinality: Cardinality::Single,
                                values: vec![PropertyValue::String("doing".into())],
                            },
                            PropertyField {
                                key: key("user.reviewers"),
                                value_type: PropertyType::String,
                                cardinality: Cardinality::Set,
                                values: Vec::new(),
                            },
                            PropertyField {
                                key: key(QUERY_PROPERTY_KEY),
                                value_type: PropertyType::Document,
                                cardinality: Cardinality::Single,
                                values: vec![PropertyValue::Document(
                                    PropertyDocument::default_query("SELECT ?item WHERE {}".into()),
                                )],
                            },
                        ]),
                        tags: vec![tag_id.clone()],
                    }],
                    tags: vec![domain::OutlineFragmentTag {
                        id: tag_id.clone(),
                        name: "Project".into(),
                    }],
                    pages: Vec::new(),
                },
            },
        ),
        "t3",
    )
    .unwrap();

    let pasted = core.page_snapshot(&page()).unwrap();
    assert_eq!(pasted.blocks[0].markdown, "ship it");
    assert_eq!(pasted.blocks[0].tags, [tag_id]);
    assert!(pasted.blocks[0].properties.iter().any(|field| {
        field.key.as_str() == "builtin.task-status"
            && field.values == [PropertyValue::String("doing".into())]
    }));
    assert!(
        pasted.blocks[0]
            .properties
            .iter()
            .any(|field| { field.key.as_str() == "user.reviewers" && field.values.is_empty() })
    );
    assert!(pasted.blocks[0].properties.iter().any(|field| {
        field.key.as_str() == QUERY_PROPERTY_KEY
            && matches!(
                field.values.first(),
                Some(PropertyValue::Document(document))
                    if document.views[0].definition.source == "SELECT ?item WHERE {}"
            )
    }));
    assert!(pasted.blocks[0].properties.iter().any(|field| {
        field.key.as_str() == "builtin.created-at"
            && field.values == [PropertyValue::String("t2".into())]
    }));
    assert!(pasted.blocks[0].properties.iter().any(|field| {
        field.key.as_str() == "builtin.updated-at"
            && field.values == [PropertyValue::String("t3".into())]
    }));
}

#[test]
fn outline_fragment_rejects_non_query_documents_and_unused_descriptors() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());

    let unsupported_document = OutlineFragment {
        kind: OUTLINE_FRAGMENT_KIND.into(),
        version: OUTLINE_FRAGMENT_VERSION,
        source_graph_id: graph(),
        items: vec![domain::OutlineFragmentItem {
            depth: 0,
            markdown: "untrusted".into(),
            page_references: Vec::new(),
            properties: property_bag(vec![PropertyField {
                key: key("user.embedded-document"),
                value_type: PropertyType::Document,
                cardinality: Cardinality::Single,
                values: vec![PropertyValue::Document(PropertyDocument::default_query(
                    "SELECT * WHERE {}".into(),
                ))],
            }]),
            tags: Vec::new(),
        }],
        tags: Vec::new(),
        pages: Vec::new(),
    };
    assert!(matches!(
        core.execute(
            envelope(
                "reject-document",
                Command::PasteOutline {
                    owner: OutlineOwner::Page { id: page() },
                    parent: None,
                    index: 0,
                    replace: None,
                    fragment: unsupported_document,
                },
            ),
            "t2",
        ),
        Err(CoreError::InvalidHierarchy(_))
    ));

    let unused_descriptor = OutlineFragment {
        kind: OUTLINE_FRAGMENT_KIND.into(),
        version: OUTLINE_FRAGMENT_VERSION,
        source_graph_id: graph(),
        items: vec![domain::OutlineFragmentItem {
            depth: 0,
            markdown: "untrusted".into(),
            page_references: Vec::new(),
            properties: PropertyBag::new(),
            tags: Vec::new(),
        }],
        tags: vec![domain::OutlineFragmentTag {
            id: TagId::new("unused").unwrap(),
            name: "Unused".into(),
        }],
        pages: Vec::new(),
    };
    assert!(matches!(
        core.execute(
            envelope(
                "reject-descriptor",
                Command::PasteOutline {
                    owner: OutlineOwner::Page { id: page() },
                    parent: None,
                    index: 0,
                    replace: None,
                    fragment: unused_descriptor,
                },
            ),
            "t3",
        ),
        Err(CoreError::InvalidHierarchy(_))
    ));
    assert!(core.page_snapshot(&page()).unwrap().blocks.is_empty());
}

#[test]
fn cross_graph_fragment_resolves_references_and_undoes_atomically() {
    let target_graph = GraphId::new("target-graph").unwrap();
    let mut core = GraphCore::new(target_graph.clone(), 1, "t0").unwrap();
    let destination = PageId::new("destination").unwrap();
    core.execute(
        CommandEnvelope {
            graph_id: target_graph.clone(),
            command_id: CommandId::new("page").unwrap(),
            command: Command::EnsurePage {
                page_id: destination.clone(),
                title: "Destination".into(),
            },
        },
        "t1",
    )
    .unwrap();
    let empty = core
        .execute(
            CommandEnvelope {
                graph_id: target_graph.clone(),
                command_id: CommandId::new("empty").unwrap(),
                command: Command::InsertBlock {
                    owner: OutlineOwner::Page {
                        id: destination.clone(),
                    },
                    parent: None,
                    index: 0,
                    markdown: String::new(),
                },
            },
            "t2",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();
    let source_page = PageId::new("source-reference").unwrap();
    let source_tag = TagId::new("source-tag").unwrap();

    core.execute(
        CommandEnvelope {
            graph_id: target_graph.clone(),
            command_id: CommandId::new("paste").unwrap(),
            command: Command::PasteOutline {
                owner: OutlineOwner::Page {
                    id: destination.clone(),
                },
                parent: None,
                index: 0,
                replace: Some(empty),
                fragment: OutlineFragment {
                    kind: OUTLINE_FRAGMENT_KIND.into(),
                    version: OUTLINE_FRAGMENT_VERSION,
                    source_graph_id: graph(),
                    items: vec![domain::OutlineFragmentItem {
                        depth: 0,
                        markdown: "portable".into(),
                        page_references: Vec::new(),
                        properties: property_bag(vec![PropertyField {
                            key: key("user.related"),
                            value_type: PropertyType::Page,
                            cardinality: Cardinality::Single,
                            values: vec![PropertyValue::Page(source_page.clone())],
                        }]),
                        tags: vec![source_tag.clone()],
                    }],
                    tags: vec![domain::OutlineFragmentTag {
                        id: source_tag,
                        name: "Project".into(),
                    }],
                    pages: vec![OutlineFragmentPage {
                        id: source_page,
                        title: "Referenced page".into(),
                        journal_date: None,
                    }],
                },
            },
        },
        "t3",
    )
    .unwrap();

    let snapshot = core.snapshot().unwrap();
    let copied_tag = snapshot
        .tags
        .iter()
        .find(|tag| tag.name == "Project")
        .unwrap();
    let copied_page = snapshot
        .pages
        .iter()
        .find(|page| page.title == "Referenced page")
        .unwrap();
    let pasted = snapshot
        .pages
        .iter()
        .find(|page| page.id == destination)
        .unwrap();
    assert_eq!(pasted.blocks[0].tags, std::slice::from_ref(&copied_tag.id));
    assert!(pasted.blocks[0].properties.iter().any(|field| {
        field.key.as_str() == "user.related"
            && field.values == [PropertyValue::Page(copied_page.id.clone())]
    }));

    core.execute(
        CommandEnvelope {
            graph_id: target_graph,
            command_id: CommandId::new("undo").unwrap(),
            command: Command::Undo,
        },
        "t4",
    )
    .unwrap();
    let undone = core.snapshot().unwrap();
    assert!(undone.tags.is_empty());
    assert!(
        undone
            .pages
            .iter()
            .all(|page| page.title != "Referenced page")
    );
    let destination = undone
        .pages
        .iter()
        .find(|page| page.title == "Destination")
        .unwrap();
    assert_eq!(destination.blocks.len(), 1);
    assert_eq!(destination.blocks[0].markdown, "");
}
