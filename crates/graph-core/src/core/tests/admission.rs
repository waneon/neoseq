//! Remote admission: a server room and a client replica must give every
//! update the same verdict, or a room can hold state every client rejects.

use super::*;
use crate::schema::keys::query_doc as query_doc_keys;
use crate::server::ServerGraph;

/// A graph with one regular page, one tag, a default query and a page query,
/// as both replicas hold it.
fn base() -> GraphCore {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    for (id, command) in [
        (
            "tag",
            Command::EnsureTag {
                tag_id: TagId::new("topic").unwrap(),
                name: "Topic".into(),
            },
        ),
        (
            "default-query",
            Command::CreateDefaultQuery {
                default_query_id: saved(),
                title: "Saved".into(),
                document: PropertyDocument::default_query("SELECT ?item WHERE {}".into()),
            },
        ),
        (
            "page-query",
            Command::SetQuerySource {
                owner: QueryOwner::Page { id: page() },
                view_id: QueryViewId::new("all").unwrap(),
                source: "SELECT ?item WHERE {}".into(),
            },
        ),
    ] {
        core.execute(envelope(id, command), "t1").unwrap();
    }
    core
}

fn saved() -> DefaultQueryId {
    DefaultQueryId::new("saved").unwrap()
}

/// The stored `all` view of the default query.
fn default_view(core: &GraphCore) -> LoroMap {
    let entry = query_doc::default_query(&core.doc, &saved()).unwrap();
    let document = child_map(&entry, settings::ENTRY_DOCUMENT).unwrap();
    view_in(&document)
}

/// The stored `all` view of the page's query document.
fn page_view(core: &GraphCore) -> LoroMap {
    let bag = core.page_properties(&page()).unwrap();
    view_in(&field::require_document(&bag, &key(QUERY_PROPERTY_KEY)).unwrap())
}

fn view_in(document: &LoroMap) -> LoroMap {
    let views = child_map(document, crate::schema::keys::query_doc::VIEWS).unwrap();
    child_map(&views, "all").unwrap()
}

/// An update another replica could send: commands and raw edits made on a
/// replica of `base`, exported as the operations `base` lacks.
fn forge(base: &GraphCore, edit: impl FnOnce(&mut GraphCore)) -> Vec<u8> {
    let mut side = GraphCore::from_snapshot(graph(), 77, &base.export_snapshot().unwrap()).unwrap();
    edit(&mut side);
    side.doc.commit();
    side.export_updates_since(&base.version_vector()).unwrap()
}

/// Whether the server room and a client replica admit the update.
fn verdicts(base: &GraphCore, update: &[u8]) -> (bool, bool) {
    let mut room =
        ServerGraph::from_checkpoint(graph(), 9, &base.export_snapshot().unwrap()).unwrap();
    let server = room.admit_update(update).is_ok();
    let client = base.validate_remote(update).is_ok();
    (server, client)
}

fn ensure_journal(core: &mut GraphCore, date: &str) -> PageId {
    core.execute(
        envelope(
            "journal",
            Command::EnsureJournal {
                date: LocalDate::new(date).unwrap(),
            },
        ),
        "t2",
    )
    .unwrap()
    .result
    .created_page
    .unwrap()
}

#[test]
fn a_journal_without_its_date_is_exempt_from_names_on_every_replica() {
    let base = base();
    // Journal-hood is the page kind. A merge can drop the date field; the
    // server never required such a page to be named, and the client used to
    // require it because it read journal-hood from the date.
    let update = forge(&base, |side| {
        let journal = ensure_journal(side, "2026-10-01");
        let properties = side.page_properties(&journal).unwrap();
        properties.delete(builtin::JOURNAL_DATE).unwrap();
        side.require_page(&journal)
            .unwrap()
            .map()
            .insert(record::NAME, "")
            .unwrap();
    });
    assert_eq!(verdicts(&base, &update), (true, true));

    // Its kind keeps it out of the name space for commands and conflicts alike.
    let mut core = base;
    core.import_remote(&update).unwrap();
    core.execute(
        envelope(
            "same-name",
            Command::EnsurePage {
                page_id: PageId::new("blank").unwrap(),
                title: "Blank".into(),
            },
        ),
        "t3",
    )
    .unwrap();
    assert!(
        !core
            .snapshot()
            .unwrap()
            .conflicts
            .iter()
            .any(|conflict| matches!(conflict, GraphConflict::DuplicateEntityName { .. }))
    );
}

#[test]
fn a_tag_must_be_named_whatever_its_page_kind() {
    let base = base();
    let update = forge(&base, |side| {
        let tag = TagId::new("topic").unwrap();
        let properties = side.tag_bag(&tag, node::PROPERTIES).unwrap();
        field::set_single(
            &properties,
            &key(builtin::PAGE_KIND),
            &PropertyValue::String(builtin::PAGE_KIND_JOURNAL.into()),
        )
        .unwrap();
        side.require_tag(&tag)
            .unwrap()
            .map()
            .insert(record::NAME, " ")
            .unwrap();
    });
    assert_eq!(verdicts(&base, &update), (false, false));
}

#[test]
fn command_uniqueness_and_projected_conflicts_share_one_name_space() {
    let base = base();
    // A regular page that a merge gave a journal date keeps its name in the
    // shared name space.
    let update = forge(&base, |side| {
        field::set_single(
            &side.page_properties(&page()).unwrap(),
            &key(builtin::JOURNAL_DATE),
            &PropertyValue::Date(LocalDate::new("2026-10-02").unwrap()),
        )
        .unwrap();
    });
    assert_eq!(verdicts(&base, &update), (true, true));
    let mut core = base;
    core.import_remote(&update).unwrap();
    let rejected = core.execute(
        envelope(
            "clash",
            Command::EnsurePage {
                page_id: PageId::new("other").unwrap(),
                title: page().as_str().into(),
            },
        ),
        "t3",
    );
    assert!(matches!(
        rejected,
        Err(CoreError::PageNameConflict { existing, .. }) if existing == page()
    ));
}

type Edit = fn(&mut GraphCore);

/// Forged updates and whether a replica must admit them. Each one used to be
/// judged by two validators; the server admitted every case marked "client
/// only" while every client rejected it, which left the room unloadable.
fn forged_updates() -> Vec<(&'static str, bool, Edit)> {
    vec![
        ("renamed view", true, |side| {
            default_view(side)
                .insert(query_doc_keys::VIEW_NAME, "Renamed")
                .unwrap();
        }),
        ("empty view name (client only)", false, |side| {
            default_view(side)
                .insert(query_doc_keys::VIEW_NAME, "")
                .unwrap();
        }),
        ("view name over the limit (client only)", false, |side| {
            page_view(side)
                .insert(query_doc_keys::VIEW_NAME, "n".repeat(129).as_str())
                .unwrap();
        }),
        ("duplicate columns (client only)", false, |side| {
            default_view(side)
                .insert(
                    query_doc_keys::VIEW_COLUMNS,
                    r#"[{"variable":"item"},{"variable":"item"}]"#,
                )
                .unwrap();
        }),
        ("too many sort terms (client only)", false, |side| {
            let sort = (0..=8)
                .map(|index| format!(r#"{{"variable":"v{index}","direction":"asc"}}"#))
                .collect::<Vec<_>>()
                .join(",");
            page_view(side)
                .insert(
                    query_doc_keys::VIEW_OPTIONS,
                    format!(r#"{{"sort":[{sort}]}}"#).as_str(),
                )
                .unwrap();
        }),
        ("unknown presentation switch", true, |side| {
            default_view(side)
                .insert(query_doc_keys::VIEW_OPTIONS, r#"{"future":true}"#)
                .unwrap();
        }),
        ("view without a tombstone", false, |side| {
            default_view(side)
                .delete(query_doc_keys::VIEW_DELETED)
                .unwrap();
        }),
        ("every view removed", true, |side| {
            default_view(side)
                .insert(query_doc_keys::VIEW_DELETED, true)
                .unwrap();
        }),
        ("source over its budget", true, |side| {
            let definition = child_map(&page_view(side), query_doc_keys::VIEW_DEFINITION).unwrap();
            query_doc::source_text(&definition)
                .unwrap()
                .insert(0, &"x".repeat(MAX_QUERY_SOURCE_BYTES + 1))
                .unwrap();
        }),
        ("unsupported document header", false, |side| {
            let bag = side.page_properties(&page()).unwrap();
            field::require_document(&bag, &key(QUERY_PROPERTY_KEY))
                .unwrap()
                .insert(query_doc_keys::VERSION, 99_i64)
                .unwrap();
        }),
        ("default query title over the limit", false, |side| {
            query_doc::default_query(&side.doc, &saved())
                .unwrap()
                .insert(settings::ENTRY_TITLE, "t".repeat(81).as_str())
                .unwrap();
        }),
        ("unsupported settings schema", false, |side| {
            side.doc
                .get_map(root::GRAPH_SETTINGS)
                .insert(settings::SCHEMA_VERSION, 2_i64)
                .unwrap();
        }),
    ]
}

#[test]
fn server_admission_and_client_validation_agree_on_forged_updates() {
    let base = base();
    for (case, admitted, edit) in forged_updates() {
        let update = forge(&base, edit);
        assert_eq!(
            verdicts(&base, &update),
            (admitted, admitted),
            "{case}: (server, client)"
        );
    }
}
