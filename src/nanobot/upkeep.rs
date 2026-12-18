//! Defender upkeep: each living Defender costs minerals a minute, paid once a
//! second from the swarm's completed Stockpiles. What cannot be paid piles up
//! as debt, and each time the debt reaches a Defender's Build Cost one
//! Defender is disbanded.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use super::{
    DefenderResponse, Health, Nanobot, NanobotType, OwnerSwarm, PlannedStructure,
    ProductionFacility, SkirmishMember, Swarm, SwarmId, SwarmMember, WaveMember,
    combat_identity::{CombatIdentity, combat_key},
};
use crate::resources::{ResourceKind, ResourceLedger, Stockpile};
use crate::tuning::Tuning;

const PAYMENT_PERIOD_TICKS: u64 = crate::SIMULATION_HZ as u64;

/// Marks a Defender whose health the upkeep took to zero: the death path
/// removes it and counts it as disbanded, not as killed.
#[derive(Component, Debug, Clone, Copy)]
pub struct Disbanded;

/// What one swarm has paid and owes for its Defenders.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UpkeepAccount {
    /// Minerals not yet paid, in whole minerals.
    pub debt: u32,
    /// Minerals paid since the match began.
    pub paid: u64,
    /// Defenders disbanded since the match began.
    pub disbanded: u64,
    /// The part of a second's upkeep below one mineral, carried to the next.
    carry: f32,
    /// Seconds left in which no Defender is built, since upkeep last went
    /// unpaid.
    hold: u32,
}

impl UpkeepAccount {
    /// Whether the swarm should build no Defender: upkeep is unpaid, or was a
    /// moment ago. The debt alone clears the second the next delivery lands,
    /// and the facility would start another Defender in the gap.
    pub fn holds_the_army(&self) -> bool {
        self.debt > 0 || self.hold > 0
    }
}

/// Seconds after upkeep was last unpaid in which no Defender is built.
const HOLD_SECONDS: u32 = 30;

#[derive(Debug, Default, Resource)]
pub struct DefenderUpkeep {
    tick: u64,
    swarms: BTreeMap<SwarmId, UpkeepAccount>,
    /// The swarms that have had a living Worker: one that never had any, as in
    /// a fixture that starts with Defenders only, has nothing to rebuild.
    had_workers: BTreeSet<SwarmId>,
}

impl DefenderUpkeep {
    pub fn account(&self, swarm: SwarmId) -> UpkeepAccount {
        self.swarms.get(&swarm).copied().unwrap_or_default()
    }
}

/// Minerals per second `defenders` Defenders cost to keep.
pub fn upkeep_per_second(defenders: u32, tuning: &Tuning) -> f32 {
    defenders as f32 * tuning.production.defender_upkeep_per_minute.max(0.0) / 60.0
}

/// Pays each swarm's upkeep once a second and disbands the Defenders it
/// cannot pay for.
pub fn defender_upkeep_system(world: &mut World) {
    let Some(mut upkeep) = world.remove_resource::<DefenderUpkeep>() else {
        return;
    };
    upkeep.tick += 1;
    if upkeep.tick.is_multiple_of(PAYMENT_PERIOD_TICKS) {
        pay_and_disband(world, &mut upkeep);
    }
    world.insert_resource(upkeep);
}

#[derive(Clone, Copy)]
struct Candidate {
    entity: Entity,
    /// Out in a Wave or a Skirmish Party, or answering a Threat.
    busy: bool,
    key: u64,
}

fn pay_and_disband(world: &mut World, upkeep: &mut DefenderUpkeep) {
    let (per_minute, cost) = {
        let tuning = world.resource::<Tuning>();
        (
            tuning.production.defender_upkeep_per_minute,
            tuning.production.defender_cost,
        )
    };
    if per_minute <= 0.0 {
        return;
    }
    let swarm_ids = world
        .query_filtered::<&SwarmId, With<Swarm>>()
        .iter(world)
        .copied()
        .collect::<Vec<_>>();
    let mut candidates = BTreeMap::<SwarmId, Vec<Candidate>>::new();
    let mut with_workers = BTreeSet::<SwarmId>::new();
    let mut bots = world.query_filtered::<(
        Entity,
        &NanobotType,
        &SwarmMember,
        Option<&Health>,
        Has<WaveMember>,
        Has<DefenderResponse>,
        Has<SkirmishMember>,
        Option<&CombatIdentity>,
        Has<Disbanded>,
    ), With<Nanobot>>();
    for (entity, kind, member, health, in_wave, responding, in_party, identity, disbanded) in
        bots.iter(world)
    {
        if *kind == NanobotType::Worker && health.is_none_or(|health| health.current > 0) {
            with_workers.insert(member.0);
        }
        if *kind == NanobotType::Defender
            && !disbanded
            && health.is_none_or(|health| health.current > 0)
        {
            candidates.entry(member.0).or_default().push(Candidate {
                entity,
                busy: in_wave || in_party || responding,
                key: combat_key(entity, identity),
            });
        }
    }
    for swarm in swarm_ids {
        if with_workers.contains(&swarm) {
            upkeep.had_workers.insert(swarm);
        }
        let defenders = candidates.remove(&swarm).unwrap_or_default();
        let account = upkeep.swarms.entry(swarm).or_default();
        if defenders.is_empty() {
            account.debt = 0;
            account.carry = 0.0;
            account.hold = 0;
            continue;
        }
        account.carry += upkeep_per_second(defenders.len() as u32, world.resource::<Tuning>());
        let due = account.carry.floor();
        account.carry -= due;
        account.debt = account.debt.saturating_add(due as u32);
        // A swarm that has lost every Worker earns nothing: what it holds
        // beyond a Worker's cost is all upkeep may take, so that it can still
        // rebuild one (the rule of `detect_swarm_elimination`).
        let keep = if upkeep.had_workers.contains(&swarm) && !with_workers.contains(&swarm) {
            world
                .resource::<Tuning>()
                .production
                .cycle_cost(NanobotType::Worker)
        } else {
            0
        };
        let paid = take_minerals(world, swarm, account.debt, keep);
        account.debt -= paid;
        account.paid += u64::from(paid);
        account.hold = if account.debt > 0 {
            HOLD_SECONDS
        } else {
            account.hold.saturating_sub(1)
        };
        let mut defenders = defenders;
        defenders.sort_unstable_by_key(|candidate| (candidate.busy, candidate.key));
        while account.debt >= cost.max(1) {
            let Some(candidate) = defenders.pop_for_disbanding() else {
                break;
            };
            account.debt -= cost.max(1);
            account.disbanded += 1;
            let mut entity = world.entity_mut(candidate.entity);
            entity.insert(Disbanded);
            match entity.get_mut::<Health>() {
                Some(mut health) => health.current = 0,
                None => {
                    entity.insert(Health { current: 0, max: 1 });
                }
            }
        }
    }
}

trait PopForDisbanding {
    /// The Defender to disband: the newest that is not busy, else the newest.
    fn pop_for_disbanding(&mut self) -> Option<Candidate>;
}

impl PopForDisbanding for Vec<Candidate> {
    fn pop_for_disbanding(&mut self) -> Option<Candidate> {
        // Sorted by (busy, key): the newest idle Defender is the last one
        // that is not busy, and with none idle the last of all.
        let idle = self.iter().rposition(|candidate| !candidate.busy);
        match idle {
            Some(index) => Some(self.remove(index)),
            None => self.pop(),
        }
    }
}

/// Takes up to `amount` minerals from the swarm's completed Stockpiles, the
/// fullest first and the lowest identity among equals, and leaves `keep`
/// minerals in them all; returns what was taken.
fn take_minerals(world: &mut World, swarm: SwarmId, amount: u32, keep: u32) -> u32 {
    if amount == 0 {
        return 0;
    }
    let owners = world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .filter(|(_, id)| **id == swarm)
        .map(|(entity, _)| entity)
        .collect::<Vec<_>>();
    let mut stockpiles = world
        .query_filtered::<(Entity, &Stockpile, &OwnerSwarm), (
            Without<PlannedStructure>,
            Without<ProductionFacility>,
        )>()
        .iter(world)
        .filter(|(_, stockpile, owner)| {
            stockpile.kind == ResourceKind::Minerals
                && stockpile.amount > 0
                && owners.contains(&owner.0)
        })
        .map(|(entity, stockpile, _)| (entity, stockpile.amount))
        .collect::<Vec<_>>();
    stockpiles.sort_unstable_by_key(|&(entity, held)| (std::cmp::Reverse(held), entity.index()));
    let standing = stockpiles
        .iter()
        .fold(0u32, |total, &(_, held)| total.saturating_add(held));
    let amount = amount.min(standing.saturating_sub(keep));
    let mut left = amount;
    for (entity, _) in stockpiles {
        if left == 0 {
            break;
        }
        if let Some(mut stockpile) = world.get_mut::<Stockpile>(entity) {
            let taken = left.min(stockpile.amount);
            stockpile.amount -= taken;
            left -= taken;
        }
    }
    let taken = amount - left;
    if taken > 0 {
        world
            .resource_mut::<ResourceLedger>()
            .remove_for(swarm, ResourceKind::Minerals, taken);
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(entity: u32, busy: bool, key: u64) -> Candidate {
        Candidate {
            entity: Entity::from_raw_u32(entity).unwrap(),
            busy,
            key,
        }
    }

    #[test]
    fn the_newest_idle_defender_goes_first_then_the_newest_busy_one() {
        let mut candidates = vec![
            candidate(1, false, 1),
            candidate(2, true, 9),
            candidate(3, false, 5),
            candidate(4, true, 2),
        ];
        candidates.sort_unstable_by_key(|candidate| (candidate.busy, candidate.key));
        let order = std::iter::from_fn(|| candidates.pop_for_disbanding())
            .map(|candidate| candidate.key)
            .collect::<Vec<_>>();
        assert_eq!(order, [5, 1, 9, 2]);
    }
}
