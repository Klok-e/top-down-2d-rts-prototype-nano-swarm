//! Claims: a swarm's claim asks it to grow into a cell and keep it.
//!
//! A claimed cell is pending until the swarm holds it. The swarm grows into
//! every candidate no other swarm holds at once, published in
//! [`GrowingCells`]; the controller's other pending claims are waiting or
//! blocked, published in [`PendingClaims`].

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

    /// Publish `swarm`'s growing cells, sorted by row then column, marking the
    /// resource changed only when they differ.
    pub(crate) fn publish(this: &mut ResMut<Self>, swarm: SwarmId, mut cells: Vec<IVec2>) {
        cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
        if this.get(swarm) != cells.as_slice() {
            this.by_swarm.insert(swarm, cells);
        }
    }
}

/// The pending claims of each swarm's controller that the swarm is not growing
/// into, as of the latest Filament planning review.
#[derive(Resource, Debug, Default)]
pub struct PendingClaims {
    by_swarm: HashMap<SwarmId, UngrownClaims>,
}

/// One swarm's pending claims that are no Growing Cells, each list by row then
/// column.
#[derive(Debug, Default)]
pub(crate) struct UngrownClaims {
    /// Wire can come to them from live ground through cells the swarm holds or
    /// has claimed, once the claims before them are held.
    pub waiting: Vec<IVec2>,
    /// No way for wire leads to them through those cells.
    pub blocked: Vec<BlockedClaim>,
}

/// A pending claim that wire cannot reach from live ground through the cells
/// the swarm holds or has claimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockedClaim {
    pub cell: IVec2,
    pub reason: BlockedReason,
}

/// What is known of a way to a blocked claim, from the swarm's latest search
/// for one: it searches when it has nothing growing and a Worker idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockedReason {
    /// The swarm has not opened a way yet.
    NoWay,
    /// Every way leads through a cell whose claim the controller released.
    WayReleased,
    /// No way leads there: terrain, structures or another swarm's ground
    /// close the claim off.
    WalledIn,
}

impl BlockedReason {
    /// The name agent control reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::NoWay => "no_way",
            Self::WayReleased => "way_released",
            Self::WalledIn => "walled_in",
        }
    }
}

impl PendingClaims {
    /// `swarm`'s waiting claims, by row then column.
    pub fn waiting(&self, swarm: SwarmId) -> &[IVec2] {
        self.by_swarm
            .get(&swarm)
            .map_or(&[], |claims| claims.waiting.as_slice())
    }

    /// `swarm`'s blocked claims, by row then column.
    pub fn blocked(&self, swarm: SwarmId) -> &[BlockedClaim] {
        self.by_swarm
            .get(&swarm)
            .map_or(&[], |claims| claims.blocked.as_slice())
    }

    /// Publish `swarm`'s claims, marking the resource changed only when they
    /// differ.
    pub(crate) fn publish(this: &mut ResMut<Self>, swarm: SwarmId, claims: UngrownClaims) {
        if this.waiting(swarm) != claims.waiting || this.blocked(swarm) != claims.blocked {
            this.by_swarm.insert(swarm, claims);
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
