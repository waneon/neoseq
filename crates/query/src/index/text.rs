//! The versioned text analyzer and its trigram postings.

use crate::QueryError;
use roaring::RoaringBitmap;
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
pub(crate) struct TextIndex {
    by_subject: HashMap<String, u32>,
    entries: Vec<Option<TextEntry>>,
    free_ids: Vec<u32>,
    postings: HashMap<[char; 3], RoaringBitmap>,
    value_ref_counts: HashMap<String, usize>,
}

pub(crate) struct TextEntry {
    subject: String,
    value: String,
}

impl TextIndex {
    pub(crate) fn insert(
        &mut self,
        subject: String,
        value: String,
        normalized_text: &mut HashMap<String, String>,
    ) -> Result<(), QueryError> {
        self.remove(&subject, normalized_text);
        let id = if let Some(id) = self.free_ids.pop() {
            id
        } else {
            let id = u32::try_from(self.entries.len())
                .map_err(|_| QueryError::Index("text subject id overflow".into()))?;
            self.entries.push(None);
            id
        };
        let normalized = normalized_text
            .entry(value.clone())
            .or_insert_with(|| normalize_text(&value))
            .clone();
        for trigram in text_trigrams(&normalized) {
            self.postings.entry(trigram).or_default().insert(id);
        }
        *self.value_ref_counts.entry(value.clone()).or_default() += 1;
        self.by_subject.insert(subject.clone(), id);
        self.entries[id as usize] = Some(TextEntry { subject, value });
        Ok(())
    }

    pub(crate) fn remove(&mut self, subject: &str, normalized_text: &mut HashMap<String, String>) {
        let Some(id) = self.by_subject.remove(subject) else {
            return;
        };
        let Some(entry) = self.entries[id as usize].take() else {
            return;
        };
        if let Some(normalized) = normalized_text.get(&entry.value) {
            for trigram in text_trigrams(normalized) {
                if let Some(posting) = self.postings.get_mut(&trigram) {
                    posting.remove(id);
                    if posting.is_empty() {
                        self.postings.remove(&trigram);
                    }
                }
            }
        }
        if let Some(count) = self.value_ref_counts.get_mut(&entry.value) {
            *count -= 1;
            if *count == 0 {
                self.value_ref_counts.remove(&entry.value);
                normalized_text.remove(&entry.value);
            }
        }
        self.free_ids.push(id);
    }

    /// Returns exact matching subjects after using trigram postings as a
    /// candidate filter. Short needles deliberately fall back to Oxigraph.
    pub(crate) fn candidates(
        &self,
        needle: &str,
        normalized_text: &HashMap<String, String>,
    ) -> Option<Vec<String>> {
        self.candidate_ids(needle, normalized_text)
            .map(|candidates| {
                candidates
                    .iter()
                    .filter_map(|id| self.subject(id).map(str::to_owned))
                    .collect()
            })
    }

    pub(crate) fn candidate_ids(
        &self,
        needle: &str,
        normalized_text: &HashMap<String, String>,
    ) -> Option<RoaringBitmap> {
        let normalized_needle = normalize_text(needle);
        let trigrams = text_trigrams(&normalized_needle);
        if trigrams.is_empty() {
            return None;
        }
        let mut postings = Vec::with_capacity(trigrams.len());
        for trigram in &trigrams {
            let Some(posting) = self.postings.get(trigram) else {
                return Some(RoaringBitmap::new());
            };
            postings.push(posting);
        }
        postings.sort_by_key(|posting| posting.len());
        let mut candidates = postings[0].clone();
        for posting in &postings[1..] {
            candidates &= *posting;
            if candidates.is_empty() {
                break;
            }
        }
        Some(
            candidates
                .iter()
                .filter(|id| {
                    self.entries
                        .get(*id as usize)
                        .and_then(Option::as_ref)
                        .is_some_and(|entry| {
                            normalized_text
                                .get(&entry.value)
                                .is_some_and(|value| value.contains(&normalized_needle))
                        })
                })
                .collect(),
        )
    }

    pub(crate) fn len(&self) -> usize {
        self.by_subject.len()
    }

    pub(crate) fn id(&self, subject: &str) -> Option<u32> {
        self.by_subject.get(subject).copied()
    }

    pub(crate) fn subject(&self, id: u32) -> Option<&str> {
        self.entries
            .get(id as usize)?
            .as_ref()
            .map(|entry| entry.subject.as_str())
    }
}

pub(crate) fn text_trigrams(value: &str) -> BTreeSet<[char; 3]> {
    let characters = value.chars().collect::<Vec<_>>();
    characters
        .windows(3)
        .map(|window| [window[0], window[1], window[2]])
        .collect()
}

/// Where a needle must sit in the text it matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextPosition {
    Anywhere,
    Start,
    End,
}

/// Whether `value` matches `needle` at `position` under the analyzer.
///
/// Both sides compare analyzed: case and punctuation between words do not
/// matter. A symbol-only needle has no analyzed words, so it matches its own
/// spelling instead of everything, and a symbol attached to a word (the `++`
/// of `C++`) must also appear as written. `normalized_value` and
/// `normalized_needle` are the analyzed forms, passed in so a caller can cache
/// them.
pub(crate) fn text_matches(
    value: &str,
    normalized_value: &str,
    needle: &str,
    normalized_needle: &str,
    position: TextPosition,
) -> bool {
    if normalized_needle.is_empty() {
        let literal = needle.trim();
        return !literal.is_empty()
            && match position {
                TextPosition::Anywhere => value.contains(literal),
                TextPosition::Start => value.trim_start().starts_with(literal),
                TextPosition::End => value.trim_end().ends_with(literal),
            };
    }
    let analyzed = match position {
        TextPosition::Anywhere => normalized_value.contains(normalized_needle),
        TextPosition::Start => normalized_value.starts_with(normalized_needle),
        TextPosition::End => normalized_value.ends_with(normalized_needle),
    };
    analyzed
        && (!has_attached_symbol(needle)
            || value.to_lowercase().contains(&needle.trim().to_lowercase()))
}

/// Whether a symbol in `needle` belongs to a word rather than joining two:
/// the "++" of "C++" or the "#" of "C#", which analysis would drop and so turn
/// into a wildcard. A joiner such as the "-" of "foo-bar" only separates words.
pub(crate) fn has_attached_symbol(needle: &str) -> bool {
    let characters: Vec<char> = needle.chars().collect();
    characters.iter().enumerate().any(|(index, character)| {
        let word = |offset: Option<usize>| {
            offset
                .and_then(|offset| characters.get(offset))
                .is_some_and(|neighbour| neighbour.is_alphanumeric())
        };
        !character.is_alphanumeric()
            && !character.is_whitespace()
            && !(word(index.checked_sub(1)) && word(Some(index + 1)))
    })
}

pub fn normalize_text(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|character| {
            if character.is_alphanumeric() || character.is_whitespace() {
                character
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
