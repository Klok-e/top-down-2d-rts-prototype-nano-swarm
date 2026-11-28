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
        defender: ChargerServiceDefender,
        deadline: f32,
        earliest_rotation: f32,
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
        let depart = first_mineral.max(earliest_rotation);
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
        Some(first_pulse_after_arrival(depart + trip.ticks, &tuning.charge).max(pulse_minerals))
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
            waypoints: Vec::new(),
        });
    }
    if navigation
        .segment_clear_with_budget(from, closest, allow_work)
        .ok()?
    {
        return (straight <= max_ticks * speed).then_some(Trip {
            ticks: straight / speed,
            endpoint: closest,
            waypoints: Vec::new(),
        });
    }
    let RouteOutcome::Found(route) =
        navigation.route_without_paint(from, RouteGoal::Interaction(region), &mut *allow_work)?
    else {
        return None;
    };
    let mut prev = from;
    let mut distance = 0.0;
    for &waypoint in &route.waypoints {
        if !allow_work() {
            return None;
        }
        distance += prev.distance(waypoint);
        prev = waypoint;
    }
    (distance <= max_ticks * speed).then_some(Trip {
        ticks: distance / speed,
        endpoint: prev,
        waypoints: route.waypoints,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
