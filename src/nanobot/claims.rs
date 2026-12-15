//! Claims: a swarm's Defend paint asks it to grow into a cell and keep it.
//!
//! A claimed cell is pending until the swarm holds it. The swarm grows into
//! every candidate no other swarm holds at once, published in
//! [`GrowingCells`]. The Objective is the one contested candidate the swarm
//! musters for, chosen by the Filament planner and published in
//! [`Objectives`] with its Muster Cell.

use std::collections::HashMap;

use bevy::prelude::*;

use super::HeldGround;
use super::components::SwarmId;
use super::filament::EDGE_NEIGHBOURS;
use crate::intent::{IntentGrid, IntentKind};

/// The cell a swarm is growing into, whether it is contested (a living
/// hostile Defender stands in it or another swarm holds it), the living
/// hostile Defenders its Wave weighs, within [`WEIGHED_REACH`] cells of it,
/// and the Muster Cell in which the swarm's
/// Reserve gathers for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Objective {
    pub cell: IVec2,
    pub contested: bool,
    pub hostile_defenders: u32,
    pub muster: IVec2,
}

/// Living Defenders by the cell they stand in and their swarm.
pub(crate) type DefendersByCell = HashMap<(IVec2, SwarmId), u32>;

/// How many cells around its Objective, diagonals included, a Wave weighs
/// the hostile Defenders of: those within engagement reach of it, and the
/// Garrisons of a home around it, which answer it as a Threat and arrive
/// within seconds.
pub(crate) const WEIGHED_REACH: i32 = 2;

/// The hostile Defenders a Wave of `swarm` for `objective` weighs: those of
/// every other swarm standing within [`WEIGHED_REACH`] cells of it.
pub(crate) fn weighed_defenders(
    standing: &DefendersByCell,
    swarm: SwarmId,
    objective: IVec2,
) -> u32 {
    standing
        .iter()
        .filter(|&(&(cell, other), _)| {
            other != swarm && (cell - objective).abs().max_element() <= WEIGHED_REACH
        })
        .map(|(_, &count)| count)
        .sum()
}

/// Whether `cell` is contested for `swarm`: another swarm holds it or a
/// living hostile Defender stands in it.
pub(crate) fn is_contested(
    standing: &DefendersByCell,
    ground: &HeldGround,
    swarm: SwarmId,
    cell: IVec2,
) -> bool {
    ground.holder(cell).is_some_and(|holder| holder != swarm)
        || standing
            .iter()
            .any(|(&(at, other), &count)| at == cell && other != swarm && count > 0)
}

/// Each swarm's Objective, as of the latest Filament planning review, with
/// whether it is contested and its hostile Defenders weighed every tick.
#[derive(Resource, Debug, Default)]
pub struct Objectives {
    by_swarm: HashMap<SwarmId, Objective>,
}

impl Objectives {
    pub fn get(&self, swarm: SwarmId) -> Option<Objective> {
        self.by_swarm.get(&swarm).copied()
    }

    /// Every swarm's Objective, by swarm.
    pub fn iter(&self) -> impl Iterator<Item = (SwarmId, Objective)> + '_ {
        let mut objectives = self
            .by_swarm
            .iter()
            .map(|(&swarm, &objective)| (swarm, objective))
            .collect::<Vec<_>>();
        objectives.sort_unstable_by_key(|(swarm, _)| *swarm);
        objectives.into_iter()
    }

    /// Weigh every Objective as it stands now: whether it is contested and
    /// its hostile Defenders.
    pub(crate) fn weigh(&mut self, standing: &DefendersByCell, ground: &HeldGround) {
        for (&swarm, objective) in &mut self.by_swarm {
            objective.contested = is_contested(standing, ground, swarm, objective.cell);
            objective.hostile_defenders = weighed_defenders(standing, swarm, objective.cell);
        }
    }

    /// Publish `swarm`'s Objective, or that it has none.
    pub fn set(&mut self, swarm: SwarmId, objective: Option<Objective>) {
        if self.get(swarm) == objective {
            return;
        }
        match objective {
            Some(objective) => self.by_swarm.insert(swarm, objective),
            None => self.by_swarm.remove(&swarm),
        };
    }
}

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
pub fn claimed_cells(grid: &IntentGrid, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = grid
        .iter_active_cells()
        .filter(|(_, paint)| paint.has_owned(IntentKind::Defend, swarm))
        .map(|(cell, _)| cell)
        .collect::<Vec<_>>();
    cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
    cells
}

/// `swarm`'s claimed cells that it does not hold, by row then column.
pub fn pending_cells(grid: &IntentGrid, ground: &HeldGround, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = claimed_cells(grid, swarm);
    cells.retain(|&cell| !ground.is_held_by(cell, swarm));
    cells
}

/// The Objective among `candidates`, ordered by `claim_order` (earliest claim
/// first). A current Objective that is still a candidate stays unless it is
/// not `committed` to a Wave and another candidate was claimed earlier.
pub(crate) fn choose_objective<K: Ord>(
    current: Option<IVec2>,
    candidates: &[IVec2],
    claim_order: impl Fn(IVec2) -> K,
    committed: bool,
) -> Option<IVec2> {
    let best = candidates
        .iter()
        .copied()
        .min_by_key(|&cell| claim_order(cell));
    match current.filter(|cell| candidates.contains(cell)) {
        Some(current)
            if committed || best.is_none_or(|best| claim_order(current) <= claim_order(best)) =>
        {
            Some(current)
        }
        _ => best,
    }
}

/// The Muster Cell for `objective`: the roomiest cell of live ground sharing
/// an edge with it, by the share of its ground `room` reports, ties by lower
/// row and then lower column.
pub(crate) fn muster_cell(
    objective: IVec2,
    live_ground: impl Fn(IVec2) -> bool,
    room: impl Fn(IVec2) -> f32,
) -> Option<IVec2> {
    EDGE_NEIGHBOURS
        .iter()
        .map(|step| objective + *step)
        .filter(|&cell| live_ground(cell))
        .map(|cell| (cell, room(cell)))
        .min_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then((a.0.y, a.0.x).cmp(&(b.0.y, b.0.x)))
        })
        .map(|(cell, _)| cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claim order of the test cells: by column.
    fn by_column(cell: IVec2) -> (i32, i32) {
        (cell.x, cell.y)
    }

    #[test]
    fn the_earliest_claimed_candidate_wins() {
        let candidates = [IVec2::new(3, 0), IVec2::new(1, 5), IVec2::new(2, 2)];
        assert_eq!(
            choose_objective(None, &candidates, by_column, false),
            Some(IVec2::new(1, 5))
        );
        assert_eq!(choose_objective(None, &[], by_column, false), None);
    }

    #[test]
    fn an_earlier_claim_replaces_the_objective_until_a_wave_has_set_out() {
        let early = IVec2::new(1, 0);
        let late = IVec2::new(3, 0);
        assert_eq!(
            choose_objective(Some(late), &[late, early], by_column, false),
            Some(early)
        );
        assert_eq!(
            choose_objective(Some(late), &[late, early], by_column, true),
            Some(late),
            "a Wave has set out"
        );
        assert_eq!(
            choose_objective(Some(early), &[late, early], by_column, false),
            Some(early),
            "a later claim does not replace it"
        );
    }

    #[test]
    fn an_objective_that_stops_being_a_candidate_ends() {
        let far = IVec2::new(3, 0);
        let near = IVec2::new(1, 0);
        assert_eq!(
            choose_objective(Some(far), &[near], by_column, false),
            Some(near)
        );
        assert_eq!(choose_objective(Some(far), &[], by_column, true), None);
        assert_eq!(
            choose_objective(Some(far), &[near], by_column, true),
            Some(near),
            "a committed Objective still ends when it stops being a candidate"
        );
    }

    #[test]
    fn the_muster_cell_is_the_roomiest_live_cell_beside_the_objective() {
        let objective = IVec2::new(2, 2);
        let south = objective - IVec2::Y;
        let north = objective + IVec2::Y;
        let live = |cell| cell == south || cell == north;
        assert_eq!(
            muster_cell(objective, live, |cell| if cell == south {
                0.75
            } else {
                1.0
            }),
            Some(north)
        );
        assert_eq!(
            muster_cell(objective, live, |_| 0.4),
            Some(south),
            "equally roomy cells go to the lower row"
        );
        assert_eq!(
            muster_cell(objective, |cell| cell == IVec2::new(1, 1), |_| 1.0),
            None,
            "a corner is not an edge"
        );
    }
}
