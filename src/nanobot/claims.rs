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
use super::power::EDGE_NEIGHBOURS;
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

/// The Objective among `candidates`: a current Objective that is still a
/// candidate stays, unless no Wave has set out for it (`committed`), it is
/// not a lost cell and a lost cell is a candidate. Otherwise lost cells come
/// first, then the cell whose centre is nearest `root`, ties by lower row and
/// then lower column.
pub(crate) fn choose_objective(
    current: Option<IVec2>,
    candidates: &[IVec2],
    lost: impl Fn(IVec2) -> bool,
    root: Vec2,
    committed: bool,
) -> Option<IVec2> {
    let nearer = nearest_root(root);
    let best = candidates
        .iter()
        .copied()
        .min_by(|a, b| lost(*b).cmp(&lost(*a)).then(nearer(a, b)));
    match current.filter(|cell| candidates.contains(cell)) {
        Some(current) if committed || lost(current) || !best.is_some_and(&lost) => Some(current),
        _ => best,
    }
}

/// The share of a cell's ground, clear of rock, at which a Reserve has room
/// to gather in it.
pub(crate) const MUSTER_ROOM: f32 = 0.5;

/// The Muster Cell for `objective`: among the cells of live ground sharing an
/// edge with it that have room, the share of their ground `room` reports at
/// least [`MUSTER_ROOM`], the one whose centre is nearest `root`; with none
/// that has room, the roomiest. Ties by lower row and then lower column.
pub(crate) fn muster_cell(
    objective: IVec2,
    live_ground: impl Fn(IVec2) -> bool,
    room: impl Fn(IVec2) -> f32,
    root: Vec2,
) -> Option<IVec2> {
    let nearest = nearest_root(root);
    let candidates = EDGE_NEIGHBOURS
        .iter()
        .map(|step| objective + *step)
        .filter(|&cell| live_ground(cell))
        .map(|cell| (cell, room(cell)))
        .collect::<Vec<_>>();
    candidates
        .iter()
        .filter(|(_, room)| *room >= MUSTER_ROOM)
        .map(|&(cell, _)| cell)
        .min_by(&nearest)
        .or_else(|| {
            candidates
                .iter()
                .min_by(|a, b| b.1.total_cmp(&a.1).then(nearest(&a.0, &b.0)))
                .map(|&(cell, _)| cell)
        })
}

/// Orders cells by the distance of their centres from `root`, ties by lower
/// row and then lower column.
pub(crate) fn nearest_root(root: Vec2) -> impl Fn(&IVec2, &IVec2) -> std::cmp::Ordering {
    move |a, b| {
        let distance = |cell: &IVec2| crate::ai::get_world_from_zone(*cell).distance_squared(root);
        distance(a)
            .total_cmp(&distance(b))
            .then((a.y, a.x).cmp(&(b.y, b.x)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: Vec2 = Vec2::new(256.0, 256.0);

    #[test]
    fn the_candidate_nearest_the_root_wins_with_ties_by_row_then_column() {
        let candidates = [IVec2::new(1, 0), IVec2::new(0, 1), IVec2::new(2, 2)];
        assert_eq!(
            choose_objective(None, &candidates, |_| false, ROOT, false),
            Some(IVec2::new(1, 0))
        );
    }

    #[test]
    fn a_lost_cell_comes_first_and_replaces_an_objective_that_is_not_lost() {
        let near = IVec2::new(1, 0);
        let lost = IVec2::new(3, 0);
        let candidates = [near, lost];
        let was_lost = |cell| cell == lost;
        assert_eq!(
            choose_objective(None, &candidates, was_lost, ROOT, false),
            Some(lost)
        );
        assert_eq!(
            choose_objective(Some(near), &candidates, was_lost, ROOT, false),
            Some(lost)
        );
        let other = IVec2::new(0, 3);
        assert_eq!(
            choose_objective(
                Some(lost),
                &[near, lost, other],
                |cell| cell != near,
                ROOT,
                false
            ),
            Some(lost),
            "a lost Objective keeps its place"
        );
    }

    #[test]
    fn the_muster_cell_is_the_nearest_with_room_or_else_the_roomiest() {
        let objective = IVec2::new(2, 2);
        let live = [IVec2::new(1, 2), IVec2::new(2, 1), IVec2::new(3, 2)];
        let live_ground = |cell| live.contains(&cell);
        let cramped = IVec2::new(2, 1);
        let rocky = |cell: IVec2| if cell == cramped { 0.2 } else { 0.6 };
        assert_eq!(
            muster_cell(objective, live_ground, rocky, ROOT),
            Some(IVec2::new(1, 2)),
            "the nearest with room"
        );
        let shares = |cell: IVec2| match cell.x {
            1 => 0.3,
            2 => 0.1,
            _ => 0.3,
        };
        assert_eq!(
            muster_cell(objective, live_ground, shares, ROOT),
            Some(IVec2::new(1, 2)),
            "with none that has room, the roomiest, ties nearest the Root"
        );
    }

    #[test]
    fn the_muster_cell_is_the_live_ground_beside_the_objective_nearest_the_root() {
        let objective = IVec2::new(2, 2);
        let live = [IVec2::new(1, 2), IVec2::new(2, 1), IVec2::new(3, 2)];
        let live_ground = |cell| live.contains(&cell);
        assert_eq!(
            muster_cell(objective, live_ground, |_| 1.0, ROOT),
            Some(IVec2::new(2, 1)),
            "(1, 2) and (2, 1) are equally near the Root; the lower row wins"
        );
        assert_eq!(
            muster_cell(objective, |cell| cell == IVec2::new(1, 1), |_| 1.0, ROOT),
            None,
            "a corner is not an edge"
        );
    }

    #[test]
    fn a_later_candidate_does_not_replace_the_objective_until_it_ends() {
        let far = IVec2::new(3, 0);
        let near = IVec2::new(1, 0);
        assert_eq!(
            choose_objective(Some(far), &[far, near], |_| false, ROOT, false),
            Some(far)
        );
        assert_eq!(
            choose_objective(Some(far), &[near], |_| false, ROOT, false),
            Some(near),
            "an Objective that stops being a candidate ends"
        );
        assert_eq!(
            choose_objective(Some(far), &[], |_| false, ROOT, false),
            None
        );
    }

    #[test]
    fn a_lost_cell_does_not_replace_an_objective_a_wave_has_set_out_for() {
        let near = IVec2::new(1, 0);
        let lost = IVec2::new(3, 0);
        let was_lost = |cell| cell == lost;
        assert_eq!(
            choose_objective(Some(near), &[near, lost], was_lost, ROOT, true),
            Some(near)
        );
        assert_eq!(
            choose_objective(Some(near), &[lost], was_lost, ROOT, true),
            Some(lost),
            "a committed Objective still ends when it stops being a candidate"
        );
    }
}
