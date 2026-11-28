//! Estimates of when a Defender can receive its first Charger pulse.

mod forecast;
pub(crate) use forecast::ServiceForecast;

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    intent::IntentGrid,
    navigation::{Navigation, RouteGoal, RouteOutcome},
    tuning::{ChargeTuning, Tuning},
};

use super::{
    Charge, Charger, ChargerAssignment, ChargerProgress, ChargerPulseProgress, CombatIdentity,
    DefenderResponse, DefenderRotationCandidate, DefenderRotationDuty, DefenderRout,
    EmptyChargeProgress, Health, InteractionRegion, Nanobot, NanobotType, OwnerSwarm,
    RemainingTravel, SupportCondition, Swarm, SwarmId, SwarmMember, WorkBlocked,
    charge::charger_can_serve_in_owned_zone, combat_key, defender_rotation_capacity,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct ChargerServiceDefender {
    pub entity: Entity,
    pub position: Vec2,
    pub charge: Charge,
}

#[derive(Clone, Copy)]
pub(super) struct ProspectiveDefender {
    pub state: ChargerServiceDefender,
    pub lethal_tick: f32,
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
            Option<&'static CombatIdentity>,
        ),
    >,
    defenders: Query<
        'w,
        's,
        (
            Entity,
            &'static NanobotType,
            &'static SwarmMember,
            &'static Transform,
            &'static Charge,
            Option<&'static Health>,
            Option<&'static CombatIdentity>,
            Has<DefenderResponse>,
            Has<DefenderRout>,
            Option<&'static ChargerAssignment>,
            Option<&'static ChargerProgress>,
            Option<&'static EmptyChargeProgress>,
            Option<&'static ChargerPulseProgress>,
            Option<&'static RemainingTravel>,
            Has<WorkBlocked>,
        ),
        With<Nanobot>,
    >,
    swarms: Query<'w, 's, &'static SwarmId, With<Swarm>>,
}

pub(super) struct PendingService {
    region: InteractionRegion,
    minerals: u32,
    pub(super) mineral_ready: f32,
    mineral_interval: f32,
    mineral_batch: u32,
    slots_used: usize,
    minerals_used: u32,
}

impl PendingService {
    pub(super) fn new(
        region: InteractionRegion,
        minerals: u32,
        mineral_ready: f32,
        mineral_interval: f32,
        mineral_batch: u32,
    ) -> Self {
        Self {
            region,
            minerals,
            mineral_ready,
            mineral_interval,
            mineral_batch,
            slots_used: 0,
            minerals_used: 0,
        }
    }

    pub(super) fn next_pulse(
        &self,
        navigation: &Navigation,
        tuning: &Tuning,
        defender: ProspectiveDefender,
        deadline: f32,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<f32> {
        let available = self.minerals.checked_sub(self.minerals_used)?;
        if available == 0 || self.slots_used >= tuning.charge.max_defenders_per_charger as usize {
            return None;
        }
        let pulse_cost = available.min(tuning.charge.material_per_pulse);
        let first_mineral = self.mineral_ready
            + self.mineral_interval * (self.minerals_used / self.mineral_batch) as f32;
        let pulse_minerals = self.mineral_ready
            + self.mineral_interval
                * ((self.minerals_used + pulse_cost - 1) / self.mineral_batch) as f32;
        let (_, earliest_rotation) = charge_window(defender.state.charge, tuning);
        let low_at = (earliest_rotation.ceil() - 1.0).max(0.0);
        // A quote of one tick means unload at future index zero, after Charge
        // runs. The mineral is available for admission at index one.
        let depart = first_mineral.ceil().max(low_at);
        if !depart.is_finite() || depart >= defender.lethal_tick {
            return None;
        }
        let interval = f32::from(tuning.charge.pulse_interval_ticks);
        let travel_limit = (deadline - depart - interval).floor();
        let pulse_minerals = pulse_minerals.ceil();
        if travel_limit < 1.0 || pulse_minerals > deadline {
            return None;
        }
        let trip = route_to(
            navigation,
            defender.state.position,
            self.region,
            travel_limit,
            tuning,
            allow_work,
        )?;
        let arrival = depart + trip.ticks.ceil().max(1.0);
        Some(first_pulse_after_arrival(arrival, &tuning.charge).max(pulse_minerals))
    }

    pub(super) fn reserve_pulse(&mut self, tuning: &Tuning) {
        self.slots_used += 1;
        self.minerals_used +=
            (self.minerals - self.minerals_used).min(tuning.charge.material_per_pulse);
    }
}

pub(super) fn first_pulse_after_arrival(arrival: f32, tuning: &ChargeTuning) -> f32 {
    arrival + f32::from(tuning.pulse_interval_ticks)
}

pub(crate) fn planning_charge_threshold(tuning: &Tuning) -> f32 {
    tuning.charge.low_threshold
        + tuning.charge.drain_per_tick
            * (tuning.construction.work_ticks + super::CHARGER_DELIVERY_ALLOWANCE_TICKS) as f32
}

pub(super) fn charge_window(defender: Charge, tuning: &Tuning) -> (f32, f32) {
    let charge = &tuning.charge;
    if charge.drain_per_tick == 0.0 {
        let deadline = if defender.is_empty() {
            0.0
        } else {
            f32::INFINITY
        };
        let earliest_rotation = if defender.needs_rotation(charge) {
            0.0
        } else {
            f32::INFINITY
        };
        return (deadline, earliest_rotation);
    }
    (
        defender.current / charge.drain_per_tick,
        ((defender.current - charge.low_threshold) / charge.drain_per_tick).max(0.0),
    )
}

pub(super) fn minimum_travel_ticks(from: Vec2, region: InteractionRegion, tuning: &Tuning) -> f32 {
    (from.distance(region.approach(from)) - 4.0).max(0.0) / tuning.logistics.bot_speed
}

pub(super) struct Trip {
    pub(super) ticks: f32,
    pub(super) endpoint: Vec2,
    waypoints: Vec<Vec2>,
}

impl Trip {
    fn position_after(
        &self,
        mut position: Vec2,
        mut distance: f32,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<Vec2> {
        let waypoints = if self.waypoints.is_empty() {
            std::slice::from_ref(&self.endpoint)
        } else {
            &self.waypoints
        };
        for &waypoint in waypoints {
            if !allow_work() {
                return None;
            }
            let leg = waypoint - position;
            let length = leg.length();
            if distance < length {
                return Some(position + leg * (distance / length));
            }
            position = waypoint;
            distance -= length;
        }
        Some(position)
    }
}

pub(super) fn route_to(
    navigation: &Navigation,
    from: Vec2,
    region: InteractionRegion,
    max_ticks: f32,
    tuning: &Tuning,
    allow_work: &mut dyn FnMut() -> bool,
) -> Option<Trip> {
    try_route_to(navigation, from, region, max_ticks, tuning, allow_work)
        .ok()
        .flatten()
}

fn try_route_to(
    navigation: &Navigation,
    from: Vec2,
    region: InteractionRegion,
    max_ticks: f32,
    tuning: &Tuning,
    allow_work: &mut dyn FnMut() -> bool,
) -> Result<Option<Trip>, ()> {
    let speed = tuning.logistics.bot_speed;
    let closest = region.approach(from);
    let straight = from.distance(closest);
    if straight > max_ticks * speed + 4.0 {
        return Ok(None);
    }
    if !allow_work() {
        return Err(());
    }
    if region.contains(from) && navigation.point_clear_with_budget(from, allow_work)? {
        return Ok(Some(Trip {
            ticks: 0.0,
            endpoint: from,
            waypoints: Vec::new(),
        }));
    }
    if navigation.segment_clear_with_budget(from, closest, allow_work)? {
        return Ok((straight <= max_ticks * speed).then_some(Trip {
            ticks: straight / speed,
            endpoint: closest,
            waypoints: Vec::new(),
        }));
    }
    let RouteOutcome::Found(route) = navigation
        .route_without_paint(from, RouteGoal::Interaction(region), &mut *allow_work)
        .ok_or(())?
    else {
        return Ok(None);
    };
    let mut prev = from;
    let mut distance = 0.0;
    for &waypoint in &route.waypoints {
        if !allow_work() {
            return Err(());
        }
        distance += prev.distance(waypoint);
        prev = waypoint;
    }
    Ok((distance <= max_ticks * speed).then_some(Trip {
        ticks: distance / speed,
        endpoint: prev,
        waypoints: route.waypoints,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prospective_service_requires_admission_before_death_but_allows_a_later_pulse() {
        let tuning = Tuning::default();
        let region = InteractionRegion::structure(&Transform::default());
        let navigation = Navigation::new(&IntentGrid::new(2, 2), Vec::new());
        let defender = ProspectiveDefender {
            state: ChargerServiceDefender {
                entity: Entity::from_bits(1),
                position: region.approach(Vec2::X * 100.0),
                charge: Charge {
                    current: 0.0,
                    max: tuning.charge.max_charge,
                },
            },
            lethal_tick: 10.0,
        };
        let pulse = |minerals_ready, deadline| {
            let service = PendingService::new(region, 3, minerals_ready, 0.0, 3);
            service.next_pulse(&navigation, &tuning, defender, deadline, &mut || true)
        };
        let expected = 10.0 + f32::from(tuning.charge.pulse_interval_ticks);
        assert_eq!(pulse(9.0, expected), Some(expected));
        assert_eq!(pulse(10.0, expected + 1.0), None);
        assert_eq!(pulse(9.0, expected - 1.0), None);
    }

    #[test]
    fn interrupted_trip_projects_along_the_route_through_a_turn() {
        let endpoint = Vec2::splat(20.);
        let trip = Trip {
            ticks: 8.,
            endpoint,
            waypoints: vec![Vec2::X * 20., endpoint],
        };
        assert_eq!(
            trip.position_after(Vec2::ZERO, 25., &mut || true),
            Some(Vec2::new(20., 5.))
        );
    }
}
