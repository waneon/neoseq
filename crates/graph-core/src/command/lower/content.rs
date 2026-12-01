//! Block text commands.

use super::*;
use crate::{core::CoreError, policy, schema::keys::inline};
use domain::{BlockId, Command, InlineContent, OutlineOwner};
use std::collections::{BTreeMap, BTreeSet};

impl ReadView<'_> {
    pub(crate) fn lower_content(
        &self,
        command: &Command,
    ) -> Result<NormalizedTransition, CoreError> {
        let transition = match command {
            Command::EditMarkdown {
                owner,
                block_id,
                markdown,
            } => NormalizedTransition::content(vec![
                self.lower_text_splice(owner, block_id, None, markdown)?,
            ]),
            Command::SpliceMarkdown {
                owner,
                block_id,
                index,
                delete,
                insert,
            } => NormalizedTransition::content(vec![self.lower_text_splice(
                owner,
                block_id,
                Some((*index, *delete)),
                insert,
            )?]),
            Command::SpliceMarkdowns { owner, splices } => {
                validate_content_batch(splices.len(), "markdown splice")?;
                let mut seen = BTreeSet::new();
                let mut operations = Vec::with_capacity(splices.len());
                for splice in splices {
                    ensure_distinct_block(&mut seen, &splice.block_id, "markdown splice")?;
                    operations.push(self.lower_text_splice(
                        owner,
                        &splice.block_id,
                        Some((splice.index, splice.delete)),
                        &splice.insert,
                    )?);
                }
                NormalizedTransition::content(operations)
            }
            Command::SpliceBlockContent {
                owner,
                block_id,
                index,
                delete,
                insert,
            } => NormalizedTransition::content(vec![
                self.lower_inline_splice(owner, block_id, *index, *delete, insert)?,
            ]),
            Command::SpliceBlockContents { owner, splices } => {
                validate_content_batch(splices.len(), "block content splice")?;
                let mut staged = BTreeMap::new();
                let mut operations = Vec::with_capacity(splices.len());
                for splice in splices {
                    self.require_block(owner, &splice.block_id)?;
                    if !staged.contains_key(&splice.block_id) {
                        staged.insert(
                            splice.block_id.clone(),
                            self.block_text(owner, &splice.block_id)?.to_string(),
                        );
                    }
                    let current = staged
                        .get_mut(&splice.block_id)
                        .expect("staged block exists");
                    let (atoms, bytes) = self.normalize_inline_insert(&splice.insert)?;
                    checked_text_range(
                        current,
                        Some((splice.index, splice.delete)),
                        bytes,
                        "block content splice",
                    )?;
                    let start = current
                        .char_indices()
                        .nth(splice.index)
                        .map_or(current.len(), |(at, _)| at);
                    let end = current
                        .char_indices()
                        .nth(splice.index + splice.delete)
                        .map_or(current.len(), |(at, _)| at);
                    let inserted: String = atoms
                        .iter()
                        .map(|atom| match atom {
                            InlineAtom::Text(value) => value.clone(),
                            InlineAtom::PageReference(_) => inline::PAGE_REFERENCE_ATOM.to_string(),
                        })
                        .collect();
                    current.replace_range(start..end, &inserted);
                    operations.push(inline_operation(
                        TextTarget {
                            owner: owner.clone(),
                            block_id: splice.block_id.clone(),
                            index: splice.index,
                            delete: splice.delete,
                        },
                        atoms,
                    ));
                }
                NormalizedTransition::content(operations)
            }
            _ => unreachable!("not a content command"),
        };
        Ok(transition)
    }

    pub(crate) fn lower_text_splice(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        range: Option<(usize, usize)>,
        insert: &str,
    ) -> Result<PrimitiveOp, CoreError> {
        self.require_block(owner, block_id)?;
        policy::check_text(insert, policy::MAX_BLOCK_TEXT_BYTES)?;
        Ok(PrimitiveOp::SpliceText {
            target: self.checked_text_target(
                owner,
                block_id,
                range,
                insert.len(),
                "markdown splice",
            )?,
            insert: insert.to_owned(),
        })
    }

    pub(crate) fn lower_inline_splice(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        index: usize,
        delete: usize,
        insert: &[InlineContent],
    ) -> Result<PrimitiveOp, CoreError> {
        self.require_block(owner, block_id)?;
        let (atoms, inserted_bytes) = self.normalize_inline_insert(insert)?;
        let target = self.checked_text_target(
            owner,
            block_id,
            Some((index, delete)),
            inserted_bytes,
            "block content splice",
        )?;
        Ok(inline_operation(target, atoms))
    }

    pub(crate) fn normalize_inline_insert(
        &self,
        content: &[InlineContent],
    ) -> Result<(Vec<InlineAtom>, usize), CoreError> {
        let mut atoms = Vec::new();
        let mut bytes = 0usize;
        for item in content {
            match item {
                InlineContent::Markdown { value } => {
                    if value.contains(inline::PAGE_REFERENCE_ATOM) {
                        return Err(CoreError::InvalidHierarchy(
                            "plain block content contains the reserved reference atom".into(),
                        ));
                    }
                    bytes = bytes.saturating_add(value.len());
                    if value.is_empty() {
                        continue;
                    }
                    match atoms.last_mut() {
                        Some(InlineAtom::Text(previous)) => previous.push_str(value),
                        _ => atoms.push(InlineAtom::Text(value.clone())),
                    }
                }
                InlineContent::PageReference { page_id } => {
                    self.require_live_document(page_id)?;
                    bytes = bytes.saturating_add(inline::PAGE_REFERENCE_ATOM.len_utf8());
                    atoms.push(InlineAtom::PageReference(page_id.clone()));
                }
            }
        }
        if bytes > policy::MAX_BLOCK_TEXT_BYTES {
            Err(CoreError::TextTooLong)
        } else {
            Ok((atoms, bytes))
        }
    }

    pub(crate) fn checked_text_target(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        range: Option<(usize, usize)>,
        inserted_bytes: usize,
        operation: &str,
    ) -> Result<TextTarget, CoreError> {
        let current = self.block_text(owner, block_id)?.to_string();
        let (index, delete) = checked_text_range(&current, range, inserted_bytes, operation)?;
        Ok(TextTarget {
            owner: owner.clone(),
            block_id: block_id.clone(),
            index,
            delete,
        })
    }
}

pub(crate) fn inline_operation(target: TextTarget, atoms: Vec<InlineAtom>) -> PrimitiveOp {
    if atoms.iter().all(|atom| matches!(atom, InlineAtom::Text(_))) {
        let insert = atoms
            .into_iter()
            .map(|atom| match atom {
                InlineAtom::Text(value) => value,
                InlineAtom::PageReference(_) => unreachable!("plain content has no reference"),
            })
            .collect();
        PrimitiveOp::SpliceText { target, insert }
    } else {
        PrimitiveOp::SpliceInline {
            target,
            insert: atoms,
        }
    }
}

pub(crate) fn checked_text_range(
    current: &str,
    range: Option<(usize, usize)>,
    inserted_bytes: usize,
    operation: &str,
) -> Result<(usize, usize), CoreError> {
    let unicode_len = current.chars().count();
    let (index, delete) = range.unwrap_or((0, unicode_len));
    if index.saturating_add(delete) > unicode_len {
        return Err(CoreError::InvalidHierarchy(format!(
            "{operation} is out of bounds"
        )));
    }
    let deleted_bytes = current
        .chars()
        .skip(index)
        .take(delete)
        .map(char::len_utf8)
        .sum::<usize>();
    let final_bytes = current
        .len()
        .saturating_sub(deleted_bytes)
        .saturating_add(inserted_bytes);
    if final_bytes > policy::MAX_BLOCK_TEXT_BYTES {
        return Err(CoreError::TextTooLong);
    }
    Ok((index, delete))
}

pub(crate) fn validate_content_batch(count: usize, operation: &str) -> Result<(), CoreError> {
    if count == 0 || count > policy::MAX_STRUCTURAL_TARGETS {
        Err(CoreError::InvalidHierarchy(format!(
            "{operation} batch must contain between 1 and {} blocks",
            policy::MAX_STRUCTURAL_TARGETS
        )))
    } else {
        Ok(())
    }
}

pub(crate) fn ensure_distinct_block(
    seen: &mut BTreeSet<BlockId>,
    block_id: &BlockId,
    operation: &str,
) -> Result<(), CoreError> {
    if seen.insert(block_id.clone()) {
        Ok(())
    } else {
        Err(CoreError::InvalidHierarchy(format!(
            "{operation} batch contains a duplicate block"
        )))
    }
}
