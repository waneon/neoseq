use super::*;
use crate::policy::{MAX_BLOCK_TEXT_BYTES, MAX_STRUCTURAL_TARGETS};
use crate::{core::CoreError, schema::walk::block_id};
use domain::{BlockId, OutlineOwner};
use loro::{LoroTree, TreeID};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutlinePlan {
    pub(crate) before: OutlineState,
    pub(crate) roots: Vec<BlockId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MovePlan {
    pub(crate) outline: OutlinePlan,
    pub(crate) parent: Option<BlockId>,
    pub(crate) after: Option<BlockId>,
}

/// An ordered program of hierarchy-independent tree moves.
///
/// Each destination names only stable block identities, so applying a prepared
/// plan never needs to rediscover siblings or parents from the live tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReparentPlan {
    /// The requested blocks in document order; other steps carry blocks they adopt.
    pub(crate) roots: Vec<BlockId>,
    pub(crate) steps: Vec<ReparentStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReparentStep {
    pub(crate) block_id: BlockId,
    pub(crate) destination: ReparentDestination,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReparentDestination {
    FirstChild { parent: BlockId },
    After { anchor: BlockId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MergePlan {
    pub(crate) before: OutlineState,
    pub(crate) source: BlockId,
    pub(crate) target: BlockId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutlineState {
    pub(crate) parents: BTreeMap<BlockId, Option<BlockId>>,
    pub(crate) children: BTreeMap<Option<BlockId>, Vec<BlockId>>,
    pub(crate) document_order: Vec<BlockId>,
}

impl OutlineState {
    pub(crate) fn from_tree(outline: &LoroTree) -> Result<Self, CoreError> {
        let mut state = Self {
            parents: BTreeMap::new(),
            children: BTreeMap::new(),
            document_order: Vec::new(),
        };
        state.add_nodes(outline, &outline.roots(), None)?;
        Ok(state)
    }

    pub(crate) fn add_nodes(
        &mut self,
        outline: &LoroTree,
        nodes: &[TreeID],
        parent: Option<BlockId>,
    ) -> Result<(), CoreError> {
        let ids = nodes.iter().copied().map(block_id).collect::<Vec<_>>();
        self.children.insert(parent.clone(), ids);
        for node in nodes {
            let id = block_id(*node);
            // `children` returns `None` for leaves as well as unknown nodes, so
            // keep the old fallible node lookup before treating `None` as an
            // empty child list.
            outline.get_meta(*node)?;
            self.parents.insert(id.clone(), parent.clone());
            self.document_order.push(id.clone());
            let children = outline.children(*node).unwrap_or_default();
            self.add_nodes(outline, &children, Some(id))?;
        }
        Ok(())
    }

    pub(crate) fn roots(&self, requested: &[BlockId]) -> Result<Vec<BlockId>, CoreError> {
        if requested.is_empty() {
            return Err(CoreError::InvalidHierarchy(
                "structural command requires at least one block".into(),
            ));
        }
        if requested.len() > MAX_STRUCTURAL_TARGETS {
            return Err(CoreError::InvalidHierarchy(
                "structural command exceeds the block target limit".into(),
            ));
        }
        let requested = requested.iter().cloned().collect::<BTreeSet<_>>();
        for block_id in &requested {
            if !self.parents.contains_key(block_id) {
                return Err(CoreError::BlockNotFound(block_id.clone()));
            }
        }

        Ok(self
            .document_order
            .iter()
            .filter(|block_id| {
                requested.contains(*block_id) && !self.has_requested_ancestor(block_id, &requested)
            })
            .cloned()
            .collect())
    }

    pub(crate) fn has_requested_ancestor(
        &self,
        block_id: &BlockId,
        requested: &BTreeSet<BlockId>,
    ) -> bool {
        let mut parent = self.parents.get(block_id).cloned().flatten();
        while let Some(current) = parent {
            if requested.contains(&current) {
                return true;
            }
            parent = self.parents.get(&current).cloned().flatten();
        }
        false
    }

    pub(crate) fn move_group(
        &mut self,
        roots: &[BlockId],
        parent: Option<BlockId>,
        after: Option<BlockId>,
    ) -> Result<(), CoreError> {
        if let Some(parent_id) = &parent
            && !self.parents.contains_key(parent_id)
        {
            return Err(CoreError::BlockNotFound(parent_id.clone()));
        }
        let root_set = roots.iter().cloned().collect::<BTreeSet<_>>();
        for root in roots {
            if parent.as_ref() == Some(root)
                || parent
                    .as_ref()
                    .is_some_and(|candidate| self.is_descendant(candidate, root))
            {
                return Err(CoreError::InvalidHierarchy(
                    "move would create a cycle".into(),
                ));
            }
        }

        let mut stationary = self
            .children
            .get(&parent)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !root_set.contains(id))
            .collect::<Vec<_>>();
        let destination = match &after {
            Some(anchor) => stationary
                .iter()
                .position(|id| id == anchor)
                .map(|position| position + 1)
                .ok_or_else(|| {
                    CoreError::InvalidHierarchy(
                        "move anchor is not a stationary target sibling".into(),
                    )
                })?,
            None => 0,
        };

        // A group move has one semantic shape: remove every root, then insert
        // their document-ordered run once. Applying N independent moves makes
        // each destination depend on the roots that have not moved yet.
        for root in roots {
            let old_parent = self
                .parents
                .get(root)
                .cloned()
                .ok_or_else(|| CoreError::BlockNotFound(root.clone()))?;
            let old_siblings = self
                .children
                .get_mut(&old_parent)
                .ok_or_else(|| CoreError::BlockNotFound(root.clone()))?;
            let old_position = old_siblings
                .iter()
                .position(|id| id == root)
                .ok_or_else(|| CoreError::BlockNotFound(root.clone()))?;
            old_siblings.remove(old_position);
            self.parents.insert(root.clone(), parent.clone());
        }
        stationary.splice(destination..destination, roots.iter().cloned());
        self.children.insert(parent, stationary);
        Ok(())
    }

    pub(crate) fn indent(&mut self, block_id: &BlockId) -> Result<ReparentStep, CoreError> {
        let parent = self
            .parents
            .get(block_id)
            .cloned()
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        let siblings = self.children.get(&parent).cloned().unwrap_or_default();
        let position = siblings
            .iter()
            .position(|id| id == block_id)
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        if position == 0 {
            return Err(CoreError::FirstSiblingIndent);
        }
        let parent = siblings[position - 1].clone();
        let destination = self
            .children
            .get(&Some(parent.clone()))
            .and_then(|children| children.last())
            .cloned()
            .map_or_else(
                || ReparentDestination::FirstChild {
                    parent: parent.clone(),
                },
                |anchor| ReparentDestination::After { anchor },
            );
        self.move_one(block_id, Some(parent), usize::MAX)?;
        Ok(ReparentStep {
            block_id: block_id.clone(),
            destination,
        })
    }

    /// Moves a block after its parent. The siblings that followed it become its
    /// last children, so the outdented block keeps the run it introduced.
    pub(crate) fn outdent(&mut self, block_id: &BlockId) -> Result<Vec<ReparentStep>, CoreError> {
        let parent = self
            .parents
            .get(block_id)
            .cloned()
            .flatten()
            .ok_or(CoreError::RootBlockOutdent)?;
        let grandparent = self
            .parents
            .get(&parent)
            .cloned()
            .ok_or_else(|| CoreError::InvalidHierarchy("missing grandparent".into()))?;
        let position = self
            .children
            .get(&grandparent)
            .and_then(|siblings| siblings.iter().position(|id| id == &parent))
            .ok_or_else(|| CoreError::InvalidHierarchy("missing parent sibling".into()))?;
        let siblings = self
            .children
            .get(&Some(parent.clone()))
            .cloned()
            .unwrap_or_default();
        let followers = siblings
            .iter()
            .position(|id| id == block_id)
            .map(|index| siblings[index + 1..].to_vec())
            .unwrap_or_default();

        let mut steps = Vec::with_capacity(followers.len() + 1);
        let mut anchor = self
            .children
            .get(&Some(block_id.clone()))
            .and_then(|children| children.last())
            .cloned();
        for follower in followers {
            self.move_one(&follower, Some(block_id.clone()), usize::MAX)?;
            steps.push(ReparentStep {
                block_id: follower.clone(),
                destination: match anchor.replace(follower) {
                    Some(anchor) => ReparentDestination::After { anchor },
                    None => ReparentDestination::FirstChild {
                        parent: block_id.clone(),
                    },
                },
            });
        }
        self.move_one(block_id, grandparent, position + 1)?;
        steps.push(ReparentStep {
            block_id: block_id.clone(),
            destination: ReparentDestination::After { anchor: parent },
        });
        Ok(steps)
    }

    pub(crate) fn move_one(
        &mut self,
        block_id: &BlockId,
        parent: Option<BlockId>,
        index: usize,
    ) -> Result<(), CoreError> {
        if parent.as_ref() == Some(block_id)
            || parent
                .as_ref()
                .is_some_and(|candidate| self.is_descendant(candidate, block_id))
        {
            return Err(CoreError::InvalidHierarchy(
                "move would create a cycle".into(),
            ));
        }
        let old_parent = self
            .parents
            .get(block_id)
            .cloned()
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        let old_siblings = self
            .children
            .get_mut(&old_parent)
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        let old_position = old_siblings
            .iter()
            .position(|id| id == block_id)
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        old_siblings.remove(old_position);

        let destination = self.children.entry(parent.clone()).or_default();
        destination.insert(index.min(destination.len()), block_id.clone());
        self.parents.insert(block_id.clone(), parent);
        Ok(())
    }

    pub(crate) fn is_descendant(&self, candidate: &BlockId, ancestor: &BlockId) -> bool {
        let mut current = Some(candidate.clone());
        while let Some(block_id) = current {
            if &block_id == ancestor {
                return true;
            }
            current = self.parents.get(&block_id).cloned().flatten();
        }
        false
    }
}

impl ReadView<'_> {
    pub(crate) fn outline_state(&self, owner: &OutlineOwner) -> Result<OutlineState, CoreError> {
        self.require_outline_owner(owner, Liveness::Live)?;
        OutlineState::from_tree(&self.outline(owner)?)
    }

    pub(crate) fn plan_move_blocks(
        &self,
        owner: &OutlineOwner,
        block_ids: &[BlockId],
        parent: Option<&BlockId>,
        after: Option<&BlockId>,
    ) -> Result<MovePlan, CoreError> {
        let before = self.outline_state(owner)?;
        let roots = before.roots(block_ids)?;
        let mut projected = before.clone();
        projected.move_group(&roots, parent.cloned(), after.cloned())?;
        Ok(MovePlan {
            outline: OutlinePlan { before, roots },
            parent: parent.cloned(),
            after: after.cloned(),
        })
    }

    pub(crate) fn plan_indent_blocks(
        &self,
        owner: &OutlineOwner,
        block_ids: &[BlockId],
    ) -> Result<ReparentPlan, CoreError> {
        let mut projected = self.outline_state(owner)?;
        let roots = projected.roots(block_ids)?;
        let mut steps = Vec::with_capacity(roots.len());
        for block_id in &roots {
            steps.push(projected.indent(block_id)?);
        }
        Ok(ReparentPlan { roots, steps })
    }

    pub(crate) fn plan_outdent_blocks(
        &self,
        owner: &OutlineOwner,
        block_ids: &[BlockId],
    ) -> Result<ReparentPlan, CoreError> {
        let mut projected = self.outline_state(owner)?;
        let roots = projected.roots(block_ids)?;
        let mut steps = Vec::with_capacity(roots.len());
        for block_id in roots.iter().rev() {
            steps.extend(projected.outdent(block_id)?);
        }
        Ok(ReparentPlan { roots, steps })
    }

    pub(crate) fn plan_delete_blocks(
        &self,
        owner: &OutlineOwner,
        block_ids: &[BlockId],
    ) -> Result<OutlinePlan, CoreError> {
        let before = self.outline_state(owner)?;
        Ok(OutlinePlan {
            roots: before.roots(block_ids)?,
            before,
        })
    }

    /// Merges a block into the line above it: the previous sibling, or a block on
    /// that sibling's last-child chain when its descendants are shown.
    pub(crate) fn plan_merge_block_backward(
        &self,
        owner: &OutlineOwner,
        block_id: &BlockId,
        requested: Option<&BlockId>,
    ) -> Result<MergePlan, CoreError> {
        let before = self.outline_state(owner)?;
        let parent = before
            .parents
            .get(block_id)
            .cloned()
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        let siblings = before
            .children
            .get(&parent)
            .ok_or_else(|| CoreError::InvalidHierarchy("block parent has no child list".into()))?;
        let position = siblings
            .iter()
            .position(|candidate| candidate == block_id)
            .ok_or_else(|| CoreError::BlockNotFound(block_id.clone()))?;
        let mut target = position
            .checked_sub(1)
            .map(|target| siblings[target].clone())
            .ok_or_else(|| {
                CoreError::InvalidHierarchy("first sibling cannot merge backward".into())
            })?;
        if let Some(requested) = requested {
            while &target != requested {
                target = before
                    .children
                    .get(&Some(target))
                    .and_then(|children| children.last())
                    .cloned()
                    .ok_or_else(|| {
                        CoreError::InvalidHierarchy("merge target is not the line above".into())
                    })?;
            }
        }
        let combined_bytes = self
            .block_text(owner, &target)?
            .to_string()
            .len()
            .saturating_add(self.block_text(owner, block_id)?.to_string().len());
        if combined_bytes > MAX_BLOCK_TEXT_BYTES {
            return Err(CoreError::TextTooLong);
        }
        Ok(MergePlan {
            before,
            source: block_id.clone(),
            target,
        })
    }
}
