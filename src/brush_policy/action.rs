//! The edits a controller can choose, under the player's claim write rules.

use bevy::prelude::IVec2;

use super::{Board, CELLS};
use crate::{
    claim::{ClaimAction, ClaimGrid},
    nanobot::SwarmId,
    reachability::SwarmReachabilityMap,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimEdit {
    pub cell: IVec2,
    pub action: ClaimAction,
}

/// One board cell. Choosing it flips the acting swarm's own claim there: a
/// claimed cell is released and an unclaimed one is claimed, so every legal
/// action changes the Claim Grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BrushAction(u16);

impl BrushAction {
    pub const COUNT: usize = CELLS;

    pub fn new(index: usize) -> Self {
        debug_assert!(index < CELLS);
        Self(index as u16)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        (index < Self::COUNT).then_some(Self(index as u16))
    }

    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    /// The edit this action makes now, or `None` when the write rules reject it.
    pub fn edit(
        self,
        board: Board,
        owner: SwarmId,
        grid: &ClaimGrid,
        reachability: &SwarmReachabilityMap,
    ) -> Option<ClaimEdit> {
        let cell = board.cell(self.index());
        let action = if grid.cell(cell)?.is_claimed_by(owner) {
            ClaimAction::Release
        } else if reachability.contains(owner, cell, grid) {
            ClaimAction::Claim
        } else {
            return None;
        };
        Some(ClaimEdit { cell, action })
    }
}
