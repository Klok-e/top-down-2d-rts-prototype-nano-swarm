//! Estimates of when a Defender can receive its first Charger pulse.

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    intent::IntentGrid,
    navigation::{Navigation, RouteGoal, RouteOutcome},
    tuning::Tuning,
};

use super::{
    Charge, Charger, ChargerAssignment, ChargerProgress, ChargerPulseProgress, Health,
    InteractionRegion, Nanobot, OwnerSwarm, RemainingTravel, SupportCondition, Swarm, SwarmId,
    SwarmMember, WorkBlocked, charge::charger_can_serve_in_owned_zone, defender_rotation_capacity,
    minerals_to_fully_charge,
};

#[derive(Clone, Copy, Debug)]
pub struct ChargerServiceDefender {
    pub entity: Entity,
    pub position: Vec2,
    pub charge: Charge,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct ChargerService<'w, 's> {
    pub(super) navigation: Res<'w, Navigation>,
    pub(super) tuning: Res<'w, Tuning>,
    chargers: Query<
        'w,
        's,
        (
            Entity,
            &'static Charger,
            &'static Transform,
            &'static OwnerSwarm,
            Option<&'static SupportCondition>,
        ),
    >,
    rotations: Query<
        'w,
        's,
        (
            &'static SwarmMember,
            &'static Transform,
            &'static Charge,
            Option<&'static Health>,
            Option<&'static ChargerAssignment>,
            Option<&'static ChargerProgress>,
            Option<&'static ChargerPulseProgress>,
            Option<&'static RemainingTravel>,
            Has<WorkBlocked>,
        ),
        (
            With<Nanobot>,
            Or<(With<ChargerAssignment>, With<ChargerProgress>)>,
        ),
    >,
    defenders: Query<
        'w,
        's,
        (&'static SwarmMember, Option<&'static Health>),
        (With<Nanobot>, With<Charge>),
    >,
    swarms: Query<'w, 's, &'static SwarmId, With<Swarm>>,
}

impl ChargerService<'_, '_> {
    /// Select Defenders whose stocked Charger can supply a first pulse before depletion.
    /// Each accepted Defender uses one slot and at least one pulse from the forecast.
    pub fn timely_defenders(
        &self,
        swarm: SwarmId,
        grid: &IntentGrid,
        defenders: &[ChargerServiceDefender],
        allow_work: impl FnMut() -> bool,
    ) -> Vec<Entity> {
        self.timely_defenders_at(swarm, grid, defenders, |_| true, allow_work)
    }

    pub(crate) fn timely_defenders_at(
        &self,
        swarm: SwarmId,
        grid: &IntentGrid,
        defenders: &[ChargerServiceDefender],
        accepts: impl Fn(Entity) -> bool,
        mut allow_work: impl FnMut() -> bool,
    ) -> Vec<Entity> {
        let mut sites = self.stocked_sites(swarm, grid, &mut allow_work);
        let mut living = 0;
        for (member, health) in &self.defenders {
            if !allow_work() {
                return Vec::new();
            }
            living +=
                u32::from(member.0 == swarm && health.is_none_or(|health| health.current > 0));
        }
        let capacity = defender_rotation_capacity(living) as usize;
        let mut releases = sites
            .iter()
            .flat_map(|site| site.occupied_slots.iter().copied())
            .collect::<Vec<_>>();
        for (member, _, _, health, assignment, progress, ..) in &self.rotations {
            if !allow_work() {
                return Vec::new();
            }
            let target = assignment
                .map(|assignment| assignment.charger)
                .or_else(|| progress.map(|progress| progress.charger));
            if member.0 == swarm
                && health.is_none_or(|health| health.current > 0)
                && !sites.iter().any(|site| Some(site.entity) == target)
            {
                releases.push(1.0);
            }
        }
        sites.retain(|site| accepts(site.entity));
        releases.sort_unstable_by(f32::total_cmp);
        let mut ordered = defenders.to_vec();
        ordered.sort_unstable_by(|a, b| {
            a.charge
                .current
                .total_cmp(&b.charge.current)
                .then_with(|| a.entity.cmp(&b.entity))
        });
        let mut supported = Vec::new();
        for defender in ordered {
            if supported.len() >= capacity {
                break;
            }
            let released = (releases.len() + supported.len() + 1).saturating_sub(capacity);
            let admission_ready = if released == 0 {
                0.0
            } else {
                releases[released - 1]
            };
            if pick_service(
                &self.navigation,
                &self.tuning,
                &mut sites,
                defender,
                admission_ready,
                &mut allow_work,
            ) {
                supported.push(defender.entity);
            }
        }
        supported
    }

    pub(super) fn stocked_sites(
        &self,
        swarm: SwarmId,
        grid: &IntentGrid,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Vec<ServiceSite> {
        let mut sites = Vec::new();
        let charge_tuning = &self.tuning.charge;
        for (entity, charger, transform, owner, condition) in &self.chargers {
            if !allow_work() {
                break;
            }
            if self.swarms.get(owner.0) != Ok(&swarm)
                || !charger_can_serve_in_owned_zone(charger, swarm, condition, grid)
            {
                continue;
            }
            let region = InteractionRegion::structure(transform);
            let mut minerals = charger.amount;
            let mut released = Vec::new();
            let interval = f32::from(charge_tuning.pulse_interval_ticks);
            let mut complete = true;
            for (
                member,
                position,
                charge,
                health,
                assignment,
                progress,
                pulse,
                remaining,
                blocked,
            ) in &self.rotations
            {
                if !allow_work() {
                    complete = false;
                    break;
                }
                let target = assignment
                    .map(|assignment| assignment.charger)
                    .or_else(|| progress.map(|progress| progress.charger));
                if member.0 != swarm
                    || target != Some(entity)
                    || health.is_some_and(|health| health.current == 0)
                {
                    continue;
                }
                let position = position.translation.truncate();
                let travel = if blocked {
                    f32::INFINITY
                } else {
                    remaining.map(|remaining| remaining.0).map_or_else(
                        || {
                            route_to(
                                &self.navigation,
                                position,
                                region,
                                charge_tuning.low_threshold / charge_tuning.drain_per_tick,
                                &self.tuning,
                                allow_work,
                            )
                            .map_or(f32::INFINITY, |trip| trip.ticks)
                        },
                        |distance| distance / self.tuning.logistics.bot_speed,
                    )
                };
                let arrive_charge = charge.current - travel * charge_tuning.drain_per_tick;
                let cost = minerals_to_fully_charge(arrive_charge, charge.max, charge_tuning);
                let refill = interval * cost.div_ceil(charge_tuning.material_per_pulse) as f32;
                let saved_work = pulse.map_or(0.0, |pulse| f32::from(pulse.ticks_elapsed));
                released.push(travel + (refill - saved_work).max(0.0));
                minerals = minerals.saturating_sub(cost);
            }
            if complete {
                released.sort_unstable_by(f32::total_cmp);
                sites.push(ServiceSite {
                    entity,
                    region,
                    minerals,
                    mineral_ready: 0.0,
                    mineral_interval: 0.0,
                    mineral_batch: minerals.max(1),
                    occupied_slots: released,
                    slots_used: 0,
                    minerals_used: 0,
                });
            }
        }
        sites.sort_unstable_by_key(|site| site.entity);
        sites
    }
}

pub(super) struct ServiceSite {
    entity: Entity,
    pub(super) region: InteractionRegion,
    pub(super) minerals: u32,
    pub(super) mineral_ready: f32,
    pub(super) mineral_interval: f32,
    pub(super) mineral_batch: u32,
    occupied_slots: Vec<f32>,
    slots_used: usize,
    minerals_used: u32,
}

impl ServiceSite {
    pub(super) fn pending(
        entity: Entity,
        region: InteractionRegion,
        minerals: u32,
        mineral_ready: f32,
        mineral_interval: f32,
        mineral_batch: u32,
    ) -> Self {
        Self {
            entity,
            region,
            minerals,
            mineral_ready,
            mineral_interval,
            mineral_batch,
            occupied_slots: Vec::new(),
            slots_used: 0,
            minerals_used: 0,
        }
    }

    pub(super) fn next_pulse(
        &self,
        navigation: &Navigation,
        tuning: &Tuning,
        defender: ChargerServiceDefender,
        deadline: f32,
        earliest_rotation: f32,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<f32> {
        let available = self.minerals.checked_sub(self.minerals_used)?;
        if available == 0 || self.slots_used >= tuning.charge.max_defenders_per_charger as usize {
            return None;
        }
        let required_releases = (self.occupied_slots.len() + self.slots_used + 1)
            .saturating_sub(tuning.charge.max_defenders_per_charger as usize);
        let slot_ready = if required_releases == 0 {
            0.0
        } else {
            self.occupied_slots[required_releases - 1]
        };
        let pulse_cost = available.min(tuning.charge.material_per_pulse);
        let first_mineral = self.mineral_ready
            + self.mineral_interval * (self.minerals_used / self.mineral_batch) as f32;
        let pulse_minerals = self.mineral_ready
            + self.mineral_interval
                * ((self.minerals_used + pulse_cost - 1) / self.mineral_batch) as f32;
        let depart = first_mineral.max(slot_ready).max(earliest_rotation);
        let interval = f32::from(tuning.charge.pulse_interval_ticks);
        if !depart.is_finite() {
            return None;
        }
        let travel_limit = deadline - depart - interval;
        if travel_limit < 0.0 || pulse_minerals > deadline || !allow_work() {
            return None;
        }
        let trip = route_to(
            navigation,
            defender.position,
            self.region,
            travel_limit,
            tuning,
            allow_work,
        )?;
        Some((depart + trip.ticks + interval).max(pulse_minerals))
    }

    pub(super) fn reserve_pulse(&mut self, tuning: &Tuning) {
        self.slots_used += 1;
        self.minerals_used +=
            (self.minerals - self.minerals_used).min(tuning.charge.material_per_pulse);
    }
}

pub(super) fn pick_service(
    navigation: &Navigation,
    tuning: &Tuning,
    sites: &mut [ServiceSite],
    defender: ChargerServiceDefender,
    admission_ready: f32,
    allow_work: &mut dyn FnMut() -> bool,
) -> bool {
    let (deadline, depart) = charge_window(defender, tuning);
    let depart = depart.max(admission_ready);
    let mut best: Option<(f32, &mut ServiceSite)> = None;
    for site in sites {
        if !allow_work() {
            break;
        }
        let deadline = best.as_ref().map_or(deadline, |(tick, _)| *tick);
        if let Some(tick) =
            site.next_pulse(navigation, tuning, defender, deadline, depart, allow_work)
            && best.as_ref().is_none_or(|(best_tick, _)| tick < *best_tick)
        {
            best = Some((tick, site));
        }
    }
    if let Some((_, site)) = best {
        site.reserve_pulse(tuning);
        true
    } else {
        false
    }
}

pub(super) fn charge_window(defender: ChargerServiceDefender, tuning: &Tuning) -> (f32, f32) {
    let charge = &tuning.charge;
    if charge.drain_per_tick == 0.0 {
        let deadline = if defender.charge.is_empty() {
            0.0
        } else {
            f32::INFINITY
        };
        let earliest_rotation = if defender.charge.needs_rotation(charge) {
            0.0
        } else {
            f32::INFINITY
        };
        return (deadline, earliest_rotation);
    }
    (
        defender.charge.current / charge.drain_per_tick,
        ((defender.charge.current - charge.low_threshold) / charge.drain_per_tick).max(0.0),
    )
}

pub(super) struct Trip {
    pub(super) ticks: f32,
    pub(super) endpoint: Vec2,
}

pub(super) fn route_to(
    navigation: &Navigation,
    from: Vec2,
    region: InteractionRegion,
    max_ticks: f32,
    tuning: &Tuning,
    allow_work: &mut dyn FnMut() -> bool,
) -> Option<Trip> {
    let speed = tuning.logistics.bot_speed;
    let closest = region.approach(from);
    let straight = from.distance(closest);
    if !allow_work() || straight > max_ticks * speed + 4.0 {
        return None;
    }
    if region.contains(from) && navigation.point_clear_with_budget(from, allow_work).ok()? {
        return Some(Trip {
            ticks: 0.0,
            endpoint: from,
        });
    }
    if navigation
        .segment_clear_with_budget(from, closest, allow_work)
        .ok()?
    {
        return (straight <= max_ticks * speed).then_some(Trip {
            ticks: straight / speed,
            endpoint: closest,
        });
    }
    let RouteOutcome::Found(route) =
        navigation.route_without_paint(from, RouteGoal::Interaction(region), &mut *allow_work)?
    else {
        return None;
    };
    let mut prev = from;
    let mut distance = 0.0;
    for waypoint in route.waypoints {
        if !allow_work() {
            return None;
        }
        distance += prev.distance(waypoint);
        prev = waypoint;
    }
    (distance <= max_ticks * speed).then_some(Trip {
        ticks: distance / speed,
        endpoint: prev,
    })
}
