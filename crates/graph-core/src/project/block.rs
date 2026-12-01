//! Outline blocks, their inline content and tag references.

use super::*;
use crate::{
    command::{Liveness, ReadView},
    core::{CoreError, GraphCore},
    policy,
    schema::{
        keys::{inline, node},
        raw::child_map,
        walk::block_id,
    },
};
use domain::{
    BlockId, BlockSnapshot, GraphConflict, InlineContent, OutlineOwner, OutlineSnapshot, PageId,
    PageReferenceSpan, PropertyOwner, PropertyTarget, TagId, TextTarget, validate_property_target,
};
use loro::{
    Container, LoroDoc, LoroMap, LoroText, LoroTree, LoroValue, TextDelta, TreeID, ValueOrContainer,
};

impl GraphCore {
    pub fn outline_snapshot(&self, owner: &OutlineOwner) -> Result<OutlineSnapshot, CoreError> {
        outline_snapshot(self.view(), owner)
    }
}

/// The visible blocks of a live outline.
pub(crate) fn outline_snapshot(
    view: ReadView<'_>,
    owner: &OutlineOwner,
) -> Result<OutlineSnapshot, CoreError> {
    let outline = view
        .require_outline_owner(owner, Liveness::Live)?
        .require_outline()?;
    let mut quarantined = Vec::new();
    let mut blocks = Vec::new();
    for root in outline.roots() {
        blocks.push(block_snapshot(
            &outline,
            root,
            owner,
            view.doc,
            &mut quarantined,
        )?);
    }
    Ok(OutlineSnapshot {
        owner: owner.clone(),
        blocks,
    })
}

/// What a whole-graph projection does with each outline. A summary carries no
/// blocks, but must still report every block whose text exceeds its limit.
#[derive(Clone, Copy)]
pub(crate) enum Blocks {
    Project,
    CheckLimits,
}

impl Blocks {
    pub(crate) fn project(
        self,
        doc: &LoroDoc,
        outline: &LoroTree,
        owner: &OutlineOwner,
        diagnostics: &mut ProjectionDiagnostics,
    ) -> Result<Vec<BlockSnapshot>, CoreError> {
        match self {
            Self::Project => outline
                .roots()
                .into_iter()
                .map(|root| project_block_snapshot(outline, root, owner, doc, diagnostics))
                .collect(),
            Self::CheckLimits => {
                let mut pending = outline.roots();
                while let Some(node) = pending.pop() {
                    if let Ok(meta) = outline.get_meta(node)
                        && let Some(ValueOrContainer::Container(Container::Text(text))) =
                            meta.get(node::CONTENT)
                    {
                        diagnostics.text_conflicts.extend(block_text_limit(
                            &text,
                            owner,
                            &block_id(node),
                        ));
                    }
                    pending.extend(outline.children(node).unwrap_or_default());
                }
                Ok(Vec::new())
            }
        }
    }
}

pub(crate) fn block_text_limit(
    text: &LoroText,
    owner: &OutlineOwner,
    id: &BlockId,
) -> Option<GraphConflict> {
    let actual_bytes = text.len_utf8();
    (actual_bytes > policy::MAX_BLOCK_TEXT_BYTES).then(|| GraphConflict::TextLimitExceeded {
        target: TextTarget::BlockContent {
            owner: owner.clone(),
            block_id: id.clone(),
        },
        actual_bytes,
        limit: policy::MAX_BLOCK_TEXT_BYTES,
    })
}

pub(crate) fn block_snapshot(
    outline: &LoroTree,
    node: TreeID,
    owner: &OutlineOwner,
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Result<BlockSnapshot, CoreError> {
    let mut diagnostics = ProjectionDiagnostics::default();
    let snapshot = project_block_snapshot(outline, node, owner, doc, &mut diagnostics)?;
    quarantined.append(&mut diagnostics.quarantined);
    Ok(snapshot)
}

pub(crate) fn project_block_snapshot(
    outline: &LoroTree,
    node: TreeID,
    owner: &OutlineOwner,
    doc: &LoroDoc,
    diagnostics: &mut ProjectionDiagnostics,
) -> Result<BlockSnapshot, CoreError> {
    let meta = outline.get_meta(node)?;
    let id = block_id(node);
    let (markdown, page_references, content) = match meta.get(node::CONTENT) {
        Some(ValueOrContainer::Container(Container::Text(text))) => {
            diagnostics
                .text_conflicts
                .extend(block_text_limit(&text, owner, &id));
            materialize_block_content(
                &text,
                doc,
                &format!("block:{node}"),
                &mut diagnostics.quarantined,
            )
        }
        _ => {
            diagnostics
                .quarantined
                .push(format!("block:{node}:missing-content"));
            (String::new(), Vec::new(), Vec::new())
        }
    };
    let property_owner = PropertyOwner::Block {
        owner: owner.clone(),
        id: id.clone(),
    };
    let (mut properties, mut issues) =
        project_bag_child(&meta, node::PROPERTIES, Some(&property_owner), diagnostics);
    diagnostics.quarantined.append(&mut issues);
    properties.retain(|entry| {
        let valid = validate_property_target(&entry.key, PropertyTarget::Block).is_ok();
        if !valid {
            diagnostics.quarantined.push(format!(
                "block:{node}:property:{}:invalid-target",
                entry.key
            ));
        }
        valid
    });
    let tags = decode_tag_refs(
        &meta,
        &format!("block:{node}"),
        doc,
        &mut diagnostics.quarantined,
    );
    let mut children = Vec::new();
    for child in outline.children(node).unwrap_or_default() {
        children.push(project_block_snapshot(
            outline,
            child,
            owner,
            doc,
            diagnostics,
        )?);
    }
    Ok(BlockSnapshot {
        id,
        content,
        markdown,
        page_references,
        properties,
        tags,
        children,
    })
}

pub(crate) fn materialize_block_content(
    text: &LoroText,
    doc: &LoroDoc,
    owner: &str,
    quarantined: &mut Vec<String>,
) -> (String, Vec<PageReferenceSpan>, Vec<InlineContent>) {
    let mut markdown = String::new();
    let mut references = Vec::new();
    let mut content = Vec::new();
    let mut plain = String::new();
    let mut display_index = 0;
    let mut logical_index = 0;

    for segment in text.to_delta() {
        let TextDelta::Insert { insert, attributes } = segment else {
            quarantined.push(format!("{owner}:page-reference:invalid-delta"));
            continue;
        };
        let marked_page = attributes
            .as_ref()
            .and_then(|attributes| attributes.get(inline::PAGE_REFERENCE_MARK))
            .and_then(|value| match value {
                LoroValue::String(value) => PageId::new(value.as_ref()).ok(),
                _ => None,
            });
        if marked_page.is_some() && !insert.contains(inline::PAGE_REFERENCE_ATOM) {
            quarantined.push(format!("{owner}:page-reference:mark-without-atom"));
        }

        for character in insert.chars() {
            if character == inline::PAGE_REFERENCE_ATOM {
                if let Some(page_id) = &marked_page {
                    if !plain.is_empty() {
                        content.push(InlineContent::Markdown {
                            value: std::mem::take(&mut plain),
                        });
                    }
                    content.push(InlineContent::PageReference {
                        page_id: page_id.clone(),
                    });
                    let title = page_title(doc, page_id);
                    let title = title.as_deref().unwrap_or_else(|| page_id.as_str());
                    let source = format!("[[{title}]]");
                    let length = source.chars().count();
                    markdown.push_str(&source);
                    references.push(PageReferenceSpan {
                        start: display_index,
                        end: display_index + length,
                        index: logical_index,
                        page_id: page_id.clone(),
                    });
                    display_index += length;
                } else {
                    markdown.push('\u{fffd}');
                    plain.push('\u{fffd}');
                    display_index += 1;
                    quarantined.push(format!("{owner}:page-reference:invalid-atom"));
                }
            } else {
                markdown.push(character);
                plain.push(character);
                display_index += 1;
            }
            logical_index += 1;
        }
    }

    if !plain.is_empty() {
        content.push(InlineContent::Markdown { value: plain });
    }
    (markdown, references, content)
}

pub(crate) fn decode_tag_refs(
    node: &LoroMap,
    owner: &str,
    doc: &LoroDoc,
    quarantined: &mut Vec<String>,
) -> Vec<TagId> {
    let Some(refs) = child_map(node, node::TAG_REFS) else {
        quarantined.push(format!("{owner}:tag-refs:missing-or-invalid"));
        return Vec::new();
    };
    let mut tags = Vec::new();
    refs.for_each(|raw_id, value| {
        let valid = matches!(value, ValueOrContainer::Value(LoroValue::Bool(true)));
        match (TagId::new(raw_id), valid) {
            (Ok(tag_id), true) if tag_is_live(doc, &tag_id) => tags.push(tag_id),
            (Ok(_), true) => quarantined.push(format!("{owner}:tag-ref:{raw_id}:dangling")),
            _ => quarantined.push(format!("{owner}:tag-ref:{raw_id}:invalid")),
        }
    });
    tags.sort();
    tags
}
