//! Defender Charge sustain loop and Charger logistics.
//!
//! Issue #14 contract: Chargers are automatic structures that
//! resupply defenders with `Charge`. Defenders use Charge, low
//! Charge weakens their attack and defense, empty/ignored
//! Charge causes defender health loss, and defenders rotate to
//! working chargers automatically. Forecast Charge demand creates
//! owner-scoped Charger plans in eligible Defend paint, and Chargers require
//! logistics support via physical resources so isolated defenses
//! degrade when haulers cannot reach them.
//!
//! Defender state machine carried on the defender by marker
//! components:
//!
//! ```text
//!   Current duty (Charge)
//!     -> (charge low + working charger available)
//!     -> Moving (ChargerAssignment + DMC, prior allocation released)
//!   Moving
//!     -> (arrive at charger)
//!     -> Charging (ChargerAssignment + ChargerProgress)
//!   Charging
//!     -> (charge full OR charger empty)
//!     -> Unengaged (markers cleared; current allocation re-picks)
//! ```
//!
//! A Defender without available service remains in the field, where empty
//! Charge drains health. Charge departure releases current regional ownership;
//! completion or invalidation returns through current allocation without
//! reclaiming prior work.
//!
//! Logistics: a `Charger` carries a `Stockpile`-shaped physical
//! buffer of `ResourceKind::Minerals`. Defenders charging from
//! the buffer consume one mineral per supplied pulse; when the
//! buffer is empty, the charger is not "working" and defenders
//! will not rotate to it. Haulers (issue #8) deliver material
//! to the buffer so a defended cell with active logistics
//! stays charged. A defended cell with no haulers reaching it
//! gradually loses charger material and the defenders degrade.

use crate::tuning::{ChargeTuning, Tuning, rescale_ticks};
use std::collections::HashMap;

use crate::battle_statistics::{BattleCounters, BattleEvent};
use bevy::prelude::*;

use crate::nanobot::InteractionRegion;

use crate::intent::{IntentGrid, IntentKind};
use crate::nanobot::allocation::DefenderResponse;
use crate::nanobot::allocation::RegionalLease;
use crate::nanobot::allocation::runtime::RegionalAllocationWake;
use crate::nanobot::autonomy::NanobotType;
use crate::nanobot::components::{
    DirectMovementComponent, Health, Nanobot, Swarm, SwarmId, SwarmMember,
};
use crate::nanobot::maintenance::SupportCondition;
use crate::nanobot::production::OwnerSwarm;
use crate::nanobot::{
    CombatIdentity, DefenderDisengagement, DefenderRout, charger_auto_creation_system, combat_key,
};
use crate::navigation::{Navigation, Route, RouteGoal, RouteRequestId, RouteStatus};
use crate::resources::{ResourceKind, ResourceLedger};
use crate::session_lifecycle::SessionGeneration;

use super::{
    STOP_THRESHOLD,
    charger_service::{ChargerServiceDefender, charge_window, first_pulse_after_arrival},
};

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

/// A local support structure that refills defender Charge.
/// Planned automatically in owned Defend paint by
/// [`charger_auto_creation_system`] when forecast service need
/// exceeds available capacity, then refilled physically by haulers (the
/// hauler's sink selection includes chargers with free space).
///
/// `amount` is the physical resource buffer; when `amount == 0` the
/// charger is "empty" and is not a valid rotation target. `capacity`
/// caps the buffer; freshly completed chargers begin empty.
#[derive(Debug, Component, Clone, Copy)]
pub struct Charger {
    /// Physical cell used to validate matching owner-scoped Defend paint for
    /// Defender service and Charger-specific Maintenance.
    pub cell: IVec2,
    /// Resource backing the charger. Always
    /// [`ResourceKind::Minerals`] in the first implementation;
    /// follows the project's "shared cost" pattern.
    pub kind: ResourceKind,
    /// Current amount of `kind` in the charger's buffer. A
    /// charger with `amount == 0` cannot refill defenders.
    pub amount: u32,
    /// Maximum amount of `kind` the charger can hold.
    pub capacity: u32,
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
        }
    }

    /// True when the charger still has material to give. A
    /// defender will not rotate to a charger that returns
    /// `false` from this method.
    pub fn has_supply(&self) -> bool {
        self.amount > 0
    }

    /// Free capacity for hauler delivery. Mirrors
    /// [`Stockpile::free_space`] so the same hauler sink
    /// selection can use both kinds interchangeably.
    pub fn free_space(&self) -> u32 {
        self.capacity.saturating_sub(self.amount)
    }
}

/// Default kind for an auto-created charger.
pub const AUTO_CHARGER_KIND: ResourceKind = ResourceKind::Minerals;

/// Defender sustain resource. Inserted on every Defender; the
/// charge systems filter on `With<Charge>` so the rest of the
/// simulation can stay oblivious to it. Only Defenders carry
/// this component -- per the issue's "only Defenders use
/// Charge" acceptance criterion, the assignment and rotation
/// systems both gate on `NanobotType::Defender`.
///
/// `current` is in `[0, max]`. Live maximum edits preserve its filled fraction.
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

    /// True when `current` has reached or exceeded `max`. The
    /// work system uses this to return a Defender through the
    /// current response and staging allocation.
    pub fn is_full(&self) -> bool {
        self.current >= self.max
    }

    /// True when `current <= 0.0`. The health-loss system uses
    /// this to decide which Defenders take empty-Charge damage.
    pub fn is_empty(&self) -> bool {
        self.current <= 0.0
    }

    /// True when the charge is low enough that the rotation
    /// system should route the Defender toward a working Charger.
    pub fn needs_rotation(&self, tuning: &ChargeTuning) -> bool {
        self.current <= tuning.low_threshold
    }
}

/// Marks a Defender as committed to a specific Charger. Set
/// by the rotation system when the defender's charge is low
/// and a working charger is reachable; retained while the
/// defender is in transit or charging, then cleared when
/// the work system finishes the charging cycle.
#[derive(Debug, Component, Clone, Copy)]
pub struct ChargerAssignment {
    pub charger: Entity,
}

/// Marks a Defender that has arrived at its assigned charger
/// and is currently being refilled. The `Without<ChargerProgress>`
/// filter on the rotation system makes the charging phase
/// idempotent: a defender that is already charging is not
/// re-rotated.
#[derive(Debug, Component, Clone, Copy)]
pub struct ChargerProgress {
    pub charger: Entity,
}

/// Fixed-tick progress toward the next supplied recharge pulse.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct ChargerPulseProgress {
    pub ticks_elapsed: u16,
}

/// Fixed-tick progress toward the next empty-charge damage pulse.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct EmptyChargeProgress {
    pub ticks_elapsed: u8,
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Duty priority used when Charge rotation capacity is scarce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DefenderRotationDuty {
    Staged,
    Tactical,
}

/// Observable inputs used to choose which low-Charge Defenders rotate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefenderRotationCandidate {
    pub entity: Entity,
    pub combat_key: u64,
    pub charge: f32,
    pub duty: DefenderRotationDuty,
}

impl DefenderRotationCandidate {
    pub(crate) fn priority(&self, other: &Self) -> std::cmp::Ordering {
        self.charge
            .total_cmp(&other.charge)
            .then_with(|| self.duty.cmp(&other.duty))
            .then_with(|| self.combat_key.cmp(&other.combat_key))
    }
}

/// Active-rotation limit for admitting new Charge rotations in a living population.
pub fn defender_rotation_capacity(living_defenders: u32) -> u32 {
    if living_defenders == 0 {
        0
    } else {
        (living_defenders / 2).max(1)
    }
}

/// Choose low-Charge Defenders for remaining swarm-wide rotation capacity.
pub fn select_defenders_for_rotation(
    candidates: &[DefenderRotationCandidate],
    living_defenders: u32,
    already_rotating: u32,
) -> Vec<Entity> {
    let remaining = defender_rotation_capacity(living_defenders).saturating_sub(already_rotating);
    let mut ordered = candidates.to_vec();
    ordered.sort_by(DefenderRotationCandidate::priority);
    ordered
        .into_iter()
        .take(remaining as usize)
        .map(|candidate| candidate.entity)
        .collect()
}

/// Minerals consumed while refilling one defender from `current` to `max`.
/// Supplied pulses offset drain over their configured interval before adding charge.
pub fn minerals_to_fully_charge(current: f32, max: f32, tuning: &ChargeTuning) -> u32 {
    if current >= max || max <= 0.0 {
        return 0;
    }
    let net_refill =
        tuning.per_pulse - tuning.drain_per_tick * f32::from(tuning.pulse_interval_ticks);
    debug_assert!(net_refill > 0.0);
    let missing_ticks = (max - current.max(0.0)) / net_refill;
    // The pulse and drain values are f32 gameplay values. A value constructed
    // by subtracting one net refill can land just above one because of their
    // representation, so retain a small domain tolerance before rounding.
    let rounding_tolerance = 1e-5 * missing_ticks.abs().max(1.0);
    ((missing_ticks - rounding_tolerance).ceil() as u32).saturating_mul(tuning.material_per_pulse)
}

/// Strength is zero at empty Charge and full at the weakened threshold.
/// Positive Charge below the threshold scales between the configured floor
/// and full strength.
pub fn charge_strength_multiplier(charge: f32, tuning: &ChargeTuning) -> f32 {
    if charge <= 0.0 {
        return 0.0;
    }
    if charge >= tuning.weakened_threshold {
        return 1.0;
    }
    let floor = tuning.weakened_strength_floor;
    floor + (1.0 - floor) * charge / tuning.weakened_threshold
}

/// Effective attack for a defender with `charge` current. The
/// base attack comes from live tuning; the multiplier comes
/// from [`charge_strength_multiplier`]. Combat uses this
/// value for delivered Defender damage.
pub fn effective_attack(charge: f32, tuning: &Tuning) -> f32 {
    tuning.combat.base_attack * charge_strength_multiplier(charge, &tuning.charge)
}

/// Effective defense for a defender with `charge` current.
/// Mirrors [`effective_attack`]: base defense scaled by the
/// charge multiplier. Combat uses this value when resolving
/// incoming Defender attacks.
pub fn effective_defense(charge: f32, tuning: &Tuning) -> f32 {
    tuning.combat.base_defense * charge_strength_multiplier(charge, &tuning.charge)
}

// ---------------------------------------------------------------------------
// Systems
// ---------------------------------------------------------------------------

/// Drain Charge at the shared gameplay pacing rate for every Defender that has
/// a `Charge` component. The system runs
/// every tick so the drain is uniform regardless of the
/// defender's current state (staging, responding, in transit, or charging).
/// A defender that is currently charging from a supplied charger recovers
/// through discrete pulses while the charge trends downward everywhere else.
///
/// The system iterates all defenders with `Charge`; the work
/// is a single `f32` decrement per Defender per fixed tick.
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

/// Earliest lethal tick for an unassigned Defender under empty-Charge damage alone.
pub(crate) fn empty_charge_death_tick(
    charge: f32,
    health: u32,
    empty_ticks: u8,
    tuning: &ChargeTuning,
) -> f32 {
    if tuning.empty_health_damage == 0 || (charge > 0.0 && tuning.drain_per_tick == 0.0) {
        return f32::INFINITY;
    }
    let (first_empty_tick, elapsed) = if charge > 0.0 {
        ((charge / tuning.drain_per_tick).ceil().max(1.0) - 1.0, 0)
    } else {
        (0.0, empty_ticks)
    };
    let pulses_to_death = health.div_ceil(tuning.empty_health_damage);
    let damage_ticks = pulses_to_death as f32 * f32::from(tuning.empty_damage_interval_ticks);
    // Charge drain and health loss both happen before rotation admission at tick zero.
    first_empty_tick + (damage_ticks - f32::from(elapsed) - 1.0).max(0.0)
}

/// Apply configured periodic health damage to an empty Defender
/// that is neither en route to nor charging at a Charger.
#[allow(clippy::type_complexity)]
pub fn defender_health_loss_when_empty_system(
    tuning: Res<Tuning>,
    mut counters: Option<ResMut<BattleCounters>>,
    mut commands: Commands,
    mut defenders: Query<
        (
            Entity,
            &mut Health,
            &Charge,
            Option<&mut EmptyChargeProgress>,
            Option<&SwarmMember>,
        ),
        (
            With<Nanobot>,
            With<NanobotType>,
            With<Charge>,
            Without<ChargerAssignment>,
            Without<ChargerProgress>,
        ),
    >,
) {
    for (entity, mut health, charge, progress, member) in &mut defenders {
        if !charge.is_empty() {
            if progress.is_some() {
                commands.entity(entity).remove::<EmptyChargeProgress>();
            }
            continue;
        }
        let elapsed = progress
            .as_ref()
            .map_or(1, |progress| progress.ticks_elapsed.saturating_add(1));
        let elapsed = if elapsed >= tuning.charge.empty_damage_interval_ticks {
            let was_alive = health.current > 0;
            health.current = health
                .current
                .saturating_sub(tuning.charge.empty_health_damage);
            if was_alive
                && health.current == 0
                && let (Some(member), Some(counters)) = (member, counters.as_deref_mut())
            {
                counters.record(member.0, BattleEvent::ChargeExpiry);
            }
            0
        } else {
            elapsed
        };
        if let Some(mut progress) = progress {
            progress.ticks_elapsed = elapsed;
        } else {
            commands.entity(entity).insert(EmptyChargeProgress {
                ticks_elapsed: elapsed,
            });
        }
    }
}

pub(crate) const CHARGER_DELIVERY_ALLOWANCE_TICKS: u32 = 13 * crate::SIMULATION_HZ as u32;

/// Whether a Charger can serve its owner from its current physical state.
pub(crate) fn charger_can_serve_in_owned_zone(
    charger: &Charger,
    swarm: SwarmId,
    condition: Option<&SupportCondition>,
    grid: &IntentGrid,
) -> bool {
    charger.has_supply() && charger_operates_in_owned_zone(charger, swarm, condition, grid)
}

pub(super) fn charger_operates_in_owned_zone(
    charger: &Charger,
    swarm: SwarmId,
    condition: Option<&SupportCondition>,
    grid: &IntentGrid,
) -> bool {
    grid.cell(charger.cell)
        .is_some_and(|cell| cell.has_owned(IntentKind::Defend, swarm))
        && condition.is_some_and(SupportCondition::is_operational)
}

/// Apply the shared service-validity rule used throughout a Charge trip.
fn charger_is_eligible(
    charger: &Charger,
    owner: Option<&OwnerSwarm>,
    condition: Option<&SupportCondition>,
    swarm: SwarmId,
    grid: &IntentGrid,
    swarms: &Query<&SwarmId, With<Swarm>>,
) -> bool {
    let charger_swarm = owner.and_then(|owner| swarms.get(owner.0).ok()).copied();
    charger_swarm == Some(swarm) && charger_can_serve_in_owned_zone(charger, swarm, condition, grid)
}

const MAX_CHARGER_ROUTE_PROBES: usize = 16;
const CHARGER_ROUTE_WAIT_TICKS: u64 = crate::SIMULATION_HZ as u64 / 5;

#[doc(hidden)]
#[derive(Default)]
pub struct ChargerRotationRoutes {
    session: Option<u64>,
    geometry: Option<u64>,
    tick: u64,
    probes: HashMap<(Entity, Entity), ChargerRouteProbe>,
    wait_deadlines: HashMap<Entity, u64>,
    pending: usize,
}

struct ChargerRouteProbe {
    origin: Vec2,
    region: InteractionRegion,
    route: ChargerRoute,
    visited: bool,
}

enum ChargerRoute {
    Pending(RouteRequestId),
    Found(Route),
    Unreachable,
}

impl ChargerRotationRoutes {
    fn begin(&mut self, navigation: &Navigation, session: Option<u64>) {
        if self.session != session {
            self.probes.clear();
            self.wait_deadlines.clear();
            self.session = session;
        }
        self.tick = navigation.work().tick;
        let geometry = navigation.clearance_identity();
        if self.geometry != Some(geometry) {
            self.probes
                .retain(|_, probe| matches!(probe.route, ChargerRoute::Pending(_)));
            self.geometry = Some(geometry);
        }
        self.pending = 0;
        for probe in self.probes.values_mut() {
            probe.visited = false;
            let ChargerRoute::Pending(request) = probe.route else {
                continue;
            };
            probe.route = match navigation.poll(request) {
                RouteStatus::Pending => {
                    self.pending += 1;
                    continue;
                }
                RouteStatus::Found(route) => ChargerRoute::Found(route),
                RouteStatus::Unreachable => ChargerRoute::Unreachable,
            };
            navigation.cancel(request);
        }
    }

    fn finish(&mut self, navigation: &Navigation, waiting: impl Fn(Entity) -> bool) {
        self.wait_deadlines.retain(|entity, _| waiting(*entity));
        self.probes.retain(|_, probe| {
            if !probe.visited
                && let ChargerRoute::Pending(request) = probe.route
            {
                navigation.cancel(request);
            }
            probe.visited
        });
    }

    fn probe(
        &mut self,
        navigation: &Navigation,
        defender: ChargerServiceDefender,
        charger: Entity,
        region: InteractionRegion,
    ) -> Option<&ChargerRouteProbe> {
        let key = (defender.entity, charger);
        let stale = self.probes.get(&key).is_some_and(|probe| {
            probe.region != region
                || (!matches!(probe.route, ChargerRoute::Pending(_))
                    && !navigation.movement_clear(defender.position, probe.origin))
        });
        if stale
            && let Some(probe) = self.probes.remove(&key)
            && let ChargerRoute::Pending(request) = probe.route
        {
            navigation.cancel(request);
            self.pending -= 1;
        }
        if self.pending < MAX_CHARGER_ROUTE_PROBES {
            self.probes.entry(key).or_insert_with(|| {
                self.pending += 1;
                ChargerRouteProbe {
                    origin: defender.position,
                    region,
                    route: ChargerRoute::Pending(
                        navigation.request_physical_route(
                            defender.position,
                            RouteGoal::Interaction(region),
                        ),
                    ),
                    visited: true,
                }
            });
        }
        let probe = self.probes.get_mut(&key)?;
        probe.visited = true;
        Some(probe)
    }

    fn may_wait(&mut self, defender: Entity) -> bool {
        let deadline = self
            .wait_deadlines
            .entry(defender)
            .or_insert(self.tick + CHARGER_ROUTE_WAIT_TICKS);
        self.tick < *deadline
    }
}

/// An admitted Defender takes the fastest eligible trip to its first pulse.
/// If no route can arrive before depletion, reachable Chargers still offer rescue.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn find_swarm_capacity_aware_charger(
    defender: ChargerServiceDefender,
    swarm: SwarmId,
    grid: &IntentGrid,
    chargers: &Query<(
        Entity,
        &Charger,
        &Transform,
        Option<&OwnerSwarm>,
        Option<&SupportCondition>,
        Option<&CombatIdentity>,
    )>,
    swarms: &Query<&SwarmId, With<Swarm>>,
    charger_loads: &HashMap<Entity, u32>,
    navigation: &Navigation,
    tuning: &Tuning,
    routes: &mut ChargerRotationRoutes,
) -> Option<(Entity, InteractionRegion)> {
    let position = defender.position;
    let speed = tuning.logistics.bot_speed;
    let travel_ticks = |distance: f32| {
        if distance > 0.0 {
            distance / speed
        } else {
            0.0
        }
    };
    let mut candidates = chargers
        .iter()
        .filter(|(entity, charger, _, owner, condition, _)| {
            charger_is_eligible(charger, *owner, *condition, swarm, grid, swarms)
                && charger_loads.get(entity).copied().unwrap_or_default()
                    < tuning.charge.max_defenders_per_charger
        })
        .map(|(entity, _, transform, _, _, identity)| {
            let region = InteractionRegion::structure(transform);
            let approach = if region.contains(position) {
                position
            } else {
                region.approach(position)
            };
            let direct = position.distance(approach);
            let lower_bound = travel_ticks((direct - STOP_THRESHOLD).max(0.0));
            (
                lower_bound,
                combat_key(entity, identity),
                entity,
                region,
                approach,
                direct,
            )
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut best = None::<((f32, u64), Entity, InteractionRegion)>;
    let mut pending_bound = (f32::INFINITY, u64::MAX);
    for (lower_bound, key, entity, region, approach, direct) in candidates {
        if best.is_some_and(|(rank, ..)| (lower_bound, key) >= rank) {
            break;
        }
        let distance = if navigation.movement_clear(position, approach) {
            direct
        } else {
            match routes.probe(navigation, defender, entity, region) {
                Some(ChargerRouteProbe {
                    origin,
                    route: ChargerRoute::Found(route),
                    ..
                }) => {
                    let first = route.waypoints[0];
                    if navigation.movement_clear(position, first) {
                        route.cost + position.distance(first) - origin.distance(first)
                    } else {
                        route.cost + position.distance(*origin)
                    }
                }
                Some(ChargerRouteProbe {
                    route: ChargerRoute::Unreachable,
                    ..
                }) => continue,
                Some(_) => {
                    if (lower_bound, key) < pending_bound {
                        pending_bound = (lower_bound, key);
                    }
                    continue;
                }
                _ => continue,
            }
        };
        let rank = (travel_ticks(distance), key);
        if best.is_none_or(|(previous, ..)| rank < previous) {
            best = Some((rank, entity, region));
        }
    }

    let (rank, entity, region) = best?;
    let (depletion, _) = charge_window(defender, tuning);
    let first_pulse_tick = first_pulse_after_arrival(rank.0.ceil(), &tuning.charge);
    let earliest_pending_pulse = first_pulse_after_arrival(pending_bound.0.ceil(), &tuning.charge);
    // Wait briefly for a contender that might deliver a sooner pulse. Depart
    // now if another tick of waiting could make the best known trip too late.
    if pending_bound < rank
        && earliest_pending_pulse <= depletion
        && (first_pulse_tick + 1.0 <= depletion || first_pulse_tick > depletion)
        && routes.may_wait(defender.entity)
    {
        return None;
    }
    Some((entity, region))
}

/// Rotate low-Charge Defenders to eligible Chargers across their swarm.
///
/// The system filters on `Without<ChargerAssignment>` and
/// `Without<ChargerProgress>` so a defender who is already
/// en route to a charger or already at one is not re-rotated.
/// Disengaged Defenders can rotate as soon as service becomes available.
#[allow(clippy::type_complexity)]
#[allow(clippy::too_many_arguments)]
pub fn defender_rotation_to_charger_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut allocation_wake: Option<ResMut<RegionalAllocationWake>>,
    grid: Res<IntentGrid>,
    navigation: Res<Navigation>,
    session: Option<Res<SessionGeneration>>,
    mut routes: Local<ChargerRotationRoutes>,
    defenders: Query<
        (
            Entity,
            &Transform,
            &Charge,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&DefenderResponse>,
            Option<&CombatIdentity>,
        ),
        (
            With<Nanobot>,
            With<NanobotType>,
            With<Charge>,
            Without<ChargerAssignment>,
            Without<ChargerProgress>,
            Without<DefenderRout>,
        ),
    >,
    defender_states: Query<
        (
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&ChargerAssignment>,
            Option<&ChargerProgress>,
        ),
        With<Nanobot>,
    >,
    chargers: Query<(
        Entity,
        &Charger,
        &Transform,
        Option<&OwnerSwarm>,
        Option<&SupportCondition>,
        Option<&CombatIdentity>,
    )>,
    swarms: Query<&SwarmId, With<Swarm>>,
) {
    routes.begin(&navigation, session.map(|session| session.0));
    let mut living_by_swarm = HashMap::<SwarmId, u32>::new();
    let mut rotating_by_swarm = HashMap::<SwarmId, u32>::new();
    let mut charger_loads = HashMap::<Entity, u32>::new();
    for (kind, member, health, charger_assignment, charger_progress) in &defender_states {
        if *kind != NanobotType::Defender || health.is_some_and(|health| health.current == 0) {
            continue;
        }
        *living_by_swarm.entry(member.0).or_default() += 1;
        let active_charger = charger_assignment
            .map(|assignment| assignment.charger)
            .or_else(|| charger_progress.map(|progress| progress.charger));
        if let Some(charger) = active_charger {
            *charger_loads.entry(charger).or_default() += 1;
            *rotating_by_swarm.entry(member.0).or_default() += 1;
        }
    }

    let candidates = defenders
        .iter()
        .filter(|(_, _, _, nanobot_type, _, health, ..)| {
            **nanobot_type == NanobotType::Defender
                && !health.is_some_and(|health| health.current == 0)
        })
        .filter(|(_, _, charge, ..)| charge.needs_rotation(&tuning.charge))
        .map(|(entity, _, charge, _, member, _, response, identity)| {
            (
                member.0,
                DefenderRotationCandidate {
                    entity,
                    combat_key: combat_key(entity, identity),
                    charge: charge.current,
                    duty: if response.is_some() {
                        DefenderRotationDuty::Tactical
                    } else {
                        DefenderRotationDuty::Staged
                    },
                },
            )
        })
        .collect::<Vec<_>>();
    let mut candidate_swarms = candidates
        .iter()
        .map(|(swarm, _)| *swarm)
        .collect::<Vec<_>>();
    candidate_swarms.sort_unstable();
    candidate_swarms.dedup();

    for swarm in candidate_swarms {
        let swarm_candidates = candidates
            .iter()
            .filter_map(|(candidate_swarm, candidate)| {
                (*candidate_swarm == swarm).then_some(*candidate)
            })
            .collect::<Vec<_>>();
        let selected = select_defenders_for_rotation(
            &swarm_candidates,
            living_by_swarm.get(&swarm).copied().unwrap_or_default(),
            rotating_by_swarm.get(&swarm).copied().unwrap_or_default(),
        );
        for entity in selected {
            let Ok((_, transform, charge, ..)) = defenders.get(entity) else {
                continue;
            };
            let position = transform.translation.truncate();
            let Some((charger_entity, region)) = find_swarm_capacity_aware_charger(
                ChargerServiceDefender {
                    entity,
                    position,
                    charge: *charge,
                },
                swarm,
                &grid,
                &chargers,
                &swarms,
                &charger_loads,
                &navigation,
                &tuning,
                &mut routes,
            ) else {
                continue;
            };
            commands
                .entity(entity)
                .remove::<RegionalLease>()
                .remove::<DefenderResponse>()
                .remove::<DirectMovementComponent>()
                .insert((
                    ChargerAssignment {
                        charger: charger_entity,
                    },
                    region.movement_from(position),
                ));
            if let Some(wake) = allocation_wake.as_deref_mut() {
                wake.request_current_pass();
            }
            *charger_loads.entry(charger_entity).or_default() += 1;
            routes.wait_deadlines.remove(&entity);
        }
    }
    routes.finish(&navigation, |entity| {
        defenders
            .get(entity)
            .is_ok_and(|(_, _, charge, _, _, health, ..)| {
                charge.needs_rotation(&tuning.charge)
                    && health.is_none_or(|health| health.current > 0)
            })
    });
}

fn release_charger_state(
    commands: &mut Commands,
    entity: Entity,
    allocation_wake: &mut Option<ResMut<RegionalAllocationWake>>,
) {
    commands
        .entity(entity)
        .remove::<ChargerAssignment>()
        .remove::<ChargerProgress>()
        .remove::<ChargerPulseProgress>()
        .remove::<DirectMovementComponent>()
        .remove::<RegionalLease>();
    if let Some(wake) = allocation_wake.as_deref_mut() {
        wake.request_current_pass();
    }
}

/// Start charging after a Defender reaches the charger's exterior interaction
/// region. Displaced Defenders retain their assignment and reapproach.
#[allow(clippy::type_complexity)]
pub fn defender_charger_arrive_system(
    mut commands: Commands,
    mut allocation_wake: Option<ResMut<RegionalAllocationWake>>,
    mut defenders: Query<
        (
            Entity,
            &ChargerAssignment,
            &Transform,
            Option<&DirectMovementComponent>,
            &SwarmMember,
            Has<super::WorkBlocked>,
        ),
        (
            With<Nanobot>,
            With<ChargerAssignment>,
            Without<ChargerProgress>,
        ),
    >,
    grid: Res<IntentGrid>,
    chargers: Query<(
        &Charger,
        &Transform,
        Option<&OwnerSwarm>,
        Option<&SupportCondition>,
    )>,
    swarms: Query<&SwarmId, With<Swarm>>,
) {
    for (entity, assignment, transform, movement, member, blocked) in &mut defenders {
        let Ok((charger, charger_transform, owner, condition)) = chargers.get(assignment.charger)
        else {
            release_charger_state(&mut commands, entity, &mut allocation_wake);
            continue;
        };
        if !charger_is_eligible(charger, owner, condition, member.0, &grid, &swarms) {
            release_charger_state(&mut commands, entity, &mut allocation_wake);
            continue;
        }
        if movement.is_some() || blocked {
            continue;
        }
        let region = InteractionRegion::structure(charger_transform);
        let position = transform.translation.truncate();
        if !region.contains(position) {
            commands
                .entity(entity)
                .insert(region.movement_from(position));
            continue;
        }
        commands.entity(entity).insert((
            ChargerProgress {
                charger: assignment.charger,
            },
            ChargerPulseProgress::default(),
        ));
    }
}

/// Defender charging work system. For every defender with a
/// `ChargerProgress`, grant the configured charge per supplied pulse from the
/// Charger. The Defender is released back to current allocation when the
/// Charge is full or the Charger runs out of supply.
///
/// The system always runs in the same chain as the rotation
/// and arrive systems; a defender at a fresh charger with
/// empty charge refills on the same tick it arrives, and a
/// Defender whose Charger empties mid-charge is released on
/// the same tick. The release is a marker remove; current response allocation
/// may pick the Defender during the same pass.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn defender_charger_work_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut allocation_wake: Option<ResMut<RegionalAllocationWake>>,
    mut defenders: Query<
        (
            Entity,
            &mut Charge,
            &Transform,
            &ChargerAssignment,
            Option<&mut ChargerPulseProgress>,
            &SwarmMember,
            Has<super::WorkBlocked>,
            Option<&CombatIdentity>,
        ),
        (With<Nanobot>, With<ChargerProgress>),
    >,
    grid: Res<IntentGrid>,
    mut chargers: Query<(
        &mut Charger,
        &Transform,
        Option<&OwnerSwarm>,
        Option<&SupportCondition>,
    )>,
    swarms: Query<&SwarmId, With<Swarm>>,
    mut ledger: ResMut<ResourceLedger>,
    mut counters: Option<ResMut<BattleCounters>>,
) {
    let mut ordered_defenders = defenders
        .iter_mut()
        .map(|(entity, _, _, _, _, _, _, identity)| (combat_key(entity, identity), entity))
        .collect::<Vec<_>>();
    ordered_defenders.sort_unstable();

    for (_, entity) in ordered_defenders {
        let Ok((entity, mut charge, transform, assignment, pulse, member, blocked, _)) =
            defenders.get_mut(entity)
        else {
            continue;
        };
        let Ok((mut charger, charger_transform, owner, condition)) =
            chargers.get_mut(assignment.charger)
        else {
            // Charger disappeared mid-charge. Drop both
            // markers and let the defender be re-assigned.
            release_charger_state(&mut commands, entity, &mut allocation_wake);
            continue;
        };
        if !charger_is_eligible(&charger, owner, condition, member.0, &grid, &swarms) {
            release_charger_state(&mut commands, entity, &mut allocation_wake);
            continue;
        }
        if charge.is_full() {
            release_charger_state(&mut commands, entity, &mut allocation_wake);
            continue;
        }
        if blocked {
            continue;
        }
        let region = InteractionRegion::structure(charger_transform);
        let position = transform.translation.truncate();
        if !region.contains(position) {
            commands
                .entity(entity)
                .insert(region.movement_from(position));
            continue;
        }
        let Some(mut pulse) = pulse else {
            commands
                .entity(entity)
                .insert(ChargerPulseProgress::default());
            continue;
        };
        pulse.ticks_elapsed = pulse.ticks_elapsed.saturating_add(1);
        if pulse.ticks_elapsed < tuning.charge.pulse_interval_ticks {
            continue;
        }
        pulse.ticks_elapsed = 0;

        let consumed = tuning.charge.material_per_pulse.min(charger.amount);
        if consumed == 0 {
            release_charger_state(&mut commands, entity, &mut allocation_wake);
            continue;
        }
        charger.amount -= consumed;
        ledger.consume_for(member.0, charger.kind, consumed);
        if let Some(counters) = counters.as_deref_mut() {
            counters.record(member.0, BattleEvent::Consumed(consumed));
            counters.record(member.0, BattleEvent::ChargerPulse);
        }
        charge.current = (charge.current + tuning.charge.per_pulse).min(charge.max);
        if charge.current >= tuning.charge.low_threshold {
            commands.entity(entity).remove::<DefenderDisengagement>();
        }
        if charge.is_full() || !charger.has_supply() {
            release_charger_state(&mut commands, entity, &mut allocation_wake);
        }
    }
}

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------

/// Plugin that wires the charge-sustain systems into the
/// fixed simulation schedule.
///
/// Demand and consumer state use separate chains. Demand observes current
/// staging after acquisition. Consumer state settles before regional projection
/// so Charge lifecycle changes are visible to the current acquisition pass.
///
/// Demand chain (single system, ordered after current regional acquisition
/// and before planned-structure work):
///
/// 1. [`charger_auto_creation_system`] -- spawn new planned
///    Chargers from unmet forecast service need. The regional allocator sees
///    the plan on its next projection/acquisition pass; a
///    Worker then builds it through the planned-structure
///    lifecycle.
///
/// Consumer chain (after movement and before regional projection):
///
/// 1. [`defender_charge_drain_system`] -- passive drain
///    first so the rotation trigger sees the post-drain
///    value.
/// 2. [`defender_health_loss_when_empty_system`] -- health
///    loss fires for unserved Defenders with empty Charge.
/// 3. [`defender_rotation_to_charger_system`] -- rotate
///    low-Charge Defenders to working Chargers.
/// 4. [`defender_charger_arrive_system`] -- transition
///    arrived defenders into the charging state.
/// 5. [`defender_charger_work_system`] -- refill charge and
///    drain charger material.
pub fn reconcile_charge_tuning(world: &mut World, old: &Tuning, new: &Tuning) {
    if old.charge.max_charge != new.charge.max_charge {
        for mut charge in world.query::<&mut Charge>().iter_mut(world) {
            let fraction = (charge.current / charge.max).clamp(0.0, 1.0);
            charge.max = new.charge.max_charge;
            charge.current = fraction * charge.max;
        }
    }
    if old.charge.pulse_interval_ticks != new.charge.pulse_interval_ticks {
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
    if old.charge.empty_damage_interval_ticks != new.charge.empty_damage_interval_ticks {
        for mut pulse in world.query::<&mut EmptyChargeProgress>().iter_mut(world) {
            pulse.ticks_elapsed = rescale_ticks(
                u32::from(pulse.ticks_elapsed),
                u32::from(old.charge.empty_damage_interval_ticks),
                u32::from(new.charge.empty_damage_interval_ticks),
            )
            .min(u32::from(
                new.charge.empty_damage_interval_ticks.saturating_sub(1),
            )) as u8;
        }
    }
    if old.charge.charger_capacity != new.charge.charger_capacity {
        for mut charger in world.query::<&mut Charger>().iter_mut(world) {
            charger.capacity = new.charge.charger_capacity;
        }
    }
}

pub struct ChargePlugin;

impl Plugin for ChargePlugin {
    fn build(&self, app: &mut App) {
        // Demand: spawn planned Chargers from unmet service need
        // after movement and current Charge state settle. The
        // regional allocator projects and claims the new plan
        // on a later allocation pass; no legacy worker-claim
        // system is registered. Run before planned work so
        // the plan is present before that lifecycle reads it.
        app.init_resource::<Tuning>().add_systems(
            FixedUpdate,
            charger_auto_creation_system
                .after(crate::nanobot::planned::sink_stockpile_demand_system)
                .after(crate::nanobot::RegionalAllocationSet::Acquire)
                .before(crate::nanobot::structure_lifecycle::worker_planned_structure_work_system),
        );
        // Consumer state settles before regional projection so Charge departure,
        // completion, and invalidation release old allocation before acquisition.
        app.add_systems(
            FixedUpdate,
            (
                defender_charge_drain_system,
                defender_health_loss_when_empty_system,
                defender_rotation_to_charger_system,
                defender_charger_arrive_system,
                defender_charger_work_system,
            )
                .chain()
                .after(crate::nanobot::NanobotSimulationSet::Movement)
                .before(crate::nanobot::RegionalAllocationSet::Project),
        );
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    //! Pure Charge data and calculation contracts. Creation, logistics,
    //! weakening, health loss, and rotation are covered in `tests/behavior/charger.rs`.

    use approx::assert_abs_diff_eq;

    use super::*;

    #[test]
    fn empty_charge_survival_allows_admission_until_the_lethal_tick() {
        let charge = Tuning::default().charge;
        let pulse = charge.empty_damage_interval_ticks;
        let health = charge.empty_health_damage;
        assert_eq!(
            empty_charge_death_tick(0.0, health, 0, &charge),
            f32::from(pulse - 1)
        );
        assert_eq!(
            empty_charge_death_tick(0.0, health, pulse - 1, &charge),
            0.0
        );
        assert_eq!(
            empty_charge_death_tick(charge.drain_per_tick, health, 0, &charge),
            f32::from(pulse - 1)
        );
    }

    #[test]
    fn charge_default_starts_full() {
        let tuning = Tuning::default();
        let c = Charge::default();
        assert_abs_diff_eq!(c.current, tuning.charge.max_charge, epsilon = 1e-5);
        assert_abs_diff_eq!(c.max, tuning.charge.max_charge, epsilon = 1e-5);
        assert!(c.is_full());
        assert!(!c.is_empty());
        assert!(!c.needs_rotation(&tuning.charge));
    }

    #[test]
    fn charge_is_full_only_at_or_above_max() {
        let mut c = Charge::default();
        assert!(c.is_full());
        c.current = c.max - f32::EPSILON;
        assert!(!c.is_full(), "just-below-max must not report full");
        c.current = c.max + 0.1;
        assert!(c.is_full(), "above-max must report full");
    }

    #[test]
    fn charge_is_empty_at_or_below_zero() {
        let mut c = Charge::default();
        assert!(!c.is_empty());
        c.current = 0.0;
        assert!(c.is_empty());
        c.current = -0.5;
        assert!(c.is_empty(), "negative charge still reports empty");
    }

    #[test]
    fn charge_needs_rotation_at_or_below_low_threshold() {
        let tuning = Tuning::default();
        let mut c = Charge::default();
        assert!(!c.needs_rotation(&tuning.charge));
        c.current = tuning.charge.low_threshold;
        assert!(
            c.needs_rotation(&tuning.charge),
            "at threshold must trigger rotation"
        );
        c.current = tuning.charge.low_threshold - 0.05;
        assert!(c.needs_rotation(&tuning.charge));
        c.current = tuning.charge.low_threshold + 0.05;
        assert!(
            !c.needs_rotation(&tuning.charge),
            "above threshold must not trigger rotation"
        );
    }

    #[test]
    fn charge_mineral_need_uses_net_pulse_boundaries() {
        let tuning = Tuning::default();
        let net_refill = tuning.charge.per_pulse
            - tuning.charge.drain_per_tick * f32::from(tuning.charge.pulse_interval_ticks);
        assert_eq!(
            minerals_to_fully_charge(
                tuning.charge.max_charge,
                tuning.charge.max_charge,
                &tuning.charge
            ),
            0
        );
        assert_eq!(
            minerals_to_fully_charge(
                tuning.charge.max_charge - net_refill,
                tuning.charge.max_charge,
                &tuning.charge,
            ),
            tuning.charge.material_per_pulse
        );
        assert_eq!(
            minerals_to_fully_charge(
                tuning.charge.max_charge - net_refill * 1.01,
                tuning.charge.max_charge,
                &tuning.charge,
            ),
            tuning.charge.material_per_pulse * 2
        );
    }

    #[test]
    fn charge_mineral_need_clamps_empty_and_out_of_range_charge() {
        let tuning = Tuning::default();
        let net_refill = tuning.charge.per_pulse
            - tuning.charge.drain_per_tick * f32::from(tuning.charge.pulse_interval_ticks);
        let full_refill_pulses = (tuning.charge.max_charge / net_refill).ceil() as u32;
        let full_refill_minerals =
            full_refill_pulses.saturating_mul(tuning.charge.material_per_pulse);
        assert_eq!(
            minerals_to_fully_charge(0.0, tuning.charge.max_charge, &tuning.charge),
            full_refill_minerals
        );
        assert_eq!(
            minerals_to_fully_charge(-1.0, tuning.charge.max_charge, &tuning.charge),
            full_refill_minerals
        );
        assert_eq!(
            minerals_to_fully_charge(
                tuning.charge.max_charge + 1.0,
                tuning.charge.max_charge,
                &tuning.charge
            ),
            0
        );
    }

    #[test]
    fn charger_starts_empty_with_full_capacity() {
        let tuning = Tuning::default();
        let charger = Charger::new(IVec2::new(1, -1));
        assert_eq!(charger.cell, IVec2::new(1, -1));
        assert_eq!(charger.kind, AUTO_CHARGER_KIND);
        assert_eq!(charger.amount, 0);
        assert_eq!(charger.capacity, tuning.charge.charger_capacity);
        assert!(!charger.has_supply());
        assert_eq!(charger.free_space(), tuning.charge.charger_capacity);
    }

    #[test]
    fn charger_has_supply_only_while_amount_is_positive() {
        let mut charger = Charger::new(IVec2::new(0, 0));
        assert!(!charger.has_supply());
        charger.amount = 1;
        assert!(charger.has_supply());
        charger.amount = 0;
        assert!(!charger.has_supply(), "empty charger must not have supply");
    }

    #[test]
    fn charger_free_space_floors_at_zero() {
        let mut charger = Charger::new(IVec2::new(0, 0));
        charger.amount = charger.capacity;
        assert_eq!(charger.free_space(), 0);
        charger.amount = charger.capacity + 5;
        assert_eq!(charger.free_space(), 0, "free space never goes negative");
    }

    #[test]
    fn supplied_pulse_outpaces_field_drain() {
        let tuning = Tuning::default();
        let net_refill = tuning.charge.per_pulse
            - tuning.charge.drain_per_tick * f32::from(tuning.charge.pulse_interval_ticks);
        assert!(net_refill > 0.0);
    }

    #[test]
    fn low_threshold_sits_above_weakened_threshold() {
        let tuning = Tuning::default();
        // The rotation must trigger *before* the defender is
        // fully weakened so the sustain loop is preventative
        // rather than reactive. A test asserting
        // tuning.charge.low_threshold > tuning.charge.weakened_threshold
        // pins the relative ordering.
        assert!(tuning.charge.low_threshold > tuning.charge.weakened_threshold);
    }

    #[test]
    fn charge_strength_multiplier_is_one_above_weakened_threshold() {
        let tuning = Tuning::default();
        // Pin the "fully charged defenders are at full
        // strength" half of the contract. A defender at
        // exactly the threshold or above must be at full
        // multiplier.
        assert!(
            (charge_strength_multiplier(tuning.charge.weakened_threshold, &tuning.charge) - 1.0)
                .abs()
                < 1e-6
        );
        assert!(
            (charge_strength_multiplier(tuning.charge.max_charge, &tuning.charge) - 1.0).abs()
                < 1e-6
        );
        assert!((charge_strength_multiplier(0.5, &tuning.charge) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn positive_charge_below_weakened_threshold_scales_from_the_strength_floor() {
        let mut charge = Tuning::default().charge;
        assert_abs_diff_eq!(
            charge_strength_multiplier(0.001, &charge),
            0.4,
            epsilon = 0.01
        );
        assert_abs_diff_eq!(
            charge_strength_multiplier(charge.weakened_threshold * 0.5, &charge),
            0.7,
            epsilon = 1e-6
        );

        charge.weakened_strength_floor = 0.6;
        assert_abs_diff_eq!(
            charge_strength_multiplier(charge.weakened_threshold * 0.5, &charge),
            0.8,
            epsilon = 1e-6
        );
    }

    #[test]
    fn charge_strength_multiplier_is_zero_at_or_below_zero() {
        let mut tuning = Tuning::default();
        tuning.charge.weakened_threshold = 0.0;
        assert_abs_diff_eq!(charge_strength_multiplier(0.0, &tuning.charge), 0.0);
        assert_abs_diff_eq!(
            charge_strength_multiplier(0.0, &Tuning::default().charge),
            0.0,
            epsilon = 1e-5
        );
        assert_abs_diff_eq!(
            charge_strength_multiplier(-0.5, &Tuning::default().charge),
            0.0,
            epsilon = 1e-5
        );
    }

    #[test]
    fn charge_strength_multiplier_clamps_above_max() {
        let tuning = Tuning::default();
        // Out-of-range inputs (e.g. an overfilling system)
        // must not produce a multiplier above 1.0.
        let at_max = charge_strength_multiplier(tuning.charge.max_charge, &tuning.charge);
        let above_max = charge_strength_multiplier(tuning.charge.max_charge * 2.0, &tuning.charge);
        assert!((at_max - 1.0).abs() < 1e-6);
        assert!((above_max - 1.0).abs() < 1e-6, "above-max clamps to 1.0");
    }

    #[test]
    fn effective_attack_tracks_charge() {
        let tuning = Tuning::default();
        assert!(
            (effective_attack(tuning.charge.max_charge, &tuning) - tuning.combat.base_attack).abs()
                < 1e-5
        );
        assert!(
            (effective_attack(tuning.charge.weakened_threshold, &tuning)
                - tuning.combat.base_attack)
                .abs()
                < 1e-5
        );
        let weakened_attack = effective_attack(tuning.charge.weakened_threshold * 0.5, &tuning);
        assert_abs_diff_eq!(weakened_attack, 18.2, epsilon = 1e-5);
        assert_abs_diff_eq!(effective_attack(0.0, &tuning), 0.0, epsilon = 1e-5);
    }

    #[test]
    fn effective_defense_tracks_charge() {
        let tuning = Tuning::default();
        assert!(
            (effective_defense(tuning.charge.max_charge, &tuning) - tuning.combat.base_defense)
                .abs()
                < 1e-5
        );
        assert!(
            (effective_defense(tuning.charge.weakened_threshold, &tuning)
                - tuning.combat.base_defense)
                .abs()
                < 1e-5
        );
        let weakened_defense = effective_defense(tuning.charge.weakened_threshold * 0.5, &tuning);
        assert_abs_diff_eq!(weakened_defense, 7.0, epsilon = 1e-5);
        assert_abs_diff_eq!(effective_defense(0.0, &tuning), 0.0, epsilon = 1e-5);
    }

    #[test]
    fn swarm_rotation_admission_capacity_reserves_half_the_living_population() {
        let cases = [(0, 0), (1, 1), (2, 1), (3, 1), (4, 2), (5, 2)];

        for (living, expected) in cases {
            assert_eq!(
                defender_rotation_capacity(living),
                expected,
                "living population {living}"
            );
        }
    }

    #[test]
    fn scarce_rotation_slots_prefer_charge_then_duty_then_identity() {
        let first_spawned = Entity::from_bits(5);
        let staged = Entity::from_bits(2);
        let tactical = Entity::from_bits(3);
        let lowest_charge = Entity::from_bits(4);
        let candidates = [
            DefenderRotationCandidate {
                entity: tactical,
                combat_key: 2,
                charge: 0.2,
                duty: DefenderRotationDuty::Tactical,
            },
            DefenderRotationCandidate {
                entity: staged,
                combat_key: 3,
                charge: 0.2,
                duty: DefenderRotationDuty::Staged,
            },
            DefenderRotationCandidate {
                entity: first_spawned,
                combat_key: 1,
                charge: 0.2,
                duty: DefenderRotationDuty::Staged,
            },
            DefenderRotationCandidate {
                entity: lowest_charge,
                combat_key: 4,
                charge: 0.1,
                duty: DefenderRotationDuty::Tactical,
            },
        ];

        assert_eq!(
            select_defenders_for_rotation(&candidates, 8, 0),
            vec![lowest_charge, first_spawned, staged, tactical]
        );
        assert_eq!(
            select_defenders_for_rotation(&candidates, 6, 2),
            vec![lowest_charge]
        );
    }
}
