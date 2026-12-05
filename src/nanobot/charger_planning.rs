use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration,
};

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    battle_statistics::{BattleCounters, BattleEvent},
    intent::{IntentGrid, IntentKind},
    navigation::{AccessStatus, Navigation, Obstacle},
    resources::{ResourceDeposit, ResourceKind, Stockpile, StockpileRole},
    structure_sprites::StructureSprites,
    terrain::RockFormation,
    tuning::Tuning,
};

use super::{
    Cargo, Charge, Charger, ChargerAssignment, ChargerProgress, CombatIdentity, DefenderResponse,
    DefenderRotationCandidate, DefenderRotationDuty, DefenderRout, EmptyChargeProgress,
    HaulerAssignment, HaulerLoading, Health, InteractionRegion, LogisticsReservation,
    MaterialWorkProgress, Nanobot, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure,
    PlannedStructureClaim, ProductionFacility, RemainingTravel, SupportCondition, Swarm, SwarmId,
    SwarmMember, WorkBlocked,
    charge::empty_charge_death_tick,
    charger_service::{
        ChargerService, ChargerServiceDefender, PendingService, ProspectiveDefender,
        ServiceForecast, charge_window, first_pulse_after_arrival, minimum_travel_ticks, route_to,
    },
    combat_key,
    construction_access::ConstructionAccess,
    defender_rotation_capacity,
    expansion_supply::{DeliveryPaths, DropoffDistance},
    logistics_leg::{NEAREST_TERMINAL_SOURCE_SLACK, refilling_sliver},
    placement::SiteLattice,
    planned_visual_components, world_to_cell,
};

const REVIEW_PERIOD: Duration = Duration::from_millis(100);
const PROGRESS_GRACE: Duration = Duration::from_secs(13);
const PLANNING_WORK: usize = 49_152;
const SITE_WORK: usize = 4_096;
const PREFERRED_SITE_REVIEW_WORK: usize = 2_048;
const DEFENDER_ANCHORS: usize = 4;
const CREW_PROBES: usize = 3;

/// The progress grace window during which unfinished or dry support reserves future slots.
#[derive(Component, Clone, PartialEq, Eq)]
pub struct ChargerServiceReservation {
    deadline: Duration,
    defenders: Vec<u64>,
}

impl ChargerServiceReservation {
    fn after(progress: Duration, defenders: &BTreeSet<Entity>) -> Self {
        Self {
            deadline: progress + PROGRESS_GRACE,
            defenders: defenders.iter().map(|id| id.to_bits()).collect(),
        }
    }

    pub fn is_pending(&self, time: &Time<Fixed>) -> bool {
        time.elapsed() <= self.deadline
    }

    pub fn defenders(&self) -> &[u64] {
        &self.defenders
    }
}

#[derive(Default)]
pub struct ChargerPlanning {
    last_review: Option<Duration>,
    rank_cursor: HashMap<SwarmId, usize>,
    lattices: HashMap<SwarmId, SiteLattice>,
    reservations: BTreeMap<Entity, ServiceReservation>,
    delivery_paths: DeliveryPaths,
}

struct ServiceReservation {
    swarm: SwarmId,
    progress: Progress,
    last_progress: Duration,
    last_plausible: Duration,
    promised: BTreeSet<Entity>,
    replacement: Option<Entity>,
}

impl ServiceReservation {
    fn last_viable_progress(&self) -> Duration {
        self.last_progress.min(self.last_plausible)
    }
}

enum Progress {
    Building { work: u32, travel: f32 },
    Refilling { trip: Option<Inbound> },
    Stocked,
}

impl Progress {
    fn advanced_since(&self, previous: &Self) -> bool {
        match (self, previous) {
            (
                Self::Building { work, travel },
                Self::Building {
                    work: old_work,
                    travel: old_travel,
                },
            ) => work < old_work || (work == old_work && travel + 1.0 < *old_travel),
            (Self::Refilling { trip }, Self::Refilling { trip: old_trip }) => trip
                .as_ref()
                .zip(old_trip.as_ref())
                .is_some_and(|(new, old)| {
                    new.hauler == old.hauler && new.delivery.ready + 0.25 < old.delivery.ready
                }),
            (Self::Stocked, Self::Stocked) => false,
            _ => true,
        }
    }
}

#[derive(Clone, Copy)]
struct Delivery {
    // Elapsed fixed ticks from this review to the first unload.
    ready: f32,
    amount: u32,
}

#[derive(Clone, Copy)]
struct Inbound {
    hauler: Entity,
    delivery: Delivery,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct ChargerPlanningInputs<'w, 's> {
    structure_sprites: Res<'w, StructureSprites>,
    swarms: Query<'w, 's, (Entity, &'static SwarmId), With<Swarm>>,
    published_reservations: Query<'w, 's, &'static ChargerServiceReservation>,
    structures: Query<
        'w,
        's,
        (
            Entity,
            &'static Transform,
            Option<&'static OwnerSwarm>,
            Option<&'static PlannedStructure>,
            Option<&'static Charger>,
            Option<&'static Stockpile>,
            Option<&'static SupportCondition>,
            Option<&'static StockpileRole>,
        ),
        Or<(
            With<PlannedStructure>,
            With<SupportCondition>,
            With<Charger>,
            With<Stockpile>,
            With<ProductionFacility>,
        )>,
    >,
    deposits: Query<'w, 's, (&'static ResourceDeposit, &'static Transform)>,
    rocks: Query<'w, 's, (&'static RockFormation, &'static Transform)>,
    bots: Query<
        'w,
        's,
        (
            Entity,
            &'static Transform,
            &'static NanobotType,
            &'static SwarmMember,
            Option<&'static Health>,
            Option<&'static RemainingTravel>,
            Has<WorkBlocked>,
            (
                Option<&'static Charge>,
                Option<&'static ChargerAssignment>,
                Option<&'static ChargerProgress>,
                Has<DefenderResponse>,
                Has<DefenderRout>,
                Option<&'static CombatIdentity>,
                Option<&'static EmptyChargeProgress>,
            ),
            (
                Option<&'static PlannedStructureClaim>,
                Option<&'static HaulerAssignment>,
                Has<HaulerLoading>,
                Option<&'static Cargo>,
                Option<&'static LogisticsReservation>,
                Option<&'static MaterialWorkProgress>,
            ),
        ),
        With<Nanobot>,
    >,
}

#[derive(Default)]
struct SwarmWork {
    workers: Vec<(Vec2, Option<Entity>)>,
    haulers: Vec<(Vec2, f32)>,
    stock: Vec<(Vec2, InteractionRegion, u32)>,
    inbound: BTreeMap<Entity, Inbound>,
    worker_travel: BTreeMap<Entity, f32>,
}

#[derive(Default)]
struct RotationDemand {
    living: u32,
    rotating: u32,
    candidates: Vec<(DefenderRotationCandidate, ProspectiveDefender)>,
}

impl RotationDemand {
    fn ordered_candidates(mut self) -> Vec<ProspectiveDefender> {
        self.candidates.sort_by(|(a, _), (b, _)| a.priority(b));
        self.candidates
            .into_iter()
            .map(|(_, defender)| defender)
            .collect()
    }
}

struct SupplySite {
    region: InteractionRegion,
    position: Vec2,
    build_ready: f32,
    footprint: Option<Obstacle>,
}

struct SupplyRoutes<'a> {
    navigation: &'a Navigation,
    tuning: &'a Tuning,
    detours: &'a mut DeliveryPaths,
    pending_delivery: Option<Delivery>,
}

impl SupplyRoutes<'_> {
    fn dropoff_ticks(
        &mut self,
        navigation: &Navigation,
        site: &SupplySite,
        from: Vec2,
        minimum: Delivery,
        deadline: f32,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<f32> {
        let limit = deadline - minimum.ready;
        let Some(footprint) = site.footprint else {
            return route_to(
                navigation,
                from,
                site.region,
                limit,
                self.tuning,
                allow_work,
            )
            .map(|trip| trip.ticks);
        };
        let speed = self.tuning.logistics.bot_speed;
        let closest = site.region.approach(from);
        let direct = from.distance(closest) / speed;
        if direct > limit || !allow_work() {
            return None;
        }
        if navigation
            .segment_clear_with_budget(from, closest, allow_work)
            .ok()?
        {
            return Some(direct);
        }
        for approach in site.region.candidates(from).into_iter().take(8) {
            let travel = from.distance(approach) / speed;
            if travel <= limit
                && navigation
                    .segment_clear_with_budget(from, approach, allow_work)
                    .ok()?
            {
                return Some(travel);
            }
        }
        match self
            .detours
            .dropoff_distance(self.navigation, footprint, from, site.region)
        {
            DropoffDistance::Found(distance) => {
                (distance / speed <= limit).then_some(distance / speed)
            }
            DropoffDistance::Pending => {
                let ready = minimum.ready + direct;
                if self
                    .pending_delivery
                    .is_none_or(|delivery| ready < delivery.ready)
                {
                    self.pending_delivery = Some(Delivery { ready, ..minimum });
                }
                None
            }
            DropoffDistance::Unreachable => None,
        }
    }
}

impl SwarmWork {
    fn minimum_delivery_ticks(&self, tuning: &Tuning, region: InteractionRegion) -> f32 {
        let builder_travel = if tuning.construction.work_ticks == 0 {
            0.0
        } else {
            self.workers
                .iter()
                .filter(|(_, claim)| claim.is_none())
                .map(|(position, _)| minimum_travel_ticks(*position, region, tuning))
                .min_by(f32::total_cmp)
                .unwrap_or(f32::INFINITY)
        };
        let build_ready = builder_travel + tuning.construction.work_ticks as f32;
        let free_at = self
            .haulers
            .iter()
            .map(|(_, free_at)| *free_at)
            .min_by(f32::total_cmp)
            .unwrap_or(f32::INFINITY);
        let load_pulses = self
            .stock
            .iter()
            .map(|(_, _, minerals)| {
                (*minerals)
                    .min(tuning.charge.charger_capacity)
                    .min(tuning.logistics.hauler_carry_capacity)
                    .div_ceil(tuning.logistics.hauler_transfer_per_pulse)
            })
            .min()
            .unwrap_or(1);
        build_ready.max(free_at)
            + (load_pulses as f32 + 1.0) * tuning.logistics.material_work_ticks as f32
    }

    fn build_ticks(
        &self,
        navigation: &Navigation,
        tuning: &Tuning,
        region: InteractionRegion,
        position: Vec2,
        site: Option<Entity>,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<f32> {
        let mut best = None;
        for (origin, _) in nearest(
            position,
            self.workers
                .iter()
                .copied()
                .filter(|(_, claim)| claim.is_none() || *claim == site),
        ) {
            if let Some(trip) = route_to(
                navigation,
                origin,
                region,
                best.unwrap_or_else(|| recovery_ticks(tuning)),
                tuning,
                allow_work,
            ) {
                best = Some(trip.ticks);
            }
        }
        best
    }

    fn delivery(
        &self,
        routes: &mut SupplyRoutes,
        tuning: &Tuning,
        site: SupplySite,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<Delivery> {
        let prospective = site
            .footprint
            .map(|shape| routes.navigation.with_prospective_obstacle(shape));
        let navigation = prospective.as_ref().unwrap_or(routes.navigation);
        let mut best: Option<Delivery> = None;
        let logistics = &tuning.logistics;
        let transfer_ticks = logistics.material_work_ticks as f32;
        let mut limit = recovery_ticks(tuning);
        let sources = nearest(
            site.position,
            self.stock
                .iter()
                .copied()
                .map(|(position, region, minerals)| (position, (region, minerals))),
        )
        .collect::<Vec<_>>();
        let first = sources.first()?.0.distance(site.position);
        for (source, (pickup, minerals)) in sources {
            if source.distance(site.position) > first + NEAREST_TERMINAL_SOURCE_SLACK {
                break;
            }
            let amount = minerals
                .min(tuning.charge.charger_capacity)
                .min(logistics.hauler_carry_capacity);
            let load = amount.div_ceil(logistics.hauler_transfer_per_pulse) as f32 * transfer_ticks;
            // Probe the Haulers that could reach the pickup soonest: the
            // nearest ones are often busy with long trips.
            let soonest = |&(position, free_at): &(Vec2, f32)| {
                free_at.max(site.build_ready) + minimum_travel_ticks(position, pickup, tuning)
            };
            let mut crew = self.haulers.clone();
            crew.sort_by(|a, b| {
                soonest(a)
                    .total_cmp(&soonest(b))
                    .then_with(|| a.0.x.total_cmp(&b.0.x))
                    .then_with(|| a.0.y.total_cmp(&b.0.y))
            });
            for &(hauler, free_at) in crew.iter().take(CREW_PROBES) {
                let free_at = free_at.max(site.build_ready);
                let Some(pickup) = route_to(
                    navigation,
                    hauler,
                    pickup,
                    limit - free_at - load,
                    tuning,
                    allow_work,
                ) else {
                    continue;
                };
                let before_delivery = free_at + pickup.ticks + load + transfer_ticks;
                let Some(dropoff_ticks) = routes.dropoff_ticks(
                    navigation,
                    &site,
                    pickup.endpoint,
                    Delivery {
                        ready: before_delivery,
                        amount,
                    },
                    limit,
                    allow_work,
                ) else {
                    continue;
                };
                let ready = before_delivery + dropoff_ticks;
                if best.is_none_or(|delivery| {
                    ready < delivery.ready || (ready == delivery.ready && amount > delivery.amount)
                }) {
                    best = Some(Delivery { ready, amount });
                    limit = ready;
                }
            }
        }
        best
    }
}

fn nearest<T>(
    origin: Vec2,
    entries: impl Iterator<Item = (Vec2, T)>,
) -> impl Iterator<Item = (Vec2, T)> {
    let mut entries = entries.collect::<Vec<_>>();
    entries.sort_by(|a, b| {
        origin
            .distance_squared(a.0)
            .total_cmp(&origin.distance_squared(b.0))
            .then_with(|| a.0.x.total_cmp(&b.0.x))
            .then_with(|| a.0.y.total_cmp(&b.0.y))
    });
    entries.into_iter().take(CREW_PROBES)
}

fn recovery_ticks(tuning: &Tuning) -> f32 {
    (tuning.construction.work_ticks + tuning.charge.delivery_allowance_ticks) as f32
        + PROGRESS_GRACE.as_secs_f32() * crate::SIMULATION_HZ as f32
}

fn incoming_delivery(
    entity: Entity,
    source_timing: Option<f32>,
    travel: f32,
    reservation: &LogisticsReservation,
    cargo: Option<&Cargo>,
    material_progress: Option<&MaterialWorkProgress>,
    tuning: &Tuning,
) -> Inbound {
    let logistics = &tuning.logistics;
    let transfer = logistics.material_work_ticks as f32;
    let progress = material_progress.map_or(0.0, |progress| progress.ticks_elapsed as f32);
    let ready = if let Some(delivery_travel) = source_timing {
        let load = reservation
            .source_remaining
            .div_ceil(logistics.hauler_transfer_per_pulse);
        travel + (load as f32 * transfer - progress).max(0.0) + delivery_travel + transfer
    } else {
        let unload = material_progress.map_or(transfer + 1.0, |_| (transfer - progress).max(1.0));
        travel + unload
    };
    let amount = if source_timing.is_some() {
        reservation.destination_remaining
    } else {
        cargo
            .map_or(0, |cargo| cargo.amount)
            .min(reservation.destination_remaining)
    };
    Inbound {
        hauler: entity,
        delivery: Delivery { ready, amount },
    }
}

impl ChargerPlanningInputs<'_, '_> {
    fn activity(
        &self,
        service: &ChargerService,
        demand: &mut BTreeMap<SwarmId, RotationDemand>,
        work: &mut BTreeMap<SwarmId, SwarmWork>,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Vec<Obstacle> {
        let tuning = &service.tuning;
        let planning_threshold = super::charger_service::planning_charge_threshold(tuning);
        let mut claims = HashMap::<Entity, u32>::new();
        let mut inbound_stock = HashMap::<Entity, u32>::new();
        let mut haulers = Vec::new();
        for (entity, transform, kind, member, health, remaining, blocked, defender, task) in
            &self.bots
        {
            if health.is_some_and(|health| health.current == 0) {
                continue;
            }
            let position = transform.translation.truncate();
            let travel = if blocked {
                f32::INFINITY
            } else {
                remaining.map_or(0.0, |remaining| remaining.0 / tuning.logistics.bot_speed)
            };
            let (claim, assignment, loading, cargo, reservation, progress) = task;
            if let Some(claim) = reservation {
                *claims.entry(claim.source).or_default() += claim.source_remaining;
                *inbound_stock.entry(claim.destination).or_default() += claim.destination_remaining;
            }
            match kind {
                NanobotType::Worker => {
                    let work = work.entry(member.0).or_default();
                    if let Some(claim) = claim
                        && (blocked || remaining.is_some())
                    {
                        work.worker_travel.insert(claim.target, travel);
                    }
                    if !blocked {
                        work.workers
                            .push((position, claim.map(|claim| claim.target)));
                    }
                }
                NanobotType::Hauler if !blocked => {
                    haulers.push((
                        entity,
                        position,
                        member.0,
                        travel,
                        assignment,
                        loading,
                        cargo,
                        reservation,
                        progress,
                    ));
                }
                NanobotType::Defender => {
                    let (charge, assignment, progress, responding, routing, identity, empty_charge) =
                        defender;
                    let demand = demand.entry(member.0).or_default();
                    demand.living += 1;
                    if assignment.is_some() || progress.is_some() {
                        demand.rotating += 1;
                    } else if let Some(&charge) = charge
                        && charge.current <= planning_threshold
                        && !routing
                    {
                        let lethal_tick = health.map_or(f32::INFINITY, |health| {
                            empty_charge_death_tick(
                                charge.current,
                                health.current,
                                empty_charge.map_or(0, |progress| progress.ticks_elapsed),
                                &tuning.charge,
                            )
                        });
                        if lethal_tick == 0.0 {
                            continue;
                        }
                        demand.candidates.push((
                            DefenderRotationCandidate {
                                entity,
                                combat_key: combat_key(entity, identity),
                                charge: charge.current,
                                duty: if responding {
                                    DefenderRotationDuty::Tactical
                                } else {
                                    DefenderRotationDuty::Staged
                                },
                            },
                            ProspectiveDefender {
                                state: ChargerServiceDefender {
                                    entity,
                                    position,
                                    charge,
                                },
                                lethal_tick,
                            },
                        ));
                    }
                }
                _ => {}
            }
        }

        let mut obstacles = self
            .deposits
            .iter()
            .map(|(deposit, transform)| {
                Obstacle::deposit(transform.translation.truncate(), deposit.radius)
            })
            .chain(
                self.rocks
                    .iter()
                    .map(|(rock, transform)| rock.obstacle(transform)),
            )
            .collect::<Vec<_>>();
        for (entity, transform, owner, _, _, stockpile, condition, role) in &self.structures {
            obstacles.push(Obstacle::structure(transform));
            if let (Some(pile), Some(&swarm)) = (
                stockpile,
                owner
                    .and_then(|owner| self.swarms.get(owner.0).ok())
                    .map(|(_, id)| id),
            ) && pile.kind == ResourceKind::Minerals
                && condition.is_none_or(SupportCondition::is_operational)
            {
                let minerals = pile
                    .amount
                    .saturating_sub(claims.get(&entity).copied().unwrap_or_default());
                let inbound = inbound_stock.get(&entity).copied().unwrap_or_default();
                if minerals > 0
                    && !(role == Some(&StockpileRole::Sink)
                        && refilling_sliver(
                            minerals,
                            inbound,
                            tuning.logistics.hauler_carry_capacity,
                        ))
                {
                    work.entry(swarm).or_default().stock.push((
                        transform.translation.truncate(),
                        InteractionRegion::structure(transform),
                        minerals,
                    ));
                }
            }
        }
        haulers.sort_unstable_by_key(|(entity, ..)| *entity);
        for (entity, position, swarm, travel, assignment, loading, cargo, reservation, progress) in
            haulers
        {
            let work = work.entry(swarm).or_default();
            let (Some(assignment), Some(reservation)) = (assignment, reservation) else {
                if assignment.is_none() && cargo.is_none_or(|cargo| cargo.amount == 0) {
                    work.haulers.push((position, 0.0));
                }
                continue;
            };
            let Ok((_, sink, owner, _, charger, _, condition, _)) =
                self.structures.get(assignment.sink)
            else {
                continue;
            };
            if owner
                .and_then(|owner| self.swarms.get(owner.0).ok())
                .map(|(_, id)| *id)
                != Some(swarm)
                || condition.is_some_and(|condition| !condition.is_operational())
                || reservation.source != assignment.source
                || reservation.destination != assignment.sink
                || reservation.kind != ResourceKind::Minerals
                || reservation.destination_remaining == 0
            {
                continue;
            }
            if demand
                .get(&swarm)
                .is_none_or(|demand| demand.candidates.is_empty())
                && !charger.is_some_and(|charger| !charger.has_supply())
            {
                continue;
            }
            let destination = InteractionRegion::structure(sink);
            let navigation = &service.navigation;
            let still_loading = loading || reservation.source_remaining > 0;
            let Some((travel, pickup_to_sink, end)) = (if still_loading {
                self.structures.get(assignment.source).ok().and_then(
                    |(_, source, _, _, _, pile, condition, _)| {
                        if pile.is_none_or(|pile| pile.amount < reservation.source_remaining)
                            || condition.is_some_and(|condition| !condition.is_operational())
                        {
                            return None;
                        }
                        let pickup = route_to(
                            navigation,
                            position,
                            InteractionRegion::structure(source),
                            recovery_ticks(tuning),
                            tuning,
                            allow_work,
                        )?;
                        let dropoff = route_to(
                            navigation,
                            pickup.endpoint,
                            destination,
                            recovery_ticks(tuning),
                            tuning,
                            allow_work,
                        )?;
                        Some((
                            pickup.ticks.max(travel),
                            Some(dropoff.ticks),
                            dropoff.endpoint,
                        ))
                    },
                )
            } else if travel > 0.0 {
                Some((travel, None, destination.approach(position)))
            } else {
                route_to(
                    navigation,
                    position,
                    destination,
                    recovery_ticks(tuning),
                    tuning,
                    allow_work,
                )
                .map(|trip| (trip.ticks.max(travel), None, trip.endpoint))
            }) else {
                continue;
            };
            let trip = incoming_delivery(
                entity,
                pickup_to_sink,
                travel,
                reservation,
                cargo,
                progress,
                tuning,
            );
            if trip.delivery.amount == 0 {
                continue;
            }
            let last_unload = trip.delivery.ready
                + (trip
                    .delivery
                    .amount
                    .div_ceil(tuning.logistics.hauler_transfer_per_pulse)
                    - 1) as f32
                    * tuning.logistics.material_work_ticks as f32;
            work.haulers.push((end, last_unload));
            let best = work.inbound.entry(assignment.sink).or_insert(trip);
            if trip.delivery.ready < best.delivery.ready {
                *best = trip;
            }
        }
        obstacles
    }
}

fn estimate_supply(
    entity: Entity,
    work: &SwarmWork,
    tuning: &Tuning,
    routes: &mut SupplyRoutes,
    transform: &Transform,
    build_work: Option<u32>,
    allow_work: &mut dyn FnMut() -> bool,
) -> Option<PendingService> {
    let region = InteractionRegion::structure(transform);
    let position = transform.translation.truncate();
    let completion = if let Some(work_ticks) = build_work {
        if work_ticks == 0 {
            0.0
        } else {
            work.build_ticks(
                routes.navigation,
                tuning,
                region,
                position,
                Some(entity),
                allow_work,
            )? + work_ticks as f32
        }
    } else {
        0.0
    };
    let delivery = if let Some(inbound) = work.inbound.get(&entity) {
        inbound.delivery
    } else {
        work.delivery(
            routes,
            tuning,
            SupplySite {
                region,
                position,
                build_ready: completion,
                footprint: build_work.map(|_| Obstacle::structure(transform)),
            },
            allow_work,
        )?
    };
    (delivery.ready <= recovery_ticks(tuning)).then(|| delivery_at(region, delivery, tuning))
}

fn delivery_at(region: InteractionRegion, delivery: Delivery, tuning: &Tuning) -> PendingService {
    PendingService::new(
        region,
        delivery.amount,
        delivery.ready,
        tuning.logistics.material_work_ticks as f32,
        tuning.logistics.hauler_transfer_per_pulse,
    )
}

fn score_service(
    site: &mut PendingService,
    navigation: &Navigation,
    tuning: &Tuning,
    defenders: &[ProspectiveDefender],
    open_slots: usize,
    allow_work: &mut dyn FnMut() -> bool,
) -> (usize, BTreeSet<Entity>) {
    let mut covered = BTreeSet::new();
    for &defender in defenders {
        if covered.len() == open_slots {
            break;
        }
        let (deadline, _) = charge_window(defender.state.charge, tuning);
        if site
            .next_pulse(navigation, tuning, defender, deadline, allow_work)
            .is_some()
        {
            site.reserve_pulse(tuning);
            covered.insert(defender.state.entity);
        }
    }
    let timely = covered.len();
    if timely > 0 {
        return (timely, covered);
    }
    for &defender in defenders {
        if covered.len() == open_slots {
            break;
        }
        if !covered.contains(&defender.state.entity)
            && site
                .next_pulse(
                    navigation,
                    tuning,
                    defender,
                    recovery_ticks(tuning),
                    allow_work,
                )
                .is_some()
        {
            site.reserve_pulse(tuning);
            covered.insert(defender.state.entity);
        }
    }
    (timely, covered)
}

fn reserve_covered(
    defenders: &mut Vec<ProspectiveDefender>,
    open_slots: &mut usize,
    covered: impl Fn(Entity) -> bool,
) {
    defenders.retain(|defender| {
        if *open_slots > 0 && covered(defender.state.entity) {
            *open_slots -= 1;
            return false;
        }
        true
    });
}

type SwarmReservationDemand = (SwarmId, (usize, Vec<ProspectiveDefender>));

fn publish_reservations(
    commands: &mut Commands,
    published: &Query<&ChargerServiceReservation>,
    demand: &[SwarmReservationDemand],
    reservations: &BTreeMap<Entity, ServiceReservation>,
    now: Duration,
) {
    let mut covered = BTreeMap::<_, BTreeSet<_>>::new();
    for (swarm, (open_slots, defenders)) in demand {
        let active = reservations
            .iter()
            .filter(|(_, reservation)| {
                reservation.swarm == *swarm
                    && !matches!(reservation.progress, Progress::Stocked)
                    && now - reservation.last_viable_progress() <= PROGRESS_GRACE
            })
            .collect::<Vec<_>>();
        for (site, defender) in defenders
            .iter()
            .filter_map(|defender| {
                let defender = defender.state.entity;
                let (site, _) = active
                    .iter()
                    .find(|(_, reservation)| reservation.promised.contains(&defender))?;
                Some((*site, defender))
            })
            .take(*open_slots)
        {
            covered.entry(*site).or_default().insert(defender);
        }
    }

    for (&site, reservation) in reservations {
        let prior = published.get(site).ok();
        let next = covered.get(&site).map(|defenders| {
            ChargerServiceReservation::after(reservation.last_viable_progress(), defenders)
        });
        if next.as_ref() == prior {
            continue;
        }
        if let Some(next) = next {
            commands.entity(site).insert(next);
        } else if matches!(reservation.progress, Progress::Stocked)
            || now - reservation.last_viable_progress() <= PROGRESS_GRACE
        {
            commands.entity(site).remove::<ChargerServiceReservation>();
        }
    }
}

struct RankedSite {
    timely: usize,
    delivery: f32,
    covered: BTreeSet<Entity>,
    cell: IVec2,
    position: Vec2,
    shortlist_order: usize,
}

#[derive(Clone, Copy)]
struct SiteRank {
    timely: usize,
    delivery: f32,
    covered: usize,
    shortlist_order: usize,
}

impl SiteRank {
    fn priority(self, other: Self) -> std::cmp::Ordering {
        other
            .timely
            .cmp(&self.timely)
            .then_with(|| self.delivery.total_cmp(&other.delivery))
            .then_with(|| other.covered.cmp(&self.covered))
            .then_with(|| self.shortlist_order.cmp(&other.shortlist_order))
    }
}

impl RankedSite {
    fn rank(&self) -> SiteRank {
        SiteRank {
            timely: self.timely,
            delivery: self.delivery,
            covered: self.covered.len(),
            shortlist_order: self.shortlist_order,
        }
    }
}

fn optimistic_site_rank(
    delivery: f32,
    region: InteractionRegion,
    defenders: &[ProspectiveDefender],
    open_slots: usize,
    tuning: &Tuning,
    shortlist_order: usize,
) -> Option<SiteRank> {
    let limit = open_slots.min(tuning.charge.max_defenders_per_charger as usize);
    let mut timely = 0;
    let mut recoverable = 0;
    for defender in defenders {
        let (depletion, low) = charge_window(defender.state.charge, tuning);
        let admission = delivery.ceil().max(low.ceil() - 1.0);
        let travel = minimum_travel_ticks(defender.state.position, region, tuning);
        let pulse = first_pulse_after_arrival(admission + travel.ceil().max(1.0), &tuning.charge);
        if admission < defender.lethal_tick && pulse <= recovery_ticks(tuning).max(depletion) {
            recoverable += 1;
            if pulse <= depletion {
                timely += 1;
                if timely == limit {
                    break;
                }
            }
        }
    }
    (recoverable != 0).then_some(SiteRank {
        timely,
        delivery,
        covered: if timely == 0 {
            recoverable.min(limit)
        } else {
            timely
        },
        shortlist_order,
    })
}

fn site_shortlist(
    lattice: &SiteLattice,
    work: &SwarmWork,
    defenders: &[ProspectiveDefender],
    known_rejection: impl Fn(Vec2) -> bool,
) -> Vec<(IVec2, Vec2)> {
    let mut shortlist = Vec::new();
    let mut rejected = HashMap::new();
    let mut add_sites = |anchor, count| {
        shortlist.extend(
            lattice
                .nearest_sites(anchor)
                .filter(|&(_, position)| {
                    !*rejected
                        .entry((position.x.to_bits(), position.y.to_bits()))
                        .or_insert_with(|| known_rejection(position))
                })
                .take(count),
        );
    };
    let centroid = defenders
        .iter()
        .map(|defender| defender.state.position)
        .sum::<Vec2>()
        / defenders.len() as f32;
    let mut tiles = BTreeSet::new();
    for center in std::iter::once(centroid)
        .chain(defenders.iter().filter_map(|defender| {
            let position = defender.state.position;
            let tile = world_to_cell(position);
            tiles.insert((tile.x, tile.y)).then_some(position)
        }))
        .take(DEFENDER_ANCHORS)
    {
        add_sites(center, 3);
    }
    if let Some((position, _, _)) = work.stock.iter().min_by(|a, b| {
        centroid
            .distance_squared(a.0)
            .total_cmp(&centroid.distance_squared(b.0))
    }) {
        add_sites(*position, 2);
    }
    if let Some((position, _)) = work.workers.iter().min_by(|a, b| {
        centroid
            .distance_squared(a.0)
            .total_cmp(&centroid.distance_squared(b.0))
    }) {
        add_sites(*position, 2);
    }
    let mut unique = BTreeSet::new();
    shortlist.retain(|(_, position)| unique.insert((position.x.to_bits(), position.y.to_bits())));
    shortlist
}

fn rank_sites(
    shortlist: Vec<(IVec2, Vec2)>,
    work: &SwarmWork,
    service: &ChargerService,
    routes: &mut SupplyRoutes,
    (defenders, open_slots): (&[ProspectiveDefender], usize),
    cursor: &mut usize,
    allow_work: &mut dyn FnMut() -> bool,
) -> Vec<RankedSite> {
    let tuning = &service.tuning;
    let navigation = &service.navigation;
    let mut ranked = Vec::new();
    let mut possible = Vec::new();
    if shortlist.is_empty() {
        return ranked;
    }
    // Each candidate can use the shared allowance on a later review if its usual share is too small.
    let preferred = *cursor % shortlist.len();
    for shortlist_order in
        std::iter::once(preferred).chain((0..shortlist.len()).filter(|&index| index != preferred))
    {
        let (cell, position) = shortlist[shortlist_order];
        let transform = PlannedKind::Charger.footprint_transform(position.extend(0.0));
        let region = InteractionRegion::structure(&transform);
        let minimum = || work.minimum_delivery_ticks(tuning, region);
        if shortlist_order != preferred && !allow_work() {
            possible.extend(optimistic_site_rank(
                minimum(),
                region,
                defenders,
                open_slots,
                tuning,
                shortlist_order,
            ));
            continue;
        }
        let per_site = if shortlist_order == preferred {
            PLANNING_WORK
        } else {
            SITE_WORK
        };
        let mut used = 0;
        let complete = Cell::new(true);
        let mut allow_site = || {
            let allowed = complete.get() && used < per_site && allow_work();
            complete.set(allowed);
            used += usize::from(allowed);
            allowed
        };
        routes.pending_delivery = None;
        let supply = estimate_supply(
            Entity::PLACEHOLDER,
            work,
            tuning,
            routes,
            &transform,
            Some(tuning.construction.work_ticks),
            &mut allow_site,
        );
        let pending_delivery = routes.pending_delivery.take();
        let best_delivery = if complete.get() {
            supply
                .as_ref()
                .map(|site| site.mineral_ready)
                .into_iter()
                .chain(pending_delivery.map(|quote| quote.ready))
                .min_by(f32::total_cmp)
        } else {
            Some(minimum())
        };
        if let Some(quote) = pending_delivery {
            let mut pending = delivery_at(region, quote, tuning);
            let (timely, covered) = score_service(
                &mut pending,
                navigation,
                tuning,
                defenders,
                open_slots,
                &mut allow_site,
            );
            if !covered.is_empty() {
                possible.push(SiteRank {
                    timely,
                    delivery: quote.ready,
                    covered: covered.len(),
                    shortlist_order,
                });
            }
        }
        let known = supply.and_then(|mut supply| {
            let delivery = supply.mineral_ready;
            let (timely, covered) = score_service(
                &mut supply,
                navigation,
                tuning,
                defenders,
                open_slots,
                &mut allow_site,
            );
            (!covered.is_empty()).then_some(RankedSite {
                timely,
                delivery,
                covered,
                cell,
                position,
                shortlist_order,
            })
        });
        if complete.get() {
            ranked.extend(known);
        } else {
            possible.extend(best_delivery.and_then(|delivery| {
                optimistic_site_rank(
                    delivery,
                    region,
                    defenders,
                    open_slots,
                    tuning,
                    shortlist_order,
                )
            }));
        }
        if shortlist_order == preferred && (complete.get() || used >= PREFERRED_SITE_REVIEW_WORK) {
            *cursor = cursor.wrapping_add(1);
        }
    }
    // An unfinished estimate defers the choice only when it might serve more
    // Defenders. Its delivery time is a lower bound that known sites rarely
    // match, and a review finishes few estimates, so waiting for a faster
    // delivery alone never settled.
    ranked.retain(|site| {
        let rank = site.rank();
        possible
            .iter()
            .all(|pending| (pending.timely, pending.covered) <= (rank.timely, rank.covered))
    });
    ranked.sort_by(|a, b| a.rank().priority(b.rank()));
    ranked
}

/// Ask for the access of the best site, moving on only when it is rejected.
/// While it waits, a lower site already known to be accepted wins: Defenders
/// need the Charge now.
fn choose_site<T>(
    ranked: impl IntoIterator<Item = T>,
    mut ask: impl FnMut(&T) -> AccessStatus,
    known_accepted: impl Fn(&T) -> bool,
) -> Option<T> {
    let mut waiting = false;
    ranked.into_iter().find(|site| {
        if waiting {
            return known_accepted(site);
        }
        let status = ask(site);
        waiting = status == AccessStatus::Pending;
        status == AccessStatus::Accepted
    })
}

pub fn charger_auto_creation_system(
    mut commands: Commands,
    mut counters: Option<ResMut<BattleCounters>>,
    access: ConstructionAccess,
    inputs: ChargerPlanningInputs,
    service: ChargerService,
    (grid, time): (Res<IntentGrid>, Res<Time<Fixed>>),
    mut planning: Local<ChargerPlanning>,
) {
    let now = time.elapsed();
    if let Some(last_review) = planning.last_review {
        if now < last_review {
            *planning = ChargerPlanning::default();
        } else if now - last_review < REVIEW_PERIOD {
            return;
        }
    }
    planning.last_review = Some(now);
    let mut remaining_work = PLANNING_WORK;
    let mut allow_work = || {
        remaining_work = usize::saturating_sub(remaining_work, 1);
        remaining_work > 0
    };
    let mut demand = BTreeMap::<SwarmId, RotationDemand>::new();
    let mut work = BTreeMap::<SwarmId, SwarmWork>::new();
    let mut obstacles = inputs.activity(&service, &mut demand, &mut work, &mut allow_work);
    let mut layout = None;
    let tuning = &service.tuning;
    let navigation = &service.navigation;
    let mut existing = inputs
        .structures
        .iter()
        .filter(|(_, _, _, plan, charger, ..)| {
            charger.is_some() || plan.is_some_and(|plan| plan.kind == PlannedKind::Charger)
        })
        .collect::<Vec<_>>();
    existing.sort_unstable_by_key(|(entity, ..)| *entity);
    planning
        .reservations
        .retain(|entity, _| inputs.structures.contains(*entity));
    for (entity, _, owner, plan, charger, _, condition, _) in &existing {
        let Some((_, &swarm)) = owner.and_then(|owner| inputs.swarms.get(owner.0).ok()) else {
            continue;
        };
        let cell = charger
            .map(|charger| charger.cell)
            .or_else(|| plan.map(|plan| plan.cell))
            .unwrap();
        if !grid
            .cell(cell)
            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, swarm))
            || condition.is_some_and(|condition| !condition.is_operational())
        {
            planning.reservations.remove(entity);
            commands
                .entity(*entity)
                .remove::<ChargerServiceReservation>();
            continue;
        }
        let work = work.entry(swarm).or_default();
        let progress = if let Some(plan) = plan {
            Progress::Building {
                work: plan.available_work(),
                travel: work
                    .worker_travel
                    .get(entity)
                    .copied()
                    .unwrap_or(f32::INFINITY),
            }
        } else if charger.is_some_and(Charger::has_supply) {
            Progress::Stocked
        } else {
            Progress::Refilling {
                trip: work.inbound.get(entity).copied(),
            }
        };
        if let Some(entry) = planning.reservations.get_mut(entity) {
            if progress.advanced_since(&entry.progress) {
                entry.last_progress = now;
            }
            entry.progress = progress;
        } else {
            planning.reservations.insert(
                *entity,
                ServiceReservation {
                    swarm,
                    progress,
                    last_progress: now,
                    last_plausible: now,
                    promised: BTreeSet::new(),
                    replacement: None,
                },
            );
        }
    }

    let ChargerPlanning {
        lattices,
        reservations,
        delivery_paths,
        rank_cursor,
        ..
    } = &mut *planning;
    delivery_paths.begin(navigation);
    let mut routes = SupplyRoutes {
        navigation,
        tuning,
        detours: delivery_paths,
        pending_delivery: None,
    };
    let mut demand = demand
        .into_iter()
        .map(|(swarm, demand)| {
            let open_slots =
                defender_rotation_capacity(demand.living).saturating_sub(demand.rotating) as usize;
            (swarm, (open_slots, demand.ordered_candidates()))
        })
        .collect::<Vec<_>>();
    if !demand.is_empty() {
        let first = (now.as_millis() / REVIEW_PERIOD.as_millis()) as usize % demand.len();
        demand.rotate_left(first);
    }
    'swarm: for (swarm, (slots, candidates)) in &mut demand {
        let swarm = *swarm;
        let Some((owner, _)) = inputs.swarms.iter().find(|(_, id)| **id == swarm) else {
            continue;
        };
        let Some(work) = work.get(&swarm) else {
            continue;
        };
        if *slots == 0 || candidates.is_empty() || work.stock.is_empty() && work.inbound.is_empty()
        {
            continue;
        }
        let targets = candidates
            .iter()
            .map(|defender| defender.state.entity)
            .collect::<Vec<_>>();
        // The full forecast simulates the whole army's rotations, so its cost
        // grows with the army; past its share of the budget, an estimate from
        // straight-line travel and current stock decides instead.
        let mut forecast_work = PLANNING_WORK / 4;
        let timely = service.timely_defenders_at(
            swarm,
            &grid,
            &targets,
            |_| true,
            ServiceForecast::Planning { open_slots: *slots },
            || {
                forecast_work = forecast_work.saturating_sub(1);
                forecast_work > 0 && allow_work()
            },
        );
        let supported = if timely.complete {
            timely.supported
        } else {
            service.roughly_timely(swarm, &grid, candidates)
        };
        reserve_covered(candidates, slots, |entity| supported.contains(&entity));
        // One new Charger serves a few Defenders, and only those whose Charge
        // outlasts its construction and delivery; scoring sites for a whole
        // army outgrew the budget.
        let mut defenders = candidates.clone();
        if defenders.len() > 2 * tuning.charge.max_defenders_per_charger as usize {
            defenders.sort_by(|a, b| b.lethal_tick.total_cmp(&a.lethal_tick));
            defenders.truncate(2 * tuning.charge.max_defenders_per_charger as usize);
        }
        let mut open_slots = *slots;

        for (entity, transform, _, plan, ..) in &existing {
            if open_slots == 0 || defenders.is_empty() {
                break;
            }
            let Some(reservation) = reservations.get_mut(entity) else {
                continue;
            };
            if reservation.swarm != swarm
                || matches!(reservation.progress, Progress::Stocked)
                || now - reservation.last_progress > PROGRESS_GRACE
            {
                continue;
            }
            routes.pending_delivery = None;
            let mut complete = true;
            let mut allow_site = || {
                complete = complete && allow_work();
                complete
            };
            let (_timely, covered) = estimate_supply(
                *entity,
                work,
                tuning,
                &mut routes,
                transform,
                plan.map(PlannedStructure::available_work),
                &mut allow_site,
            )
            .map_or((0, BTreeSet::new()), |mut site| {
                score_service(
                    &mut site,
                    navigation,
                    tuning,
                    &defenders,
                    open_slots,
                    &mut allow_site,
                )
            });
            let mut provisionally_covered = BTreeSet::new();
            if let Some(quote) = routes.pending_delivery.take()
                && covered.is_empty()
                && now - reservation.last_viable_progress() <= PROGRESS_GRACE
            {
                let mut pending =
                    delivery_at(InteractionRegion::structure(transform), quote, tuning);
                provisionally_covered = score_service(
                    &mut pending,
                    navigation,
                    tuning,
                    &defenders,
                    open_slots,
                    &mut allow_site,
                )
                .1;
            }
            if !complete {
                continue 'swarm;
            }
            if !covered.is_empty() {
                reservation.last_plausible = now;
                reservation.promised = covered;
            }
            reservation
                .promised
                .retain(|&entity| inputs.bots.contains(entity));
            if now - reservation.last_viable_progress() <= PROGRESS_GRACE {
                reserve_covered(&mut defenders, &mut open_slots, |defender| {
                    reservation.promised.contains(&defender)
                        || provisionally_covered.contains(&defender)
                });
            }
        }
        // One stalled site and one overlapping replacement can coexist while
        // the original cannot supply the same Defenders.
        for reservation in reservations.values() {
            if reservation.swarm == swarm
                && !matches!(reservation.progress, Progress::Stocked)
                && reservation
                    .replacement
                    .is_some_and(|entity| reservations.contains_key(&entity))
            {
                reserve_covered(&mut defenders, &mut open_slots, |defender| {
                    reservation.promised.contains(&defender)
                });
            }
        }
        if open_slots == 0
            || defenders.is_empty()
            || work.workers.is_empty()
            || work.stock.is_empty()
            || work.haulers.is_empty()
        {
            continue;
        }

        let mut defend_cells = grid
            .iter_active_cells()
            .filter_map(|(cell, intent)| {
                intent.has_owned(IntentKind::Defend, swarm).then_some(cell)
            })
            .collect::<Vec<_>>();
        defend_cells.sort_unstable_by_key(|cell| (cell.x, cell.y));
        let lattice = lattices
            .entry(swarm)
            .or_insert_with(|| SiteLattice::build(&defend_cells, &obstacles));
        if !lattice.is_for(&defend_cells, &obstacles) {
            *lattice = SiteLattice::build(&defend_cells, &obstacles);
        }
        let layout = layout.get_or_insert_with(|| access.snapshot());
        let shortlist = site_shortlist(lattice, work, &defenders, {
            let known = access.known_status(layout, &grid, swarm, PlannedKind::Charger);
            move |position| known(position) == Some(AccessStatus::Rejected)
        });
        if shortlist.is_empty() || !allow_work() {
            continue;
        }
        let cursor = rank_cursor.entry(swarm).or_default();
        let ranked = rank_sites(
            shortlist,
            work,
            &service,
            &mut routes,
            (&defenders, open_slots),
            cursor,
            &mut allow_work,
        );
        let chosen = {
            let known = access.known_status(layout, &grid, swarm, PlannedKind::Charger);
            choose_site(
                ranked,
                |site| {
                    let status = access.site_status(
                        layout,
                        &grid,
                        swarm,
                        PlannedKind::Charger,
                        site.position,
                    );
                    if let Some(counters) = counters.as_deref_mut() {
                        counters.record(
                            swarm,
                            if status == AccessStatus::Pending {
                                BattleEvent::ChargerSitePending
                            } else {
                                BattleEvent::ChargerSiteDecided
                            },
                        );
                    }
                    status
                },
                |site| known(site.position) == Some(AccessStatus::Accepted),
            )
        };
        let Some(site) = chosen else {
            continue;
        };
        let entity = commands
            .spawn((
                PlannedStructure::new(PlannedKind::Charger, site.cell)
                    .with_work_budget(tuning.construction.work_ticks),
                OwnerSwarm(owner),
                planned_visual_components(
                    PlannedKind::Charger,
                    &inputs.structure_sprites,
                    site.position,
                ),
            ))
            .id();
        if let Some(counters) = counters.as_deref_mut() {
            counters.record(swarm, BattleEvent::ChargerPlanStarted);
        }
        let transform = PlannedKind::Charger.footprint_transform(site.position.extend(0.0));
        layout.reserve(swarm, transform);
        obstacles.push(Obstacle::structure(&transform));
        for reservation in reservations.values_mut().filter(|reservation| {
            reservation.swarm == swarm
                && now - reservation.last_viable_progress() > PROGRESS_GRACE
                && !reservation.promised.is_disjoint(&site.covered)
        }) {
            reservation.replacement = Some(entity);
        }
        reservations.insert(
            entity,
            ServiceReservation {
                swarm,
                progress: Progress::Building {
                    work: tuning.construction.work_ticks,
                    travel: f32::INFINITY,
                },
                last_progress: now,
                last_plausible: now,
                promised: site.covered,
                replacement: None,
            },
        );
    }
    publish_reservations(
        &mut commands,
        &inputs.published_reservations,
        &demand,
        reservations,
        now,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_accepted_site_wins_while_a_better_one_waits() {
        use AccessStatus::{Accepted, Pending, Rejected};
        let choose = |statuses: &[AccessStatus]| {
            let mut asked = Vec::new();
            let chosen = choose_site(
                0..statuses.len(),
                |&site| {
                    asked.push(site);
                    statuses[site]
                },
                |&site| statuses[site] == Accepted,
            );
            (chosen, asked)
        };
        assert_eq!(choose(&[Accepted, Accepted]), (Some(0), vec![0]));
        assert_eq!(choose(&[Rejected, Accepted]), (Some(1), vec![0, 1]));
        assert_eq!(
            choose(&[Pending, Rejected, Accepted]),
            (Some(2), vec![0]),
            "no new check starts behind a waiting site"
        );
        assert_eq!(choose(&[Pending, Pending]), (None, vec![0]));
    }
}
