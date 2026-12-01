//! Lowering and application of the command IR.

use super::*;
use crate::{
    SemanticEvent,
    core::{CoreError, GraphCore},
    policy,
    schema::keys::inline,
};
use domain::{
    BlockContentSplice, BlockId, Cardinality, Command, CommandEnvelope, CommandId, EntityId,
    GraphId, HistoryScope, InlineContent, LocalDate, MarkdownSplice, OutlineItem, OutlineOwner,
    PageId, PropertyChange, PropertyKey, PropertyOwner, PropertyType, PropertyValue, QueryOwner,
    QueryPlan, QueryViewId, TagId,
};
use std::collections::BTreeSet;

fn execute(core: &mut GraphCore, graph_id: &GraphId, id: &str, command: Command, now: &str) {
    core.execute(
        CommandEnvelope {
            graph_id: graph_id.clone(),
            command_id: CommandId::new(id).unwrap(),
            command,
        },
        now,
    )
    .unwrap();
}

fn insert_test_block(
    core: &mut GraphCore,
    graph_id: &GraphId,
    command_id: &str,
    owner: &OutlineOwner,
    parent: Option<BlockId>,
    index: usize,
    markdown: &str,
) -> BlockId {
    core.execute(
        CommandEnvelope {
            graph_id: graph_id.clone(),
            command_id: CommandId::new(command_id).unwrap(),
            command: Command::InsertBlock {
                owner: owner.clone(),
                parent,
                index,
                markdown: markdown.into(),
            },
        },
        "t1",
    )
    .unwrap()
    .result
    .created_block
    .expect("an insert command creates a block")
}

#[test]
fn tag_removal_operations_derive_touch_and_history_footprints() {
    let page_id = PageId::new("page").unwrap();
    let tag_id = TagId::new("tag").unwrap();
    let owner = OutlineOwner::Page {
        id: page_id.clone(),
    };
    let block_id = BlockId::new("1@1").unwrap();
    let transition = NormalizedTransition::new(
        SemanticEvent::TagDeleted,
        vec![
            PrimitiveOp::AssignDeleted {
                target: LifecycleEntity::Tag(tag_id.clone()),
                deleted: true,
            },
            PrimitiveOp::RemoveTagReference {
                target: TagReferenceTarget::PageRoot(page_id),
                tag_id: tag_id.clone(),
            },
            PrimitiveOp::RemoveTagReference {
                target: TagReferenceTarget::Block {
                    owner: owner.clone(),
                    block_id: block_id.clone(),
                },
                tag_id,
            },
        ],
        HistoryShape::Graph,
    );

    assert_eq!(
        transition.footprint.entities,
        BTreeSet::from([TouchedEntity::Tag(TagId::new("tag").unwrap())])
    );
    assert_eq!(transition.footprint.blocks, vec![(owner.clone(), block_id)]);
    assert_eq!(
        transition.footprint.outlines,
        BTreeSet::from([owner.clone()])
    );
    assert_eq!(transition.history.entry.scope, HistoryScope::Graph);
    assert_eq!(transition.history.entry.affected_outlines, vec![owner]);
}

#[test]
fn journal_seed_derives_identity_semantic_and_history() {
    let page_id = PageId::new("journal").unwrap();
    let transition = NormalizedTransition::ensure(EntitySeed::JournalPage {
        page_id: page_id.clone(),
        date: LocalDate::new("2026-09-04").unwrap(),
    });

    assert_eq!(transition.semantic, SemanticEvent::JournalEnsured);
    assert_eq!(
        transition.footprint.entities,
        BTreeSet::from([TouchedEntity::Page(page_id.clone())])
    );
    assert_eq!(transition.history.entry.scope, HistoryScope::Outline);
    assert_eq!(
        transition.history.entry.affected_outlines,
        vec![OutlineOwner::Page { id: page_id }]
    );
}

#[test]
fn tag_defaults_and_membership_share_one_entity_footprint() {
    let page_id = PageId::new("page").unwrap();
    let entity = EntityId::Page {
        id: page_id.clone(),
    };
    let owner = PropertyOwner::Page {
        id: page_id.clone(),
    };
    let key = PropertyKey::new("user.default").unwrap();
    let transition = NormalizedTransition::tag_membership(vec![
        PrimitiveOp::SetTagMembership {
            entity,
            tag_id: TagId::new("tag").unwrap(),
            present: true,
        },
        PrimitiveOp::DeclareProperty {
            owner: owner.clone(),
            key: key.clone(),
            value_type: PropertyType::String,
            cardinality: Cardinality::Single,
        },
        PrimitiveOp::AssignProperty {
            owner: owner.clone(),
            key,
            value: PropertyValue::String("default".into()),
        },
    ]);

    assert_eq!(
        transition.semantic,
        SemanticEvent::TagAddedAndDefaultsMaterialized
    );
    assert_eq!(
        transition.footprint.entities,
        BTreeSet::from([TouchedEntity::Page(page_id.clone())])
    );
    assert_eq!(transition.footprint.property_owners, vec![owner]);
    assert_eq!(transition.history.entry.scope, HistoryScope::Outline);
    assert_eq!(
        transition.history.entry.affected_outlines,
        vec![OutlineOwner::Page { id: page_id }]
    );
}

#[test]
fn content_edit_wire_variants_share_one_canonical_transition_and_undo_result() {
    let graph_id = GraphId::new("content-transition-test").unwrap();
    let page_id = PageId::new("page").unwrap();
    let owner = OutlineOwner::Page {
        id: page_id.clone(),
    };
    let mut core = GraphCore::new(graph_id.clone(), 1, "t0").unwrap();
    execute(
        &mut core,
        &graph_id,
        "page",
        Command::EnsurePage {
            page_id: page_id.clone(),
            title: "Page".into(),
        },
        "t1",
    );
    let block_id = core
        .execute(
            CommandEnvelope {
                graph_id: graph_id.clone(),
                command_id: CommandId::new("block").unwrap(),
                command: Command::InsertBlock {
                    owner: owner.clone(),
                    parent: None,
                    index: 0,
                    markdown: "한글tail".into(),
                },
            },
            "t2",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();
    let commands = [
        Command::EditMarkdown {
            owner: owner.clone(),
            block_id: block_id.clone(),
            markdown: "replacement".into(),
        },
        Command::SpliceMarkdown {
            owner: owner.clone(),
            block_id: block_id.clone(),
            index: 0,
            delete: 6,
            insert: "replacement".into(),
        },
        Command::SpliceMarkdowns {
            owner: owner.clone(),
            splices: vec![MarkdownSplice {
                block_id: block_id.clone(),
                index: 0,
                delete: 6,
                insert: "replacement".into(),
            }],
        },
        Command::SpliceBlockContent {
            owner: owner.clone(),
            block_id: block_id.clone(),
            index: 0,
            delete: 6,
            insert: vec![InlineContent::Markdown {
                value: "replacement".into(),
            }],
        },
        Command::SpliceBlockContents {
            owner: owner.clone(),
            splices: vec![BlockContentSplice {
                block_id: block_id.clone(),
                index: 0,
                delete: 6,
                insert: vec![InlineContent::Markdown {
                    value: "replacement".into(),
                }],
            }],
        },
    ];

    let canonical = core.view().lower(&commands[0]).unwrap();
    assert!(matches!(
        canonical.operations.as_slice(),
        [PrimitiveOp::SpliceText {
            target: TextTarget {
                index: 0,
                delete: 6,
                ..
            },
            insert,
        }] if insert == "replacement"
    ));
    assert_eq!(canonical.semantic, SemanticEvent::BlockTextChanged);
    assert_eq!(canonical.history.entry.scope, HistoryScope::Entity);
    assert_eq!(
        canonical.history.entry.affected_outlines,
        vec![owner.clone()]
    );

    let baseline = core.page_snapshot(&page_id).unwrap();
    let mut expected_changed = None;
    let mut expected_undo_effect = None;
    for (index, command) in commands.into_iter().enumerate() {
        let transition = core.view().lower(&command).unwrap();
        assert_eq!(transition.operations, canonical.operations);
        assert_eq!(transition.footprint.blocks.len(), 1);
        assert_eq!(transition.history.entry.undo_candidates.len(), 1);

        let mut variant = core.validation_fork().unwrap();
        let changed = variant
            .execute(
                CommandEnvelope {
                    graph_id: graph_id.clone(),
                    command_id: CommandId::new(format!("wire-{index}")).unwrap(),
                    command,
                },
                "t3",
            )
            .unwrap();
        assert_eq!(changed.semantic, SemanticEvent::BlockTextChanged);
        assert_eq!(
            variant.page_snapshot(&page_id).unwrap().blocks[0].markdown,
            "replacement"
        );
        let changed_snapshot = variant.page_snapshot(&page_id).unwrap();
        let undo = variant
            .execute(
                CommandEnvelope {
                    graph_id: graph_id.clone(),
                    command_id: CommandId::new(format!("undo-{index}")).unwrap(),
                    command: Command::Undo,
                },
                "t4",
            )
            .unwrap();
        let restored = variant.page_snapshot(&page_id).unwrap();
        assert_eq!(restored, baseline);
        if let Some(expected) = &expected_changed {
            assert_eq!(&changed_snapshot, expected);
        } else {
            expected_changed = Some(changed_snapshot);
        }
        if let Some(expected) = &expected_undo_effect {
            assert_eq!(&undo.result.history_effect, expected);
        } else {
            expected_undo_effect = Some(undo.result.history_effect);
        }
    }
}

#[test]
fn content_splices_validate_the_final_block_byte_limit() {
    let graph_id = GraphId::new("content-limit-test").unwrap();
    let page_id = PageId::new("page").unwrap();
    let reference_id = PageId::new("reference").unwrap();
    let owner = OutlineOwner::Page {
        id: page_id.clone(),
    };
    let mut core = GraphCore::new(graph_id.clone(), 1, "t0").unwrap();
    for (id, page_id) in [("page", &page_id), ("reference", &reference_id)] {
        execute(
            &mut core,
            &graph_id,
            id,
            Command::EnsurePage {
                page_id: page_id.clone(),
                title: id.into(),
            },
            "t1",
        );
    }
    let initial = "a".repeat(policy::MAX_BLOCK_TEXT_BYTES - inline::PAGE_REFERENCE_ATOM.len_utf8());
    let index = initial.chars().count();
    let block_id = core
        .execute(
            CommandEnvelope {
                graph_id: graph_id.clone(),
                command_id: CommandId::new("block").unwrap(),
                command: Command::InsertBlock {
                    owner: owner.clone(),
                    parent: None,
                    index: 0,
                    markdown: initial,
                },
            },
            "t2",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();

    let markdown = |delete, insert: &str| Command::SpliceMarkdown {
        owner: owner.clone(),
        block_id: block_id.clone(),
        index: index - delete,
        delete,
        insert: insert.into(),
    };
    assert!(core.view().lower(&markdown(0, "xyz")).is_ok());
    assert!(core.view().lower(&markdown(1, "wxyz")).is_ok());
    assert!(matches!(
        core.view().lower(&markdown(0, "wxyz")),
        Err(CoreError::TextTooLong)
    ));

    let inline = |extra: &str| Command::SpliceBlockContent {
        owner: owner.clone(),
        block_id: block_id.clone(),
        index,
        delete: 0,
        insert: vec![
            InlineContent::PageReference {
                page_id: reference_id.clone(),
            },
            InlineContent::Markdown {
                value: extra.into(),
            },
        ],
    };
    let exact = core.view().lower(&inline("")).unwrap();
    assert!(matches!(
        exact.operations.as_slice(),
        [PrimitiveOp::SpliceInline {
            insert,
            ..
        }] if matches!(
            insert.as_slice(),
            [InlineAtom::PageReference(page_id)] if page_id == &reference_id
        )
    ));
    assert!(matches!(
        core.view().lower(&inline("x")),
        Err(CoreError::TextTooLong)
    ));
}

#[test]
fn block_insert_wire_variants_share_one_owned_plan_and_undo_result() {
    let graph_id = GraphId::new("insert-transition-test").unwrap();
    let page_id = PageId::new("page").unwrap();
    let owner = OutlineOwner::Page {
        id: page_id.clone(),
    };
    let mut core = GraphCore::new(graph_id.clone(), 1, "t0").unwrap();
    execute(
        &mut core,
        &graph_id,
        "page",
        Command::EnsurePage {
            page_id: page_id.clone(),
            title: "Page".into(),
        },
        "t1",
    );
    let commands = [
        Command::InsertBlock {
            owner: owner.clone(),
            parent: None,
            index: 0,
            markdown: "same block".into(),
        },
        Command::InsertOutline {
            owner: owner.clone(),
            parent: None,
            index: 0,
            replace: None,
            items: vec![OutlineItem {
                depth: 0,
                markdown: "same block".into(),
            }],
        },
    ];
    let canonical = core.view().lower(&commands[0]).unwrap();
    assert!(matches!(
        canonical.operations.as_slice(),
        [PrimitiveOp::InsertOutline { plan }]
            if plan.items.len() == 1 && plan.dependencies.is_empty()
    ));
    assert_eq!(canonical.semantic, SemanticEvent::BlockInserted);
    assert!(canonical.history.redo_created_block);
    assert_eq!(canonical.history.entry.affected_outlines, vec![owner]);

    let baseline = core.page_snapshot(&page_id).unwrap();
    let baseline_bytes = core.export_snapshot().unwrap();
    let mut expected = None;
    for (index, command) in commands.into_iter().enumerate() {
        let transition = core.view().lower(&command).unwrap();
        assert_eq!(transition.operations, canonical.operations);

        let mut variant = GraphCore::from_snapshot(graph_id.clone(), 2, &baseline_bytes).unwrap();
        let inserted = variant
            .execute(
                CommandEnvelope {
                    graph_id: graph_id.clone(),
                    command_id: CommandId::new(format!("insert-{index}")).unwrap(),
                    command,
                },
                "t2",
            )
            .unwrap();
        assert_eq!(inserted.semantic, SemanticEvent::BlockInserted);
        assert!(inserted.result.created_block.is_some());
        let snapshot = variant.page_snapshot(&page_id).unwrap();
        assert_eq!(snapshot.blocks[0].markdown, "same block");
        if let Some(expected) = &expected {
            assert_eq!(&snapshot, expected);
        } else {
            expected = Some(snapshot);
        }

        variant
            .execute(
                CommandEnvelope {
                    graph_id: graph_id.clone(),
                    command_id: CommandId::new(format!("undo-{index}")).unwrap(),
                    command: Command::Undo,
                },
                "t3",
            )
            .unwrap();
        assert_eq!(variant.page_snapshot(&page_id).unwrap(), baseline);
    }
}

#[test]
fn reparent_plans_own_ordered_destinations_and_apply_without_replanning() {
    let graph_id = GraphId::new("reparent-transition-test").unwrap();
    let page_id = PageId::new("page").unwrap();
    let owner = OutlineOwner::Page {
        id: page_id.clone(),
    };
    let mut base = GraphCore::new(graph_id.clone(), 1, "t0").unwrap();
    execute(
        &mut base,
        &graph_id,
        "page",
        Command::EnsurePage {
            page_id: page_id.clone(),
            title: "Page".into(),
        },
        "t1",
    );
    let parent = insert_test_block(&mut base, &graph_id, "parent", &owner, None, 0, "parent");
    let first = insert_test_block(&mut base, &graph_id, "first", &owner, None, 1, "first");
    let second = insert_test_block(&mut base, &graph_id, "second", &owner, None, 2, "second");
    let next = insert_test_block(&mut base, &graph_id, "next", &owner, None, 3, "next");
    let existing = insert_test_block(
        &mut base,
        &graph_id,
        "existing",
        &owner,
        Some(parent.clone()),
        0,
        "existing",
    );
    let baseline = base.page_snapshot(&page_id).unwrap();
    let baseline_bytes = base.export_snapshot().unwrap();
    let indent = Command::IndentBlocks {
        owner: owner.clone(),
        block_ids: vec![second.clone(), first.clone(), second.clone()],
    };

    let mut expected = GraphCore::from_snapshot(graph_id.clone(), 2, &baseline_bytes).unwrap();
    execute(&mut expected, &graph_id, "indent", indent.clone(), "t2");
    let indented = expected.page_snapshot(&page_id).unwrap();

    let mut planned = GraphCore::from_snapshot(graph_id.clone(), 3, &baseline_bytes).unwrap();
    let transition = planned.view().lower(&indent).unwrap();
    let [
        PrimitiveOp::IndentBlocks {
            owner: planned_owner,
            plan,
        },
    ] = transition.operations.as_slice()
    else {
        panic!("indent must lower to one reparent plan")
    };
    assert_eq!(planned_owner, &owner);
    assert_eq!(plan.steps.len(), 2);
    assert_eq!(plan.steps[0].block_id, first);
    assert_eq!(
        plan.steps[0].destination,
        ReparentDestination::After {
            anchor: existing.clone()
        }
    );
    assert_eq!(plan.steps[1].block_id, second);
    assert_eq!(
        plan.steps[1].destination,
        ReparentDestination::After {
            anchor: first.clone()
        }
    );
    assert_eq!(
        transition.footprint.blocks,
        vec![
            (owner.clone(), first.clone()),
            (owner.clone(), second.clone()),
        ]
    );

    // Perturb the hierarchy after preparation. Applying the immutable plan
    // must still use its owned destinations, not the block's new siblings.
    planned
        .outline(&owner)
        .unwrap()
        .mov_after(tree_id(&first).unwrap(), tree_id(&next).unwrap())
        .unwrap();
    let mut outcome = MutationOutcome::default();
    planned
        .apply_transition(&transition, "t2", &mut outcome)
        .unwrap();
    planned.doc.commit();
    assert!(outcome.changed);
    assert_eq!(planned.page_snapshot(&page_id).unwrap(), indented);

    execute(&mut expected, &graph_id, "undo-indent", Command::Undo, "t3");
    assert_eq!(expected.page_snapshot(&page_id).unwrap(), baseline);
    execute(&mut expected, &graph_id, "redo-indent", Command::Redo, "t4");
    assert_eq!(expected.page_snapshot(&page_id).unwrap(), indented);

    let nested_bytes = expected.export_snapshot().unwrap();
    let outdent = Command::OutdentBlocks {
        owner: owner.clone(),
        block_ids: vec![first.clone(), second.clone(), first.clone()],
    };
    execute(&mut expected, &graph_id, "outdent", outdent.clone(), "t5");
    let outdented = expected.page_snapshot(&page_id).unwrap();

    let mut planned = GraphCore::from_snapshot(graph_id.clone(), 4, &nested_bytes).unwrap();
    let transition = planned.view().lower(&outdent).unwrap();
    let [PrimitiveOp::OutdentBlocks { plan, .. }] = transition.operations.as_slice() else {
        panic!("outdent must lower to one reparent plan")
    };
    assert_eq!(
        plan.steps
            .iter()
            .map(|step| step.block_id.clone())
            .collect::<Vec<_>>(),
        vec![second.clone(), first.clone()]
    );
    assert!(plan.steps.iter().all(|step| {
        step.destination
            == ReparentDestination::After {
                anchor: parent.clone(),
            }
    }));

    planned
        .outline(&owner)
        .unwrap()
        .mov(tree_id(&first).unwrap(), tree_id(&next).unwrap())
        .unwrap();
    let mut outcome = MutationOutcome::default();
    planned
        .apply_transition(&transition, "t5", &mut outcome)
        .unwrap();
    planned.doc.commit();
    assert_eq!(planned.page_snapshot(&page_id).unwrap(), outdented);

    execute(
        &mut expected,
        &graph_id,
        "undo-outdent",
        Command::Undo,
        "t6",
    );
    assert_eq!(expected.page_snapshot(&page_id).unwrap(), indented);
    execute(
        &mut expected,
        &graph_id,
        "redo-outdent",
        Command::Redo,
        "t7",
    );
    assert_eq!(expected.page_snapshot(&page_id).unwrap(), outdented);
}

#[test]
fn reparent_boundaries_fail_during_planning_without_a_partial_change() {
    let graph_id = GraphId::new("reparent-boundary-test").unwrap();
    let page_id = PageId::new("page").unwrap();
    let owner = OutlineOwner::Page {
        id: page_id.clone(),
    };
    let mut core = GraphCore::new(graph_id.clone(), 1, "t0").unwrap();
    execute(
        &mut core,
        &graph_id,
        "page",
        Command::EnsurePage {
            page_id: page_id.clone(),
            title: "Page".into(),
        },
        "t1",
    );
    let first = insert_test_block(&mut core, &graph_id, "first", &owner, None, 0, "first");
    let before = core.page_snapshot(&page_id).unwrap();

    for command in [
        Command::IndentBlocks {
            owner: owner.clone(),
            block_ids: Vec::new(),
        },
        Command::OutdentBlocks {
            owner: owner.clone(),
            block_ids: Vec::new(),
        },
    ] {
        assert!(matches!(
            core.view().lower(&command),
            Err(CoreError::InvalidHierarchy(_))
        ));
    }
    assert!(matches!(
        core.view().lower(&Command::IndentBlocks {
            owner: owner.clone(),
            block_ids: vec![first.clone()],
        }),
        Err(CoreError::FirstSiblingIndent)
    ));
    assert!(matches!(
        core.view().lower(&Command::OutdentBlocks {
            owner: owner.clone(),
            block_ids: vec![first.clone()],
        }),
        Err(CoreError::RootBlockOutdent)
    ));
    assert_eq!(core.page_snapshot(&page_id).unwrap(), before);
}

#[test]
fn property_patch_matches_its_primitive_operation_sequence() {
    let graph_id = GraphId::new("property-transition-test").unwrap();
    let page_id = PageId::new("page").unwrap();
    let owner = PropertyOwner::Page {
        id: page_id.clone(),
    };
    let alpha = PropertyKey::new("user.alpha").unwrap();
    let beta = PropertyKey::new("user.beta").unwrap();
    let mut patched = GraphCore::new(graph_id.clone(), 1, "t0").unwrap();
    let mut primitive = GraphCore::new(graph_id.clone(), 2, "t0").unwrap();

    for core in [&mut patched, &mut primitive] {
        execute(
            core,
            &graph_id,
            "page",
            Command::EnsurePage {
                page_id: page_id.clone(),
                title: "Page".into(),
            },
            "t1",
        );
    }
    execute(
        &mut patched,
        &graph_id,
        "patch-initial",
        Command::SetProperties {
            owner: owner.clone(),
            changes: vec![
                PropertyChange {
                    key: alpha.clone(),
                    value: Some(PropertyValue::String("old".into())),
                },
                PropertyChange {
                    key: beta.clone(),
                    value: Some(PropertyValue::String("remove".into())),
                },
            ],
        },
        "t2",
    );
    for (id, key, value) in [
        ("set-alpha", alpha.clone(), "old"),
        ("set-beta", beta.clone(), "remove"),
    ] {
        execute(
            &mut primitive,
            &graph_id,
            id,
            Command::SetProperty {
                owner: owner.clone(),
                key,
                value: PropertyValue::String(value.into()),
            },
            "t2",
        );
    }

    execute(
        &mut patched,
        &graph_id,
        "patch-final",
        Command::SetProperties {
            owner: owner.clone(),
            changes: vec![
                PropertyChange {
                    key: alpha.clone(),
                    value: Some(PropertyValue::String("new".into())),
                },
                PropertyChange {
                    key: beta.clone(),
                    value: None,
                },
            ],
        },
        "t3",
    );
    execute(
        &mut primitive,
        &graph_id,
        "replace-alpha",
        Command::SetProperty {
            owner: owner.clone(),
            key: alpha,
            value: PropertyValue::String("new".into()),
        },
        "t3",
    );
    execute(
        &mut primitive,
        &graph_id,
        "remove-beta",
        Command::RemoveProperty { owner, key: beta },
        "t3",
    );

    assert_eq!(
        patched.page_snapshot(&page_id).unwrap(),
        primitive.page_snapshot(&page_id).unwrap()
    );
}

#[test]
fn query_plan_lowers_to_an_owned_definition_transition_and_undoes() {
    let graph_id = GraphId::new("query-transition-test").unwrap();
    let page_id = PageId::new("page").unwrap();
    let owner = QueryOwner::Page {
        id: page_id.clone(),
    };
    let view_id = QueryViewId::new("all").unwrap();
    let plan = QueryPlan {
        version: domain::QUERY_PLAN_VERSION,
        payload: serde_json::json!({
            "version": domain::QUERY_PLAN_VERSION,
            "grain": "entity",
            "subject": "block",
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
    };
    let mut core = GraphCore::new(graph_id.clone(), 1, "t0").unwrap();
    execute(
        &mut core,
        &graph_id,
        "page",
        Command::EnsurePage {
            page_id: page_id.clone(),
            title: "Page".into(),
        },
        "t1",
    );
    let baseline = core.page_snapshot(&page_id).unwrap();
    let command = Command::SetQueryPlan {
        owner: owner.clone(),
        view_id: view_id.clone(),
        plan: plan.clone(),
    };
    let transition = core.view().lower(&command).unwrap();
    drop(command);

    assert!(matches!(
        transition.operations.as_slice(),
        [
            PrimitiveOp::InitializeQueryDocument { owner: initialized },
            PrimitiveOp::AssignQueryPlan {
                target: plan_target,
                plan: Some(stored_plan),
            },
        ] if initialized == &owner
            && plan_target.owner == owner
            && plan_target.view_id == view_id
            && stored_plan == &plan
    ));
    assert_eq!(transition.semantic, SemanticEvent::PropertiesChanged);
    assert_eq!(transition.footprint.query_owners, vec![owner.clone()]);
    assert_eq!(transition.history.entry.scope, HistoryScope::Outline);

    execute(
        &mut core,
        &graph_id,
        "plan",
        Command::SetQueryPlan {
            owner,
            view_id,
            plan,
        },
        "t2",
    );
    assert!(core.page_snapshot(&page_id).unwrap() != baseline);
    execute(&mut core, &graph_id, "undo", Command::Undo, "t3");
    assert_eq!(core.page_snapshot(&page_id).unwrap(), baseline);
}
