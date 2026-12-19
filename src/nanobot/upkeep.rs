//! Defender upkeep: each living Defender costs minerals a minute, paid once a
//! second from the swarm's completed Stockpiles. What cannot be paid piles up
//! as debt, and each time the debt reaches a Defender's Build Cost one
//! Defender is disbanded.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use super::{
    DefenderResponse, Health, LogisticsReservation, Nanobot, NanobotType, OwnerSwarm,
    PlannedStructure, ProductionFacility, SkirmishMember, SupportCondition, Swarm, SwarmId,
    SwarmMember, WaveMember,
    sim_id::{SimId, SimIds, sim_key},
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
    /// Seconds left in which no Defender is built, since one was last
    /// disbanded.
    hold: u32,
}

impl UpkeepAccount {
    /// The part of a second's upkeep carried to the next, for the simulation checksum.
    pub(crate) fn carry(&self) -> f32 {
        self.carry
    }

    /// Seconds the Defender Target stays capped, for the simulation checksum.
    pub(crate) fn hold(&self) -> u32 {
        self.hold
    }

    /// Whether the swarm should build no Defender: one was disbanded within
    /// the last `HOLD_SECONDS`. A debt below a Defender's Build Cost holds
    /// nothing, so a match's first Defenders, owing upkeep before any mineral
    /// is stocked, do not stop the army from growing.
    pub fn holds_the_army(&self) -> bool {
        self.hold > 0
    }
}

/// Seconds after a Defender was last disbanded in which no Defender is built.
const HOLD_SECONDS: u32 = 30;

#[derive(Debug, Default, Resource)]
pub struct DefenderUpkeep {
    tick: u64,
    swarms: BTreeMap<SwarmId, UpkeepAccount>,
    /// The swarms that have had a living Worker: one that never had any, as in
    /// a fixture that starts with Defenders only, has nothing to rebuild.
    had_workers: BTreeSet<SwarmId>,
    /// Minerals in each Stockpile that Haulers and plans may not take: the
    /// upkeep reserve, set at each payment.
    reserved: BTreeMap<Entity, u32>,
}

impl DefenderUpkeep {
    pub fn account(&self, swarm: SwarmId) -> UpkeepAccount {
        self.swarms.get(&swarm).copied().unwrap_or_default()
    }

    /// Minerals of `stockpile` kept for upkeep: not for Haulers to carry to a
    /// facility.
    pub fn reserved_at(&self, stockpile: Entity) -> u32 {
        self.reserved.get(&stockpile).copied().unwrap_or_default()
    }

    /// Iterates the Stockpiles holding an upkeep reserve and its size.
    pub fn reserves(&self) -> impl Iterator<Item = (Entity, u32)> + '_ {
        self.reserved
            .iter()
            .map(|(&stockpile, &held)| (stockpile, held))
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
        // Nothing is owed any more: no debt stands and no building is held.
        // What was paid and disbanded stays counted: it was since the match began.
        for account in upkeep.swarms.values_mut() {
            account.debt = 0;
            account.carry = 0.0;
            account.hold = 0;
        }
        upkeep.reserved.clear();
        return;
    }
    upkeep.reserved.clear();
    let reserve_seconds = world.resource::<Tuning>().production.upkeep_reserve_seconds;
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
        Option<&SimId>,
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
                key: sim_key(entity, identity),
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
        // Hold the next seconds of upkeep where the Haulers cannot take them.
        // A swarm with no Worker holds none: a Worker's cost comes first.
        let mut reserve = if keep > 0 {
            0
        } else {
            (upkeep_per_second(defenders.len() as u32, world.resource::<Tuning>())
                * reserve_seconds.max(0.0))
            .ceil() as u32
        };
        for (stockpile, held) in unreserved_stockpiles(world, swarm) {
            let hold = held.min(reserve);
            if hold > 0 {
                upkeep.reserved.insert(stockpile, hold);
                reserve -= hold;
            }
        }
        account.hold = account.hold.saturating_sub(1);
        let mut defenders = defenders;
        defenders.sort_unstable_by_key(|candidate| (candidate.busy, candidate.key));
        while account.debt >= cost.max(1) {
            let Some(candidate) = defenders.pop_for_disbanding() else {
                break;
            };
            account.debt -= cost.max(1);
            account.disbanded += 1;
            account.hold = HOLD_SECONDS;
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

/// The swarm's operational Stockpiles with the minerals in each that no Hauler
/// has promised, the fullest first and the lowest identity among equals.
fn unreserved_stockpiles(world: &mut World, swarm: SwarmId) -> Vec<(Entity, u32)> {
    let owners = world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .filter(|(_, id)| **id == swarm)
        .map(|(entity, _)| entity)
        .collect::<Vec<_>>();
    let mut promised = BTreeMap::<Entity, u32>::new();
    for reservation in world.query::<&LogisticsReservation>().iter(world) {
        if reservation.kind == ResourceKind::Minerals {
            *promised.entry(reservation.source).or_default() += reservation.source_remaining;
        }
    }
    let mut stockpiles = world
        .query_filtered::<(Entity, &Stockpile, &OwnerSwarm, Option<&SupportCondition>), (
            Without<PlannedStructure>,
            Without<ProductionFacility>,
        )>()
        .iter(world)
        .filter(|(_, stockpile, owner, condition)| {
            stockpile.kind == ResourceKind::Minerals
                && owners.contains(&owner.0)
                && condition.is_none_or(SupportCondition::is_operational)
        })
        .map(|(entity, stockpile, ..)| {
            let promised = promised.get(&entity).copied().unwrap_or_default();
            (entity, stockpile.amount.saturating_sub(promised))
        })
        .filter(|(_, held)| *held > 0)
        .collect::<Vec<_>>();
    let ids = world.resource::<SimIds>();
    stockpiles.sort_unstable_by_key(|&(entity, held)| (std::cmp::Reverse(held), ids.key(entity)));
    stockpiles
}

/// Takes up to `amount` minerals from the swarm's operational Stockpiles, the
/// fullest first and the lowest identity among equals, never what a Hauler has
/// promised, and leaves `keep` minerals in them all; returns what was taken.
fn take_minerals(world: &mut World, swarm: SwarmId, amount: u32, keep: u32) -> u32 {
    if amount == 0 {
        return 0;
    }
    let stockpiles = unreserved_stockpiles(world, swarm);
    let standing = stockpiles
        .iter()
        .fold(0u32, |total, &(_, held)| total.saturating_add(held));
    let amount = amount.min(standing.saturating_sub(keep));
    let mut left = amount;
    for (entity, held) in stockpiles {
        if left == 0 {
            break;
        }
        if let Some(mut stockpile) = world.get_mut::<Stockpile>(entity) {
            let taken = left.min(held).min(stockpile.amount);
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

    #[test]
    fn a_new_session_starts_with_no_debt_hold_count_or_phase() {
        let mut world = World::new();
        let mut upkeep = DefenderUpkeep {
            tick: 125,
            ..default()
        };
        upkeep.swarms.insert(
            SwarmId::PLAYER,
            UpkeepAccount {
                debt: 7,
                paid: 90,
                disbanded: 3,
                carry: 0.5,
                hold: 20,
            },
        );
        upkeep.had_workers.insert(SwarmId::PLAYER);
        upkeep.reserved.insert(Entity::PLACEHOLDER, 5);
        world.insert_resource(upkeep);
        crate::nanobot::reset_session(&mut world);
        let upkeep = world.resource::<DefenderUpkeep>();
        assert_eq!(upkeep.tick, 0);
        assert_eq!(upkeep.account(SwarmId::PLAYER), UpkeepAccount::default());
        assert!(upkeep.had_workers.is_empty() && upkeep.reserved.is_empty());
    }
}
