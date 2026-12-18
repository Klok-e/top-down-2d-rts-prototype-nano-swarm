//! Skirmish Parties: the small party each Front Cell keeps out in the enemy
//! cell beside it.
//!
//! A review (`garrisons.rs`) picks each party's members and its target cell; a
//! party member keeps its post or its Stronghold's call and is also marked
//! out. Every fixed tick [`skirmish_system`] ends a party: when its Front Cell
//! is no longer its swarm's, when the cell it is in has been taken, or when
//! the swarm's claim on the emptied cell has been released. A cell nobody
//! holds any more is claimed for the swarm, an Automatic Claim, and the party
//! stays in it until the swarm holds it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use bevy::{math::FloatOrd, prelude::*};

use super::garrisons::ceil_product;
use crate::{
    ai::get_world_from_zone,
    battle_statistics::{BattleCounters, BattleEvent},
    claim::{ClaimClass, ClaimGrid},
    nanobot::{AutomaticClaims, HeldGround, SwarmId, SwarmMember},
    reachability::{SwarmReachabilityMap, apply_reachable_claim_as},
};

/// A Defender out in its swarm's Skirmish Party at the Front Cell `front`,
/// in or on its way to the enemy cell `target`. It keeps the post or the call
/// it has.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkirmishMember {
    pub front: IVec2,
    pub target: IVec2,
}

type Key = (SwarmId, (i32, i32));

fn key(swarm: SwarmId, front: IVec2) -> Key {
    (swarm, (front.y, front.x))
}

/// Every swarm's Skirmish Parties, by Front Cell.
#[derive(Resource, Debug, Default)]
pub struct SkirmishParties {
    /// The enemy cell each party is in or goes to.
    targets: BTreeMap<Key, IVec2>,
    /// Emptied cells a swarm cannot claim, which no party is sent at while
    /// nobody holds them.
    unreachable: BTreeSet<Key>,
}

impl SkirmishParties {
    /// The cell the party at `front` is in or goes to.
    pub fn target_of(&self, swarm: SwarmId, front: IVec2) -> Option<IVec2> {
        self.targets.get(&key(swarm, front)).copied()
    }

    /// The cells `swarm`'s parties are in or go to.
    pub fn targets(&self, swarm: SwarmId) -> impl Iterator<Item = IVec2> + '_ {
        self.of(swarm).map(|(_, target)| target)
    }

    /// `swarm`'s parties as their Front Cell and target.
    pub fn of(&self, swarm: SwarmId) -> impl Iterator<Item = (IVec2, IVec2)> + '_ {
        self.targets
            .range((swarm, (i32::MIN, i32::MIN))..=(swarm, (i32::MAX, i32::MAX)))
            .map(|(&(_, (y, x)), &target)| (IVec2::new(x, y), target))
    }

    /// Sends the party at `front` to `target`.
    pub fn set(&mut self, swarm: SwarmId, front: IVec2, target: IVec2) {
        self.targets.insert(key(swarm, front), target);
    }

    pub(super) fn remove(&mut self, swarm: SwarmId, front: IVec2) {
        self.targets.remove(&key(swarm, front));
    }

    /// Whether `swarm` has found `cell` unclaimable while nobody holds it.
    pub(super) fn is_unreachable(&self, swarm: SwarmId, cell: IVec2) -> bool {
        self.unreachable.contains(&key(swarm, cell))
    }
}

/// Defenders a Front Cell keeps out: `share` of the `standing` Defenders
/// belonging to it, rounded up, always leaving one in the cell.
pub fn party_size(standing: usize, share: f32) -> usize {
    (ceil_product(standing as u32, share) as usize).min(standing.saturating_sub(1))
}

/// Whether a party of `size` may set out into an enemy cell where `hostile`
/// Defenders stand: not while it is outnumbered there.
pub(super) fn may_set_out(size: usize, hostile: usize) -> bool {
    hostile <= size
}

/// Whether a party of `size` already out in an enemy cell where `hostile`
/// Defenders stand is called home: once they outnumber it by more than a
/// quarter of its size, so a count that wavers about the party's size does
/// not send it out and home at every review.
pub(super) fn must_recall(size: usize, hostile: usize) -> bool {
    hostile > size + size.div_ceil(4)
}

/// A Defender belonging to a Front Cell, as the choice of its party sees it.
#[derive(Debug, Clone, Copy)]
pub(super) struct PartyPick {
    pub combat_key: u64,
    pub position: Vec2,
    /// Already out in the Front Cell's party.
    pub out: bool,
}

/// The `size` Defenders of `picks` the party takes, as their indices: those
/// already out first, then the rest, nearest the target cell first, ties by
/// simulation identity. So a dead member is replaced by the nearest Defender
/// of the cell.
pub(super) fn pick_party(picks: &[PartyPick], size: usize, target: IVec2) -> Vec<usize> {
    if size >= picks.len() {
        return (0..picks.len()).collect();
    }
    if size == 0 {
        return Vec::new();
    }
    let centre = get_world_from_zone(target);
    let mut order = (0..picks.len()).collect::<Vec<_>>();
    order.select_nth_unstable_by_key(size - 1, |&index| {
        let pick = picks[index];
        (
            !pick.out,
            FloatOrd(pick.position.distance_squared(centre)),
            pick.combat_key,
        )
    });
    order.truncate(size);
    order
}

/// The cell a party at `front` goes to: the edge-neighbour another swarm
/// holds that has the fewest hostile Defenders, ties by lowest row and then
/// lowest column.
pub(super) fn choose_target(
    front: IVec2,
    swarm: SwarmId,
    ground: &HeldGround,
    hostile_defenders: impl Fn(IVec2) -> usize,
    skip: impl Fn(IVec2) -> bool,
) -> Option<IVec2> {
    [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y]
        .into_iter()
        .map(|step| front + step)
        .filter(|&cell| ground.holder(cell).is_some_and(|holder| holder != swarm))
        .filter(|&cell| !skip(cell))
        .min_by_key(|&cell| (hostile_defenders(cell), cell.y, cell.x))
}

/// Ends parties and takes the cells they have emptied: a party ends when its
/// Front Cell is no longer live ground of its swarm, when the swarm holds the
/// cell, or when the swarm's claim on it is refused. A cell no swarm holds is
/// claimed for the swarm, an Automatic Claim, and the party stays until the
/// swarm holds it.
#[allow(clippy::type_complexity)]
pub(super) fn skirmish_system(
    mut commands: Commands,
    ground: Option<Res<HeldGround>>,
    mut parties: ResMut<SkirmishParties>,
    mut grid: ResMut<ClaimGrid>,
    reachability: Option<Res<SwarmReachabilityMap>>,
    (mut automatic, mut counters): (
        Option<ResMut<AutomaticClaims>>,
        Option<ResMut<BattleCounters>>,
    ),
    members: Query<(Entity, &SwarmMember, &SkirmishMember)>,
) {
    let Some(ground) = ground else {
        return;
    };
    // A cell held again may be claimable again.
    parties
        .unreachable
        .retain(|&(_, (y, x))| ground.holder(IVec2::new(x, y)).is_none());
    let mut ended = Vec::new();
    let mut claims = Vec::new();
    let mut taken = HashSet::new();
    for (&(swarm, (y, x)), &target) in &parties.targets {
        let front = IVec2::new(x, y);
        if !ground.is_live_ground(front, swarm) {
            ended.push((swarm, front));
            continue;
        }
        match ground.holder(target) {
            Some(holder) if holder != swarm => {}
            Some(_) => {
                // Taken by a party only when the swarm's own claim made it the
                // swarm's, not an Attack's or the controller's.
                if grid.claim_class(swarm, target) == Some(ClaimClass::Automatic)
                    && taken.insert((swarm, target.to_array()))
                    && let Some(counters) = counters.as_deref_mut()
                {
                    counters.record(swarm, BattleEvent::PartyTookCell);
                }
                ended.push((swarm, front));
            }
            None if grid.is_claimed_by(target, swarm) => {}
            None if grid.is_refused(target, swarm) => ended.push((swarm, front)),
            None => {
                if !claims.contains(&(swarm, target.to_array())) {
                    claims.push((swarm, target.to_array()));
                }
            }
        }
    }
    for (swarm, target) in claims {
        let target = IVec2::from_array(target);
        let made = match reachability.as_deref() {
            Some(reachability) => apply_reachable_claim_as(
                &mut grid,
                reachability,
                swarm,
                target,
                ClaimClass::Automatic,
            ),
            None => Ok(grid.claim_as(target, swarm, ClaimClass::Automatic)),
        };
        match made {
            Ok(true) => {
                if let Some(automatic) = automatic.as_deref_mut() {
                    automatic.record_made(swarm, 1);
                }
            }
            Ok(false) => {}
            // A cell the swarm cannot claim ends the parties at it, and none is
            // sent while nobody holds it.
            Err(_) => {
                parties.unreachable.insert(key(swarm, target));
                ended.extend(
                    parties
                        .of(swarm)
                        .filter(|&(_, at)| at == target)
                        .map(|(front, _)| (swarm, front)),
                );
            }
        }
    }
    for (swarm, front) in ended {
        parties.remove(swarm, front);
    }
    for (entity, member, skirmish) in &members {
        if parties.target_of(member.0, skirmish.front) != Some(skirmish.target) {
            commands.entity(entity).remove::<SkirmishMember>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_party_is_a_tenth_rounded_up_and_leaves_one_in_the_cell() {
        assert_eq!(party_size(20, 0.1), 2);
        assert_eq!(party_size(4, 0.1), 1);
        assert_eq!(party_size(1, 0.1), 0);
        assert_eq!(party_size(0, 0.1), 0);
        assert_eq!(party_size(2, 1.0), 1);
        assert_eq!(party_size(21, 0.1), 3);
    }

    #[test]
    fn a_party_sets_out_unless_outnumbered_and_is_recalled_only_past_a_quarter_more() {
        // Set out: at most as many hostile Defenders as the party has.
        assert!(may_set_out(4, 0));
        assert!(may_set_out(4, 4));
        assert!(!may_set_out(4, 5));
        assert!(!may_set_out(0, 1));
        // Recalled: more than the size plus a quarter of it, rounded up.
        assert!(!must_recall(4, 5));
        assert!(must_recall(4, 6));
        assert!(!must_recall(8, 10));
        assert!(must_recall(8, 11));
        assert!(must_recall(1, 3));
        assert!(!must_recall(1, 2));
        // The same inputs give the same answers, and the two do not
        // alternate on a count that stays put: from 5 to 6 against a party
        // of 4, the band between them keeps it where it is.
        for hostile in 0..20 {
            assert_eq!(may_set_out(4, hostile), may_set_out(4, hostile));
            assert!(!(must_recall(4, hostile) && may_set_out(4, hostile)));
        }
    }

    #[test]
    fn the_target_is_the_hostile_neighbour_with_the_fewest_defenders_ties_by_row_then_column() {
        let ground = HeldGround::from_holders([
            (IVec2::new(1, 0), SwarmId(1)),
            (IVec2::new(-1, 0), SwarmId(1)),
            (IVec2::new(0, 1), SwarmId(1)),
            (IVec2::new(0, -1), SwarmId(0)),
        ]);
        let target = |counts: &[((i32, i32), usize)]| {
            choose_target(
                IVec2::ZERO,
                SwarmId(0),
                &ground,
                |cell| {
                    counts
                        .iter()
                        .find(|(at, _)| *at == (cell.x, cell.y))
                        .map_or(0, |(_, count)| *count)
                },
                |_| false,
            )
        };
        // Rows are `y`: (-1, 0) and (1, 0) are in row 0, (0, 1) in row 1.
        assert_eq!(target(&[]), Some(IVec2::new(-1, 0)));
        assert_eq!(
            target(&[((1, 0), 3), ((-1, 0), 4), ((0, 1), 4)]),
            Some(IVec2::new(1, 0))
        );
        assert_eq!(
            target(&[((1, 0), 3), ((-1, 0), 3), ((0, 1), 1)]),
            Some(IVec2::new(0, 1)),
            "the fewest Defenders beat the lowest row"
        );
    }
}
