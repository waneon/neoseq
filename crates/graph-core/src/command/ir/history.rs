//! History shapes: how a lowering names the undo entry it wants, and how that
//! name becomes a concrete plan once the transition's footprint is known.

use super::super::*;
use crate::history::{HistoryEntry, HistoryPlan, HistoryTarget};
use domain::{BlockId, EntityId, HistoryScope, OutlineOwner, PageId};

#[derive(Debug)]
pub(crate) enum HistoryShape {
    PageCreated(PageId),
    PageChanged {
        page_id: PageId,
        reveal_on_undo: bool,
        reveal_on_redo: bool,
    },
    Graph,
    Property,
    Query,
    Entity,
    Content,
    /// An outline structure edit, shaped by its one operation.
    Structural,
}

impl HistoryShape {
    pub(crate) fn materialize(
        self,
        operations: &[PrimitiveOp],
        footprint: &TransitionFootprint,
    ) -> HistoryPlan {
        match self {
            Self::PageCreated(page_id) => HistoryPlan {
                redo_created_page: true,
                ..history_plan(
                    HistoryScope::Outline,
                    vec![OutlineOwner::Page { id: page_id }],
                    Vec::new(),
                    Vec::new(),
                )
            },
            Self::PageChanged {
                page_id,
                reveal_on_undo,
                reveal_on_redo,
            } => {
                let target = page_target(&page_id);
                history_plan(
                    HistoryScope::Outline,
                    vec![OutlineOwner::Page { id: page_id }],
                    reveal_on_undo.then(|| target.clone()).into_iter().collect(),
                    reveal_on_redo.then_some(target).into_iter().collect(),
                )
            }
            Self::Graph => history_plan(
                HistoryScope::Graph,
                footprint.outlines.iter().cloned().collect(),
                Vec::new(),
                Vec::new(),
            ),
            Self::Property => entity_history(&TouchedEntity::from_property_owner(
                footprint.property_owner(),
            )),
            Self::Query => property_owner_from_query_owner(footprint.query_owner()).map_or_else(
                || Self::Graph.materialize(operations, footprint),
                |owner| entity_history(&TouchedEntity::from_property_owner(&owner)),
            ),
            Self::Entity => entity_history(
                footprint
                    .entities
                    .first()
                    .expect("an entity transition has one entity"),
            ),
            Self::Content => {
                let candidates = footprint
                    .blocks
                    .iter()
                    .map(|(owner, block_id)| block_target(owner, block_id))
                    .collect::<Vec<_>>();
                history_plan(
                    HistoryScope::Entity,
                    footprint.outlines.iter().cloned().collect(),
                    candidates.clone(),
                    candidates,
                )
            }
            Self::Structural => {
                let [operation] = operations else {
                    unreachable!("a structural transition has one operation")
                };
                structural_history(operation, footprint)
            }
        }
    }
}

/// An entry with no created entity to reveal on redo.
fn history_plan(
    scope: HistoryScope,
    affected_outlines: Vec<OutlineOwner>,
    undo_candidates: Vec<HistoryTarget>,
    redo_candidates: Vec<HistoryTarget>,
) -> HistoryPlan {
    HistoryPlan {
        entry: HistoryEntry {
            scope,
            affected_outlines,
            undo_candidates,
            redo_candidates,
        },
        redo_created_block: false,
        redo_created_page: false,
    }
}

fn page_target(page_id: &PageId) -> HistoryTarget {
    HistoryTarget::Entity(EntityId::Page {
        id: page_id.clone(),
    })
}

fn block_target(owner: &OutlineOwner, block_id: &BlockId) -> HistoryTarget {
    HistoryTarget::Entity(EntityId::Block {
        owner: owner.clone(),
        id: block_id.clone(),
    })
}

/// The page an outline belongs to; a tag's outline has none to reveal.
fn outline_target(owner: &OutlineOwner) -> Option<HistoryTarget> {
    match owner {
        OutlineOwner::Page { id } => Some(page_target(id)),
        OutlineOwner::Tag { .. } => None,
    }
}

fn entity_history(target: &TouchedEntity) -> HistoryPlan {
    let (scope, affected_outlines, target) = match target {
        TouchedEntity::Page(page_id) => (
            HistoryScope::Outline,
            vec![OutlineOwner::Page {
                id: page_id.clone(),
            }],
            Some(page_target(page_id)),
        ),
        TouchedEntity::Block { owner, block_id } => (
            HistoryScope::Entity,
            vec![owner.clone()],
            Some(block_target(owner, block_id)),
        ),
        TouchedEntity::Tag(_) => (HistoryScope::Graph, Vec::new(), None),
    };
    let candidates: Vec<_> = target.into_iter().collect();
    history_plan(scope, affected_outlines, candidates.clone(), candidates)
}

fn structural_history(operation: &PrimitiveOp, footprint: &TransitionFootprint) -> HistoryPlan {
    let history = |undo_candidates, redo_candidates| {
        history_plan(
            HistoryScope::Entity,
            footprint.outlines.iter().cloned().collect(),
            undo_candidates,
            redo_candidates,
        )
    };
    let moved = |owner: &OutlineOwner, block_ids: Vec<&BlockId>| {
        let candidates = block_ids
            .into_iter()
            .map(|block_id| block_target(owner, block_id))
            .chain(outline_target(owner))
            .collect::<Vec<_>>();
        history(candidates.clone(), candidates)
    };

    match operation {
        PrimitiveOp::InsertOutline { plan } => {
            let undo_candidates = plan
                .parent
                .as_ref()
                .map(|parent| block_target(&plan.owner, parent))
                .into_iter()
                .chain(outline_target(&plan.owner))
                .collect();
            HistoryPlan {
                redo_created_block: true,
                ..history(undo_candidates, Vec::new())
            }
        }
        PrimitiveOp::SplitBlock { plan } => {
            let target = block_target(&plan.owner, &plan.target);
            let undo_candidates = [target.clone()]
                .into_iter()
                .chain(outline_target(&plan.owner))
                .collect();
            HistoryPlan {
                redo_created_block: true,
                ..history(undo_candidates, vec![target])
            }
        }
        PrimitiveOp::MergeBlockBackward { owner, plan } => {
            let parent = plan.before.parents.get(&plan.source).cloned().flatten();
            let index = plan
                .before
                .children
                .get(&parent)
                .and_then(|siblings| siblings.iter().position(|id| id == &plan.source))
                .expect("a prepared merge source has a stable sibling position");
            let target = block_target(owner, &plan.target);
            history(
                vec![
                    HistoryTarget::BlockPosition {
                        owner: owner.clone(),
                        parent,
                        index,
                    },
                    target.clone(),
                ],
                vec![target],
            )
        }
        PrimitiveOp::MoveBlocks { owner, plan, .. } => {
            moved(owner, plan.outline.roots.iter().collect())
        }
        PrimitiveOp::IndentBlocks { owner, plan } | PrimitiveOp::OutdentBlocks { owner, plan } => {
            moved(
                owner,
                plan.roots
                    .iter()
                    .chain(
                        plan.steps
                            .iter()
                            .map(|step| &step.block_id)
                            .filter(|block_id| !plan.roots.contains(block_id)),
                    )
                    .collect(),
            )
        }
        PrimitiveOp::DeleteBlocks { owner, plan } => {
            let state = &plan.before;
            let undo_candidates = plan
                .roots
                .iter()
                .map(|block_id| {
                    let parent = state
                        .parents
                        .get(block_id)
                        .cloned()
                        .expect("a prepared deletion root has a parent entry");
                    let index = state
                        .children
                        .get(&parent)
                        .and_then(|siblings| siblings.iter().position(|id| id == block_id))
                        .expect("a prepared deletion root has a sibling position");
                    HistoryTarget::BlockPosition {
                        owner: owner.clone(),
                        parent,
                        index,
                    }
                })
                .chain(outline_target(owner))
                .collect();
            let mut redo_candidates = Vec::new();
            if let Some(first) = plan.roots.first()
                && let Some(parent) = state.parents.get(first).cloned()
            {
                if let Some(previous) = state.children.get(&parent).and_then(|siblings| {
                    siblings
                        .iter()
                        .position(|id| id == first)
                        .and_then(|position| position.checked_sub(1))
                        .map(|position| siblings[position].clone())
                }) {
                    redo_candidates.push(block_target(owner, &previous));
                }
                if let Some(parent) = parent {
                    redo_candidates.push(block_target(owner, &parent));
                }
            }
            redo_candidates.extend(outline_target(owner));
            history(undo_candidates, redo_candidates)
        }
        _ => unreachable!("only structural operations have structural history"),
    }
}
