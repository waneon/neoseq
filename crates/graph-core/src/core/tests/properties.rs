//! Property fields, patches, and tag defaults.

use super::*;

#[test]
fn model_rejects_generic_writes_to_core_managed_properties() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let before = core.snapshot().unwrap();

    for (index, raw_key) in [
        "builtin.page-kind",
        "builtin.journal-date",
        "builtin.deleted-at",
    ]
    .into_iter()
    .enumerate()
    {
        let value = if raw_key == "builtin.journal-date" {
            PropertyValue::Date(LocalDate::new("2026-08-08").unwrap())
        } else {
            PropertyValue::String("user-value".into())
        };
        let error = core
            .execute(
                envelope(
                    &format!("forbidden-{index}"),
                    Command::SetProperty {
                        owner: PropertyOwner::Page { id: page() },
                        key: key(raw_key),
                        value,
                    },
                ),
                "t2",
            )
            .unwrap_err();
        assert!(matches!(
            error,
            CoreError::Property(PropertyError::CoreManaged(_))
        ));
    }

    assert_eq!(core.snapshot().unwrap(), before);
}

#[test]
fn property_patch_is_one_atomic_undo_boundary() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let owner = PropertyOwner::Page { id: page() };

    core.execute(
        envelope(
            "moment",
            Command::SetProperties {
                owner,
                changes: vec![
                    PropertyChange {
                        key: key("builtin.task-scheduled"),
                        value: Some(PropertyValue::Date(LocalDate::new("2026-08-25").unwrap())),
                    },
                    PropertyChange {
                        key: key("builtin.task-scheduled-time"),
                        value: Some(PropertyValue::String("21:30".into())),
                    },
                ],
            },
        ),
        "t2",
    )
    .unwrap();

    let written = core.page_snapshot(&page()).unwrap();
    assert_eq!(
        property_date(&written.properties, "builtin.task-scheduled"),
        Some("2026-08-25")
    );
    assert_eq!(
        property_string(&written.properties, "builtin.task-scheduled-time"),
        Some("21:30")
    );

    core.execute(envelope("undo-moment", Command::Undo), "t3")
        .unwrap();
    let undone = core.page_snapshot(&page()).unwrap();
    assert_eq!(
        property_date(&undone.properties, "builtin.task-scheduled"),
        None
    );
    assert_eq!(
        property_string(&undone.properties, "builtin.task-scheduled-time"),
        None
    );
}

#[test]
fn property_patch_validates_every_change_before_mutating() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());

    let rejected = core.execute(
        envelope(
            "invalid-moment",
            Command::SetProperties {
                owner: PropertyOwner::Page { id: page() },
                changes: vec![
                    PropertyChange {
                        key: key("builtin.task-scheduled"),
                        value: Some(PropertyValue::Date(LocalDate::new("2026-08-25").unwrap())),
                    },
                    PropertyChange {
                        key: key("builtin.task-scheduled-time"),
                        value: Some(PropertyValue::Date(LocalDate::new("2026-08-25").unwrap())),
                    },
                ],
            },
        ),
        "t2",
    );
    assert!(matches!(
        rejected,
        Err(CoreError::Property(PropertyError::WrongType { .. }))
    ));

    let snapshot = core.page_snapshot(&page()).unwrap();
    assert_eq!(
        property_date(&snapshot.properties, "builtin.task-scheduled"),
        None
    );
    assert_eq!(
        property_string(&snapshot.properties, "builtin.task-scheduled-time"),
        None
    );
}

#[test]
fn model_round_trip_all_values_unknown_and_tag_defaults() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    let tag = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "p",
            Command::EnsurePage {
                page_id: page(),
                title: "Home".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    core.execute(
        envelope(
            "ensure-tag",
            Command::EnsureTag {
                tag_id: tag.clone(),
                name: "Project".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    let block = core
        .execute(
            envelope(
                "b",
                Command::InsertBlock {
                    owner: OutlineOwner::Page { id: page() },
                    parent: None,
                    index: 0,
                    markdown: "hello".into(),
                },
            ),
            "t2",
        )
        .unwrap()
        .result
        .created_block
        .unwrap();
    let defaults = [
        ("builtin.task-status", PropertyValue::String("todo".into())),
        ("user.number", PropertyValue::Number(1.25)),
        ("user.text", PropertyValue::String("value".into())),
        ("user.flag", PropertyValue::Checkbox(true)),
        (
            "user.date",
            PropertyValue::Date(LocalDate::new("2026-08-03").unwrap()),
        ),
        ("user.page", PropertyValue::Page(page())),
    ];
    for (index, (raw_key, value)) in defaults.into_iter().enumerate() {
        core.execute(
            envelope(
                &format!("d{index}"),
                Command::SetProperty {
                    owner: PropertyOwner::TagDefault {
                        tag_id: tag.clone(),
                    },
                    key: key(raw_key),
                    value,
                },
            ),
            "t3",
        )
        .unwrap();
    }
    core.execute(
        envelope(
            "tag",
            Command::AddTag {
                entity: EntityId::Block {
                    owner: OutlineOwner::Page { id: page() },
                    id: block.clone(),
                },
                tag_id: tag.clone(),
            },
        ),
        "t4",
    )
    .unwrap();
    core.execute(
        envelope(
            "direct",
            Command::SetProperty {
                owner: PropertyOwner::Block {
                    owner: OutlineOwner::Page { id: page() },
                    id: block.clone(),
                },
                key: key("builtin.task-status"),
                value: PropertyValue::String("doing".into()),
            },
        ),
        "t5",
    )
    .unwrap();
    core.execute(
        envelope(
            "tag-again",
            Command::AddTag {
                entity: EntityId::Block {
                    owner: OutlineOwner::Page { id: page() },
                    id: block.clone(),
                },
                tag_id: tag.clone(),
            },
        ),
        "t6",
    )
    .unwrap();
    core.execute(
        envelope(
            "change-default",
            Command::SetProperty {
                owner: PropertyOwner::TagDefault { tag_id: tag },
                key: key("user.number"),
                value: PropertyValue::Number(9.0),
            },
        ),
        "t7",
    )
    .unwrap();
    for (id, label) in [("repeat-one", "one"), ("repeat-two", "two")] {
        core.execute(
            envelope(
                id,
                Command::AddRepeatedProperty {
                    owner: PropertyOwner::Block {
                        owner: OutlineOwner::Page { id: page() },
                        id: block.clone(),
                    },
                    key: key("user.labels"),
                    value: PropertyValue::String(label.into()),
                },
            ),
            "t8",
        )
        .unwrap();
    }
    core.execute(
        envelope(
            "repeat-remove",
            Command::RemoveRepeatedProperty {
                owner: PropertyOwner::Block {
                    owner: OutlineOwner::Page { id: page() },
                    id: block,
                },
                key: key("user.labels"),
                value: PropertyValue::String("one".into()),
            },
        ),
        "t9",
    )
    .unwrap();
    let snapshot = core.snapshot().unwrap();
    let entries = &snapshot.pages[0].blocks[0].properties;
    assert!(
        entries
            .iter()
            .any(|entry| entry.key.as_str() == "user.number")
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.key.as_str() == "builtin.task-status"
                && entry.values == [PropertyValue::String("doing".into())])
    );
    assert_eq!(
        snapshot.pages[0].blocks[0].tags,
        [TagId::new("project").unwrap()]
    );
    assert!(entries.iter().any(|entry| {
        entry.key.as_str() == "user.number" && entry.values == [PropertyValue::Number(1.25)]
    }));
    let labels = entries
        .iter()
        .find(|entry| entry.key.as_str() == "user.labels")
        .unwrap();
    assert_eq!(labels.values, vec![PropertyValue::String("two".into())]);
}

#[test]
fn empty_tag_defaults_materialize_as_empty_fields() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "work");
    let tag = TagId::new("project").unwrap();
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: tag.clone(),
                name: "Project".into(),
            },
        ),
        "t2",
    )
    .unwrap();
    core.execute(
        envelope(
            "empty-default",
            Command::EnsureProperty {
                owner: PropertyOwner::TagDefault {
                    tag_id: tag.clone(),
                },
                key: key("builtin.task-priority"),
                value_type: PropertyType::String,
                cardinality: Cardinality::Single,
            },
        ),
        "t3",
    )
    .unwrap();
    core.execute(
        envelope(
            "apply-tag",
            Command::AddTag {
                entity: EntityId::Block {
                    owner: OutlineOwner::Page { id: page() },
                    id: block.clone(),
                },
                tag_id: tag,
            },
        ),
        "t4",
    )
    .unwrap();

    let snapshot = core.snapshot().unwrap();
    let default = snapshot.tags[0]
        .defaults
        .iter()
        .find(|field| field.key.as_str() == "builtin.task-priority")
        .unwrap();
    assert!(default.values.is_empty());
    let inherited = snapshot.pages[0].blocks[0]
        .properties
        .iter()
        .find(|field| field.key.as_str() == "builtin.task-priority")
        .unwrap();
    assert!(inherited.values.is_empty());

    core.execute(envelope("undo-tag", Command::Undo), "t5")
        .unwrap();
    let snapshot = core.snapshot().unwrap();
    assert!(
        snapshot.pages[0].blocks[0]
            .properties
            .iter()
            .all(|field| field.key.as_str() != "builtin.task-priority")
    );
}

#[test]
fn clearing_values_preserves_a_field_while_removing_drops_it() {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    let block = insert_root(&mut core, "block", &page(), 0, "work");
    let owner = PropertyOwner::Block {
        owner: OutlineOwner::Page { id: page() },
        id: block,
    };
    let key = key("builtin.task-status");
    core.execute(
        envelope(
            "set",
            Command::SetProperty {
                owner: owner.clone(),
                key: key.clone(),
                value: PropertyValue::String("todo".into()),
            },
        ),
        "t2",
    )
    .unwrap();
    core.execute(
        envelope(
            "clear",
            Command::ClearPropertyValues {
                owner: owner.clone(),
                key: key.clone(),
            },
        ),
        "t3",
    )
    .unwrap();
    let snapshot = core.snapshot().unwrap();
    let field = snapshot.pages[0].blocks[0]
        .properties
        .iter()
        .find(|field| field.key == key)
        .unwrap();
    assert!(field.values.is_empty());

    core.execute(
        envelope(
            "remove",
            Command::RemoveProperty {
                owner,
                key: key.clone(),
            },
        ),
        "t4",
    )
    .unwrap();
    let snapshot = core.snapshot().unwrap();
    assert!(
        snapshot.pages[0].blocks[0]
            .properties
            .iter()
            .all(|field| field.key != key)
    );
}
