//! Block content: splicing text and inline atoms into a block's text.

use super::*;
use crate::schema::keys::inline;
use loro::LoroText;

impl GraphCore {
    pub(super) fn apply_content(&self, operation: &PrimitiveOp) -> Result<bool, CoreError> {
        match operation {
            PrimitiveOp::SpliceText { target, insert } => {
                let text = self.apply_text_range(target)?;
                if !insert.is_empty() {
                    text.insert(target.index, insert)?;
                }
            }
            PrimitiveOp::SpliceInline { target, insert } => {
                let text = self.apply_text_range(target)?;
                insert_inline_atoms(&text, target.index, insert)?;
            }
            _ => unreachable!("not a content operation"),
        }
        Ok(true)
    }

    /// Deletes the target range and returns the text to insert into.
    fn apply_text_range(&self, target: &TextTarget) -> Result<LoroText, CoreError> {
        let text = self.block_text(&target.owner, &target.block_id)?;
        if target.delete > 0 {
            text.delete(target.index, target.delete)?;
        }
        Ok(text)
    }
}

pub(super) fn insert_inline_atoms(
    text: &LoroText,
    index: usize,
    atoms: &[InlineAtom],
) -> Result<(), CoreError> {
    let mut position = index;
    for atom in atoms {
        match atom {
            InlineAtom::Text(value) => {
                if !value.is_empty() {
                    text.insert(position, value)?;
                    position += value.chars().count();
                }
            }
            InlineAtom::PageReference(page_id) => {
                text.insert(position, &inline::PAGE_REFERENCE_ATOM.to_string())?;
                text.mark(
                    position..position + 1,
                    inline::PAGE_REFERENCE_MARK,
                    page_id.as_str(),
                )?;
                position += 1;
            }
        }
    }
    Ok(())
}
