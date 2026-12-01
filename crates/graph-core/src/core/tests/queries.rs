//! Query documents, plans, views, and graph default queries.

use super::*;

#[test]
fn graph_default_queries_are_ordered_query_documents() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let first = DefaultQueryId::new("dq-first").unwrap();
    let second = DefaultQueryId::new("dq-second").unwrap();
    for (command_id, id, title) in [
        ("first", first.clone(), "First"),
        ("second", second.clone(), "Second"),
    ] {
        core.execute(
            envelope(
                command_id,
                Command::CreateDefaultQuery {
                    default_query_id: id,
                    title: title.into(),
                    document: PropertyDocument::default_query("SELECT ?item WHERE {}".into()),
                },
            ),
            "t1",
        )
        .unwrap();
    }
    core.execute(
        envelope(
            "edit",
            Command::SetQuerySource {
                owner: QueryOwner::GraphDefault {
                    default_query_id: first.clone(),
                },
                view_id: QueryViewId::new("all").unwrap(),
                source: "SELECT ?block WHERE {}".into(),
            },
        ),
        "t2",
    )
    .unwrap();
    core.execute(
        envelope(
            "move",
            Command::MoveDefaultQuery {
                default_query_id: second.clone(),
                index: 0,
            },
        ),
        "t3",
    )
    .unwrap();

    let settings = core.summary().unwrap().settings;
    assert_eq!(
        settings
            .default_queries
            .iter()
            .map(|query| query.id.clone())
            .collect::<Vec<_>>(),
        vec![second, first.clone()]
    );
    assert_eq!(
        settings.default_queries[1].document.views[0]
            .definition
            .source,
        "SELECT ?block WHERE {}"
    );

    core.execute(
        envelope(
            "delete",
            Command::DeleteDefaultQuery {
                default_query_id: first,
            },
        ),
        "t4",
    )
    .unwrap();
    assert_eq!(core.summary().unwrap().settings.default_queries.len(), 1);

    core.execute(envelope("undo-delete", Command::Undo), "t5")
        .unwrap();
    assert_eq!(core.summary().unwrap().settings.default_queries.len(), 2);
}

#[test]
fn a_tag_owns_a_query_document_with_views_of_its_own() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let tag = TagId::new("t-project").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: tag.clone(),
                name: "Project".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    let owner = QueryOwner::Tag {
        tag_id: tag.clone(),
    };
    core.execute(
        envelope(
            "plan",
            Command::SetQueryPlan {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                plan: query_plan("block"),
            },
        ),
        "t2",
    )
    .unwrap();
    core.execute(
        envelope(
            "view",
            Command::PutQueryView {
                owner: owner.clone(),
                view: QueryView {
                    id: QueryViewId::new("v-open").unwrap(),
                    name: "Open".into(),
                    definition: query_definition("SELECT ?item WHERE {}"),
                    kind: QueryViewKind::List,
                    position: 2,
                    columns: Vec::new(),
                    options: QueryViewOptions::default(),
                },
            },
        ),
        "t3",
    )
    .unwrap();
    core.execute(
        envelope(
            "default-view",
            Command::SetQueryDefaultView {
                owner: owner.clone(),
                view_id: QueryViewId::new("v-open").unwrap(),
            },
        ),
        "t4",
    )
    .unwrap();

    let snapshot = core.snapshot().unwrap();
    let record = snapshot.tags.iter().find(|item| item.id == tag).unwrap();
    let field = record
        .properties
        .iter()
        .find(|field| field.key.as_str() == QUERY_PROPERTY_KEY)
        .unwrap();
    let PropertyValue::Document(document) = &field.values[0] else {
        panic!("a tag's query did not decode as a document")
    };
    assert!(
        document.views[0]
            .definition
            .source
            .starts_with(query::DERIVED_SOURCE_PROVENANCE)
    );
    assert_eq!(document.default_view_id.as_str(), "v-open");
    assert_eq!(document.views.len(), 2);
    // A tag's query lives in its metadata, never in the defaults it copies.
    assert!(
        record
            .defaults
            .iter()
            .all(|field| field.key.as_str() != QUERY_PROPERTY_KEY)
    );
}

#[test]
fn query_documents_use_semantic_commands_and_round_trip_structured_views() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "query");
    let source = "SELECT ?item WHERE {}";
    let owner = QueryOwner::Block {
        owner: OutlineOwner::Page { id: page() },
        id: block.clone(),
    };

    core.execute(
        envelope(
            "query",
            Command::SetQuerySource {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                source: source.into(),
            },
        ),
        "t3",
    )
    .unwrap();
    core.execute(
        envelope(
            "query-splice",
            Command::SpliceQuerySource {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                index: source.chars().count(),
                delete: 0,
                insert: " LIMIT 10".into(),
            },
        ),
        "t4",
    )
    .unwrap();
    core.execute(
        envelope(
            "query-add-view",
            Command::PutQueryView {
                owner: owner.clone(),
                view: QueryView {
                    id: QueryViewId::new("v-list").unwrap(),
                    name: "As a list".into(),
                    definition: query_definition(source),
                    kind: QueryViewKind::List,
                    position: 1,
                    columns: Vec::new(),
                    options: QueryViewOptions::default(),
                },
            },
        ),
        "t5",
    )
    .unwrap();
    core.execute(
        envelope(
            "query-view",
            Command::SetQueryDefaultView {
                owner: owner.clone(),
                view_id: QueryViewId::new("v-list").unwrap(),
            },
        ),
        "t6",
    )
    .unwrap();

    let snapshot = core.page_snapshot(&page()).unwrap();
    let field = snapshot.blocks[0]
        .properties
        .iter()
        .find(|field| field.key.as_str() == QUERY_PROPERTY_KEY)
        .unwrap();
    let PropertyValue::Document(document) = &field.values[0] else {
        panic!("query property did not decode as a document")
    };
    assert_eq!(
        document.views[0].definition.source,
        "SELECT ?item WHERE {} LIMIT 10"
    );
    assert_eq!(document.default_view_id.as_str(), "v-list");
    assert_eq!(document.views.len(), 2);

    let error = core
        .execute(
            envelope(
                "oversized-query-splice",
                Command::SpliceQuerySource {
                    owner: owner.clone(),
                    view_id: QueryViewId::new("all").unwrap(),
                    index: document.views[0].definition.source.chars().count(),
                    delete: 0,
                    insert: "😀".repeat(20_000),
                },
            ),
            "t7",
        )
        .unwrap_err();
    assert!(matches!(error, CoreError::TextTooLong));

    let error = core
        .execute(
            envelope(
                "generic-query-write",
                Command::SetProperty {
                    owner: PropertyOwner::Block {
                        owner: OutlineOwner::Page { id: page() },
                        id: block,
                    },
                    key: key(QUERY_PROPERTY_KEY),
                    value: PropertyValue::Document(document.clone()),
                },
            ),
            "t8",
        )
        .unwrap_err();
    assert!(matches!(
        error,
        CoreError::Property(PropertyError::DocumentCommandRequired(_))
    ));
}

#[test]
fn query_plan_derives_its_source_in_core_and_detaches_on_a_hand_edit() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "query");
    let owner = QueryOwner::Block {
        owner: OutlineOwner::Page { id: page() },
        id: block.clone(),
    };
    let read = |core: &GraphCore| {
        let snapshot = core.page_snapshot(&page()).unwrap();
        let field = snapshot.blocks[0]
            .properties
            .iter()
            .find(|field| field.key.as_str() == QUERY_PROPERTY_KEY)
            .cloned()
            .unwrap();
        let PropertyValue::Document(document) = field.values[0].clone() else {
            panic!("query property did not decode as a document")
        };
        document
    };

    core.execute(
        envelope(
            "plan",
            Command::SetQueryPlan {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                plan: query_plan("block"),
            },
        ),
        "t3",
    )
    .unwrap();
    let document = read(&core);
    assert!(
        document.views[0]
            .definition
            .source
            .starts_with(query::DERIVED_SOURCE_PROVENANCE)
    );
    assert_eq!(
        document.views[0]
            .definition
            .plan
            .as_ref()
            .map(|plan| plan.version),
        Some(domain::QUERY_PLAN_VERSION)
    );

    let stored_document = core.require_query_document_for_owner(&owner).unwrap();
    let stored_definition =
        query_doc::require_definition(&stored_document, &QueryViewId::new("all").unwrap()).unwrap();
    assert!(
        stored_definition
            .get(crate::schema::keys::query_doc::PLAN_STATE)
            .is_some()
    );
    assert!(stored_definition.get("plan_version").is_none());
    assert!(stored_definition.get("plan").is_none());
    assert_eq!(
        stored_definition
            .get("source")
            .and_then(as_text)
            .unwrap()
            .to_string(),
        ""
    );

    // A text splice is not an implicit Built -> Raw transition because the
    // projected explanation is not authoritative source text.
    let splice_error = core
        .execute(
            envelope(
                "splice-built",
                Command::SpliceQuerySource {
                    owner: owner.clone(),
                    view_id: QueryViewId::new("all").unwrap(),
                    index: 0,
                    delete: 0,
                    insert: "# edit".into(),
                },
            ),
            "t3-splice",
        )
        .unwrap_err();
    assert!(matches!(
        splice_error,
        CoreError::Property(PropertyError::InvalidDocument(_))
    ));
    assert!(read(&core).views[0].definition.plan.is_some());

    // Replacing the SPARQL explicitly makes the raw source authoritative.
    core.execute(
        envelope(
            "hand-edit",
            Command::SetQuerySource {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                source: "# note\nSELECT ?item WHERE {}".into(),
            },
        ),
        "t4",
    )
    .unwrap();
    assert!(read(&core).views[0].definition.plan.is_none());
    let stored_document = core.require_query_document_for_owner(&owner).unwrap();
    let stored_definition =
        query_doc::require_definition(&stored_document, &QueryViewId::new("all").unwrap()).unwrap();
    assert!(
        query_doc::decode_plan_state(&stored_definition, "query definition")
            .unwrap()
            .is_none()
    );

    core.execute(
        envelope(
            "replan",
            Command::SetQueryPlan {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                plan: query_plan("page"),
            },
        ),
        "t5",
    )
    .unwrap();
    assert!(read(&core).views[0].definition.plan.is_some());
    core.execute(
        envelope(
            "eject-plan",
            Command::SetQuerySource {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                source: "SELECT ?item WHERE {}".into(),
            },
        ),
        "t6",
    )
    .unwrap();
    let detached = read(&core);
    assert!(detached.views[0].definition.plan.is_none());
    assert_eq!(detached.views[0].definition.source, "SELECT ?item WHERE {}");

    let error = core
        .execute(
            envelope(
                "invalid-plan",
                Command::SetQueryPlan {
                    owner,
                    view_id: QueryViewId::new("all").unwrap(),
                    plan: QueryPlan {
                        version: domain::QUERY_PLAN_VERSION,
                        payload: "not json".into(),
                    },
                },
            ),
            "t7",
        )
        .unwrap_err();
    assert!(matches!(
        error,
        CoreError::Property(PropertyError::InvalidDocument(_))
    ));
}

#[test]
fn plan_bearing_document_commands_ignore_caller_supplied_source() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let default_query_id = DefaultQueryId::new("dq-authority").unwrap();
    let mut document = PropertyDocument::default_query("caller supplied".into());
    document.views[0].definition.plan = Some(query_plan("block"));

    core.execute(
        envelope(
            "create",
            Command::CreateDefaultQuery {
                default_query_id: default_query_id.clone(),
                title: "Authority".into(),
                document,
            },
        ),
        "t1",
    )
    .unwrap();

    let created = &core.summary().unwrap().settings.default_queries[0]
        .document
        .views[0];
    assert_ne!(created.definition.source, "caller supplied");
    assert!(
        created
            .definition
            .source
            .starts_with(query::DERIVED_SOURCE_PROVENANCE)
    );

    core.execute(
        envelope(
            "put",
            Command::PutQueryView {
                owner: QueryOwner::GraphDefault { default_query_id },
                view: QueryView {
                    id: QueryViewId::new("page-view").unwrap(),
                    name: "Pages".into(),
                    definition: QueryDefinition {
                        source: "another caller source".into(),
                        language: domain::QUERY_LANGUAGE.into(),
                        plan: Some(query_plan("page")),
                    },
                    kind: QueryViewKind::Table,
                    position: 1,
                    columns: Vec::new(),
                    options: QueryViewOptions::default(),
                },
            },
        ),
        "t2",
    )
    .unwrap();

    let settings = core.summary().unwrap().settings;
    let added = &settings.default_queries[0].document.views[1];
    assert_ne!(added.definition.source, "another caller source");
    assert!(
        added
            .definition
            .source
            .starts_with(query::DERIVED_SOURCE_PROVENANCE)
    );
    assert!(added.definition.plan.is_some());
}

#[test]
fn projection_preserves_unknown_plans_and_quarantines_corrupt_envelopes() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "query");
    let owner = QueryOwner::Block {
        owner: OutlineOwner::Page { id: page() },
        id: block,
    };
    core.execute(
        envelope(
            "source",
            Command::SetQuerySource {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                source: "SELECT * WHERE {}".into(),
            },
        ),
        "t3",
    )
    .unwrap();

    // Simulate a document authored by a newer peer. Projection must retain
    // the plan's presence so an older client cannot execute its explanation
    // artifact as if it were hand-authored raw SPARQL.
    let document = core.require_query_document_for_owner(&owner).unwrap();
    let definition =
        query_doc::require_definition(&document, &QueryViewId::new("all").unwrap()).unwrap();
    // Remove the canonical register to exercise the v2 two-key read adapter.
    definition
        .delete(crate::schema::keys::query_doc::PLAN_STATE)
        .unwrap();
    definition
        .insert("plan_version", i64::from(domain::QUERY_PLAN_VERSION + 1))
        .unwrap();
    definition
        .insert(
            "plan",
            serde_json::json!({"version": domain::QUERY_PLAN_VERSION + 1, "future": true})
                .to_string(),
        )
        .unwrap();

    let snapshot = core.page_snapshot(&page()).unwrap();
    let field = snapshot.blocks[0]
        .properties
        .iter()
        .find(|field| field.key.as_str() == QUERY_PROPERTY_KEY)
        .unwrap();
    let PropertyValue::Document(projected) = &field.values[0] else {
        panic!("query property did not decode as a document")
    };
    assert_eq!(
        projected.views[0]
            .definition
            .plan
            .as_ref()
            .map(|plan| plan.version),
        Some(domain::QUERY_PLAN_VERSION + 1)
    );
    assert_eq!(projected.views[0].definition.source, "SELECT * WHERE {}");

    definition.insert("plan", "not json").unwrap();
    let snapshot = core.page_snapshot(&page()).unwrap();
    let field = snapshot.blocks[0]
        .properties
        .iter()
        .find(|field| field.key.as_str() == QUERY_PROPERTY_KEY)
        .unwrap();
    assert!(field.values.is_empty());
}

#[test]
fn unsupported_query_plans_recover_without_reinterpreting_their_source() {
    for version in [1, domain::QUERY_PLAN_VERSION + 1] {
        let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
        ensure_regular_page(&mut core, "page", &page());
        let block = insert_root(&mut core, "block", &page(), 0, "query");
        let owner = QueryOwner::Block {
            owner: OutlineOwner::Page { id: page() },
            id: block,
        };
        let source = "# explanation retained verbatim\nSELECT ?old WHERE {}";
        core.execute(
            envelope(
                "source",
                Command::SetQuerySource {
                    owner: owner.clone(),
                    view_id: QueryViewId::new("all").unwrap(),
                    source: source.into(),
                },
            ),
            "t3",
        )
        .unwrap();
        let document = core.require_query_document_for_owner(&owner).unwrap();
        let definition =
            query_doc::require_definition(&document, &QueryViewId::new("all").unwrap()).unwrap();
        let plan = QueryPlan {
            version,
            payload: serde_json::json!({"version": version, "opaque": true}).to_string(),
        };
        query_doc::write_plan_state(&definition, Some(&plan)).unwrap();
        core.doc.commit();
        let recovered =
            GraphCore::from_snapshot(graph(), 2, &core.export_snapshot().unwrap()).unwrap();
        let document = recovered.view().query_document(&owner).unwrap();
        assert_eq!(document.views[0].definition.plan.as_ref(), Some(&plan));
        assert_eq!(document.views[0].definition.source, source);
        assert!(query::derive_plan_source(&plan).is_err());
        assert!(recovered.snapshot().unwrap().quarantined.is_empty());
    }
}

#[test]
fn authored_column_identity_does_not_expand_the_compiler_source() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "query");
    let owner = QueryOwner::Block {
        owner: OutlineOwner::Page { id: page() },
        id: block,
    };
    let mut payload: serde_json::Value =
        serde_json::from_str(&query_plan("block").payload).unwrap();
    payload["columns"][0]["id"] = serde_json::Value::String("x".repeat(20_000));
    payload["columns"][0]["source"] =
        serde_json::json!({"kind": "property", "key": "builtin.task-scheduled"});
    let plan = QueryPlan {
        version: domain::QUERY_PLAN_VERSION,
        payload: payload.to_string(),
    };
    assert!(plan.payload.len() <= domain::QUERY_PLAN_LIMIT);
    core.execute(
        envelope(
            "opaque-column-id",
            Command::SetQueryPlan {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                plan: plan.clone(),
            },
        ),
        "t3",
    )
    .unwrap();
    let document = core.view().query_document(&owner).unwrap();
    assert_eq!(document.views[0].definition.plan.as_ref(), Some(&plan));
    assert!(document.views[0].definition.source.len() < 1_000);
}

#[test]
fn query_conditions_disclosure_survives_reload_and_concurrent_plan_edits() {
    let mut base = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut base, "page", &page());
    let block = insert_root(&mut base, "block", &page(), 0, "query");
    let default_query_id = DefaultQueryId::new("default-query").unwrap();
    base.execute(
        envelope(
            "default-query",
            Command::CreateDefaultQuery {
                default_query_id: default_query_id.clone(),
                title: "Default query".into(),
                document: PropertyDocument::default_query(String::new()),
            },
        ),
        "t1",
    )
    .unwrap();
    let owners = [
        QueryOwner::Block {
            owner: OutlineOwner::Page { id: page() },
            id: block,
        },
        QueryOwner::GraphDefault { default_query_id },
    ];
    let view_id = QueryViewId::new("all").unwrap();
    let initial_plan = query_plan("block");
    for (index, owner) in owners.iter().enumerate() {
        base.execute(
            envelope(
                &format!("plan-{index}"),
                Command::SetQueryPlan {
                    owner: owner.clone(),
                    view_id: view_id.clone(),
                    plan: initial_plan.clone(),
                },
            ),
            "t2",
        )
        .unwrap();
    }

    let baseline = base.export_snapshot().unwrap();
    for owner in owners {
        let mut left = GraphCore::from_snapshot(graph(), 2, &baseline).unwrap();
        let mut right = GraphCore::from_snapshot(graph(), 3, &baseline).unwrap();
        let mut view = right.view().query_document(&owner).unwrap().views.remove(0);
        assert_eq!(view.options.conditions_open, None);

        // Even an empty condition group can be closed explicitly, and
        // changing disclosure must leave the query definition untouched.
        for open in [false, true] {
            view.options.conditions_open = Some(open);
            right
                .execute(
                    envelope(
                        &format!("conditions-{open}"),
                        Command::PutQueryView {
                            owner: owner.clone(),
                            view: view.clone(),
                        },
                    ),
                    "t3",
                )
                .unwrap();
            right =
                GraphCore::from_snapshot(graph(), 3, &right.export_snapshot().unwrap()).unwrap();
            let restored = right.view().query_document(&owner).unwrap().views.remove(0);
            assert_eq!(restored.options.conditions_open, Some(open));
            assert_eq!(restored.definition.plan, Some(initial_plan.clone()));
        }

        let edited_plan = query_plan("page");
        left.execute(
            envelope(
                "edit-plan",
                Command::SetQueryPlan {
                    owner: owner.clone(),
                    view_id: view_id.clone(),
                    plan: edited_plan.clone(),
                },
            ),
            "t4",
        )
        .unwrap();
        let left_update = left.export_all().unwrap();
        let right_update = right.export_all().unwrap();
        left.import_remote(&right_update).unwrap();
        right.import_remote(&left_update).unwrap();
        for core in [&left, &right] {
            let restored =
                GraphCore::from_snapshot(graph(), 4, &core.export_snapshot().unwrap()).unwrap();
            let view = restored
                .view()
                .query_document(&owner)
                .unwrap()
                .views
                .remove(0);
            assert_eq!(view.options.conditions_open, Some(true));
            assert_eq!(view.definition.plan, Some(edited_plan.clone()));
            assert!(restored.snapshot().unwrap().quarantined.is_empty());
        }
        assert_eq!(left.fingerprint().unwrap(), right.fingerprint().unwrap());
    }
}

#[test]
fn query_view_columns_round_trip_through_loro() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "query");
    let owner = QueryOwner::Block {
        owner: OutlineOwner::Page { id: page() },
        id: block,
    };
    core.execute(
        envelope(
            "source",
            Command::SetQuerySource {
                owner: owner.clone(),
                view_id: QueryViewId::new("all").unwrap(),
                source: "SELECT ?item WHERE {}".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    core.execute(
        envelope(
            "view",
            Command::PutQueryView {
                owner: owner.clone(),
                view: QueryView {
                    id: QueryViewId::new("table").unwrap(),
                    name: "Table".into(),
                    definition: query_definition("SELECT ?item WHERE {}"),
                    kind: QueryViewKind::Table,
                    position: 0,
                    columns: vec![
                        QueryViewColumn {
                            variable: "item".into(),
                            hidden: false,
                            width: Some(240),
                        },
                        QueryViewColumn {
                            variable: "status".into(),
                            hidden: true,
                            width: None,
                        },
                    ],
                    options: QueryViewOptions {
                        conditions_open: None,
                        compact: true,
                        wrap: false,
                        sort: vec![
                            QueryViewSort {
                                variable: "status".into(),
                                descending: true,
                            },
                            QueryViewSort {
                                variable: "item".into(),
                                descending: false,
                            },
                        ],
                        list_sort: vec![QueryViewFieldSort {
                            field: "property:builtin.task-priority".into(),
                            descending: false,
                        }],
                    },
                },
            },
        ),
        "t2",
    )
    .unwrap();

    let snapshot = core.page_snapshot(&page()).unwrap();
    let PropertyValue::Document(document) = snapshot.blocks[0]
        .properties
        .iter()
        .find(|field| field.key.as_str() == QUERY_PROPERTY_KEY)
        .map(|field| field.values[0].clone())
        .unwrap()
    else {
        panic!("query property did not decode as a document")
    };
    let table = document
        .views
        .iter()
        .find(|view| view.id.as_str() == "table")
        .unwrap();
    assert_eq!(table.columns.len(), 2);
    assert_eq!(table.columns[0].width, Some(240));
    assert!(table.columns[1].hidden);
    assert!(table.options.compact);
    // Every term survives, in order: the precedence is the list's own.
    assert_eq!(table.options.sort.len(), 2);
    assert_eq!(table.options.sort[0].variable, "status");
    assert!(table.options.sort[0].descending);
    assert_eq!(table.options.sort[1].variable, "item");
    assert!(!table.options.sort[1].descending);
    assert_eq!(table.options.list_sort.len(), 1);
    assert_eq!(
        table.options.list_sort[0].field,
        "property:builtin.task-priority"
    );
}
