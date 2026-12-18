//! Automatic Claims: a swarm with no Growing Cell claims clear cells beside
//! its live ground for itself, one for each idle Worker.
//!
//! The claims go first to the cells that open a way for wire to its
//! controller's blocked claims, which Filament planning finds
//! (`filament_planning::ways`). Past those, the cell chosen is the candidate
//! with the most edges touching the swarm's own ground, so a claim fills a
//! notch before it extends a side. Filament planning makes the claims at each
//! review, before the Grow plans.

use std::collections::{BTreeMap, HashSet};

use bevy::prelude::*;

use super::SwarmId;
use super::filament::EDGE_NEIGHBOURS;

/// What each swarm's Filament planning review last made of its Automatic
/// Claims: the claims made since the match began and the Workers that were
/// idle at the latest review of a swarm with no Growing Cell.
#[derive(Resource, Debug, Default)]
pub struct AutomaticClaims {
    made: BTreeMap<SwarmId, u32>,
    idle_workers: BTreeMap<SwarmId, u32>,
}

impl AutomaticClaims {
    /// Automatic Claims `swarm` has made.
    pub fn made(&self, swarm: SwarmId) -> u32 {
        self.made.get(&swarm).copied().unwrap_or_default()
    }

    /// Workers of `swarm` that were idle at its latest review, when it had no
    /// Growing Cell; none while it has one.
    pub fn idle_workers(&self, swarm: SwarmId) -> u32 {
        self.idle_workers.get(&swarm).copied().unwrap_or_default()
    }

    pub(crate) fn record_idle_workers(&mut self, swarm: SwarmId, idle: u32) {
        if idle == 0 {
            self.idle_workers.remove(&swarm);
        } else {
            self.idle_workers.insert(swarm, idle);
        }
    }

    pub(crate) fn record_made(&mut self, swarm: SwarmId, claims: u32) {
        if claims > 0 {
            *self.made.entry(swarm).or_default() += claims;
        }
    }
}

/// The cells `count` Automatic Claims take, in the order they are made.
///
/// `live_ground` is the swarm's live ground. A candidate shares an edge with
/// it and is `eligible`: no swarm holds it, the swarm does not claim it, it
/// is in the swarm's reachable map and is not refused. A candidate's score is
/// the number of its four edges that touch the swarm's own ground: a cell
/// `own` reports, which is a claimed cell, a cell of unreachable rock or the
/// outside of the map, or a cell chosen earlier. Ties go to the lowest row,
/// then the lowest column.
pub fn choose_claims(
    count: u32,
    live_ground: &[IVec2],
    own: impl Fn(IVec2) -> bool,
    eligible: impl Fn(IVec2) -> bool,
) -> Vec<IVec2> {
    let mut candidates = live_ground
        .iter()
        .flat_map(|cell| EDGE_NEIGHBOURS.iter().map(move |step| *cell + *step))
        .filter(|cell| eligible(*cell))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    candidates.sort_unstable_by_key(|cell| (cell.y, cell.x));
    let mut chosen = Vec::new();
    for _ in 0..count {
        let score = |cell: IVec2| {
            EDGE_NEIGHBOURS
                .iter()
                .filter(|step| {
                    let neighbour = cell + **step;
                    own(neighbour) || chosen.contains(&neighbour)
                })
                .count()
        };
        // `max_by_key` keeps the last of equal scores, so the first by row
        // then column wins when the candidates are reversed.
        let Some(best) = candidates
            .iter()
            .copied()
            .rev()
            .max_by_key(|cell| score(*cell))
        else {
            break;
        };
        candidates.retain(|cell| *cell != best);
        chosen.push(best);
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(list: &[(i32, i32)]) -> Vec<IVec2> {
        list.iter().map(|&(x, y)| IVec2::new(x, y)).collect()
    }

    #[test]
    fn a_notch_is_claimed_before_a_cell_touching_one_own_cell() {
        // A U of own ground around (1, 0): the notch touches three of its
        // cells, the cell above (0, 0) one.
        let own = cells(&[(0, 0), (0, 1), (1, 1), (2, 1), (2, 0)]);
        let live = own.clone();
        let chosen = choose_claims(
            1,
            &live,
            |cell| own.contains(&cell),
            |cell| !own.contains(&cell),
        );
        assert_eq!(chosen, cells(&[(1, 0)]));
    }

    #[test]
    fn an_exact_tie_goes_to_the_lowest_row_then_the_lowest_column() {
        let own = cells(&[(0, 0)]);
        let chosen = choose_claims(
            4,
            &own,
            |cell| own.contains(&cell),
            |cell| !own.contains(&cell),
        );
        assert_eq!(chosen, cells(&[(0, -1), (-1, 0), (1, 0), (0, 1)]));
    }

    #[test]
    fn rock_and_the_map_edge_count_as_the_swarms_own_ground() {
        // Every candidate touches the live cell; (1, 0) also has rock on two
        // sides, so it wins over the lower-row (0, -1). The outside of the
        // map counts the same way.
        let live = cells(&[(0, 0)]);
        let rock = cells(&[(2, 0), (1, 1)]);
        let chosen = choose_claims(
            1,
            &live,
            |cell| live.contains(&cell) || rock.contains(&cell),
            |cell| cell != IVec2::ZERO && !rock.contains(&cell),
        );
        assert_eq!(chosen, cells(&[(1, 0)]));
        let edge = choose_claims(
            1,
            &live,
            |cell| live.contains(&cell) || cell.y < 0,
            |cell| cell != IVec2::ZERO && cell.y >= 0,
        );
        assert_eq!(edge, cells(&[(-1, 0)]));
    }

    #[test]
    fn claims_of_one_review_count_for_the_next() {
        // After (0, -1) is chosen, (1, -1) touches it and (1, 0): it beats
        // the cells touching one own cell, though (-1, 0) comes first.
        let live = cells(&[(0, 0), (1, 0)]);
        let chosen = choose_claims(
            2,
            &live,
            |cell| live.contains(&cell),
            |cell| !live.contains(&cell),
        );
        assert_eq!(chosen, cells(&[(0, -1), (1, -1)]));
    }
}
