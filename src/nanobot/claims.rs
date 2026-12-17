//! Claims: a swarm's claim asks it to grow into a cell and keep it.
//!
//! A claimed cell is pending until the swarm holds it. The swarm grows into
//! every candidate no other swarm holds at once, published in
//! [`GrowingCells`].

use std::collections::HashMap;

use bevy::prelude::*;

use super::HeldGround;
use super::components::SwarmId;
use crate::claim::ClaimGrid;

/// Each swarm's growing cells, as of the latest Filament planning review:
/// its candidates that no other swarm holds, into which it grows at once.
#[derive(Resource, Debug, Default)]
pub struct GrowingCells {
    by_swarm: HashMap<SwarmId, Vec<IVec2>>,
}

impl GrowingCells {
    /// `swarm`'s growing cells, by row then column.
    pub fn get(&self, swarm: SwarmId) -> &[IVec2] {
        self.by_swarm.get(&swarm).map_or(&[], Vec::as_slice)
    }

    /// Publish `swarm`'s growing cells, sorted by row then column.
    pub(crate) fn set(&mut self, swarm: SwarmId, mut cells: Vec<IVec2>) {
        cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
        if self.get(swarm) == cells.as_slice() {
            return;
        }
        if cells.is_empty() {
            self.by_swarm.remove(&swarm);
        } else {
            self.by_swarm.insert(swarm, cells);
        }
    }
}

/// `swarm`'s claimed cells, by row then column.
pub fn claimed_cells(grid: &ClaimGrid, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = grid
        .iter_active_cells()
        .filter(|(_, paint)| paint.is_claimed_by(swarm))
        .map(|(cell, _)| cell)
        .collect::<Vec<_>>();
    cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
    cells
}

/// `swarm`'s claimed cells that it does not hold, by row then column.
pub fn pending_cells(grid: &ClaimGrid, ground: &HeldGround, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = claimed_cells(grid, swarm);
    cells.retain(|&cell| !ground.is_held_by(cell, swarm));
    cells
}
