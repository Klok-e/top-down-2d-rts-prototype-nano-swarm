//! The edits a policy can choose, under the player's intent write rules.

use bevy::prelude::IVec2;

use super::{Board, CELLS};
use crate::{
    intent::{IntentGrid, IntentKind},
    nanobot::SwarmId,
    reachability::SwarmReachabilityMap,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentEditAction {
    Paint,
    Erase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntentEdit {
    pub cell: IVec2,
    pub kind: IntentKind,
    pub action: IntentEditAction,
}

/// One intent kind at one board cell. Choosing it flips the acting swarm's own
/// paint there: a painted layer is erased and an unpainted one is painted, so
/// every legal action changes the Intent Grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BrushAction(u16);

impl BrushAction {
    pub const COUNT: usize = IntentKind::COUNT * CELLS;

    pub fn new(kind: IntentKind, index: usize) -> Self {
        debug_assert!(index < CELLS);
        Self((kind.index() * CELLS + index) as u16)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        (index < Self::COUNT).then_some(Self(index as u16))
    }

    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    fn kind(self) -> IntentKind {
        IntentKind::ALL[self.index() / CELLS]
    }

    /// The edit this action makes now, or `None` when the write rules reject it.
    pub fn edit(
        self,
        board: Board,
        owner: SwarmId,
        grid: &IntentGrid,
        reachability: &SwarmReachabilityMap,
    ) -> Option<IntentEdit> {
        let cell = board.cell(self.index() % CELLS);
        let kind = self.kind();
        let action = if grid.cell(cell)?.has_owned(kind, owner) {
            IntentEditAction::Erase
        } else if reachability.contains(owner, cell, grid) {
            IntentEditAction::Paint
        } else {
            return None;
        };
        Some(IntentEdit { cell, kind, action })
    }
}
