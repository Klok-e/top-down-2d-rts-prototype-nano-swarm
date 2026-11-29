//! Read-only world observation and owner-scoped application of strategic intent.

mod mine_pressure;
mod mines;

use bevy::prelude::*;
use mine_pressure::MinePressureHistory;
use mines::MineHistory;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
};

use crate::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Cargo, Charge, Charger, ChargerAssignment, ChargerProgress, ChargerServiceReservation,
        ClearingEvacuation, Commitment, DefenderDisengagement, DefenderEngagements,
        DefenderResponse, DefenderRout, DefenderStagingAssignments, DirectMovementComponent,
        DropOffArea, ExtractProgress, GatherAssignment, GatherQuotas, HAUL_WINDOW_TICKS,
        HaulQuotas, HaulerAssignment, HaulerLoading, Health, InteractionRegion,
        LogisticsReservation, MaintenanceAssignment, MaintenanceProgress, MatchOutcome, Nanobot,
        NanobotType, OwnerSwarm, PlannedKind, PlannedStructure, PlannedStructureClaim,
        PopulationDemand, ProductionFacility, RegionalAllocationSet, ResolvedCombatFact,
        ReturningToStockpile, SOURCE_STOCKPILE_PLACEMENT_COUNT, Structure, Swarm, SwarmId,
        SwarmMember, WorkBlocked,
        charger_service::{ChargerService, ServiceForecast},
        construction_access::ConstructionAccess,
        effective_attack, find_deposit_source_stockpile_placement, footprint_intent_cells,
        gather_worker_slots,
    },
    navigation::{AccessStatus, Navigation, Obstacle, RouteGoal, RouteOutcome},
    reachability::{IntentWriteAction, SwarmReachabilityMap, apply_reachable_intent},
    resources::{
        ResourceDeposit, ResourceKind, ResourceLedger, SinkUpkeep, Stockpile, StockpileRole,
        buffered_minerals,
    },
    strategic_controller::{
        BotState, BuildFootprint, ChargerSupport, Controller, DefenderDuty, DepositState,
        EconomyObservation, FrontlineSupport, GameState, IntentEditAction, MineObservationAt,
        SourceCheck, StructureKind, StructureState, SupplyState, SwarmState,
    },
    terrain::RockFormation,
};

#[derive(Component, Debug)]
pub struct StrategicController {
    planner: Controller,
}

impl StrategicController {
    pub fn new(owner: SwarmId) -> Self {
        Self {
            planner: Controller::new(owner),
        }
    }

    pub fn owner(&self) -> SwarmId {
        self.planner.owner()
    }
}

pub struct StrategicControllerPlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StrategicControllerSet;

impl Plugin for StrategicControllerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::tuning::Tuning>()
            .init_resource::<ControllerTelemetry>()
            .add_message::<ResolvedCombatFact>()
            .add_systems(
                FixedUpdate,
                strategic_intent_system
                    .in_set(StrategicControllerSet)
                    .after(crate::nanobot::NanobotSimulationSet::Movement)
                    .before(RegionalAllocationSet::Project)
                    .run_if(resource_exists::<SwarmReachabilityMap>),
            );
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ControllerProfile {
    pub reviews: u64,
    pub intent_edits: u64,
    #[serde(default)]
    pub defend_erased: u64,
    pub work_units: u64,
    pub last_explanation: String,
}

#[derive(Resource, Default)]
pub struct ControllerTelemetry {
    profiles: BTreeMap<u32, ControllerProfile>,
}

impl ControllerTelemetry {
    pub fn profiles(&self) -> BTreeMap<u32, ControllerProfile> {
        self.profiles.clone()
    }

    fn record_review(
        &mut self,
        owner: u32,
        intent_edits: usize,
        work_units: usize,
        explanation: String,
    ) {
        let profile = self.profiles.entry(owner).or_default();
        profile.reviews += 1;
        profile.intent_edits += intent_edits as u64;
        profile.work_units += work_units as u64;
        profile.last_explanation = explanation;
    }
}

#[derive(Default)]
struct StrategicRouteCache {
    revision: u64,
    results: VecDeque<(Vec2, RouteGoal, RouteOutcome)>,
}

impl StrategicRouteCache {
    /// Adopt a new navigation revision, keeping only found routes whose whole path is still
    /// movement-clear. A kept route may be longer than a fresh search would find; unreachable
    /// outcomes could have been invalidated by removed obstacles, so they are dropped.
    fn revalidate(&mut self, navigation: &Navigation) {
        self.revision = navigation.revision();
        self.results.retain(|(start, _, outcome)| match outcome {
            RouteOutcome::Found(route) => route.still_clear(navigation, *start),
            RouteOutcome::Unreachable => false,
        });
    }

    fn query(
        &mut self,
        navigation: &Navigation,
        start: Vec2,
        goal: RouteGoal,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<RouteOutcome> {
        const CACHE_LIMIT: usize = 64;
        for (cached_start, cached_goal, outcome) in &self.results {
            if !allow_work() {
                return None;
            }
            if *cached_start == start && *cached_goal == goal {
                return Some(outcome.clone());
            }
        }
        let outcome = navigation.route_without_paint(start, goal, allow_work)?;
        if self.results.len() == CACHE_LIMIT {
            self.results.pop_front();
        }
        self.results.push_back((start, goal, outcome.clone()));
        Some(outcome)
    }
}

#[derive(Default)]
struct MineralFlowHistory {
    samples: VecDeque<(u64, u64)>,
}

impl MineralFlowHistory {
    fn per_second(&mut self, tick: u64, total: u64, window_ticks: u64, min_seconds: f32) -> f32 {
        const TICKS_PER_SECOND: u64 = crate::SIMULATION_HZ as u64;

        if self
            .samples
            .back()
            .is_some_and(|&(previous_tick, previous_total)| {
                tick < previous_tick || total < previous_total
            })
        {
            self.samples.clear();
        }
        if self.samples.back().is_none_or(|&(previous_tick, _)| {
            tick.saturating_sub(previous_tick) >= TICKS_PER_SECOND
        }) {
            self.samples.push_back((tick, total));
        }
        while self.samples.len() > 1 && tick.saturating_sub(self.samples[1].0) >= window_ticks {
            self.samples.pop_front();
        }

        let (start, start_total) = self.samples[0];
        let elapsed_seconds = (tick - start) as f32 / TICKS_PER_SECOND as f32;
        (total - start_total) as f32 / elapsed_seconds.max(min_seconds)
    }
}

#[derive(Default)]
struct SwarmMineralFlows {
    extraction: MineralFlowHistory,
    delivery: MineralFlowHistory,
}

#[derive(Default)]
struct StrategicObservations {
    routes: StrategicRouteCache,
    previous_positions: HashMap<Entity, Vec2>,
    last_charger: HashMap<Entity, Entity>,
    mines: HashMap<(SwarmId, Entity), MineHistory>,
    active_workers: HashMap<(SwarmId, Entity), u32>,
    unladen_gatherers: HashMap<(SwarmId, Entity), u32>,
    mine_pressure: MinePressureHistory,
    low_reserve_since: BTreeMap<SwarmId, u64>,
}

#[derive(Clone, Copy)]
struct SourceObservation {
    id: Entity,
    owner: Option<SwarmId>,
    position: Vec2,
    interaction: InteractionRegion,
    room: u32,
    capacity: u32,
    operational: bool,
    planned: bool,
    gather_footprint: Option<(Vec2, Vec2)>,
}

#[derive(Default, Clone, Copy)]
struct MineralBuffers {
    banked_minerals: u32,
    idle_full_production: bool,
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn strategic_intent_system(
    tuning: Res<crate::tuning::Tuning>,
    mut controllers: Query<(Entity, &SwarmId, &mut StrategicController)>,
    swarms: Query<(Entity, &SwarmId, Option<&Transform>), With<Swarm>>,
    bots: Query<
        (
            Entity,
            &SwarmMember,
            &NanobotType,
            &Transform,
            &Health,
            Option<&Charge>,
            Option<&Cargo>,
            (
                Option<&GatherAssignment>,
                Option<&LogisticsReservation>,
                Has<ExtractProgress>,
                Has<ReturningToStockpile>,
                Has<DirectMovementComponent>,
                Has<WorkBlocked>,
            ),
            (
                Has<PlannedStructureClaim>,
                (Has<MaintenanceAssignment>, Has<MaintenanceProgress>),
                Has<HaulerAssignment>,
                Has<HaulerLoading>,
            ),
            (
                Option<&Commitment>,
                Option<&ChargerAssignment>,
                Option<&ChargerProgress>,
                Has<DefenderDisengagement>,
                Has<DefenderRout>,
                Has<ClearingEvacuation>,
                Option<&DefenderResponse>,
            ),
        ),
        With<Nanobot>,
    >,
    structures: Query<
        (
            Entity,
            Option<&Transform>,
            Option<&OwnerSwarm>,
            Option<&Structure>,
            Option<&ProductionFacility>,
            Option<&Stockpile>,
            Option<&StockpileRole>,
            Option<&Charger>,
            Option<&PlannedStructure>,
            Option<&SinkUpkeep>,
            Option<&ChargerServiceReservation>,
        ),
        Or<(
            With<Structure>,
            With<ProductionFacility>,
            With<Stockpile>,
            With<Charger>,
            With<PlannedStructure>,
        )>,
    >,
    deposits: Query<(Entity, &Transform, &ResourceDeposit, Option<&OwnerSwarm>)>,
    rocks: Query<(&RockFormation, &Transform)>,
    ledger: Res<ResourceLedger>,
    mut grid: ResMut<IntentGrid>,
    reachability: Res<SwarmReachabilityMap>,
    (navigation, staging_assignments, construction, charger_service, engagements): (
        Res<Navigation>,
        Option<Res<DefenderStagingAssignments>>,
        ConstructionAccess,
        ChargerService,
        Option<Res<DefenderEngagements>>,
    ),
    (time, mut combat): (Res<Time<Fixed>>, MessageReader<ResolvedCombatFact>),
    economy: (
        Option<Res<MatchOutcome>>,
        Option<Res<GatherQuotas>>,
        Option<Res<HaulQuotas>>,
        Option<Res<PopulationDemand>>,
    ),
    mut telemetry: ResMut<ControllerTelemetry>,
    mut observations: Local<StrategicObservations>,
    mut mineral_flows: Local<BTreeMap<Entity, SwarmMineralFlows>>,
) {
    let (outcome, gather_quotas, haul_quotas, population_demand) = economy;
    if controllers.is_empty()
        || outcome
            .as_deref()
            .is_some_and(|outcome| *outcome != MatchOutcome::InProgress)
    {
        combat.clear();
        observations.mine_pressure = MinePressureHistory::default();
        return;
    }
    let StrategicObservations {
        routes,
        previous_positions,
        last_charger,
        mines,
        active_workers,
        unladen_gatherers,
        mine_pressure,
        low_reserve_since,
    } = &mut *observations;
    let owners: BTreeMap<_, _> = swarms.iter().map(|(entity, id, _)| (entity, *id)).collect();
    let tick = (time.elapsed_secs_f64() * crate::SIMULATION_HZ).round() as u64;
    if mine_pressure.begin_tick(&owners, tick) {
        combat.clear();
    }
    for fact in combat.read() {
        if let ResolvedCombatFact::Hit(hit) = fact {
            mine_pressure.record_hit(tick, *hit);
        }
    }
    mine_pressure.clear_links();
    mineral_flows.retain(|entity, _| owners.contains_key(entity));
    previous_positions.retain(|entity, _| bots.get(*entity).is_ok());
    active_workers.clear();
    unladen_gatherers.clear();
    let mut supply = BTreeMap::<SwarmId, EconomyObservation>::new();
    let mut reserved_room = HashMap::<Entity, u32>::new();
    last_charger.retain(|bot, charger| bots.contains(*bot) && structures.contains(*charger));
    let mut rotating = HashSet::new();
    let mut bot_states: Vec<_> = bots
        .iter()
        .map(
            |(
                entity,
                owner,
                kind,
                transform,
                health,
                charge,
                cargo,
                gathering,
                (building, maintaining, hauling, loading),
                (
                    commitment,
                    assigned_charger,
                    charging,
                    disengaging,
                    routing,
                    evacuating,
                    response,
                ),
            )| {
                let (assignment, reservation, extracting, returning, moving, blocked) = gathering;
                if let Some(reservation) = reservation.filter(|r| r.destination_remaining > 0) {
                    let room = reserved_room.entry(reservation.destination).or_default();
                    *room = room.saturating_add(reservation.destination_remaining);
                }
                if *kind == NanobotType::Worker
                    && health.current > 0
                    && !returning
                    && cargo.is_none_or(|cargo| cargo.amount == 0)
                    && let Some(assignment) = assignment
                {
                    *unladen_gatherers
                        .entry((owner.0, assignment.deposit))
                        .or_default() += 1;
                }
                if *kind == NanobotType::Worker && health.current > 0 && !blocked {
                    let deposit = if returning && cargo.is_some_and(|cargo| cargo.amount > 0) {
                        reservation.map(|reservation| reservation.source)
                    } else if extracting || moving {
                        assignment.map(|assignment| assignment.deposit)
                    } else {
                        None
                    };
                    if let Some(deposit) = deposit.filter(|&deposit| deposits.contains(deposit)) {
                        *active_workers.entry((owner.0, deposit)).or_default() += 1;
                        mine_pressure.link_mine_work(entity, deposit);
                        if let Some(reservation) = reservation.filter(|r| r.source == deposit) {
                            mine_pressure.link_mine_work(reservation.destination, deposit);
                        }
                    }
                }
                if health.current > 0 {
                    let loaded = cargo.is_some_and(|cargo| cargo.amount > 0);
                    match kind {
                        NanobotType::Worker if building || maintaining.0 || maintaining.1 => {
                            supply.entry(owner.0).or_default().upkeep_workers += 1;
                        }
                        NanobotType::Hauler if hauling || loading || loaded => {
                            supply.entry(owner.0).or_default().committed_haulers += 1;
                        }
                        _ => {}
                    }
                }
                if health.current > 0
                    && let Some(charger) = assigned_charger
                        .map(|assignment| assignment.charger)
                        .or_else(|| charging.map(|progress| progress.charger))
                {
                    last_charger.insert(entity, charger);
                    rotating.insert(charger);
                }
                let position = transform.translation.truncate();
                if *kind == NanobotType::Defender
                    && health.current > 0
                    && effective_attack(charge.map_or(0.0, |charge| charge.current), &tuning) > 0.0
                {
                    mine_pressure.record_defender(entity, owner.0, position);
                }
                let previous = previous_positions
                    .insert(entity, position)
                    .unwrap_or(position);
                let defender_duty = if *kind != NanobotType::Defender {
                    DefenderDuty::Available
                } else if commitment.is_some_and(|task| *task != Commitment::Idle)
                    || assigned_charger.is_some()
                    || charging.is_some()
                    || disengaging
                    || routing
                    || evacuating
                {
                    DefenderDuty::Unavailable
                } else if let Some(response) = response {
                    let response_position =
                        bots.get(response.target)
                            .ok()
                            .map(|(_, _, _, transform, ..)| transform.translation.truncate())
                            .or_else(|| {
                                structures.get(response.target).ok().and_then(
                                    |(_, transform, ..)| {
                                        transform.map(|transform| transform.translation.truncate())
                                    },
                                )
                            });
                    response_position.map_or(DefenderDuty::Available, DefenderDuty::RespondingTo)
                } else {
                    staging_assignments
                        .as_ref()
                        .and_then(|assignments| assignments.destination(entity))
                        .map_or(DefenderDuty::Available, DefenderDuty::StagingAt)
                };
                BotState {
                    id: entity.to_bits(),
                    owner: owner.0,
                    kind: *kind,
                    position,
                    health: health.current,
                    max_health: health.max,
                    charge: charge.map_or(0.0, |c| c.current),
                    max_charge: charge.map_or(0.0, |c| c.max),
                    cargo: cargo.map_or(0, |c| c.amount),
                    displacement: position - previous,
                    defender_duty,
                }
            },
        )
        .collect();
    for &key in active_workers.keys() {
        mines.entry(key).or_default();
    }
    mines.retain(|&(owner, deposit), history| {
        let Ok((_, _, _, exclusive)) = deposits.get(deposit) else {
            return false;
        };
        if !swarm_exists(&owners, owner, exclusive) {
            return false;
        }
        let workers = active_workers.get(&(owner, deposit)).copied().unwrap_or(0);
        history.observe(tick, workers, ledger.worker_deliveries_for(owner, deposit));
        true
    });
    bot_states.sort_by_key(|bot| bot.id);
    low_reserve_since.retain(|owner, _| {
        gather_quotas
            .as_ref()
            .is_some_and(|quotas| quotas.economy(*owner).is_some())
    });
    for (entity, &owner, _) in &swarms {
        let entry = supply.entry(owner).or_default();
        entry.delivered_per_second = mineral_flows
            .entry(entity)
            .or_default()
            .delivery
            .per_second(
                tick,
                ledger.delivered_minerals_for(owner),
                HAUL_WINDOW_TICKS,
                HAUL_WINDOW_TICKS as f32 / crate::SIMULATION_HZ as f32,
            );
        let Some(gather) = gather_quotas
            .as_ref()
            .and_then(|quotas| quotas.economy(owner))
        else {
            continue;
        };
        entry.gather = gather;
        entry.haul = haul_quotas
            .as_ref()
            .and_then(|quotas| quotas.economy(owner));
        if let Some(demand) = &population_demand {
            let upkeep = demand
                .desired_for(owner, NanobotType::Worker)
                .saturating_sub(gather.gather_quota);
            entry.upkeep_workers = entry.upkeep_workers.max(upkeep);
        }
        if gather.spending_capacity > 0.0
            && (gather.reserve_target == 0 || gather.reserve_stock < gather.reserve_target)
        {
            let since = low_reserve_since.entry(owner).or_insert(tick);
            entry.low_reserve_ticks = tick.saturating_sub(*since);
        } else {
            low_reserve_since.remove(&owner);
        }
    }
    let mut economies = BTreeMap::<SwarmId, MineralBuffers>::new();
    let mut sources = Vec::new();
    let mut build_footprints = Vec::new();
    let mut charger_support = Vec::new();
    let mut charger_users = HashMap::<Entity, Vec<u64>>::new();
    for (&bot, &charger) in last_charger.iter() {
        charger_users
            .entry(charger)
            .or_default()
            .push(bot.to_bits());
    }
    let mut structure_states: Vec<_> = structures
        .iter()
        .filter_map(
            |(
                entity,
                transform,
                owner,
                condition,
                facility,
                stockpile,
                role,
                charger,
                plan,
                upkeep,
                reservation,
            )| {
                let owner = match owner {
                    Some(owner) => Some(*owners.get(&owner.0)?),
                    None => None,
                };
                let kind = if plan.is_some() {
                    StructureKind::Planned
                } else if facility.is_some() {
                    StructureKind::Facility
                } else if charger.is_some() {
                    StructureKind::Charger
                } else if stockpile.is_some() {
                    if role == Some(&StockpileRole::Sink) {
                        StructureKind::Sink
                    } else {
                        StructureKind::Source
                    }
                } else {
                    StructureKind::Other
                };
                let minerals = buffered_minerals(facility, stockpile, charger);
                let operational = transform.is_some()
                    && plan.is_none()
                    && condition.is_none_or(Structure::is_operational);
                let stockpile_source = stockpile.filter(|stockpile| {
                    kind == StructureKind::Source
                        && stockpile.kind == ResourceKind::Minerals
                        && stockpile.capacity > 0
                });
                if let Some(transform) = transform
                    && (stockpile_source.is_some()
                        || plan.is_some_and(|plan| plan.kind == PlannedKind::SourceStockpile))
                {
                    sources.push(SourceObservation {
                        id: entity,
                        owner,
                        position: transform.translation.truncate(),
                        interaction: InteractionRegion::structure(transform),
                        room: stockpile_source.map_or(0, Stockpile::free_space),
                        capacity: stockpile_source.map_or(0, |stockpile| stockpile.capacity),
                        operational,
                        planned: plan.is_some(),
                        gather_footprint: (owner.is_some()
                            && (condition.is_some() || plan.is_some()))
                        .then(|| Obstacle::structure(transform).bounds()),
                    });
                }
                let owner = owner?;
                let health = condition.map_or(tuning.construction.max_health, |c| c.health);
                let planned = plan.is_some_and(|plan| plan.kind == PlannedKind::Charger);
                if let Some(transform) = transform
                    && health > 0
                    && (planned || charger.is_some())
                {
                    let (center, half) = Obstacle::structure(transform).bounds();
                    charger_support.push(ChargerSupport {
                        region: InteractionRegion::structure(transform),
                        owner,
                        id: entity.to_bits(),
                        center,
                        half,
                        planned,
                        stocked: charger.is_some_and(|c| {
                            crate::nanobot::charger_can_serve_in_owned_zone(
                                c, owner, condition, &grid,
                            )
                        }),
                        pending: reservation.is_some_and(|r| r.is_pending(&time)),
                        promised: reservation.map_or_else(Vec::new, |r| r.defenders().to_vec()),
                        users: charger_users.remove(&entity).unwrap_or_default(),
                        rotating: rotating.contains(&entity),
                    });
                }
                let needs_build = match kind {
                    StructureKind::Planned => plan.is_some_and(|plan| {
                        plan.kind.placement_intent() == crate::intent::IntentKind::Build
                    }),
                    StructureKind::Facility => true,
                    StructureKind::Sink => {
                        SinkUpkeep::paid(upkeep)
                            || stockpile.is_some_and(|stockpile| stockpile.amount > 0)
                    }
                    _ => false,
                };
                if let Some(transform) = transform
                    && health > 0
                    && needs_build
                {
                    let (center, half) = Obstacle::structure(transform).bounds();
                    build_footprints.push(BuildFootprint {
                        owner,
                        center,
                        half,
                    });
                }
                if operational {
                    let economy = economies.entry(owner).or_default();
                    economy.banked_minerals = economy.banked_minerals.saturating_add(minerals);
                    economy.idle_full_production |= facility.is_some_and(|facility| {
                        facility.current_target.is_none()
                            && facility.finished_at.is_none()
                            && facility.input_amount >= facility.input_capacity
                            && facility.input_amount >= tuning.production.cost_per_bot
                    });
                }
                Some(StructureState {
                    id: entity.to_bits(),
                    owner,
                    position: transform.map(|transform| transform.translation.truncate()),
                    kind,
                    operational,
                    health,
                    max_health: tuning.construction.max_health,
                    minerals,
                })
            },
        )
        .collect();
    structure_states.sort_by_key(|structure| structure.id);
    sources.sort_by_key(|source| source.id.to_bits());
    for (owner, buffers) in &economies {
        supply.entry(*owner).or_default().idle_full_production = buffers.idle_full_production;
    }
    let mut swarm_states: Vec<_> = swarms
        .iter()
        .map(|(entity, id, position)| {
            let economy = economies.get(id).copied().unwrap_or_default();
            SwarmState {
                id: *id,
                home: position.map_or(Vec2::ZERO, |t| t.translation.truncate()),
                minerals: economy.banked_minerals,
                mineral_income_per_second: mineral_flows
                    .entry(entity)
                    .or_default()
                    .extraction
                    .per_second(
                        tick,
                        ledger.extracted_minerals_for(*id),
                        8 * crate::SIMULATION_HZ as u64,
                        1.0,
                    ),
            }
        })
        .collect();
    swarm_states.sort_by_key(|swarm| swarm.id);
    let mut deposit_states: Vec<_> = deposits
        .iter()
        .filter_map(|(entity, transform, deposit, owner)| {
            let owner = match owner {
                Some(owner) => Some(*owners.get(&owner.0)?),
                None => None,
            };
            Some(DepositState {
                id: entity.to_bits(),
                owner,
                position: transform.translation.truncate(),
                amount: deposit.amount,
                radius: deposit.radius,
            })
        })
        .collect();
    deposit_states.sort_by_key(|deposit| deposit.id);
    let retained_mines = controllers.iter().flat_map(|(_, owner, controller)| {
        controller
            .planner
            .retained_mine_cells()
            .map(move |(id, cells)| (*owner, id, cells))
    });
    mine_pressure.update_presence(tick, retained_mines, &deposit_states, &tuning);
    let terrain: Vec<_> = rocks
        .iter()
        .map(|(rock, transform)| rock.obstacle(transform))
        .collect();
    if reachability.is_changed() {
        routes.revision = navigation.revision();
        routes.results.clear();
    } else if routes.revision != navigation.revision() {
        routes.revalidate(&navigation);
    }
    let routes = RefCell::new(routes);
    let route_query = |start, goal, allow_work: &mut dyn FnMut() -> bool| {
        routes
            .borrow_mut()
            .query(&navigation, start, goal, allow_work)
    };
    let source_placement_obstacles = std::cell::OnceCell::new();
    let source_construction_layout = std::cell::OnceCell::new();
    let mine_query = |owner: SwarmId,
                      deposit: &DepositState,
                      location: MineObservationAt<'_>,
                      allow_work: &mut dyn FnMut() -> bool| {
        if !allow_work() {
            return None;
        }
        let (mut observation, delivery_room) = mines
            .get(&(owner, Entity::from_bits(deposit.id)))
            .map_or_else(Default::default, |history| history.recent(tick));
        observation.unladen_gatherers = unladen_gatherers
            .get(&(owner, Entity::from_bits(deposit.id)))
            .copied()
            .unwrap_or(0);
        let (gather_cell, other_gather, source_check) = match location {
            MineObservationAt::Service {
                gather,
                other_gather,
                source_check,
            } => (gather, other_gather, source_check),
            MineObservationAt::Defense(cells) => {
                observation.pressure =
                    mine_pressure.observe(tick, owner, deposit, cells, &tuning, allow_work)?;
                return Some(observation);
            }
        };
        let drop_off_area = DropOffArea::for_deposit(deposit.position, deposit.radius, &tuning);
        let deposit_region = InteractionRegion::deposit(
            &Transform::from_translation(deposit.position.extend(0.0)),
            deposit.radius,
        )
        .within_cell(gather_cell);
        let gather_start = |allow_work: &mut dyn FnMut() -> bool| {
            let swarm = swarm_states
                .binary_search_by_key(&owner, |swarm| swarm.id)
                .ok()?;
            let home = swarm_states[swarm].home;
            Some(
                match route_query(home, RouteGoal::Interaction(deposit_region), allow_work)? {
                    RouteOutcome::Found(route) => {
                        Some(route.waypoints.last().copied().unwrap_or(home))
                    }
                    RouteOutcome::Unreachable => None,
                },
            )
        };
        let mut gather_approach = None;
        let mut reachable_source = false;
        let mut reachable_plan = false;
        let mut existing_source_blocks_placement = false;
        let mut free_room = 0u32;
        let mut available_room = 0u32;
        let mut total_capacity = 0u32;
        let ring_limit = gather_worker_slots(deposit.radius);
        let carry_capacity = tuning.logistics.worker_carry_capacity.max(1);
        for source in &sources {
            if !allow_work() {
                return None;
            }
            if source
                .owner
                .is_some_and(|source_owner| source_owner != owner)
                || !drop_off_area.contains(source.position)
            {
                continue;
            }
            if let Some((center, half)) = source.gather_footprint {
                let mut covered = true;
                for cell in footprint_intent_cells(center, half) {
                    for _ in 0..=other_gather.len() {
                        if !allow_work() {
                            return None;
                        }
                    }
                    if cell != gather_cell && !other_gather.contains(&cell) {
                        covered = false;
                        break;
                    }
                }
                if !covered {
                    continue;
                }
            }
            existing_source_blocks_placement |= (source.planned
                || source.operational && source.room > 0)
                && source.position.distance(deposit.position)
                    <= tuning.logistics.source_proximity_radius;
            if source.operational || source.planned {
                observation.covered_sources = observation.covered_sources.saturating_add(1);
            }
            let approach = match gather_approach {
                Some(approach) => approach,
                None => {
                    let approach = gather_start(allow_work)?;
                    gather_approach = Some(approach);
                    approach
                }
            };
            let Some(start) = approach else {
                continue;
            };
            if navigation
                .connected_interaction_with_budget(start, source.interaction, allow_work)
                .ok()?
                .is_none()
            {
                continue;
            }
            reachable_source = true;
            reachable_plan |= source.planned;
            if source.operational {
                free_room = free_room.saturating_add(source.room);
                total_capacity = total_capacity.saturating_add(source.capacity);
                if matches!(source_check, SourceCheck::Claim { .. }) {
                    let reserved = reserved_room.get(&source.id).copied().unwrap_or_default();
                    available_room =
                        available_room.saturating_add(source.room.saturating_sub(reserved));
                }
            }
            if match source_check {
                SourceCheck::Claim {
                    allow_construction, ..
                } => available_room > 0 || allow_construction && reachable_plan,
                _ => free_room.div_ceil(carry_capacity) >= ring_limit,
            } {
                break;
            }
        }
        let (mut source_path, check_placement) = match source_check {
            SourceCheck::Existing => (reachable_source, false),
            SourceCheck::Restore => (reachable_source, true),
            SourceCheck::Claim {
                allow_construction, ..
            } => (
                available_room > 0 || allow_construction && reachable_plan,
                allow_construction,
            ),
        };
        if !source_path
            && !existing_source_blocks_placement
            && check_placement
            && let Some(start) = match gather_approach {
                Some(approach) => approach,
                None => gather_start(allow_work)?,
            }
        {
            let obstacle_count = terrain.len() + deposits.iter().len() + structures.iter().len();
            let placement_work = obstacle_count.saturating_add(other_gather.len()).max(1);
            for _ in 0..SOURCE_STOCKPILE_PLACEMENT_COUNT.saturating_mul(placement_work) {
                if !allow_work() {
                    return None;
                }
            }
            let obstacles = source_placement_obstacles.get_or_init(|| {
                deposits
                    .iter()
                    .map(|(_, transform, deposit, _)| {
                        Obstacle::deposit(transform.translation.truncate(), deposit.radius)
                    })
                    .chain(
                        structures
                            .iter()
                            .filter(|(_, _, _, _, facility, stockpile, _, charger, plan, ..)| {
                                facility.is_some()
                                    || stockpile.is_some()
                                    || charger.is_some()
                                    || plan.is_some()
                            })
                            .filter_map(|(_, transform, ..)| transform.map(Obstacle::structure)),
                    )
                    .collect::<Vec<_>>()
            });
            let mut gather_cells = other_gather.to_vec();
            gather_cells.push(gather_cell);
            let mut complete = true;
            source_path = find_deposit_source_stockpile_placement(
                deposit.position,
                deposit.radius,
                &gather_cells,
                obstacles,
                Vec2::ZERO,
                |position| {
                    if !complete || !drop_off_area.contains(position) {
                        return false;
                    }
                    let layout = source_construction_layout.get_or_init(|| construction.snapshot());
                    match construction.assess_source_site(
                        layout,
                        owner,
                        position,
                        (deposit_region, start),
                        &gather_cells,
                        matches!(
                            source_check,
                            SourceCheck::Claim {
                                defer_placement: true,
                                ..
                            }
                        ),
                        allow_work,
                    ) {
                        Ok(AccessStatus::Accepted) => true,
                        Ok(AccessStatus::Rejected) => false,
                        Ok(AccessStatus::Pending) | Err(()) => {
                            complete = false;
                            false
                        }
                    }
                },
            )
            .is_some();
            if !complete {
                return None;
            }
        }
        observation.source_path = (source_path
            || existing_source_blocks_placement
            || gather_approach == Some(None)
            || !matches!(source_check, SourceCheck::Existing))
        .then_some(source_path);
        // Reservations use physical room. Recent deliveries also show how much room
        // hauling can turn over in one Worker cycle even when the buffer is now full.
        let usable_room = free_room.max(delivery_room).min(total_capacity);
        observation.worker_capacity = ring_limit.min(usable_room.div_ceil(carry_capacity));
        Some(observation)
    };
    let estimate_service = |owner,
                            sites: Option<&[u64]>,
                            defenders: &[&BotState],
                            allow_work: &mut dyn FnMut() -> bool| {
        let mut ids = Vec::with_capacity(defenders.len());
        for bot in defenders {
            if !allow_work() {
                return Vec::new();
            }
            ids.push(Entity::from_bits(bot.id));
        }
        charger_service
            .timely_defenders_at(
                owner,
                &grid,
                &ids,
                |entity| sites.is_none_or(|ids| ids.binary_search(&entity.to_bits()).is_ok()),
                if sites.is_some() {
                    ServiceForecast::Handoff
                } else {
                    ServiceForecast::Frontline
                },
                allow_work,
            )
            .supported
    };
    let frontline_service = |owner, bots: &[&BotState], work: &mut dyn FnMut() -> bool| {
        estimate_service(owner, None, bots, work)
            .into_iter()
            .map(Entity::to_bits)
            .collect()
    };
    let handoff_service =
        |owner, sites: &[u64], bots: &[&BotState], work: &mut dyn FnMut() -> bool| {
            estimate_service(owner, Some(sites), bots, work).len()
        };
    let withdrawal_service =
        |owner, site, on_frontline: bool, bots: &[&BotState], work: &mut dyn FnMut() -> bool| {
            let mut ids = Vec::with_capacity(bots.len());
            for bot in bots {
                if !work() {
                    return false;
                }
                ids.push(Entity::from_bits(bot.id));
            }
            !charger_service
                .timely_defenders_at(
                    owner,
                    &grid,
                    &ids,
                    |entity| entity.to_bits() == site,
                    ServiceForecast::Withdrawal {
                        hold_site: on_frontline.then(|| Entity::from_bits(site)),
                    },
                    work,
                )
                .supported
                .is_empty()
        };
    let rout_safe = |owner, cell| {
        engagements
            .as_ref()
            .is_none_or(|e| e.safe_rout_cell(owner, cell, tuning.combat.rout_radius))
    };
    let state = GameState {
        frontline_support: FrontlineSupport {
            chargers: &charger_support,
            handoff_service: Some(&handoff_service),
            withdrawal_service: Some(&withdrawal_service),
            rout_safe: Some(&rout_safe),
        },
        grid: &grid,
        swarms: &swarm_states,
        bots: &bot_states,
        structures: &structure_states,
        build_footprints: &build_footprints,
        deposits: &deposit_states,
        terrain: &terrain,
        charge: &tuning.charge,
        reachability: Some(&reachability),
        route_query: Some(&route_query),
        mine_query: Some(&mine_query),
        frontline_service: Some(&frontline_service),
        supply: Some(SupplyState {
            economies: &supply,
            logistics: &tuning.logistics,
        }),
        tick,
        finished: false,
    };
    let mut ordered: Vec<_> = controllers
        .iter()
        .map(|(entity, owner, _)| (*owner, entity))
        .collect();
    ordered.sort_by_key(|(owner, entity)| (*owner, entity.to_bits()));
    let mut decisions = Vec::with_capacity(ordered.len());
    for (owner, entity) in ordered {
        let Ok((_, _, mut controller)) = controllers.get_mut(entity) else {
            continue;
        };
        if controller.owner() != owner {
            continue;
        }
        telemetry.profiles.entry(owner.0).or_default();
        let decision = controller.planner.decide(&tuning.autonomy, &state);
        if decision.reviewed {
            telemetry.record_review(
                owner.0,
                decision.edits.len(),
                decision.work_units,
                decision.explanation.clone(),
            );
        } else {
            telemetry.profiles.entry(owner.0).or_default().work_units += decision.work_units as u64;
        }
        decisions.push((owner, decision));
    }
    for (owner, decision) in decisions {
        for edit in decision.edits {
            let action = match edit.action {
                IntentEditAction::Paint => IntentWriteAction::Paint,
                IntentEditAction::Erase => IntentWriteAction::Erase,
            };
            match apply_reachable_intent(
                &mut grid,
                &reachability,
                owner,
                edit.cell,
                edit.kind,
                action,
            ) {
                Ok(true)
                    if edit.kind == IntentKind::Defend
                        && edit.action == IntentEditAction::Erase =>
                {
                    telemetry.profiles.entry(owner.0).or_default().defend_erased += 1;
                }
                Ok(_) => {}
                Err(error) => {
                    log::error!("Strategic Controller emitted rejected intent edit: {error}")
                }
            }
        }
    }
}

fn swarm_exists(
    owners: &BTreeMap<Entity, SwarmId>,
    owner: SwarmId,
    exclusive: Option<&OwnerSwarm>,
) -> bool {
    match exclusive {
        Some(exclusive) => owners.get(&exclusive.0) == Some(&owner),
        None => owners.values().any(|&current| current == owner),
    }
}

/// Ask existing controllers to review changed scores under their retained allowance.
pub fn reconcile_controller_tuning(
    world: &mut World,
    old: &crate::tuning::Tuning,
    new: &crate::tuning::Tuning,
) {
    if old.autonomy == new.autonomy
        && old.combat == new.combat
        && old.charge == new.charge
        && old.construction == new.construction
    {
        return;
    }
    for mut controller in world.query::<&mut StrategicController>().iter_mut(world) {
        controller.planner.request_tuning_review();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::Obstacle;

    #[test]
    fn delivery_rate_spreads_new_shipments_over_the_window_and_expires_old_shipments() {
        let second = crate::SIMULATION_HZ as u64;
        let mut history = MineralFlowHistory::default();
        assert_eq!(history.per_second(0, 80, 20 * second, 20.0), 0.0);
        assert_eq!(history.per_second(second, 100, 20 * second, 20.0), 1.0);

        for elapsed in 2..=20 {
            assert_eq!(
                history.per_second(elapsed * second, 100, 20 * second, 20.0),
                1.0
            );
        }
        assert_eq!(history.per_second(21 * second, 100, 20 * second, 20.0), 0.0);
    }

    #[test]
    fn revalidation_drops_unreachable_outcomes_and_keeps_clear_found_routes() {
        let grid = crate::intent::IntentGrid::new(8, 8);
        let wall = Obstacle::Rectangle {
            center: Vec2::new(1000.0, 0.0),
            half: Vec2::splat(200.0),
        };
        let mut navigation = Navigation::new(&grid, vec![wall]);
        let mut cache = StrategicRouteCache::default();
        let start = Vec2::new(-1000.0, 0.0);
        let free = RouteGoal::Point(Vec2::new(-500.0, 300.0));
        let walled = RouteGoal::Point(Vec2::new(1000.0, 0.0));
        let mut allow = || true;
        assert!(matches!(
            cache.query(&navigation, start, free, &mut allow),
            Some(RouteOutcome::Found(_))
        ));
        assert!(matches!(
            cache.query(&navigation, start, walled, &mut allow),
            Some(RouteOutcome::Unreachable)
        ));
        assert_eq!(cache.results.len(), 2);

        navigation.refresh(&grid, Vec::new());
        cache.revalidate(&navigation);
        assert_eq!(cache.revision, navigation.revision());
        assert_eq!(cache.results.len(), 1);
        assert_eq!(cache.results[0].1, free);
    }
}
