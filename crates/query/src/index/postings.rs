//! Exact, presence, and ordered property postings for candidate selection.

use super::catalog::PropertyCatalog;
use super::text::TextIndex;
use crate::vocab::{NEO_CONTENT, NEO_NAME};
use oxigraph::model::{NamedNodeRef, Term, Triple, vocab::xsd};
use roaring::RoaringBitmap;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy)]
pub(crate) struct TotalF64(f64);

impl PartialEq for TotalF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for TotalF64 {}

impl PartialOrd for TotalF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TotalF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// A literal the accelerator can order. SPARQL compares every numeric
/// datatype by value and never compares a number with a date, so integers,
/// decimals, and doubles share one class and dates form another.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OrderedValue {
    Number(TotalF64),
    Date(String),
}

impl OrderedValue {
    pub(crate) fn same_class(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Number(_), Self::Number(_)) | (Self::Date(_), Self::Date(_))
        )
    }
}

/// How many values of each class one predicate holds. Only a predicate whose
/// values all share one ordered class orders the same way SPARQL does.
#[derive(Default, Clone, Copy)]
pub(crate) struct ValueClasses {
    numbers: usize,
    dates: usize,
    other: usize,
}

impl ValueClasses {
    pub(crate) fn adjust(&mut self, value: Option<&OrderedValue>, insert: bool) {
        let slot = match value {
            Some(OrderedValue::Number(_)) => &mut self.numbers,
            Some(OrderedValue::Date(_)) => &mut self.dates,
            None => &mut self.other,
        };
        *slot = if insert {
            *slot + 1
        } else {
            slot.saturating_sub(1)
        };
    }

    pub(crate) fn is_empty(self) -> bool {
        self.numbers == 0 && self.dates == 0 && self.other == 0
    }

    pub(crate) fn uniformly_ordered(self) -> bool {
        self.other == 0 && (self.numbers == 0) != (self.dates == 0)
    }
}

#[derive(Default)]
pub(crate) struct PropertyIndex {
    presence: HashMap<String, RoaringBitmap>,
    exact: HashMap<(String, Term), RoaringBitmap>,
    ordered: HashMap<String, BTreeMap<OrderedValue, RoaringBitmap>>,
    classes: HashMap<String, ValueClasses>,
    pub(crate) catalog: PropertyCatalog,
}

impl PropertyIndex {
    pub(crate) fn insert_subject(&mut self, id: u32, triples: &HashSet<Triple>) {
        for triple in triples {
            self.catalog.record(triple, true);
            let predicate = triple.predicate.as_str();
            if !indexed_predicate(predicate) {
                continue;
            }
            let predicate = predicate.to_owned();
            let value = triple.object.clone();
            self.presence
                .entry(predicate.clone())
                .or_default()
                .insert(id);
            self.exact
                .entry((predicate.clone(), value.clone()))
                .or_default()
                .insert(id);
            let ordered = ordered_value(&value);
            self.classes
                .entry(predicate.clone())
                .or_default()
                .adjust(ordered.as_ref(), true);
            if let Some(value) = ordered {
                self.ordered
                    .entry(predicate.clone())
                    .or_default()
                    .entry(value)
                    .or_default()
                    .insert(id);
            }
        }
    }

    pub(crate) fn remove_subject(&mut self, id: u32, triples: &HashSet<Triple>) {
        for triple in triples {
            self.catalog.record(triple, false);
            let predicate = triple.predicate.as_str();
            if !indexed_predicate(predicate) {
                continue;
            }
            let predicate = predicate.to_owned();
            let value = triple.object.clone();
            remove_from_posting(&mut self.presence, &predicate, id);
            remove_from_posting(&mut self.exact, &(predicate.clone(), value.clone()), id);
            let ordered = ordered_value(&value);
            if let Some(classes) = self.classes.get_mut(&predicate) {
                classes.adjust(ordered.as_ref(), false);
                if classes.is_empty() {
                    self.classes.remove(&predicate);
                }
            }
            if let Some(ordered) = ordered
                && let Some(values) = self.ordered.get_mut(&predicate)
            {
                if let Some(posting) = values.get_mut(&ordered) {
                    posting.remove(id);
                    if posting.is_empty() {
                        values.remove(&ordered);
                    }
                }
                if values.is_empty() {
                    self.ordered.remove(&predicate);
                }
            }
        }
    }

    pub(crate) fn exact(&self, predicate: &str, value: &Term) -> RoaringBitmap {
        self.exact
            .get(&(predicate.to_owned(), value.clone()))
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn presence(&self, predicate: &str) -> RoaringBitmap {
        self.presence.get(predicate).cloned().unwrap_or_default()
    }

    pub(crate) fn compare(
        &self,
        predicate: &str,
        operator: Comparison,
        bound: &OrderedValue,
    ) -> RoaringBitmap {
        let Some(values) = self.ordered.get(predicate) else {
            return RoaringBitmap::new();
        };
        let mut matches = RoaringBitmap::new();
        for (value, posting) in values {
            // A number and a date never compare in SPARQL; the filter is false.
            if !value.same_class(bound) {
                continue;
            }
            let ordering = value.cmp(bound);
            let accepted = match operator {
                Comparison::Equal => ordering == Ordering::Equal,
                Comparison::Less => ordering == Ordering::Less,
                Comparison::LessOrEqual => ordering != Ordering::Greater,
                Comparison::Greater => ordering == Ordering::Greater,
                Comparison::GreaterOrEqual => ordering != Ordering::Less,
            };
            if accepted {
                matches |= posting;
            }
        }
        matches
    }

    /// Whether ordering this predicate's values by [`OrderedValue`] is the
    /// order SPARQL gives them: every value is a number, or every one a date.
    pub(crate) fn orders_uniformly(&self, predicate: &str) -> bool {
        self.classes
            .get(predicate)
            .is_some_and(|classes| classes.uniformly_ordered())
    }

    pub(crate) fn ordered_subjects(
        &self,
        predicate: &str,
        candidates: &RoaringBitmap,
        descending: bool,
        limit: usize,
        text_index: &TextIndex,
    ) -> Vec<String> {
        let Some(values) = self.ordered.get(predicate) else {
            return Vec::new();
        };
        let mut subjects = Vec::new();
        let mut seen = RoaringBitmap::new();
        {
            let mut append = |posting: &RoaringBitmap| {
                let matching = (posting & candidates) - &seen;
                let mut tied = matching
                    .iter()
                    .filter_map(|id| text_index.subject(id).map(|subject| (subject, id)))
                    .collect::<Vec<_>>();
                tied.sort_by(|left, right| left.0.cmp(right.0));
                for (subject, id) in tied {
                    seen.insert(id);
                    subjects.push(subject.to_owned());
                    if subjects.len() == limit {
                        return true;
                    }
                }
                false
            };
            if descending {
                for posting in values.values().rev() {
                    if append(posting) {
                        break;
                    }
                }
            } else {
                for posting in values.values() {
                    if append(posting) {
                        break;
                    }
                }
            }
        }
        if subjects.len() < limit {
            let missing = candidates - &seen;
            let mut missing = missing
                .iter()
                .filter_map(|id| text_index.subject(id))
                .collect::<Vec<_>>();
            missing.sort();
            subjects.extend(
                missing
                    .into_iter()
                    .take(limit - subjects.len())
                    .map(str::to_owned),
            );
        }
        subjects
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Comparison {
    Equal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl Comparison {
    pub(crate) fn reverse(self) -> Self {
        match self {
            Self::Equal => Self::Equal,
            Self::Less => Self::Greater,
            Self::LessOrEqual => Self::GreaterOrEqual,
            Self::Greater => Self::Less,
            Self::GreaterOrEqual => Self::LessOrEqual,
        }
    }
}

pub(crate) fn remove_from_posting<K: Eq + std::hash::Hash + Clone>(
    postings: &mut HashMap<K, RoaringBitmap>,
    key: &K,
    id: u32,
) {
    if let Some(posting) = postings.get_mut(key) {
        posting.remove(id);
        if posting.is_empty() {
            postings.remove(key);
        }
    }
}

pub(crate) fn indexed_predicate(predicate: &str) -> bool {
    predicate != NEO_CONTENT && predicate != NEO_NAME
}

pub(crate) const NUMERIC_DATATYPES: &[NamedNodeRef<'static>] = &[
    xsd::DOUBLE,
    xsd::FLOAT,
    xsd::DECIMAL,
    xsd::INTEGER,
    xsd::LONG,
    xsd::INT,
    xsd::SHORT,
    xsd::BYTE,
    xsd::NON_NEGATIVE_INTEGER,
    xsd::NON_POSITIVE_INTEGER,
    xsd::POSITIVE_INTEGER,
    xsd::NEGATIVE_INTEGER,
    xsd::UNSIGNED_LONG,
    xsd::UNSIGNED_INT,
    xsd::UNSIGNED_SHORT,
    xsd::UNSIGNED_BYTE,
];

pub(crate) fn ordered_value(value: &Term) -> Option<OrderedValue> {
    let Term::Literal(value) = value else {
        return None;
    };
    let datatype = value.datatype();
    if NUMERIC_DATATYPES.contains(&datatype) {
        return value
            .value()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            // SPARQL equality holds between -0 and 0; a total order does not.
            .map(|value| if value == 0.0 { 0.0 } else { value })
            .map(TotalF64)
            .map(OrderedValue::Number);
    }
    if datatype == xsd::DATE {
        return Some(OrderedValue::Date(value.value().to_owned()));
    }
    None
}
