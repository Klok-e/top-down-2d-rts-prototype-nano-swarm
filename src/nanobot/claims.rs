//! Claims: a swarm's Defend paint asks it to grow into a cell and keep it.
//!
//! A claimed cell is pending until the swarm holds it. The Objective is the
//! one pending cell the swarm is growing into, chosen among its candidates by
//! the Filament planner and published in [`Objectives`].

use std::collections::HashMap;

use bevy::prelude::*;

use super::HeldGround;
use super::components::SwarmId;
use crate::intent::{IntentGrid, IntentKind};

/// The cell a swarm is growing into, and whether it is contested: a living
/// hostile Defender stands in it or another swarm holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Objective {
    pub cell: IVec2,
    pub contested: bool,
}

/// Each swarm's Objective, as of the latest Filament planning review.
#[derive(Resource, Debug, Default)]
pub struct Objectives {
    by_swarm: HashMap<SwarmId, Objective>,
}

impl Objectives {
    pub fn get(&self, swarm: SwarmId) -> Option<Objective> {
        self.by_swarm.get(&swarm).copied()
    }

    pub(crate) fn set(&mut self, swarm: SwarmId, objective: Option<Objective>) {
        if self.get(swarm) == objective {
            return;
        }
        match objective {
            Some(objective) => self.by_swarm.insert(swarm, objective),
            None => self.by_swarm.remove(&swarm),
        };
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
/// candidate stays, unless it is not a lost cell and a lost cell is a
/// candidate. Otherwise lost cells come first, then the cell whose centre is
/// nearest `root`, ties by lower row and then lower column.
pub(crate) fn choose_objective(
    current: Option<IVec2>,
    candidates: &[IVec2],
    lost: impl Fn(IVec2) -> bool,
    root: Vec2,
) -> Option<IVec2> {
    let rank = |cell: IVec2| {
        let distance = crate::ai::get_world_from_zone(cell).distance_squared(root);
        (!lost(cell), distance, cell.y, cell.x)
    };
    let best = candidates.iter().copied().min_by(|&a, &b| {
        let (a, b) = (rank(a), rank(b));
        a.0.cmp(&b.0)
            .then(a.1.total_cmp(&b.1))
            .then((a.2, a.3).cmp(&(b.2, b.3)))
    });
    match current.filter(|cell| candidates.contains(cell)) {
        Some(current) if lost(current) || !best.is_some_and(&lost) => Some(current),
        _ => best,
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
            choose_objective(None, &candidates, |_| false, ROOT),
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
            choose_objective(None, &candidates, was_lost, ROOT),
            Some(lost)
        );
        assert_eq!(
            choose_objective(Some(near), &candidates, was_lost, ROOT),
            Some(lost)
        );
        let other = IVec2::new(0, 3);
        assert_eq!(
            choose_objective(Some(lost), &[near, lost, other], |cell| cell != near, ROOT),
            Some(lost),
            "a lost Objective keeps its place"
        );
    }

    #[test]
    fn a_later_candidate_does_not_replace_the_objective_until_it_ends() {
        let far = IVec2::new(3, 0);
        let near = IVec2::new(1, 0);
        assert_eq!(
            choose_objective(Some(far), &[far, near], |_| false, ROOT),
            Some(far)
        );
        assert_eq!(
            choose_objective(Some(far), &[near], |_| false, ROOT),
            Some(near),
            "an Objective that stops being a candidate ends"
        );
        assert_eq!(choose_objective(Some(far), &[], |_| false, ROOT), None);
    }
}
