//! Hauler behaviour and automatic stockpile creation.
//!
//! Haulers move large physical loads between logistics buffers:
//! source stockpiles, sink stockpiles, and terminal consumers
//! (production facilities / stations). Deposits are worker-only
//! sources under the tiered logistics model; legacy manual hauler
//! assignments can still drain them defensively for tests.

pub(super) mod restart;

use crate::battle_statistics::{BattleCounters, BattleEvent};
use crate::{intent::IntentGrid, tuning::Tuning};
use bevy::{ecs::system::SystemParam, prelude::*};

use crate::nanobot::{
    Cargo, InteractionRegion, LogisticsReservation, OwnerSwarm, PlannedStructure,
    ProductionFacility, SupportCondition,
    components::{DirectMovementComponent, Nanobot, Swarm, SwarmId, SwarmMember},
    logistics_leg::{Destination, DestinationRole},
    power::{PowerShortfalls, PowerStation},
};
use crate::navigation::{ConnectivityStatus, Navigation, RouteGoal};
use crate::resources::{
    ResourceDeposit, ResourceKind, ResourceLedger, SinkUpkeep, Stockpile, StockpileRole,
};

/// Backwards-compatible name for the shared cargo carried by a Hauler.
/// Cargo exists during gradual loading and remains after loading completes.
pub type HaulerLoad = Cargo;

/// Marks a Hauler as committed to a specific `(source, sink)` pair.
/// In normal tiered logistics, `source` is a non-empty stockpile and
/// `sink` is a sink stockpile or terminal consumer. Defensive legacy
/// paths still tolerate deposit sources for hand-seeded assignments.
/// Both are kept on the same component because the hauler commits to
/// the whole trip in the assignment system rather than picking the
/// sink at delivery time.
#[derive(Debug, Component, Clone, Copy)]
pub struct HaulerAssignment {
    pub source: Entity,
    pub sink: Entity,
    /// The original pickup tier remains authoritative if the source is destroyed.
    pub pickup_role: StockpileRole,
}

/// Marks a Hauler as standing at its assigned source and loading cargo.
#[derive(Debug, Component, Default, Clone, Copy)]
pub struct HaulerLoading;

fn endpoint_is_operational(entity: Entity, conditions: &Query<&SupportCondition>) -> bool {
    conditions
        .get(entity)
        .map_or(true, |condition| condition.is_operational())
}

/// Detect a hauler that has arrived at its assigned source and
/// start loading from its exterior interaction region.
/// The `Without<HaulerLoading>` filter makes arrival idempotent; the
/// `Without<HaulerLoad>` filter keeps a Carrying hauler from being
/// re-loaded when it happens to be at the source between trips.
#[allow(clippy::type_complexity)]
pub fn hauler_arrive_source_system(
    mut commands: Commands,
    haulers: Query<
        (
            Entity,
            &Transform,
            &HaulerAssignment,
            Option<&LogisticsReservation>,
        ),
        (
            Without<super::WorkBlocked>,
            With<Nanobot>,
            With<HaulerAssignment>,
            Without<DirectMovementComponent>,
            Without<HaulerLoading>,
            Without<HaulerLoad>,
        ),
    >,
    deposits: Query<(&ResourceDeposit, &Transform)>,
    stockpiles: Query<(&Stockpile, &Transform)>,
    stations: Query<(&PowerStation, &Transform)>,
    conditions: Query<&SupportCondition>,
) {
    for (entity, transform, assignment, reservation) in &haulers {
        if !endpoint_is_operational(assignment.source, &conditions) {
            release_hauler_trip(&mut commands, entity);
            continue;
        }
        let region = if let Ok((d, t)) = deposits.get(assignment.source) {
            InteractionRegion::deposit(t, d.radius)
        } else if let Ok((_, t)) = stockpiles.get(assignment.source) {
            InteractionRegion::structure(t)
        } else if let Ok((_, t)) = stations.get(assignment.source) {
            InteractionRegion::structure(t)
        } else {
            // Source entity disappeared; drop the assignment and
            // let a later tick reassign.
            release_hauler_trip(&mut commands, entity);
            continue;
        };
        if region.contains(transform.translation.truncate()) {
            let kind = reservation
                .map(|reservation| reservation.kind)
                .unwrap_or(ResourceKind::Minerals);
            commands.entity(entity).insert((
                HaulerLoading,
                Cargo::empty(kind),
                super::MaterialWorkProgress::default(),
            ));
        } else {
            // Restore the final work goal while the source commitment remains active.
            commands
                .entity(entity)
                .insert(region.movement_from(transform.translation.truncate()));
        }
    }
}

/// Drain one mineral from the assigned source after each material-work
/// interval while the hauler is at the source and the load is
/// not full. When the load is full or the source empties (or
/// disappears), transition the hauler to Carrying.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn hauler_load_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    navigation: Res<Navigation>,
    grid: Res<IntentGrid>,
    mut haulers: Query<
        (
            Entity,
            &mut Cargo,
            &Transform,
            &HaulerAssignment,
            Option<&mut LogisticsReservation>,
            &SwarmMember,
            &mut super::MaterialWorkProgress,
            Option<&mut super::RegionalLease>,
        ),
        (
            Without<super::WorkBlocked>,
            With<Nanobot>,
            With<HaulerLoading>,
        ),
    >,
    mut deposits: Query<(&mut ResourceDeposit, &Transform)>,
    mut source_stockpiles: Query<(&mut Stockpile, &Transform)>,
    source_stations: Query<(&PowerStation, &Transform)>,
    conditions: Query<&SupportCondition>,
    mut ledger: ResMut<ResourceLedger>,
    mut counters: Option<ResMut<BattleCounters>>,
) {
    for (entity, mut cargo, transform, assignment, mut reservation, swarm, mut work, lease) in
        &mut haulers
    {
        let target_amount = reservation
            .as_ref()
            .map(|reservation| reservation.amount)
            .unwrap_or(tuning.logistics.hauler_carry_capacity)
            .min(tuning.logistics.hauler_carry_capacity);
        let finish_reservation = |reservation: Option<&mut LogisticsReservation>, carried| {
            if let Some(reservation) = reservation {
                reservation.source_remaining = 0;
                reservation.destination_remaining = carried;
            }
        };
        if !endpoint_is_operational(assignment.source, &conditions)
            || !endpoint_is_operational(assignment.sink, &conditions)
        {
            finish_reservation(reservation.as_deref_mut(), cargo.amount);
            commands.entity(entity).remove::<DirectMovementComponent>();
            transition_to_carrying(&mut commands, entity, cargo.amount);
            continue;
        }
        if cargo.amount >= target_amount {
            finish_reservation(reservation.as_deref_mut(), cargo.amount);
            transition_to_carrying(&mut commands, entity, cargo.amount);
            continue;
        }

        let (region, can_load) = if let Ok((deposit, target)) = deposits.get(assignment.source) {
            (
                Some(InteractionRegion::deposit(target, deposit.radius)),
                deposit.amount > 0,
            )
        } else if let Ok((stockpile, target)) = source_stockpiles.get(assignment.source) {
            (
                Some(InteractionRegion::structure(target)),
                stockpile.amount > 0,
            )
        } else {
            (
                source_stations
                    .get(assignment.source)
                    .ok()
                    .map(|(_, target)| InteractionRegion::structure(target)),
                false,
            )
        };
        if let Some(region) = region
            && !region.contains(transform.translation.truncate())
        {
            work.reset();
            if matches!(
                navigation.query_connectivity(
                    transform.translation.truncate(),
                    RouteGoal::Interaction(region)
                ),
                ConnectivityStatus::Unreachable
            ) {
                finish_reservation(reservation.as_deref_mut(), cargo.amount);
                commands.entity(entity).remove::<DirectMovementComponent>();
                transition_to_carrying(&mut commands, entity, cargo.amount);
            } else {
                commands
                    .entity(entity)
                    .insert(region.movement_from(transform.translation.truncate()));
            }
            continue;
        }

        if can_load && let Some(mut lease) = lease {
            lease.record_work();
        }
        if !work.completes_unit(tuning.logistics.material_work_ticks) {
            continue;
        }

        if let Ok((mut deposit, deposit_transform)) = deposits.get_mut(assignment.source) {
            if deposit.amount == 0 {
                finish_reservation(reservation.as_deref_mut(), cargo.amount);
                transition_to_carrying(&mut commands, entity, cargo.amount);
                continue;
            }
            let can_still_carry = target_amount - cargo.amount;
            let actual = tuning
                .logistics
                .hauler_transfer_per_pulse
                .min(deposit.amount)
                .min(can_still_carry);
            cargo.amount += actual;
            deposit.amount -= actual;
            ledger.extract_for(swarm.0, deposit.kind, actual);
            if let Some(counters) = counters.as_deref_mut() {
                let painted = super::gather::painted_gather_regions(
                    &grid,
                    swarm.0,
                    *deposit_transform,
                    deposit.radius,
                )
                .next()
                .is_some();
                counters.record(
                    swarm.0,
                    BattleEvent::Gathered {
                        amount: actual,
                        deposit: assignment.source,
                        painted,
                    },
                );
            }
            if let Some(reservation) = reservation.as_deref_mut() {
                reservation.source_remaining = reservation.source_remaining.saturating_sub(actual);
            }
            continue;
        }

        if let Ok((mut stockpile, _)) = source_stockpiles.get_mut(assignment.source) {
            if stockpile.amount == 0 {
                finish_reservation(reservation.as_deref_mut(), cargo.amount);
                transition_to_carrying(&mut commands, entity, cargo.amount);
                continue;
            }
            let can_still_carry = target_amount - cargo.amount;
            let actual = tuning
                .logistics
                .hauler_transfer_per_pulse
                .min(stockpile.amount)
                .min(can_still_carry);
            cargo.amount += actual;
            stockpile.amount -= actual;
            if let Some(reservation) = reservation.as_deref_mut() {
                reservation.source_remaining = reservation.source_remaining.saturating_sub(actual);
            }
            continue;
        }

        if source_stations.get(assignment.source).is_ok() {
            finish_reservation(reservation.as_deref_mut(), cargo.amount);
            transition_to_carrying(&mut commands, entity, cargo.amount);
            continue;
        }

        finish_reservation(reservation.as_deref_mut(), cargo.amount);
        transition_to_carrying(&mut commands, entity, cargo.amount);
    }
}

fn transition_to_carrying(commands: &mut Commands, entity: Entity, amount: u32) {
    if amount == 0 {
        release_hauler_trip(commands, entity);
    } else {
        commands
            .entity(entity)
            .remove::<(HaulerLoading, super::MaterialWorkProgress)>();
    }
}

pub(super) fn release_hauler_trip(commands: &mut Commands, entity: Entity) {
    commands.entity(entity).remove::<(
        HaulerAssignment,
        HaulerLoading,
        ReturningCargo,
        LogisticsReservation,
        super::MaterialWorkProgress,
        Cargo,
    )>();
}

/// A loaded Hauler returning minerals to a compatible Stockpile.
#[derive(Component)]
pub struct ReturningCargo;

fn logistics_owner(
    owner: Option<&OwnerSwarm>,
    swarms: &Query<&SwarmId, With<Swarm>>,
) -> Option<SwarmId> {
    owner.and_then(|owner| swarms.get(owner.0).ok()).copied()
}

fn reserved_destination_capacity(
    reservations: &Query<(Entity, &LogisticsReservation)>,
    destination: Entity,
    excluded: Option<Entity>,
) -> u32 {
    reservations
        .iter()
        .filter(|(entity, reservation)| {
            Some(*entity) != excluded && reservation.destination == destination
        })
        .map(|(_, reservation)| reservation.destination_remaining)
        .sum()
}

fn reservation_covers_destination(
    reservation: Option<&LogisticsReservation>,
    destination: Entity,
    amount: u32,
) -> bool {
    reservation.is_none_or(|reservation| {
        reservation.destination == destination
            && reservation.destination_remaining > 0
            && amount > 0
    })
}

/// Every buffer a Hauler can unload into: Stockpiles, Production Facility
/// hoppers, Power Stations, and Planned Structures awaiting their Build Cost.
#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct HaulDestinations<'w, 's> {
    stockpiles: Query<
        'w,
        's,
        (
            Entity,
            &'static mut Stockpile,
            &'static Transform,
            Option<&'static StockpileRole>,
            Option<&'static OwnerSwarm>,
            Option<&'static SinkUpkeep>,
        ),
    >,
    facilities: Query<
        'w,
        's,
        (
            Entity,
            &'static mut ProductionFacility,
            &'static Transform,
            Option<&'static OwnerSwarm>,
        ),
    >,
    stations: Query<
        'w,
        's,
        (
            Entity,
            &'static mut PowerStation,
            &'static Transform,
            Option<&'static OwnerSwarm>,
        ),
    >,
    plans: Query<
        'w,
        's,
        (
            Entity,
            &'static mut PlannedStructure,
            &'static Transform,
            Option<&'static OwnerSwarm>,
        ),
    >,
    conditions: Query<'w, 's, &'static SupportCondition>,
    swarms: Query<'w, 's, &'static SwarmId, With<Swarm>>,
}

impl HaulDestinations<'_, '_> {
    fn endpoint(
        &self,
        destination: Entity,
        tuning: &Tuning,
    ) -> Option<(Destination, &Transform, u32)> {
        let owner = |owner| logistics_owner(owner, &self.swarms);
        if let Ok((_, stockpile, transform, role, stockpile_owner, upkeep)) =
            self.stockpiles.get(destination)
        {
            Some((
                Destination {
                    kind: stockpile.kind,
                    role: DestinationRole::Stockpile(role.copied().unwrap_or_default()),
                    free_space: stockpile.free_space(),
                    owner: owner(stockpile_owner),
                    accepts_fill: SinkUpkeep::paid(upkeep),
                },
                transform,
                stockpile.capacity,
            ))
        } else if let Ok((_, facility, transform, facility_owner)) =
            self.facilities.get(destination)
        {
            Some((
                Destination {
                    kind: facility.input_kind,
                    role: DestinationRole::ProductionFacility,
                    free_space: facility.claimable_space(tuning),
                    owner: owner(facility_owner),
                    accepts_fill: true,
                },
                transform,
                facility.claimable_capacity(tuning),
            ))
        } else if let Ok((_, station, transform, station_owner)) = self.stations.get(destination) {
            Some((
                Destination {
                    kind: station.kind,
                    role: DestinationRole::PowerStation,
                    free_space: station.free_space(),
                    owner: owner(station_owner),
                    accepts_fill: true,
                },
                transform,
                station.capacity,
            ))
        } else if let Ok((_, plan, transform, plan_owner)) = self.plans.get(destination) {
            Some((
                Destination {
                    kind: ResourceKind::Minerals,
                    role: DestinationRole::PlannedStructure,
                    free_space: plan.minerals_needed(),
                    owner: owner(plan_owner),
                    accepts_fill: true,
                },
                transform,
                plan.mineral_cost(),
            ))
        } else {
            None
        }
    }

    /// Where a Hauler stands to unload `cargo` here, if the destination
    /// can still take it after `incoming_claims`.
    fn region(
        &self,
        destination: Entity,
        returning: bool,
        cargo: Cargo,
        swarm: SwarmId,
        incoming_claims: u32,
        tuning: &Tuning,
    ) -> Option<InteractionRegion> {
        if !endpoint_is_operational(destination, &self.conditions) {
            return None;
        }
        let (endpoint, transform, capacity) = self.endpoint(destination, tuning)?;
        endpoint
            .can_receive_load(
                swarm,
                Cargo {
                    amount: cargo.amount.min(capacity),
                    ..cargo
                },
                returning,
                incoming_claims,
            )
            .then(|| InteractionRegion::structure(transform))
    }

    fn free_space(&self, destination: Entity, tuning: &Tuning) -> u32 {
        self.endpoint(destination, tuning)
            .map_or(0, |(endpoint, ..)| endpoint.free_space)
    }

    /// Every destination, flagged when it is a Stockpile.
    fn candidates(&self) -> impl Iterator<Item = (Entity, bool)> + '_ {
        let terminals = self
            .facilities
            .iter()
            .map(|(entity, ..)| entity)
            .chain(self.stations.iter().map(|(entity, ..)| entity))
            .chain(self.plans.iter().map(|(entity, ..)| entity));
        self.stockpiles
            .iter()
            .map(|(entity, ..)| (entity, true))
            .chain(terminals.map(|entity| (entity, false)))
    }
}

/// Redirect loaded cargo when its destination is no longer valid.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn hauler_reroute_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut haulers: Query<
        (
            Entity,
            &Transform,
            &Cargo,
            &mut HaulerAssignment,
            &SwarmMember,
            Option<&LogisticsReservation>,
            Option<&ReturningCargo>,
        ),
        (With<Nanobot>, Without<HaulerLoading>),
    >,
    destinations: HaulDestinations,
    reservations: Query<(Entity, &LogisticsReservation)>,
    navigation: Res<Navigation>,
    identities: Query<&super::CombatIdentity>,
    mut ordered: Local<Vec<(u64, Entity)>>,
) {
    let mut same_tick_claims = std::collections::HashMap::<Entity, u32>::new();
    let identity = |entity: Entity| super::combat_key(entity, identities.get(entity).ok());
    ordered.clear();
    ordered.extend(
        haulers
            .iter()
            .filter(|(_, _, cargo, ..)| cargo.amount > 0)
            .map(|(entity, ..)| (identity(entity), entity)),
    );
    ordered.sort_unstable();
    for &(_, entity) in &*ordered {
        let Ok((_, transform, cargo, mut assignment, swarm_member, reservation, returning)) =
            haulers.get_mut(entity)
        else {
            continue;
        };
        let role = assignment.pickup_role;
        let position = transform.translation.truncate();
        let endpoint = |candidate, is_return, amount| {
            let incoming = reserved_destination_capacity(&reservations, candidate, Some(entity))
                .saturating_add(
                    same_tick_claims
                        .get(&candidate)
                        .copied()
                        .unwrap_or_default(),
                );
            destinations.region(
                candidate,
                is_return,
                Cargo { amount, ..*cargo },
                swarm_member.0,
                incoming,
                &tuning,
            )
        };
        if reservation_covers_destination(reservation, assignment.sink, cargo.amount)
            && let Some(current) = endpoint(
                assignment.sink,
                returning.is_some(),
                reservation.map_or(cargo.amount, |reservation| {
                    reservation.destination_remaining.min(cargo.amount)
                }),
            )
        {
            match navigation.query_connectivity(position, RouteGoal::Interaction(current)) {
                ConnectivityStatus::Connected { .. } | ConnectivityStatus::Pending => continue,
                ConnectivityStatus::Unreachable => {}
            }
        }
        let mut best: Option<(bool, f32, Entity, InteractionRegion)> = None;
        let mut pending_destination = false;
        for (candidate, is_stockpile) in destinations.candidates() {
            let ordinary = (role != StockpileRole::Sink || !is_stockpile)
                .then(|| endpoint(candidate, false, cargo.amount))
                .flatten();
            let (is_return, target) = if let Some(target) = ordinary {
                (false, target)
            } else if is_stockpile && let Some(target) = endpoint(candidate, true, cargo.amount) {
                (true, target)
            } else {
                continue;
            };
            let cost = match navigation.query_connectivity(position, RouteGoal::Interaction(target))
            {
                ConnectivityStatus::Connected { endpoint } => position.distance(endpoint),
                ConnectivityStatus::Pending => {
                    pending_destination |= !is_return;
                    continue;
                }
                ConnectivityStatus::Unreachable => continue,
            };
            if best
                .as_ref()
                .is_none_or(|(old_return, old_cost, old_entity, _)| {
                    (is_return, cost, identity(candidate), candidate.to_bits())
                        < (
                            *old_return,
                            *old_cost,
                            identity(*old_entity),
                            old_entity.to_bits(),
                        )
                })
            {
                best = Some((is_return, cost, candidate, target));
            }
        }
        if pending_destination && best.as_ref().is_none_or(|(is_return, ..)| *is_return) {
            release_destination_claim(&mut commands, entity, reservation);
            continue;
        }
        let Some((is_return, _, destination, target)) = best else {
            release_destination_claim(&mut commands, entity, reservation);
            continue;
        };
        let free_space = destinations.free_space(destination, &tuning);
        let claim = cargo.amount.min(
            free_space.saturating_sub(
                reserved_destination_capacity(&reservations, destination, Some(entity))
                    .saturating_add(
                        same_tick_claims
                            .get(&destination)
                            .copied()
                            .unwrap_or_default(),
                    ),
            ),
        );
        *same_tick_claims.entry(destination).or_default() += claim;
        assignment.sink = destination;
        let mut redirected =
            LogisticsReservation::new(assignment.source, destination, cargo.kind, cargo.amount);
        redirected.source_remaining = 0;
        redirected.destination_remaining = claim;
        commands
            .entity(entity)
            .insert((redirected, target.movement_from(position)));
        if is_return {
            commands.entity(entity).insert(ReturningCargo);
        } else {
            commands.entity(entity).remove::<ReturningCargo>();
        }
    }
}

fn release_destination_claim(
    commands: &mut Commands,
    entity: Entity,
    reservation: Option<&LogisticsReservation>,
) {
    if let Some(reservation) = reservation {
        let mut released = *reservation;
        released.destination_remaining = 0;
        commands.entity(entity).insert(released);
    }
    commands.entity(entity).remove::<DirectMovementComponent>();
}

/// Route loaded haulers only after revalidating the committed destination.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn hauler_carry_assign_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    haulers: Query<
        (
            Entity,
            &Transform,
            &Cargo,
            &HaulerAssignment,
            &SwarmMember,
            Option<&ReturningCargo>,
        ),
        (
            With<Nanobot>,
            With<Cargo>,
            Without<DirectMovementComponent>,
            Without<HaulerLoading>,
        ),
    >,
    destinations: HaulDestinations,
    reservations: Query<(Entity, &LogisticsReservation)>,
) {
    for (entity, transform, cargo, assignment, swarm_member, returning) in &haulers {
        if !reservation_covers_destination(
            reservations
                .get(entity)
                .ok()
                .map(|(_, reservation)| reservation),
            assignment.sink,
            cargo.amount,
        ) {
            continue;
        }
        let incoming = reserved_destination_capacity(&reservations, assignment.sink, Some(entity));
        let Some(sink) = destinations.region(
            assignment.sink,
            returning.is_some(),
            Cargo {
                amount: reservations
                    .get(entity)
                    .ok()
                    .map_or(cargo.amount, |(_, reservation)| {
                        reservation.destination_remaining.min(cargo.amount)
                    }),
                ..*cargo
            },
            swarm_member.0,
            incoming,
            &tuning,
        ) else {
            continue;
        };
        let hauler_pos = transform.translation.truncate();
        if sink.contains(hauler_pos) {
            continue;
        }
        let movement = sink.movement_from(hauler_pos);
        commands.entity(entity).insert(movement);
    }
}

/// Unload only into a destination that remains valid for cargo's source tier.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn hauler_delivery_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut haulers: Query<
        (
            Entity,
            &Transform,
            &mut Cargo,
            &HaulerAssignment,
            Option<&LogisticsReservation>,
            &SwarmMember,
            Option<&ReturningCargo>,
            Option<&mut super::MaterialWorkProgress>,
        ),
        (
            Without<super::WorkBlocked>,
            With<Nanobot>,
            With<Cargo>,
            With<HaulerAssignment>,
            Without<DirectMovementComponent>,
            Without<HaulerLoading>,
        ),
    >,
    mut destinations: HaulDestinations,
    reservations: Query<(Entity, &LogisticsReservation)>,
    (time, mut power_shortfalls): (Option<Res<Time<Fixed>>>, Option<ResMut<PowerShortfalls>>),
) {
    let mut destination_claims = std::collections::HashMap::<Entity, u32>::new();
    for (_, reservation) in &reservations {
        let total = destination_claims
            .entry(reservation.destination)
            .or_default();
        *total = total.saturating_add(reservation.destination_remaining);
    }

    for (entity, transform, mut load, assignment, reservation, swarm_member, returning, work) in
        &mut haulers
    {
        if !reservation_covers_destination(reservation, assignment.sink, load.amount) {
            continue;
        }
        let own_claim = reservation
            .filter(|reservation| reservation.destination == assignment.sink)
            .map(|reservation| reservation.destination_remaining)
            .unwrap_or_default();
        let incoming = destination_claims
            .get(&assignment.sink)
            .copied()
            .unwrap_or_default()
            .saturating_sub(own_claim);
        let Some(endpoint) = destinations.region(
            assignment.sink,
            returning.is_some(),
            Cargo {
                amount: reservation.map_or(load.amount, |reservation| {
                    reservation.destination_remaining.min(load.amount)
                }),
                ..*load
            },
            swarm_member.0,
            incoming,
            &tuning,
        ) else {
            continue;
        };
        if !endpoint.contains(transform.translation.truncate()) {
            if let Some(mut work) = work {
                work.reset();
            }
            continue;
        }
        let Some(mut work) = work else {
            commands
                .entity(entity)
                .insert(super::MaterialWorkProgress::default());
            continue;
        };
        if !work.completes_unit(tuning.logistics.material_work_ticks) {
            continue;
        }
        let transfer_limit = load
            .amount
            .min(tuning.logistics.hauler_transfer_per_pulse)
            .min(reservation.map_or(u32::MAX, |reservation| reservation.destination_remaining));
        let sink = assignment.sink;
        let actual = if let Ok((_, mut stockpile, ..)) = destinations.stockpiles.get_mut(sink) {
            let actual = transfer_limit.min(stockpile.free_space());
            stockpile.amount += actual;
            actual
        } else if let Ok((_, mut facility, ..)) = destinations.facilities.get_mut(sink) {
            let actual = transfer_limit.min(facility.input_free_space());
            facility.input_amount += actual;
            actual
        } else if let Ok((_, mut station, ..)) = destinations.stations.get_mut(sink) {
            let actual = transfer_limit.min(station.free_space());
            station.amount += actual;
            if actual > 0
                && let (Some(time), Some(shortfalls)) = (&time, power_shortfalls.as_deref_mut())
            {
                shortfalls.observe_station(sink, &station, time.elapsed());
            }
            actual
        } else if let Ok((_, mut plan, ..)) = destinations.plans.get_mut(sink) {
            plan.receive_minerals(transfer_limit)
        } else {
            0
        };
        if actual == 0 {
            continue;
        }
        load.amount -= actual;
        if let Some(reservation) = reservation {
            let remaining = if load.amount == 0 {
                0
            } else {
                reservation.destination_remaining.saturating_sub(actual)
            };
            let released = reservation.destination_remaining.saturating_sub(remaining);
            let total = destination_claims
                .entry(reservation.destination)
                .or_default();
            *total = total.saturating_sub(released);
        }
        if load.amount == 0 {
            release_hauler_trip(&mut commands, entity);
        } else if let Some(reservation) = reservation {
            let mut updated = *reservation;
            updated.destination_remaining = updated.destination_remaining.saturating_sub(actual);
            commands.entity(entity).insert(updated);
        }
    }
}

/// Plugin that wires the hauler systems into the Update
/// schedule. The chain runs after `move_velocity_system` so the
/// movement system has already pruned arrived bots (which is the
/// trigger the arrive and delivery systems wait for).
///
/// Note: the previous "instant stockpile" auto-creation system
/// (issue #8's `stockpile_auto_creation_system`) was removed in
/// issue #26. Sink Stockpiles now emerge through the planned
/// structure lifecycle in [`PlannedStructurePlugin`], where a
/// Build-painted cell plans a `PlannedKind::SinkStockpile` that
/// a Worker builds into a completed `Stockpile` stamped with
/// [`crate::resources::StockpileRole::Sink`]. Source Stockpiles
/// follow the same lifecycle but live in Gather cells (see
/// [`crate::nanobot::gather::source_stockpile_demand_system`]).
/// There is no longer a path that spawns a completed `Stockpile`
/// directly from Build paint.
pub struct HaulPlugin;

impl Plugin for HaulPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            FixedUpdate,
            (
                hauler_arrive_source_system,
                hauler_load_system,
                hauler_reroute_system,
                hauler_carry_assign_system,
                hauler_delivery_system,
            )
                .chain()
                .after(super::gather::worker_gather_delivery_system)
                .after(crate::nanobot::RegionalAllocationSet::Acquire)
                .after(crate::nanobot::NanobotSimulationSet::Movement),
        );
    }
}
