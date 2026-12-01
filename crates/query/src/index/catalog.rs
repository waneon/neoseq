//! Every property key a condition can match, and the types its values are
//! stored with.
//!
//! The catalog is maintained with the property postings, one entity at a time,
//! so it describes the whole graph whichever outlines a client has loaded. It
//! counts the fields and values pages, blocks, and tags carry. A tag default is
//! what the tag copies onto an entity when it is added there, not a value any
//! entity has, so a condition never reads it and the catalog leaves it out.

use crate::vocab::{NEO_NS, PROPERTY_KEY_NS, PROPERTY_NS, decode_component};
use oxigraph::model::{Term, Triple, vocab::xsd};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The type one stored property value has. It names the same five atomic types
/// a property field is written with.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredType {
    String,
    Number,
    Checkbox,
    Date,
    Page,
}

/// How many stored values of one key have one type.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredTypeCount {
    #[serde(rename = "type")]
    #[cfg_attr(feature = "typescript", ts(rename = "type"))]
    pub value_type: StoredType,
    pub count: usize,
}

/// One stored property key. A key every field of which is empty has no types.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogProperty {
    pub key: String,
    /// Most common first.
    pub types: Vec<StoredTypeCount>,
}

#[derive(Debug, Default, Clone)]
struct KeyCounts {
    fields: usize,
    types: BTreeMap<StoredType, usize>,
}

#[derive(Debug, Default, Clone)]
pub struct PropertyCatalog {
    keys: BTreeMap<String, KeyCounts>,
}

static NO_CATALOG: PropertyCatalog = PropertyCatalog {
    keys: BTreeMap::new(),
};

impl PropertyCatalog {
    /// The catalog of a graph that stores nothing: what validation and
    /// lowering see, so a plan means the same whatever the graph holds.
    pub(crate) fn none() -> &'static Self {
        &NO_CATALOG
    }

    /// Counts one projected triple in or out. Field markers make a key present;
    /// value triples type it. Tag defaults are neither.
    pub(crate) fn record(&mut self, triple: &Triple, insert: bool) {
        let predicate = triple.predicate.as_str();
        let Some(local) = predicate.strip_prefix(NEO_NS) else {
            let Some(key) = predicate.strip_prefix(PROPERTY_NS) else {
                return;
            };
            let Some(value_type) = stored_type(&triple.object) else {
                return;
            };
            let key = decode_component(key);
            let counts = self.keys.entry(key.clone()).or_default();
            let count = counts.types.entry(value_type).or_default();
            adjust(count, insert);
            if *count == 0 {
                counts.types.remove(&value_type);
            }
            self.forget_if_empty(&key);
            return;
        };
        if local != "hasProperty" {
            return;
        }
        let Term::NamedNode(object) = &triple.object else {
            return;
        };
        let Some(key) = object.as_str().strip_prefix(PROPERTY_KEY_NS) else {
            return;
        };
        let key = decode_component(key);
        adjust(
            &mut self.keys.entry(key.clone()).or_default().fields,
            insert,
        );
        self.forget_if_empty(&key);
    }

    fn forget_if_empty(&mut self, key: &str) {
        if self
            .keys
            .get(key)
            .is_some_and(|counts| counts.fields == 0 && counts.types.is_empty())
        {
            self.keys.remove(key);
        }
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.contains_key(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.keys.keys().map(String::as_str)
    }

    /// The type most of a key's values are stored with. Ties go to the type
    /// listed first in [`StoredType`], so the answer never depends on which
    /// value the index met first.
    pub fn dominant_type(&self, key: &str) -> Option<StoredType> {
        self.keys
            .get(key)?
            .types
            .iter()
            .max_by(|(left_type, left), (right_type, right)| {
                left.cmp(right).then(right_type.cmp(left_type))
            })
            .map(|(value_type, _)| *value_type)
    }

    pub fn properties(&self) -> Vec<CatalogProperty> {
        self.keys
            .iter()
            .map(|(key, counts)| {
                let mut types = counts
                    .types
                    .iter()
                    .map(|(value_type, count)| StoredTypeCount {
                        value_type: *value_type,
                        count: *count,
                    })
                    .collect::<Vec<_>>();
                types.sort_by(|left, right| {
                    right
                        .count
                        .cmp(&left.count)
                        .then(left.value_type.cmp(&right.value_type))
                });
                CatalogProperty {
                    key: key.clone(),
                    types,
                }
            })
            .collect()
    }
}

fn adjust(count: &mut usize, insert: bool) {
    *count = if insert {
        *count + 1
    } else {
        count.saturating_sub(1)
    };
}

fn stored_type(value: &Term) -> Option<StoredType> {
    match value {
        Term::NamedNode(_) => Some(StoredType::Page),
        Term::Literal(literal) => {
            let datatype = literal.datatype();
            if datatype == xsd::STRING {
                Some(StoredType::String)
            } else if datatype == xsd::DOUBLE {
                Some(StoredType::Number)
            } else if datatype == xsd::BOOLEAN {
                Some(StoredType::Checkbox)
            } else if datatype == xsd::DATE {
                Some(StoredType::Date)
            } else {
                None
            }
        }
        Term::BlankNode(_) => None,
    }
}
