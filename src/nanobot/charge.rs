//! Defender Charge and the Chargers that restore it.
//!
//! Charge is a buff: a Defender with any Charge left fights with the charged
//! attack and defense bonuses, and one at zero fights at base strength. Every
//! pulse an operational Charger restores full Charge to each friendly Defender
//! within its charging radius, paying minerals from its hauled buffer in
//! proportion to the Charge restored. Defenders inside that radius also get the
//! Charger defense bonus. Defenders never travel to Chargers; Defend paint and
//! Threats decide where they go.

use bevy::prelude::*;

use crate::battle_statistics::{BattleCounters, BattleEvent};
use crate::nanobot::autonomy::NanobotType;
use crate::nanobot::combat::damage_divisor;
use crate::nanobot::components::{Health, Nanobot, Swarm, SwarmId, SwarmMember};
use crate::nanobot::maintenance::SupportCondition;
use crate::nanobot::production::OwnerSwarm;
use crate::nanobot::{CombatIdentity, charger_auto_creation_system, combat_key};
use crate::resources::{ResourceKind, ResourceLedger};
use crate::tuning::{ChargeTuning, Tuning, rescale_ticks};

/// A support structure that restores Charge to its swarm's Defenders within
/// its charging radius. Haulers stock its mineral buffer; freshly completed
/// Chargers begin empty.
#[derive(Debug, Component, Clone, Copy)]
#[require(ChargerPulseProgress)]
pub struct Charger {
    pub cell: IVec2,
    pub kind: ResourceKind,
    pub amount: u32,
    pub capacity: u32,
    /// Part of a mineral already taken from `amount` and not yet spent on Charge.
    pub mineral_credit: f32,
    /// A living friendly Defender stands within the charging radius.
    pub defender_in_radius: bool,
}

impl Charger {
    /// Build a new empty charger in `cell` with default capacity.
    pub fn new(cell: IVec2) -> Self {
        Self::with_tuning(cell, &Tuning::default())
    }

    pub fn with_tuning(cell: IVec2, tuning: &Tuning) -> Self {
        Self {
            cell,
            kind: AUTO_CHARGER_KIND,
            amount: 0,
            capacity: tuning.charge.charger_capacity,
            mineral_credit: 0.0,
            defender_in_radius: false,
        }
    }

    pub fn has_supply(&self) -> bool {
        self.amount > 0
    }

    /// Free capacity for hauler delivery. Mirrors
    /// [`crate::resources::Stockpile::free_space`] so the same hauler sink
    /// selection can use both kinds interchangeably.
    pub fn free_space(&self) -> u32 {
        self.capacity.saturating_sub(self.amount)
    }

    /// Pay `minerals` of Charge cost from the credit left by earlier payments
    /// and whole minerals from the buffer. Returns the whole minerals taken, or
    /// `None`, leaving the Charger unchanged, when the buffer cannot pay.
    pub fn pay(&mut self, minerals: f32) -> Option<u32> {
        let owed = (minerals - self.mineral_credit).max(0.0);
        let whole = owed.ceil();
        if whole > self.amount as f32 {
            return None;
        }
        let whole = whole as u32;
        self.amount -= whole;
        self.mineral_credit = (self.mineral_credit + whole as f32 - minerals).max(0.0);
        Some(whole)
    }
}

/// Fixed ticks since a Charger's last charging pulse. Kept apart from
/// [`Charger`] so counting does not mark the Charger changed every tick.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct ChargerPulseProgress {
    pub ticks_elapsed: u16,
}

/// Default kind for an auto-created charger.
pub const AUTO_CHARGER_KIND: ResourceKind = ResourceKind::Minerals;

/// Whether a Charger can charge Defenders and lend its defense bonus: it is
/// completed, standing, its Building Footprint is covered by its owner's Build
/// paint, and it holds minerals.
pub fn charger_is_operational(charger: &Charger, condition: Option<&SupportCondition>) -> bool {
    charger.has_supply() && condition.is_some_and(SupportCondition::is_operational)
}

/// Defender Charge. Only Defenders carry it. `current` is in `[0, max]`; live
/// maximum edits preserve its filled fraction.
#[derive(Debug, Component, Clone, Copy)]
pub struct Charge {
    pub current: f32,
    pub max: f32,
}

impl Default for Charge {
    fn default() -> Self {
        Self::with_tuning(&Tuning::default())
    }
}

impl Charge {
    pub fn with_tuning(tuning: &Tuning) -> Self {
        Self {
            current: tuning.charge.max_charge,
            max: tuning.charge.max_charge,
        }
    }

    pub fn is_full(&self) -> bool {
        self.current >= self.max
    }

    /// Whether the Defender has the Charge buff: any Charge left.
    pub fn is_charged(&self) -> bool {
        self.current > 0.0
    }

    /// Share of a full Charge missing, in `[0, 1]`.
    fn missing_share(&self) -> f32 {
        if self.max > 0.0 {
            ((self.max - self.current.max(0.0)) / self.max).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Marks a living Defender within the radius of an operational friendly Charger.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct WithinChargerRadius;

/// Multiplier on base attack for a Defender with or without the Charge buff.
pub fn attack_multiplier(charged: bool, tuning: &ChargeTuning) -> f32 {
    1.0 + if charged {
        tuning.charged_attack_bonus
    } else {
        0.0
    }
}

/// Multiplier on base defense: the Charge buff and the Charger defense bonus add up.
pub fn defense_multiplier(
    charged: bool,
    within_charger_radius: bool,
    tuning: &ChargeTuning,
) -> f32 {
    let mut multiplier = 1.0;
    if charged {
        multiplier += tuning.charged_defense_bonus;
    }
    if within_charger_radius {
        multiplier += tuning.charger_defense_bonus;
    }
    multiplier
}

pub fn effective_attack(charged: bool, tuning: &Tuning) -> f32 {
    tuning.combat.base_attack * attack_multiplier(charged, &tuning.charge)
}

pub fn effective_defense(charged: bool, within_charger_radius: bool, tuning: &Tuning) -> f32 {
    tuning.combat.base_defense * defense_multiplier(charged, within_charger_radius, &tuning.charge)
}

/// Fighting strength relative to a Defender at base strength: the damage it
/// deals times the damage it withstands.
pub fn defender_strength_multiplier(
    charged: bool,
    within_charger_radius: bool,
    tuning: &Tuning,
) -> f32 {
    attack_multiplier(charged, &tuning.charge)
        * damage_divisor(effective_defense(charged, within_charger_radius, tuning))
        / damage_divisor(tuning.combat.base_defense)
}

/// Drain Charge every fixed tick for every Defender.
pub fn defender_charge_drain_system(
    tuning: Res<Tuning>,
    mut defenders: Query<(&mut Charge, &NanobotType), With<Nanobot>>,
) {
    for (mut charge, nanobot_type) in &mut defenders {
        if *nanobot_type != NanobotType::Defender {
            continue;
        }
        charge.current = (charge.current - tuning.charge.drain_per_tick).max(0.0);
    }
}

struct RadiusDefender {
    entity: Entity,
    key: u64,
    swarm: SwarmId,
    position: Vec2,
}

fn living_defenders<'a>(
    defenders: impl Iterator<
        Item = (
            Entity,
            &'a Transform,
            &'a NanobotType,
            &'a SwarmMember,
            Option<&'a Health>,
            Option<&'a CombatIdentity>,
        ),
    >,
) -> Vec<RadiusDefender> {
    let mut living = defenders
        .filter(|(_, _, kind, _, health, _)| {
            **kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0)
        })
        .map(
            |(entity, transform, _, member, _, identity)| RadiusDefender {
                entity,
                key: combat_key(entity, identity),
                swarm: member.0,
                position: transform.translation.truncate(),
            },
        )
        .collect::<Vec<_>>();
    living.sort_unstable_by_key(|defender| defender.key);
    living
}

/// Every `pulse_interval_ticks`, each operational Charger restores full Charge
/// to its swarm's Defenders within `charging_radius` whose Charge is below
/// full, most depleted first, until its minerals cannot pay for the next one.
/// A Defender within several radii is full after the first, so later Chargers
/// skip it.
#[allow(clippy::type_complexity)]
pub fn charger_pulse_system(
    tuning: Res<Tuning>,
    mut chargers: Query<(
        Entity,
        &mut Charger,
        &mut ChargerPulseProgress,
        &Transform,
        &OwnerSwarm,
        Option<&SupportCondition>,
        Option<&CombatIdentity>,
    )>,
    mut defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&CombatIdentity>,
            &mut Charge,
        ),
        With<Nanobot>,
    >,
    swarms: Query<&SwarmId, With<Swarm>>,
    mut ledger: ResMut<ResourceLedger>,
    mut counters: Option<ResMut<BattleCounters>>,
) {
    let interval = tuning.charge.pulse_interval_ticks;
    let mut pulsing = Vec::new();
    for (entity, charger, mut pulse, transform, owner, condition, identity) in &mut chargers {
        pulse.ticks_elapsed = pulse.ticks_elapsed.saturating_add(1);
        if pulse.ticks_elapsed < interval {
            continue;
        }
        pulse.ticks_elapsed = 0;
        if let Ok(&swarm) = swarms.get(owner.0)
            && charger_is_operational(&charger, condition)
        {
            pulsing.push((
                combat_key(entity, identity),
                entity,
                swarm,
                transform.translation.truncate(),
            ));
        }
    }
    if pulsing.is_empty() {
        return;
    }
    pulsing.sort_unstable_by_key(|(key, ..)| *key);
    let radius_squared = tuning.charge.charging_radius.powi(2);
    let living = living_defenders(defenders.iter().map(
        |(entity, transform, kind, member, health, identity, _)| {
            (entity, transform, kind, member, health, identity)
        },
    ));
    for (_, entity, swarm, center) in pulsing {
        let mut in_radius = living
            .iter()
            .filter(|defender| {
                defender.swarm == swarm
                    && defender.position.distance_squared(center) <= radius_squared
            })
            .filter_map(|defender| {
                let charge = *defenders.get(defender.entity).ok()?.6;
                (!charge.is_full()).then_some((charge.current, defender.key, defender.entity))
            })
            .collect::<Vec<_>>();
        in_radius.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let (_, mut charger, ..) = chargers.get_mut(entity).expect("pulsing Charger exists");
        let mut restored = false;
        let mut spent = 0;
        for (_, _, defender) in in_radius {
            let mut charge = defenders.get_mut(defender).expect("living Defender").6;
            let Some(minerals) =
                charger.pay(charge.missing_share() * tuning.charge.minerals_per_full_charge)
            else {
                break;
            };
            spent += minerals;
            charge.current = charge.max;
            restored = true;
        }
        if spent > 0 {
            ledger.consume_for_charge(swarm, charger.kind, spent);
        }
        if let Some(counters) = counters.as_deref_mut() {
            if spent > 0 {
                counters.record(swarm, BattleEvent::Consumed(spent));
            }
            if restored {
                counters.record(swarm, BattleEvent::ChargerPulse);
            }
        }
    }
}

/// Mark Defenders within the radius of an operational friendly Charger, and
/// record on every Charger whether a living friendly Defender stands within
/// its radius.
#[allow(clippy::type_complexity)]
pub fn charger_coverage_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut chargers: Query<(
        &mut Charger,
        &Transform,
        &OwnerSwarm,
        Option<&SupportCondition>,
    )>,
    defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&CombatIdentity>,
        ),
        With<Nanobot>,
    >,
    marked: Query<Entity, With<WithinChargerRadius>>,
    swarms: Query<&SwarmId, With<Swarm>>,
) {
    let radius_squared = tuning.charge.charging_radius.powi(2);
    let living = living_defenders(defenders.iter());
    let mut supported = vec![false; living.len()];
    for (mut charger, transform, owner, condition) in &mut chargers {
        let Ok(&swarm) = swarms.get(owner.0) else {
            continue;
        };
        let center = transform.translation.truncate();
        let operational = charger_is_operational(&charger, condition);
        let mut any = false;
        for (index, defender) in living.iter().enumerate() {
            if defender.swarm == swarm
                && defender.position.distance_squared(center) <= radius_squared
            {
                any = true;
                if !operational {
                    break;
                }
                supported[index] = true;
            }
        }
        if charger.defender_in_radius != any {
            charger.defender_in_radius = any;
        }
    }
    for (defender, supported) in living.iter().zip(supported) {
        let was = marked.contains(defender.entity);
        if supported && !was {
            commands.entity(defender.entity).insert(WithinChargerRadius);
        } else if !supported && was {
            commands
                .entity(defender.entity)
                .remove::<WithinChargerRadius>();
        }
    }
    for entity in &marked {
        if !defenders
            .get(entity)
            .is_ok_and(|(_, _, kind, _, health, _)| {
                *kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0)
            })
        {
            commands.entity(entity).remove::<WithinChargerRadius>();
        }
    }
}

pub fn reconcile_charge_tuning(world: &mut World, old: &Tuning, new: &Tuning) {
    if old.charge.max_charge != new.charge.max_charge {
        for mut charge in world.query::<&mut Charge>().iter_mut(world) {
            let fraction = (charge.current / charge.max).clamp(0.0, 1.0);
            charge.max = new.charge.max_charge;
            charge.current = fraction * charge.max;
        }
    }
    let pulse_changed = old.charge.pulse_interval_ticks != new.charge.pulse_interval_ticks;
    let capacity_changed = old.charge.charger_capacity != new.charge.charger_capacity;
    if pulse_changed {
        for mut pulse in world.query::<&mut ChargerPulseProgress>().iter_mut(world) {
            pulse.ticks_elapsed = rescale_ticks(
                u32::from(pulse.ticks_elapsed),
                u32::from(old.charge.pulse_interval_ticks),
                u32::from(new.charge.pulse_interval_ticks),
            )
            .min(u32::from(new.charge.pulse_interval_ticks.saturating_sub(1)))
                as u16;
        }
    }
    if capacity_changed {
        for mut charger in world.query::<&mut Charger>().iter_mut(world) {
            charger.capacity = new.charge.charger_capacity;
        }
    }
}

pub struct ChargePlugin;

impl Plugin for ChargePlugin {
    fn build(&self, app: &mut App) {
        // Plans exist before planned-structure work reads them; the regional
        // allocator claims them on a later pass.
        app.init_resource::<Tuning>().add_systems(
            FixedUpdate,
            charger_auto_creation_system
                .after(crate::nanobot::planned::sink_stockpile_demand_system)
                .after(crate::nanobot::RegionalAllocationSet::Acquire)
                .before(crate::nanobot::structure_lifecycle::worker_planned_structure_work_system),
        );
        // Coverage settles before regional projection so Charger Maintenance
        // sees the Defenders now within each radius.
        app.add_systems(
            FixedUpdate,
            (
                defender_charge_drain_system,
                charger_pulse_system,
                charger_coverage_system,
            )
                .chain()
                .after(crate::nanobot::NanobotSimulationSet::Movement)
                .before(crate::nanobot::RegionalAllocationSet::Project),
        );
    }
}

#[cfg(test)]
mod tests {
    //! Pure Charge and Charger contracts. Pulses, coverage and planning are
    //! covered in `tests/behavior/charger.rs` and `tests/behavior/charger_planned.rs`.

    use approx::assert_abs_diff_eq;

    use super::*;

    #[test]
    fn charge_default_starts_full_and_charged() {
        let tuning = Tuning::default();
        let charge = Charge::default();
        assert_abs_diff_eq!(charge.current, tuning.charge.max_charge);
        assert!(charge.is_full());
        assert!(charge.is_charged());
    }

    #[test]
    fn any_positive_charge_is_charged_and_zero_is_not() {
        let mut charge = Charge {
            current: f32::EPSILON,
            ..Charge::default()
        };
        assert!(charge.is_charged());
        charge.current = 0.0;
        assert!(!charge.is_charged());
    }

    #[test]
    fn charge_buff_and_charger_bonus_add_up_over_base_strength() {
        let tuning = Tuning::default();
        let base_attack = tuning.combat.base_attack;
        let base_defense = tuning.combat.base_defense;
        assert_abs_diff_eq!(effective_attack(false, &tuning), base_attack);
        assert_abs_diff_eq!(effective_attack(true, &tuning), base_attack * 1.5);
        assert_abs_diff_eq!(effective_defense(false, false, &tuning), base_defense);
        assert_abs_diff_eq!(effective_defense(true, false, &tuning), base_defense * 1.5);
        assert_abs_diff_eq!(effective_defense(false, true, &tuning), base_defense * 1.5);
        assert_abs_diff_eq!(effective_defense(true, true, &tuning), base_defense * 2.0);
    }

    #[test]
    fn strength_grows_with_each_bonus_and_is_one_at_base() {
        let tuning = Tuning::default();
        let base = defender_strength_multiplier(false, false, &tuning);
        let charged = defender_strength_multiplier(true, false, &tuning);
        let supported = defender_strength_multiplier(true, true, &tuning);
        assert_abs_diff_eq!(base, 1.0);
        assert!(base < charged && charged < supported);
    }

    #[test]
    fn pay_takes_whole_minerals_and_carries_the_fraction() {
        let mut charger = Charger::new(IVec2::ZERO);
        charger.amount = 2;
        assert_eq!(charger.pay(0.5), Some(1));
        assert_eq!(charger.amount, 1);
        assert_abs_diff_eq!(charger.mineral_credit, 0.5);
        assert_eq!(charger.pay(0.25), Some(0));
        assert_eq!(charger.amount, 1);
        assert_abs_diff_eq!(charger.mineral_credit, 0.25);
        assert_eq!(charger.pay(1.5), None, "1.25 owed needs two minerals");
        assert_eq!(charger.amount, 1);
        assert_abs_diff_eq!(charger.mineral_credit, 0.25);
        assert_eq!(charger.pay(1.25), Some(1));
        assert_eq!(charger.amount, 0);
        assert_abs_diff_eq!(charger.mineral_credit, 0.0);
    }

    #[test]
    fn charger_starts_empty_with_full_capacity() {
        let tuning = Tuning::default();
        let charger = Charger::new(IVec2::new(1, -1));
        assert_eq!(charger.amount, 0);
        assert_eq!(charger.capacity, tuning.charge.charger_capacity);
        assert!(!charger.has_supply());
        assert_eq!(charger.free_space(), tuning.charge.charger_capacity);
    }
}
