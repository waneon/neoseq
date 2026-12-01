//! Typed reads of Loro values. These answer "is this slot the expected kind of
//! value", never "is this document valid"; the codecs decide that.

use loro::{Container, LoroMap, LoroText, LoroTree, LoroValue, ValueOrContainer};

pub(crate) fn as_map(value: ValueOrContainer) -> Option<LoroMap> {
    match value {
        ValueOrContainer::Container(Container::Map(map)) => Some(map),
        _ => None,
    }
}

pub(crate) fn as_tree(value: ValueOrContainer) -> Option<LoroTree> {
    match value {
        ValueOrContainer::Container(Container::Tree(tree)) => Some(tree),
        _ => None,
    }
}

pub(crate) fn as_text(value: ValueOrContainer) -> Option<LoroText> {
    match value {
        ValueOrContainer::Container(Container::Text(text)) => Some(text),
        _ => None,
    }
}

pub(crate) fn as_string(value: ValueOrContainer) -> Option<String> {
    match value {
        ValueOrContainer::Value(LoroValue::String(value)) => Some((*value).clone()),
        _ => None,
    }
}

pub(crate) fn child_map(parent: &LoroMap, key: &str) -> Option<LoroMap> {
    parent.get(key).and_then(as_map)
}

pub(crate) fn child_tree(parent: &LoroMap, key: &str) -> Option<LoroTree> {
    parent.get(key).and_then(as_tree)
}

pub(crate) fn child_text(parent: &LoroMap, key: &str) -> Option<LoroText> {
    parent.get(key).and_then(as_text)
}

pub(crate) fn map_string(map: &LoroMap, key: &str) -> Option<String> {
    map.get(key).and_then(as_string)
}

pub(crate) fn map_i64(map: &LoroMap, key: &str) -> Option<i64> {
    match map.get(key) {
        Some(ValueOrContainer::Value(LoroValue::I64(value))) => Some(value),
        _ => None,
    }
}

pub(crate) fn map_u32(map: &LoroMap, key: &str) -> Option<u32> {
    map_i64(map, key).and_then(|value| u32::try_from(value).ok())
}

pub(crate) fn map_bool(map: &LoroMap, key: &str) -> Option<bool> {
    match map.get(key) {
        Some(ValueOrContainer::Value(LoroValue::Bool(value))) => Some(value),
        _ => None,
    }
}
