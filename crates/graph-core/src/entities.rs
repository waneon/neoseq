//! One document identity and name space. Legacy storage homes are immutable:
//! reading them in place preserves Loro tree/container IDs and offline history.
use crate::core::CoreError;
use crate::schema::keys::{node, record, root};
use domain::{EntityKind, OutlineOwner, PageId, TagId};
use loro::{Container, LoroDoc, LoroMap, ValueOrContainer};

pub(crate) fn root(record: &LoroMap) -> LoroMap {
    match record.get(record::ROOT) {
        Some(ValueOrContainer::Container(Container::Map(root))) => root,
        _ => record.clone(), // schema 7 tag
    }
}

pub(crate) fn kind(record: &LoroMap) -> EntityKind {
    match record.get(record::KIND) {
        Some(ValueOrContainer::Value(loro::LoroValue::String(value)))
            if value.as_ref() == record::KIND_TAG =>
        {
            EntityKind::Tag
        }
        Some(ValueOrContainer::Value(loro::LoroValue::String(value)))
            if value.as_ref() == record::KIND_PAGE =>
        {
            EntityKind::Page
        }
        _ if record.get(record::ROOT).is_none() => EntityKind::Tag,
        _ => EntityKind::Page,
    }
}

/// A document's name is one last-writer-wins register (schema 9; schema-7 tags
/// already stored theirs so). A schema-8 document that has not been renamed
/// since still holds its name as the root text.
pub(crate) fn name(record: &LoroMap) -> Option<String> {
    match record.get(record::NAME) {
        Some(ValueOrContainer::Value(loro::LoroValue::String(value))) => Some(value.to_string()),
        _ => match root(record).get(node::CONTENT) {
            Some(ValueOrContainer::Container(Container::Text(text))) => Some(text.to_string()),
            _ => None,
        },
    }
}

/// Concurrent renames resolve to one of the names, never a merge of both. The
/// legacy root text is emptied so the register stays the only home.
pub(crate) fn set_name(record: &LoroMap, name: &str) -> Result<(), CoreError> {
    record.insert(record::NAME, name)?;
    if record.get(record::ROOT).is_some()
        && let Some(ValueOrContainer::Container(Container::Text(text))) =
            root(record).get(node::CONTENT)
        && text.len_unicode() > 0
    {
        text.delete(0, text.len_unicode())?;
    }
    Ok(())
}

pub(crate) fn owner(id: &str, record: &LoroMap) -> OutlineOwner {
    match kind(record) {
        EntityKind::Page => OutlineOwner::Page {
            id: PageId::new(id).expect("validated entity ID"),
        },
        EntityKind::Tag => OutlineOwner::Tag {
            id: TagId::new(id).expect("validated entity ID"),
        },
    }
}

pub(crate) struct Entities<'a> {
    doc: &'a LoroDoc,
    tags_only: bool,
}
pub(crate) fn all(doc: &LoroDoc) -> Entities<'_> {
    Entities {
        doc,
        tags_only: false,
    }
}
pub(crate) fn tags(doc: &LoroDoc) -> Entities<'_> {
    Entities {
        doc,
        tags_only: true,
    }
}
impl Entities<'_> {
    // Lookup is kind-independent: old routes, references and in-flight commands
    // retain their identity across a conversion. Admission checks kind separately.
    pub(crate) fn get(&self, id: &str) -> Option<ValueOrContainer> {
        root::HOMES
            .into_iter()
            .find_map(|home| self.doc.get_map(home).get(id))
    }
    pub(crate) fn for_each(&self, mut visit: impl FnMut(&str, ValueOrContainer)) {
        for home in root::HOMES {
            self.doc.get_map(home).for_each(|id, value| {
                if self.tags_only {
                    let ValueOrContainer::Container(Container::Map(record)) = &value else {
                        return;
                    };
                    if kind(record) != EntityKind::Tag {
                        return;
                    }
                }
                visit(id, value);
            });
        }
    }
    pub(crate) fn keys(&self) -> std::vec::IntoIter<String> {
        let mut keys = Vec::new();
        self.for_each(|id, _| keys.push(id.to_owned()));
        keys.into_iter()
    }
}
