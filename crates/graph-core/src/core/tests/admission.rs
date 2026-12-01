//! Remote admission: a server room and a client replica must give every
//! update the same verdict, or a room can hold state every client rejects.

use super::*;
use crate::server::ServerGraph;

/// A graph with one regular page and one tag, as both replicas hold it.
fn base() -> GraphCore {
    let mut core = GraphCore::new(graph(), 1, "t0").unwrap();
    ensure_regular_page(&mut core, "page", &page());
    core.execute(
        envelope(
            "tag",
            Command::EnsureTag {
                tag_id: TagId::new("topic").unwrap(),
                name: "Topic".into(),
            },
        ),
        "t1",
    )
    .unwrap();
    core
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
