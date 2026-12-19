//! Demand-driven production facilities.
//!
//! Production facilities consume delivered resources and fill typed workload
//! shortages. Expansion requires
//! every facility to keep producing and room at the Gather-painted deposits
//! for one more facility's Workers. Swarms without an operational facility can
//! plan a replacement.
//!
//! ## State machine
//!
//! Each [`ProductionFacility`] cycles through:
//!
//! ```text
//!   Idle (no current_target)
//!      -> pick the greatest relative Worker or Hauler shortage, then the
//!         Defender shortage
//!      -> try consume material from the facility hopper
//!      -> on success: Working (current_target set, progress=0)
//!      -> on failure: remain Idle
//!   Working
//!      -> advance progress each tick
//!      -> on reaching the configured cycle budget:
//!         spawn a new nanobot of current_target
//!         reset to Idle
//! ```
//!
//! Material flow: the facility pulls the full configured cost from
//! its input hopper at the start of a production cycle. Haulers physically fill
//! that hopper through the final logistics leg, and production consumes the
//! committed material up front.

use crate::navigation::{AccessStatus, Obstacle};
use crate::tuning::Tuning;
use std::collections::HashMap;

use bevy::prelude::*;

use crate::ai::AiStateComponent;
use crate::battle_statistics::{BattleCounters, BattleEvent, MineralStarvationObservation};
use crate::claim::ClaimGrid;
use crate::nanobot::autonomy::{Commitment, NanobotType};
use crate::nanobot::components::{Health, Nanobot, Swarm, SwarmId, SwarmMember, VelocityComponent};
use crate::nanobot::maintenance::SupportCondition;
use crate::nanobot::planned::{PlannedKind, planned_visual_components};
use crate::nanobot::{NanobotBundle, PlannedStructure, SimId, sim_key};
use crate::resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile};
use crate::structure_sprites::StructureSprites;

use super::expansion::{ExpansionHistory, observe_expansion_supply};

/// How long each swarm has needed a recovery facility.
#[derive(Debug, Default, Resource)]
pub struct ProductionPressure {
    ticks_by_swarm: HashMap<SwarmId, u32>,
}

impl ProductionPressure {
    pub fn ticks_for(&self, swarm: SwarmId) -> u32 {
        self.ticks_by_swarm.get(&swarm).copied().unwrap_or(0)
    }

    fn set_ticks(&mut self, swarm: SwarmId, ticks: u32) {
        if ticks == 0 {
            self.ticks_by_swarm.remove(&swarm);
        } else {
            self.ticks_by_swarm.insert(swarm, ticks);
        }
    }
}

/// Marker for a [`crate::nanobot::Swarm`] that is driven by
/// starting claims. Opponent nanobots still run
/// through the same scoring, logistics, and production systems
/// as the player swarm; the marker only lets callers query
/// opponents separately.
#[derive(Debug, Component, Default)]
pub struct OpponentSwarm {}

/// Ties a production facility to the swarm that owns it. Used
/// to resolve typed demand and to decide which swarm a completed cycle spawns
/// its new nanobot under. Every production facility must carry this marker.
#[derive(Debug, Component, Clone, Copy)]
pub struct OwnerSwarm(pub Entity);

/// Starts still due, including the first cycle that needed a delivery
/// when the current demand returned.
#[derive(Debug, Component, Default)]
pub struct RestartCycles {
    remaining: Option<u32>,
    needed: bool,
}

impl RestartCycles {
    pub(super) fn forecast_starts(&self) -> Option<u32> {
        self.remaining.filter(|_| self.needed)
    }

    fn update(
        &mut self,
        facility: &ProductionFacility,
        target: NanobotType,
        cost: u32,
        missing: u32,
    ) {
        let covered = facility.input_amount / cost;
        self.remaining = self
            .remaining
            .filter(|_| facility.next_target == Some(target))
            .or_else(|| (facility.next_target != Some(target)).then(|| covered + 1))
            .filter(|&starts| missing > 0 && starts > covered)
            .map(|starts| starts.min(covered + 1));
        self.needed = self.remaining.is_some_and(|starts| starts <= missing);
    }
}

/// An automatic production facility. Spawned by
/// `production_facility_auto_creation_system` under Production Pressure. The
/// facility's own state is carried on this component so multiple facilities
/// can run independently.
#[derive(Debug, Component, Clone)]
#[require(RestartCycles)]
pub struct ProductionFacility {
    /// Tick counter within the current production cycle. Reset
    /// to 0 when a new cycle starts; reaches
    /// the configured cycle budget to finish the cycle.
    pub progress: u32,
    /// Simulation tick when output finished; retained until a free exterior exit exists.
    pub finished_at: Option<u64>,
    /// Type currently being produced, or `None` if the facility
    /// is idle and waiting to pick its next target.
    pub current_target: Option<NanobotType>,
    /// Resource kind the input hopper accepts. Always
    /// [`ResourceKind::Minerals`] in the first implementation;
    /// kept as a field so the hauler sink matcher can pair it
    /// against the hauler's carried kind without a hardcoded
    /// assumption.
    pub input_kind: ResourceKind,
    /// Material currently sitting in the facility's input hopper.
    /// Haulers (logistics leg 3) deliver into this buffer;
    /// production pulls the configured cost from it at
    /// the start of each cycle. This is the ONLY buffer
    /// production consumes from -- a sink stockpile no longer
    /// feeds production directly, so the three-leg chain is
    /// real and the hauler cannot be bypassed.
    pub input_amount: u32,
    /// Maximum material the input hopper can hold. Haulers may still claim
    /// queued space beyond it (see [`Self::claimable_capacity`]), but unload
    /// only into its real free space.
    pub input_capacity: u32,
    /// The next type the swarm needs, including while the hopper cannot fund it.
    pub next_target: Option<NanobotType>,
    /// Space beyond the hopper Haulers may claim while the facility is busy:
    /// what it consumes during one delivery's lead time, in whole Hauler
    /// loads. Kept by [`facility_delivery_window_system`]; 0 until first
    /// sized. [`Self::claimable_capacity`] never offers less than one cycle.
    pub queued_space: u32,
    /// Fixed ticks from a Hauler claiming a delivery here to arriving with it,
    /// averaged over recent deliveries; `None` until one arrives. Kept by
    /// [`facility_lead_time_system`].
    pub measured_lead_ticks: Option<f32>,
}

impl ProductionFacility {
    /// New idle facility with an empty input hopper, used by the
    /// auto-creation promotion path and by tests. A facility
    /// starts idle and stays idle until a hauler delivers enough
    /// material for at least one production cycle.
    pub fn new() -> Self {
        Self::with_tuning(&Tuning::default())
    }

    pub fn with_tuning(tuning: &Tuning) -> Self {
        Self {
            progress: 0,
            finished_at: None,
            current_target: None,
            input_kind: ResourceKind::Minerals,
            input_amount: 0,
            input_capacity: tuning.production.input_capacity,
            next_target: None,
            queued_space: 0,
            measured_lead_ticks: None,
        }
    }

    /// True while the facility is producing, before output can be released.
    pub fn is_busy(&self, tuning: &crate::tuning::ProductionTuning) -> bool {
        self.current_target
            .is_some_and(|kind| self.progress < tuning.cycle_ticks(kind))
    }

    /// Whether the facility produces, or waits to produce, for Population
    /// Demand.
    pub fn serves_demand(&self) -> bool {
        self.production_type().is_some()
    }

    pub fn production_type(&self) -> Option<NanobotType> {
        self.current_target.or(self.next_target)
    }

    /// Free capacity in the input hopper for hauler delivery.
    /// Mirrors [`crate::resources::Stockpile::free_space`] so the
    /// hauler sink selection treats both terminal/buffer kinds
    /// through the same shape.
    pub fn input_free_space(&self) -> u32 {
        self.input_capacity.saturating_sub(self.input_amount)
    }

    /// Hopper capacity haulers may claim: the hopper plus the delivery window.
    pub fn claimable_capacity(&self, tuning: &Tuning) -> u32 {
        self.input_capacity
            .saturating_add(self.delivery_window(tuning))
    }

    /// Space beyond the hopper Haulers may claim ([`Self::queued_space`], at
    /// least one production cycle) while the facility serves demand:
    /// Haulers holding that claim travel or wait while cycles drain the
    /// hopper, so the next load is already on its way when the hopper empties.
    pub fn delivery_window(&self, tuning: &Tuning) -> u32 {
        self.next_target.or(self.current_target).map_or(0, |kind| {
            self.queued_space.max(tuning.production.cycle_cost(kind))
        })
    }

    /// Unfilled part of [`Self::claimable_capacity`]. Unloading still moves
    /// minerals only into [`Self::input_free_space`].
    pub fn claimable_space(&self, tuning: &Tuning) -> u32 {
        self.claimable_capacity(tuning)
            .saturating_sub(self.input_amount)
    }
}

impl Default for ProductionFacility {
    fn default() -> Self {
        Self::new()
    }
}

/// Cycle progress for a [`ProductionFacility`] as an
/// integer percent in `[0, 100]`. An idle facility
/// (`current_target = None`) reports 0% so the label
/// formatter does not have to special-case it. A working
/// facility's percent is elapsed ticks / cycle ticks
/// floored to an integer; the label uses this directly.
///
/// The function is pure and lives next to the
/// production data so unit tests can pin the contract
/// without a Bevy `App`. The structure-overlay module
/// uses it through the `crate::nanobot` re-export.
pub fn production_progress_percent(
    facility: &ProductionFacility,
    tuning: &crate::tuning::ProductionTuning,
) -> u32 {
    let Some(kind) = facility.current_target else {
        return 0;
    };
    let ticks = u64::from(tuning.cycle_ticks(kind).max(1));
    (u64::from(facility.progress) * 100 / ticks).min(100) as u32
}

/// Count nanobots that belong to `swarm_id`'s swarm, keyed by
/// type. Used by the per-swarm production systems to measure
/// only the population that the swarm owns, so an opponent
/// swarm's shortage count is not muddied by the player swarm's
/// nanobots.
///
/// Issue #38 / ADR-0004: nanobots are top-level entities,
/// not children of the swarm. The function looks up every
/// `Nanobot` whose `SwarmMember` matches the supplied
/// `SwarmId`. The previous `Entity` + `Children` based
/// signature is replaced with a `SwarmId` based signature
/// so the function does not need to re-query the swarm's
/// own components on every call. Callers already have the
/// `SwarmId` from the swarm-iteration query.
pub fn count_swarm_nanobots_by_type(
    swarm_id: SwarmId,
    nanobots: &Query<(&NanobotType, &crate::nanobot::components::SwarmMember), With<Nanobot>>,
) -> HashMap<NanobotType, u32> {
    let mut counts = HashMap::new();
    for (ty, member) in nanobots.iter() {
        if member.0 == swarm_id {
            *counts.entry(*ty).or_insert(0) += 1;
        }
    }
    counts
}

/// Plan a Production Facility where it pays, at the free site on live ground
/// nearest a Source Stockpile, in any of these cases:
///
/// - **Pay-off.** The Haulers a facility beside the Source would save for its
///   flow, against the route to the nearest operational facility, cost
///   `facility_margin` times the facility's Build Cost or more.
/// - **Capacity.** Income has exceeded Spending Capacity over two measuring
///   windows while Population Demand goes unmet.
/// - **Recovery.** No facility is operational while Population Demand goes
///   unmet.
///
/// Of several Sources the one with the larger saving is used, ties by lower
/// row and then lower column. A swarm has at most one unfinished expansion.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn production_facility_auto_creation_system(
    mut commands: Commands,
    access: super::construction_access::ConstructionAccess,
    grid: Res<ClaimGrid>,
    structure_sprites: Res<StructureSprites>,
    tuning: Res<Tuning>,
    population_demand: Res<crate::nanobot::PopulationDemand>,
    mut pressure: ResMut<ProductionPressure>,
    (history, gather, mut haul): (
        Option<Res<ExpansionHistory>>,
        Option<Res<crate::nanobot::GatherQuotas>>,
        Option<ResMut<crate::nanobot::HaulQuotas>>,
    ),
    nanobots: Query<(&NanobotType, &crate::nanobot::components::SwarmMember), With<Nanobot>>,
    (facilities, sources): (
        Query<(
            Entity,
            &ProductionFacility,
            &Transform,
            &OwnerSwarm,
            Option<&SupportCondition>,
        )>,
        Query<(
            Entity,
            &Stockpile,
            &Transform,
            &OwnerSwarm,
            Option<&crate::resources::StockpileRole>,
            Option<&SupportCondition>,
        )>,
    ),
    (existing_targets, planned_facilities, deposits): (
        Query<
            (
                &Transform,
                Has<crate::nanobot::Filament>,
                Option<&PlannedStructure>,
            ),
            Or<(
                With<PlannedStructure>,
                With<ProductionFacility>,
                With<Stockpile>,
                With<crate::nanobot::Filament>,
            )>,
        >,
        Query<(&PlannedStructure, &OwnerSwarm)>,
        Query<(&ResourceDeposit, &Transform)>,
    ),
    swarms: Query<(Entity, &SwarmId), With<Swarm>>,
    held: crate::nanobot::HeldGroundRules,
    navigation: Option<Res<crate::navigation::Navigation>>,
    ids: Res<super::SimIds>,
) {
    use super::expansion::FlowSource;
    use super::haul_quota::{RouteLength, route_status};

    let navigation = navigation.as_deref();
    let mut placement = None;
    let kind = PlannedKind::ProductionFacility;
    let mut ordered_swarms: Vec<_> = swarms.iter().collect();
    ordered_swarms.sort_unstable_by_key(|(_, id)| **id);
    for (swarm_entity, swarm_id) in ordered_swarms {
        let pending = planned_facilities
            .iter()
            .any(|(planned, owner)| planned.kind == kind && owner.0 == swarm_entity);
        let owned = |owner: &OwnerSwarm| owner.0 == swarm_entity;
        // While a plan is pending the capacity count stays clear, so once it
        // completes or is lost the swarm assesses its capacity afresh.
        if pending {
            pressure.set_ticks(*swarm_id, 0);
            if let Some(haul) = haul.as_deref_mut() {
                haul.restart_capacity_windows(*swarm_id);
            }
            continue;
        }
        // Routes are asked for in the order of the identity of the facilities and Sources.
        let mut operational_keyed: Vec<_> = facilities
            .iter()
            .filter(|(_, _, _, owner, condition)| {
                owned(owner) && condition.is_none_or(SupportCondition::is_operational)
            })
            .map(|(entity, facility, transform, ..)| {
                (ids.key(entity), (*transform, facility.production_type()))
            })
            .collect();
        operational_keyed.sort_unstable_by_key(|&(key, _)| key);
        let operational: Vec<(Transform, Option<NanobotType>)> = operational_keyed
            .into_iter()
            .map(|(_, facility)| facility)
            .collect();

        let recovery = if operational.is_empty() {
            let counts = count_swarm_nanobots_by_type(*swarm_id, &nanobots);
            if !population_demand.has_shortage(*swarm_id, &counts) {
                pressure.set_ticks(*swarm_id, 0);
                continue;
            }
            let delay = tuning.production.pressure_ticks;
            let ticks = pressure.ticks_for(*swarm_id).saturating_add(1).min(delay);
            pressure.set_ticks(*swarm_id, ticks);
            if ticks < delay {
                continue;
            }
            true
        } else {
            pressure.set_ticks(*swarm_id, 0);
            false
        };
        // Income that outruns the facilities' spending asks for another one
        // only while there are Nanobots left to produce.
        let capacity = haul
            .as_deref()
            .and_then(|haul| haul.economy(*swarm_id))
            .is_some_and(|economy| economy.windows_over_capacity >= 2)
            && population_demand.has_shortage(
                *swarm_id,
                &count_swarm_nanobots_by_type(*swarm_id, &nanobots),
            );

        // A site or route still being resolved defers the whole choice to a
        // later tick, so no Source is judged on a partial search.
        let unresolved = std::cell::Cell::new(false);
        // The Source Stockpiles with a flow a facility beside them could carry.
        let expansion_rate = operational
            .iter()
            .filter_map(|(_, kind)| *kind)
            .map(|kind| super::gather_quota::spending_capacity([kind], &tuning))
            .fold(0.0, f32::max)
            .max(super::gather_quota::spending_capacity(
                [NanobotType::Worker],
                &tuning,
            ));
        let mut flows: Vec<FlowSource> = Vec::new();
        let mut ordered_sources: Vec<_> = sources.iter().collect();
        ordered_sources.sort_unstable_by_key(|(entity, ..)| ids.key(*entity));
        for (entity, stockpile, transform, owner, role, condition) in ordered_sources {
            if !owned(owner)
                || stockpile.kind != ResourceKind::Minerals
                || role.is_some_and(|role| *role != crate::resources::StockpileRole::Source)
                || condition.is_some_and(|condition| !condition.is_operational())
            {
                continue;
            }
            let rate = (history
                .as_deref()
                .map_or(0.0, |history| history.drop_rate(*swarm_id, entity))
                + gather
                    .as_deref()
                    .map_or(0.0, |gather| gather.income_headroom_at(entity)))
            .min(expansion_rate);
            if rate <= 0.0 {
                continue;
            }
            let mut route_to_facility = None::<f32>;
            let mut cut_off = !operational.is_empty();
            for (facility, _) in &operational {
                match route_status(navigation, transform, facility) {
                    RouteLength::Known(length) => {
                        cut_off = false;
                        route_to_facility =
                            Some(route_to_facility.map_or(length, |it| it.min(length)));
                    }
                    RouteLength::Pending(_) => unresolved.set(true),
                    RouteLength::Unreachable => {}
                }
            }
            flows.push(FlowSource {
                transform: *transform,
                rate,
                route_to_facility,
                cut_off,
            });
        }
        // Pay-off needs a flow whose saving could reach the margin even beside
        // the Source; the other cases take any Source.
        let candidates: Vec<FlowSource> = if recovery || capacity {
            flows
        } else {
            flows
                .into_iter()
                .filter(|flow| {
                    FlowSource::pays(flow.saved_haulers(0.0, &tuning.logistics), &tuning)
                })
                .collect()
        };
        let fallback = candidates.is_empty() && (recovery || capacity);
        if candidates.is_empty() && !fallback {
            continue;
        }

        let (access_layout, obstacles, build_cells_by_swarm) = placement.get_or_insert_with(|| {
            let mut obstacles: Vec<Obstacle> = deposits
                .iter()
                .map(|(deposit, transform)| {
                    Obstacle::deposit(transform.translation.truncate(), deposit.radius)
                })
                .collect();
            obstacles.extend(existing_targets.iter().map(|(transform, filament, plan)| {
                super::placement::placement_obstacle(
                    transform,
                    filament || super::placement::plans_filament(plan),
                )
            }));
            let mut build_cells_by_swarm = HashMap::<SwarmId, Vec<IVec2>>::new();
            for (_, swarm) in &swarms {
                build_cells_by_swarm.insert(*swarm, held.live_cells(&grid, *swarm));
            }
            (access.snapshot(), obstacles, build_cells_by_swarm)
        });
        let Some(build_cells) = build_cells_by_swarm.get(swarm_id) else {
            continue;
        };
        let site_near = |origin: Vec2| {
            super::placement::find_nearest_build_zone_placement_until(
                build_cells,
                obstacles,
                kind.footprint_half_extent(),
                origin,
                |position| match access.placement_status(
                    access_layout,
                    &grid,
                    *swarm_id,
                    kind,
                    position,
                ) {
                    AccessStatus::Accepted => Some(true),
                    AccessStatus::Rejected => Some(false),
                    AccessStatus::Pending => {
                        unresolved.set(true);
                        None
                    }
                },
            )
        };

        // The site beside each candidate Source and what it saves there; the
        // larger saving wins, ties by the lower row and then lower column of
        // the Source's cell.
        let mut best: Option<(f32, (i32, i32), IVec2, Vec2)> = None;
        if fallback {
            // No Source carries a flow: beside the Source Stockpile on live
            // ground holding the most minerals, ties by lower row and then
            // lower column; with none, at the earliest-claimed live cell.
            let live = |position: Vec2| {
                held.is_live_ground(crate::nanobot::world_to_cell(position), *swarm_id)
            };
            let origin = sources
                .iter()
                .filter(|(_, stockpile, transform, owner, role, condition)| {
                    owned(owner)
                        && stockpile.kind == ResourceKind::Minerals
                        && role.is_none_or(|role| *role == crate::resources::StockpileRole::Source)
                        && condition.is_none_or(SupportCondition::is_operational)
                        && live(transform.translation.truncate())
                })
                .min_by_key(|(_, stockpile, transform, ..)| {
                    let cell = crate::nanobot::world_to_cell(transform.translation.truncate());
                    (std::cmp::Reverse(stockpile.amount), cell.y, cell.x)
                })
                .map(|(_, _, transform, ..)| transform.translation.truncate())
                .or_else(|| {
                    build_cells
                        .iter()
                        .min_by_key(|&&cell| {
                            (
                                grid.claim_age(*swarm_id, cell).unwrap_or(u64::MAX),
                                cell.y,
                                cell.x,
                            )
                        })
                        .map(|&cell| crate::ai::get_world_from_zone(cell))
                });
            if let Some((cell, position)) = origin.and_then(site_near) {
                best = Some((0.0, (0, 0), cell, position));
            }
        }
        for flow in &candidates {
            let origin = flow.transform.translation.truncate();
            let Some((cell, position)) = site_near(origin) else {
                continue;
            };
            let site = kind.footprint_transform(position.extend(0.0));
            let saved = match route_status(navigation, &flow.transform, &site) {
                RouteLength::Known(route) => flow.saved_haulers(route, &tuning.logistics),
                RouteLength::Pending(_) => {
                    unresolved.set(true);
                    0.0
                }
                RouteLength::Unreachable => 0.0,
            };
            if !(recovery || capacity || FlowSource::pays(saved, &tuning)) {
                continue;
            }
            // Savings within a tenth of a Hauler tie, however the sites fall on
            // the lattice.
            let saved = (saved * 10.0).round() / 10.0;
            let source_cell = crate::nanobot::world_to_cell(origin);
            let key = (source_cell.y, source_cell.x);
            if best.is_none_or(|(best_saved, best_key, ..)| {
                saved > best_saved || (saved == best_saved && key < best_key)
            }) {
                best = Some((saved, key, cell, position));
            }
        }
        if unresolved.get() {
            continue;
        }
        let Some((_, _, build_cell, placement_pos)) = best else {
            continue;
        };
        let footprint = kind.footprint_transform(placement_pos.extend(0.0));
        access_layout.reserve(*swarm_id, footprint);
        obstacles.push(Obstacle::structure(&footprint));
        commands.spawn((
            PlannedStructure::with_tuning(kind, build_cell, &tuning),
            OwnerSwarm(swarm_entity),
            planned_visual_components(kind, &structure_sprites, placement_pos),
        ));
        pressure.set_ticks(*swarm_id, 0);
        if let Some(haul) = haul.as_deref_mut() {
            haul.restart_capacity_windows(*swarm_id);
        }
    }
}

/// Pick the next production target for every funded idle facility. Production
/// never scans stockpiles: the input hopper
/// is the only buffer it consumes from, so the three-leg chain
/// cannot be bypassed. Once Population Demand is covered, the facility idles.
///
/// Counts are scoped to the explicit owner so opponent and player populations
/// cannot leak into each other's shortage calculation.
///
/// Issue #38 / ADR-0004: counts now match the per-swarm
/// `SwarmId` rather than walking the swarm's `Children`,
/// because nanobots are top-level entities.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn production_facility_pick_target_system(
    tuning: Res<Tuning>,
    population_demand: Res<crate::nanobot::PopulationDemand>,
    nanobots: Query<(&NanobotType, &crate::nanobot::components::SwarmMember), With<Nanobot>>,
    swarms: Query<&SwarmId, With<Swarm>>,
    mut facility_queries: ParamSet<(
        Query<(&ProductionFacility, &OwnerSwarm, Option<&SupportCondition>)>,
        Query<(
            Entity,
            &mut ProductionFacility,
            &OwnerSwarm,
            Option<&SupportCondition>,
            &mut RestartCycles,
        )>,
    )>,
    mut ledger: ResMut<ResourceLedger>,
    (mut counters, mut starvation): (Option<ResMut<BattleCounters>>, MineralStarvationObservation),
    ids: Res<super::SimIds>,
) {
    let mut available_by_swarm = HashMap::<SwarmId, HashMap<NanobotType, u32>>::new();
    for swarm_id in &swarms {
        available_by_swarm.insert(
            *swarm_id,
            count_swarm_nanobots_by_type(*swarm_id, &nanobots),
        );
    }
    for (facility, owner, condition) in &facility_queries.p0() {
        if condition.is_some_and(|condition| !condition.is_operational()) {
            continue;
        }
        let Some(kind) = facility.current_target else {
            continue;
        };
        let Ok(owner_id) = swarms.get(owner.0).copied() else {
            continue;
        };
        *available_by_swarm
            .entry(owner_id)
            .or_insert_with(|| count_swarm_nanobots_by_type(owner_id, &nanobots))
            .entry(kind)
            .or_default() += 1;
    }

    // Each start counts towards what the next facility sees as wanted.
    let mut facilities = facility_queries.p1();
    for entity in ids.ordered(facilities.iter().map(|row| row.0)) {
        let Ok((_, mut facility, owner, condition, mut restart)) = facilities.get_mut(entity)
        else {
            continue;
        };
        if condition.is_some_and(|condition| !condition.is_operational()) {
            continue;
        }

        // Issue #38 / ADR-0004: the per-swarm count uses
        // the owner's `SwarmId` rather than walking
        // children, because nanobots are top-level
        // entities.
        let Ok(owner_id) = swarms.get(owner.0).copied() else {
            continue;
        };
        let counts = available_by_swarm
            .entry(owner_id)
            .or_insert_with(|| count_swarm_nanobots_by_type(owner_id, &nanobots));
        let target = population_demand.production_target(owner_id, counts);
        if let Some(kind) = target
            && (facility.next_target != target || restart.remaining.is_some())
        {
            let missing = NanobotType::ALL
                .into_iter()
                .map(|kind| {
                    population_demand
                        .desired_for(owner_id, kind)
                        .saturating_sub(counts.get(&kind).copied().unwrap_or_default())
                })
                .sum();
            restart.update(&facility, kind, tuning.production.cycle_cost(kind), missing);
        } else if target.is_none() && restart.remaining.is_some() {
            *restart = RestartCycles::default();
        }
        // Write only on change so haul projection is not invalidated every tick.
        if facility.next_target != target {
            facility.next_target = target;
        }
        if facility.current_target.is_some() {
            continue;
        }
        let Some(kind) = target else {
            continue;
        };
        let cost = tuning.production.cycle_cost(kind);
        if facility.input_amount < cost {
            ledger.record_mineral_starved_facility_tick(owner_id);
            if let Some(counters) = counters.as_deref_mut() {
                counters.record(owner_id, BattleEvent::MineralStarvedFacilityTick);
            }
            starvation.mark_stall(entity, owner_id, &facility, cost);
            continue;
        }
        facility.input_amount -= cost;
        ledger.consume_for(owner_id, facility.input_kind, cost);
        if let Some(counters) = counters.as_deref_mut() {
            counters.record(owner_id, BattleEvent::Consumed(cost));
        }
        facility.current_target = Some(kind);
        facility.progress = 0;
        if let Some(starts) = &mut restart.remaining {
            *starts -= 1;
        }
        *counts.entry(kind).or_default() += 1;
    }
    starvation.finish_tick();
}

/// Advance production and release finished output once a body-clear exterior cell
/// is free. Output retains its funded type and cycle until release or destruction.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn production_facility_work_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut tick: Local<u64>,
    generation: Option<Res<crate::session_lifecycle::SessionGeneration>>,
    mut previous_generation: Local<Option<u64>>,
    mut facilities: Query<(
        Entity,
        &mut ProductionFacility,
        &Transform,
        &OwnerSwarm,
        Option<&SupportCondition>,
        Option<&SimId>,
    )>,
    swarms: Query<&SwarmId, With<Swarm>>,
    nanobots: Query<&Transform, With<Nanobot>>,
    physical: crate::physical_world::PhysicalWorld,
    mut counters: Option<ResMut<BattleCounters>>,
) {
    use crate::navigation::{BODY_RADIUS, CELL_WIDTH, Obstacle};
    if let Some(generation) = generation.as_deref().map(|generation| generation.0)
        && *previous_generation != Some(generation)
    {
        *tick = 0;
        *previous_generation = Some(generation);
    }
    *tick = tick.saturating_add(1);
    let mut occupied: Vec<_> = nanobots.iter().map(|t| t.translation.truncate()).collect();
    let geometry = physical.snapshot();
    let mut ready = Vec::new();
    for (entity, mut facility, _, _, condition, identity) in &mut facilities {
        if condition.is_some_and(|c| !c.is_operational()) {
            continue;
        }
        let Some(kind) = facility.current_target else {
            continue;
        };
        let ticks = tuning.production.cycle_ticks(kind);
        facility.progress = facility.progress.saturating_add(1).min(ticks);
        if facility.progress < ticks {
            continue;
        }
        let finished = *facility.finished_at.get_or_insert(*tick);
        ready.push((finished, sim_key(entity, identity), entity));
    }
    ready.sort_unstable_by_key(|(finished, key, entity)| (*finished, *key, entity.to_bits()));
    for (_, _, entity) in ready {
        let Ok((_, mut facility, transform, owner, _, _)) = facilities.get_mut(entity) else {
            continue;
        };
        let Ok(swarm_id) = swarms.get(owner.0).copied() else {
            continue;
        };
        let shape = Obstacle::structure(transform);
        let Obstacle::Rectangle { center, half } = shape else {
            unreachable!()
        };
        let min = ((center - half) / CELL_WIDTH).floor().as_ivec2() - IVec2::ONE;
        let max = ((center + half) / CELL_WIDTH).ceil().as_ivec2();
        let mut exit = None;
        'cells: for y in min.y..=max.y {
            for x in min.x..=max.x {
                let position = (IVec2::new(x, y).as_vec2() + Vec2::splat(0.5)) * CELL_WIDTH;
                if !shape.admits_body(position) {
                    continue;
                }
                if geometry.can_occupy(position)
                    && occupied.iter().all(|other| {
                        position.distance_squared(*other) >= (2.0 * BODY_RADIUS).powi(2)
                    })
                {
                    exit = Some(position);
                    break 'cells;
                }
            }
        }
        let Some(position) = exit else {
            continue;
        };
        let target = facility
            .current_target
            .take()
            .expect("ready output retains its type");
        commands.spawn((
            NanobotBundle {
                nanobot: Nanobot {},
                nanobot_type: target,
                velocity: VelocityComponent::default(),
                ai_state: AiStateComponent::new(),
                health: Health::with_tuning(&tuning),
                swarm_member: SwarmMember::new(swarm_id),
            },
            Commitment::Idle,
            Transform::from_translation(position.extend(0.0)),
        ));
        if let Some(counters) = counters.as_deref_mut() {
            counters.record(swarm_id, BattleEvent::Birth);
        }
        occupied.push(position);
        facility.progress = 0;
        facility.finished_at = None;
    }
}

pub(crate) fn reconcile_production_tuning(world: &mut World, old: &Tuning, new: &Tuning) {
    let mut facilities = world.query::<&mut ProductionFacility>();
    for mut facility in facilities.iter_mut(world) {
        if old.production.input_capacity != new.production.input_capacity {
            facility.input_capacity = new.production.input_capacity;
        }
        let Some(kind) = facility.current_target else {
            continue;
        };
        let old_ticks = old.production.cycle_ticks(kind);
        let new_ticks = new.production.cycle_ticks(kind);
        if old_ticks != new_ticks {
            facility.progress = if facility.finished_at.is_some() || facility.progress >= old_ticks
            {
                new_ticks
            } else {
                crate::tuning::rescale_ticks(facility.progress, old_ticks, new_ticks)
                    .min(new_ticks.saturating_sub(1))
            };
        }
    }
    if old.production.pressure_ticks != new.production.pressure_ticks
        && let Some(mut pressure) = world.get_resource_mut::<ProductionPressure>()
    {
        for ticks in pressure.ticks_by_swarm.values_mut() {
            *ticks = if *ticks >= old.production.pressure_ticks {
                new.production.pressure_ticks
            } else {
                crate::tuning::rescale_ticks(
                    *ticks,
                    old.production.pressure_ticks,
                    new.production.pressure_ticks,
                )
                .min(new.production.pressure_ticks.saturating_sub(1))
            };
        }
    }
}

/// Produces Nanobots and plans facilities after movement settles.
pub struct ProductionPlugin;

impl Plugin for ProductionPlugin {
    fn build(&self, app: &mut App) {
        crate::nanobot::SimIdPlugin::ensure(app);
        app.init_resource::<Tuning>()
            .init_resource::<ProductionPressure>()
            .init_resource::<ExpansionHistory>()
            .init_resource::<FacilityClaimTimes>()
            .add_systems(
                FixedUpdate,
                (facility_lead_time_system, facility_delivery_window_system)
                    .chain()
                    .after(crate::nanobot::RegionalAllocationSet::Invalidate)
                    .after(production_facility_pick_target_system)
                    .before(crate::nanobot::RegionalAllocationSet::Acquire)
                    .run_if(crate::nanobot::allocation::allocation_tick_due),
            )
            .add_systems(
                FixedUpdate,
                (
                    production_facility_pick_target_system
                        .before(crate::nanobot::RegionalAllocationSet::Acquire),
                    production_facility_work_system
                        .after_ignore_deferred(facility_delivery_window_system)
                        .before_ignore_deferred(crate::nanobot::RegionalAllocationSet::Acquire),
                    observe_expansion_supply
                        .after(super::gather::worker_gather_delivery_system)
                        .after(super::haul::hauler_delivery_system)
                        .after(super::RegionalAllocationSet::Acquire),
                    production_facility_auto_creation_system
                        .before(crate::nanobot::planned::sink_stockpile_demand_system),
                )
                    .chain()
                    .after(crate::nanobot::NanobotSimulationSet::Movement),
            );
    }
}

/// Weight of each new delivery in a facility's measured lead time.
const LEAD_TIME_SMOOTHING: f32 = 0.2;

/// Fixed ticks for one delivery from a pickup `pickup_distance` away, before
/// any delivery has been measured: the trip to the pickup, loading a full
/// load, and the trip back.
pub fn estimated_lead_ticks(
    logistics: &crate::tuning::LogisticsTuning,
    pickup_distance: f32,
) -> f32 {
    let carry = logistics.hauler_carry_capacity.max(1);
    let loading = (carry * logistics.material_work_ticks) as f32;
    let travel = 2.0 * pickup_distance.max(0.0) / logistics.bot_speed;
    loading + travel
}

/// Minerals a facility consumes during `lead_ticks`, rounded up to whole
/// Hauler loads: it consumes one cycle's cost per production cycle while a
/// delivery is under way (Little's law).
pub fn window_for_lead(tuning: &Tuning, kind: NanobotType, lead_ticks: f32) -> u32 {
    let carry = tuning.logistics.hauler_carry_capacity.max(1);
    let per_tick = tuning.production.cycle_cost(kind) as f32
        / tuning.production.cycle_ticks(kind).max(1) as f32;
    let loads = (per_tick * lead_ticks.max(0.0) / carry as f32).ceil() as u32;
    loads.saturating_mul(carry)
}

/// Delivery window for an unmeasured facility whose nearest stocked pickup is
/// `pickup_distance` away.
pub fn delivery_window(tuning: &Tuning, kind: NanobotType, pickup_distance: f32) -> u32 {
    window_for_lead(
        tuning,
        kind,
        estimated_lead_ticks(&tuning.logistics, pickup_distance),
    )
}

/// Facility claims Haulers hold, by Hauler, with the allocation tick each was
/// first seen; kept until the claim ends.
#[derive(Debug, Default, Resource)]
pub struct FacilityClaimTimes {
    claims: HashMap<Entity, ClaimTime>,
}

impl FacilityClaimTimes {
    /// When `hauler`'s claim was first seen, and whether it has arrived since.
    pub(crate) fn claim_of(&self, hauler: Entity) -> Option<(u64, bool)> {
        self.claims
            .get(&hauler)
            .map(|claim| (claim.claimed_at, claim.arrived))
    }
}

#[derive(Debug, Clone, Copy)]
struct ClaimTime {
    facility: Entity,
    claimed_at: u64,
    arrived: bool,
}

/// Time each Hauler's facility claim from when it is first seen until the
/// Hauler stands at the facility with its load, and fold it into the
/// facility's measured lead time. Time spent waiting for hopper room after
/// arriving is excluded, so a facility that cannot consume faster does not
/// read as far away. Runs on the allocation cadence, when claims are made.
#[allow(clippy::type_complexity)]
pub fn facility_lead_time_system(
    clock: Res<crate::nanobot::AllocationClock>,
    mut times: ResMut<FacilityClaimTimes>,
    haulers: Query<
        (
            Entity,
            &Transform,
            &crate::nanobot::LogisticsReservation,
            Option<&crate::nanobot::Cargo>,
            Has<crate::nanobot::DirectMovementComponent>,
        ),
        With<crate::nanobot::HaulerAssignment>,
    >,
    mut facilities: Query<(
        &mut ProductionFacility,
        &Transform,
        Option<&SupportCondition>,
    )>,
    ids: Res<super::SimIds>,
) {
    let now = clock.tick();
    let fixed_ticks_per_period =
        crate::nanobot::ALLOCATION_TICK_PERIOD.as_secs_f32() * crate::SIMULATION_HZ as f32;
    let mut live = std::collections::HashSet::new();
    // Two arrivals at one facility fold into its average one after the other.
    for hauler in ids.ordered(haulers.iter().map(|row| row.0)) {
        let Ok((_, transform, reservation, cargo, moving)) = haulers.get(hauler) else {
            continue;
        };
        let Ok((mut facility, facility_transform, condition)) =
            facilities.get_mut(reservation.destination)
        else {
            continue;
        };
        if condition.is_some_and(|condition| !condition.is_operational()) {
            continue;
        }
        live.insert(hauler);
        let fresh = ClaimTime {
            facility: reservation.destination,
            claimed_at: now,
            arrived: false,
        };
        let time = times.claims.entry(hauler).or_insert(fresh);
        if time.facility != reservation.destination {
            *time = fresh;
        }
        let loaded = cargo.is_some_and(|cargo| cargo.amount > 0);
        if time.arrived
            || moving
            || !loaded
            || !crate::nanobot::InteractionRegion::structure(facility_transform)
                .contains(transform.translation.truncate())
        {
            continue;
        }
        time.arrived = true;
        // Claims are made after this system runs, so each was first seen one
        // period after it was made.
        let lead = (now - time.claimed_at + 1) as f32 * fixed_ticks_per_period;
        facility.measured_lead_ticks = Some(facility.measured_lead_ticks.map_or(lead, |average| {
            average + LEAD_TIME_SMOOTHING * (lead - average)
        }));
    }
    times.claims.retain(|hauler, _| live.contains(hauler));
}

/// Size each busy facility's delivery window from its measured lead time, or
/// before any delivery is measured, from its nearest stocked Source or Sink
/// Stockpile of the same owner. Runs on the allocation cadence, since only
/// claims read it. The window never shrinks below what Haulers already
/// claimed, so a pickup emptying or restocking nearby cannot revoke a delivery
/// in flight; Hauler
/// claims are summed only when some window would shrink.
#[allow(clippy::type_complexity)]
pub fn facility_delivery_window_system(
    tuning: Res<Tuning>,
    mut facilities: Query<(
        Entity,
        &mut ProductionFacility,
        &Transform,
        &OwnerSwarm,
        Option<&SupportCondition>,
    )>,
    pickups: Query<(
        &Stockpile,
        &Transform,
        Option<&OwnerSwarm>,
        Option<&SupportCondition>,
    )>,
    reservations: Query<
        &crate::nanobot::LogisticsReservation,
        With<crate::nanobot::HaulerAssignment>,
    >,
) {
    let mut claimed: Option<HashMap<Entity, u32>> = None;
    for (entity, mut facility, transform, owner, condition) in &mut facilities {
        if condition.is_some_and(|condition| !condition.is_operational()) {
            continue;
        }
        let Some(kind) = facility.next_target.or(facility.current_target) else {
            continue;
        };
        let position = transform.translation.truncate();
        let nearest = pickups
            .iter()
            .filter(|(stockpile, _, pickup_owner, condition)| {
                stockpile.amount > 0
                    && pickup_owner.is_some_and(|pickup_owner| pickup_owner.0 == owner.0)
                    && condition.is_none_or(|condition| condition.is_operational())
            })
            .map(|(_, pickup, ..)| pickup.translation.truncate().distance(position))
            .min_by(f32::total_cmp);
        let derived = facility
            .measured_lead_ticks
            .or_else(|| nearest.map(|distance| estimated_lead_ticks(&tuning.logistics, distance)))
            .map_or(0, |lead| window_for_lead(&tuning, kind, lead));
        let window = if derived >= facility.queued_space {
            derived
        } else {
            let claimed = claimed.get_or_insert_with(|| {
                let mut claimed = HashMap::<Entity, u32>::new();
                for reservation in &reservations {
                    *claimed.entry(reservation.destination).or_default() +=
                        reservation.destination_remaining;
                }
                claimed
            });
            let held = (facility.input_amount + claimed.get(&entity).copied().unwrap_or_default())
                .saturating_sub(facility.input_capacity);
            derived.max(held)
        };
        if facility.queued_space != window {
            facility.queued_space = window;
        }
    }
}

#[cfg(test)]
mod tests {
    //! Pure-helper unit tests. End-to-end behaviour lives in the production
    //! facility behavior tests.

    use super::*;

    #[test]
    fn production_facility_starts_idle() {
        let f = ProductionFacility::new();
        assert!(!f.is_busy(&Tuning::default().production));
        assert_eq!(f.progress, 0);
        assert_eq!(f.current_target, None);
    }

    #[test]
    fn claimable_capacity_queues_space_only_when_a_cycle_will_start() {
        let tuning = Tuning::default();
        let queued = tuning.production.cost_per_bot;
        let mut f = ProductionFacility::new();
        assert_eq!(f.claimable_capacity(&tuning), f.input_capacity);
        f.next_target = Some(NanobotType::Worker);
        assert_eq!(f.claimable_capacity(&tuning), f.input_capacity + queued);
        f.next_target = None;
        f.current_target = Some(NanobotType::Worker);
        assert_eq!(f.claimable_capacity(&tuning), f.input_capacity + queued);
    }

    fn balance_tuning() -> Tuning {
        let mut tuning = Tuning::default();
        tuning.production.cost_per_bot = 5;
        tuning.production.ticks_per_bot = 120;
        tuning.logistics.hauler_carry_capacity = 10;
        tuning.logistics.material_work_ticks = 24;
        tuning.logistics.bot_speed = 5.0;
        tuning
    }

    #[test]
    fn delivery_window_covers_consumption_during_the_lead_time() {
        let tuning = balance_tuning();
        // 240 ticks loading + 240 ticks travel at 5/120 per tick = 20.
        assert_eq!(delivery_window(&tuning, NanobotType::Worker, 600.0), 20);
        // 240 + 600 ticks = 35 minerals, rounded up to four loads.
        assert_eq!(delivery_window(&tuning, NanobotType::Worker, 1_500.0), 40);
        // Loading alone takes 240 ticks: ten minerals, one load.
        assert_eq!(delivery_window(&tuning, NanobotType::Worker, 0.0), 10);
    }

    #[test]
    fn claimable_space_queues_at_least_one_cycle() {
        let tuning = balance_tuning();
        let mut f = ProductionFacility::with_tuning(&tuning);
        f.current_target = Some(NanobotType::Worker);
        assert_eq!(f.claimable_capacity(&tuning), f.input_capacity + 5);
        f.queued_space = 30;
        assert_eq!(f.claimable_capacity(&tuning), f.input_capacity + 30);
    }

    #[test]
    fn production_facility_is_busy_with_target() {
        let mut f = ProductionFacility::new();
        f.current_target = Some(NanobotType::Worker);
        assert!(f.is_busy(&Tuning::default().production));
    }

    #[test]
    fn production_progress_percent_reports_zero_when_idle() {
        let f = ProductionFacility::new();
        assert_eq!(
            production_progress_percent(&f, &Tuning::default().production),
            0
        );
    }

    #[test]
    fn production_progress_percent_scales_with_progress() {
        let mut f = ProductionFacility::new();
        f.current_target = Some(NanobotType::Worker);
        f.progress = 0;
        assert_eq!(
            production_progress_percent(&f, &Tuning::default().production),
            0
        );
        f.progress = Tuning::default().production.ticks_per_bot * 2 / 5;
        assert_eq!(
            production_progress_percent(&f, &Tuning::default().production),
            40
        );
        f.progress = Tuning::default().production.ticks_per_bot;
        assert_eq!(
            production_progress_percent(&f, &Tuning::default().production),
            100
        );
        // Defensive: progress over the budget must not
        // report >100%.
        f.progress = Tuning::default().production.ticks_per_bot + 5;
        assert_eq!(
            production_progress_percent(&f, &Tuning::default().production),
            100
        );
    }
}
