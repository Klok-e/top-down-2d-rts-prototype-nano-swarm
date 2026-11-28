use super::*;
use crate::nanobot::empty_charge_death_tick;
use std::collections::HashSet;

pub(crate) enum ServiceForecast {
    Frontline,
    Handoff,
    Planning { open_slots: usize },
    Withdrawal { hold_site: Option<Entity> },
}

pub(crate) struct TimelyService {
    pub supported: Vec<Entity>,
    pub complete: bool,
}

#[derive(Clone, Copy)]
struct ForecastDefender {
    state: ChargerServiceDefender,
    priority: DefenderRotationCandidate,
    charge_tick: f32,
    // Remaining unassigned ticks at empty Charge, including the lethal tick.
    empty_life: f32,
    needs_first_pulse: bool,
}

impl ForecastDefender {
    fn charge_at(&self, now: f32, tuning: &ChargeTuning) -> f32 {
        (self.state.charge.current - (now - self.charge_tick) * tuning.drain_per_tick).max(0.)
    }

    fn wait(mut self, tuning: &Tuning) -> WaitingDefender {
        if self.state.charge.current > tuning.charge.drain_per_tick {
            let interval = f32::from(tuning.charge.empty_damage_interval_ticks);
            self.empty_life = (self.empty_life / interval).ceil() * interval;
        }
        let (depletion, low) = charge_window(self.state.charge, tuning);
        let first_empty = (depletion.ceil() - 1.).max(0.);
        WaitingDefender {
            low_at: self.charge_tick + (low.ceil() - 1.).max(0.),
            admission_deadline: self.charge_tick + first_empty + self.empty_life - 1.,
            defender: self,
        }
    }
}

struct WaitingDefender {
    defender: ForecastDefender,
    low_at: f32,
    admission_deadline: f32,
}

struct ScheduledPulse {
    defender: ForecastDefender,
    site: usize,
    at: f32,
    departure: f32,
    arrival: f32,
    trip: Option<Trip>,
    work_from: f32,
    timely: bool,
    complete: bool,
}

impl ChargerService<'_, '_> {
    /// Select Defenders whose stocked Charger can supply a first pulse before depletion.
    /// Each accepted Defender uses one slot and at least one pulse from the forecast.
    pub fn timely_defenders(
        &self,
        swarm: SwarmId,
        grid: &IntentGrid,
        defenders: &[Entity],
        allow_work: impl FnMut() -> bool,
    ) -> Vec<Entity> {
        self.timely_defenders_at(
            swarm,
            grid,
            defenders,
            |_| true,
            ServiceForecast::Frontline,
            allow_work,
        )
        .supported
    }

    pub(crate) fn timely_defenders_at(
        &self,
        swarm: SwarmId,
        grid: &IntentGrid,
        defenders: &[Entity],
        accepts: impl Fn(Entity) -> bool,
        forecast: ServiceForecast,
        allow_work: impl FnMut() -> bool,
    ) -> TimelyService {
        self.forecast_with_navigation(
            (&self.navigation, grid),
            swarm,
            defenders,
            accepts,
            forecast,
            allow_work,
        )
    }

    pub(crate) fn observe_timely_defenders(
        &self,
        navigation: &Navigation,
        grid: &IntentGrid,
        swarm: SwarmId,
        defenders: &[Entity],
        allow_work: impl FnMut() -> bool,
    ) -> TimelyService {
        self.forecast_with_navigation(
            (navigation, grid),
            swarm,
            defenders,
            |_| true,
            ServiceForecast::Handoff,
            allow_work,
        )
    }

    fn forecast_with_navigation(
        &self,
        (navigation, grid): (&Navigation, &IntentGrid),
        swarm: SwarmId,
        defenders: &[Entity],
        accepts: impl Fn(Entity) -> bool,
        forecast: ServiceForecast,
        mut allow_work: impl FnMut() -> bool,
    ) -> TimelyService {
        let mut complete = true;
        let supported = self.forecast_inner(
            (navigation, grid),
            swarm,
            defenders,
            accepts,
            forecast,
            || {
                complete = complete && allow_work();
                complete
            },
        );
        TimelyService {
            supported,
            complete,
        }
    }

    fn forecast_inner(
        &self,
        (navigation, grid): (&Navigation, &IntentGrid),
        swarm: SwarmId,
        defenders: &[Entity],
        accepts: impl Fn(Entity) -> bool,
        forecast: ServiceForecast,
        mut allow_work: impl FnMut() -> bool,
    ) -> Vec<Entity> {
        if defenders.is_empty() {
            return Vec::new();
        }
        let targets: HashSet<_> = defenders.iter().copied().collect();
        let recovery_site = match forecast {
            ServiceForecast::Withdrawal { hold_site, .. } => hold_site,
            _ => None,
        };
        let mut queue = RotationQueue::default();
        for (entity, charger, transform, owner, condition, identity) in &self.chargers {
            if !allow_work() {
                return Vec::new();
            }
            if self.swarms.get(owner.0) == Ok(&swarm)
                && charger_can_serve_in_owned_zone(charger, swarm, condition, grid)
            {
                queue.sites.push(StockedSite {
                    entity,
                    key: combat_key(entity, identity),
                    region: InteractionRegion::structure(transform),
                    minerals: charger.amount,
                    accepts_new: accepts(entity),
                    slots_used: 0,
                    last_consumer: None,
                });
            }
        }
        if !queue.sites.iter().any(|site| site.accepts_new) {
            return Vec::new();
        }
        queue.sites.sort_unstable_by_key(|site| site.entity);
        for (
            entity,
            kind,
            member,
            position,
            charge,
            health,
            identity,
            responding,
            routing,
            assigned,
            progress,
            empty_charge,
            pulse,
            remaining,
            blocked,
        ) in &self.defenders
        {
            if !allow_work() {
                return Vec::new();
            }
            if member.0 != swarm
                || *kind != NanobotType::Defender
                || health.is_some_and(|h| h.current == 0)
            {
                continue;
            }
            queue.living += 1;
            let position = position.translation.truncate();
            let key = combat_key(entity, identity);
            let empty_ticks = empty_charge.map_or(0, |progress| progress.ticks_elapsed);
            let empty_life = health.map_or(f32::INFINITY, |health| {
                empty_charge_death_tick(0., health.current, empty_ticks, &self.tuning.charge) + 1.
            });
            let mut defender = ForecastDefender {
                state: ChargerServiceDefender {
                    entity,
                    position,
                    charge: *charge,
                },
                priority: DefenderRotationCandidate {
                    entity,
                    combat_key: key,
                    charge: charge.current,
                    duty: if responding {
                        DefenderRotationDuty::Tactical
                    } else {
                        DefenderRotationDuty::Staged
                    },
                },
                charge_tick: 0.,
                empty_life,
                needs_first_pulse: true,
            };
            if let Some(target) = assigned
                .map(|assignment| assignment.charger)
                .or_else(|| progress.map(|progress| progress.charger))
            {
                let Ok(site) = queue
                    .sites
                    .binary_search_by_key(&target, |site| site.entity)
                else {
                    defender.state.charge.current = defender.charge_at(1., &self.tuning.charge);
                    defender.charge_tick = 1.;
                    queue.releasing.push(defender);
                    continue;
                };
                let (travel, trip) = if blocked {
                    (f32::INFINITY, None)
                } else if let Some(remaining) = remaining {
                    (remaining.0 / self.tuning.logistics.bot_speed, None)
                } else {
                    let trip = route_to(
                        navigation,
                        position,
                        queue.sites[site].region,
                        f32::INFINITY,
                        &self.tuning,
                        &mut allow_work,
                    );
                    (trip.as_ref().map_or(f32::INFINITY, |trip| trip.ticks), trip)
                };
                let saved_ticks = pulse.map_or(0, |pulse| pulse.ticks_elapsed);
                let work_ticks = self
                    .tuning
                    .charge
                    .pulse_interval_ticks
                    .saturating_sub(saved_ticks)
                    .max(1);
                let at = travel.ceil() + f32::from(work_ticks);
                queue.sites[site].slots_used += 1;
                queue.active.push(ScheduledPulse {
                    defender,
                    site,
                    at,
                    departure: 0.,
                    arrival: travel.ceil(),
                    trip,
                    work_from: if progress.is_some() {
                        0.
                    } else {
                        travel.ceil() + 1.
                    },
                    timely: recovery_site == Some(target),
                    complete: false,
                });
                continue;
            }
            let waiting = defender.wait(&self.tuning);
            if routing || !waiting.low_at.is_finite() {
                if waiting.admission_deadline.is_finite() {
                    queue.non_candidate_deaths.push(waiting.admission_deadline);
                }
            } else {
                queue.waiting.push(waiting);
            }
        }
        queue.forecast(
            navigation,
            &self.tuning,
            &targets,
            forecast,
            &mut allow_work,
        )
    }
}

struct StockedSite {
    entity: Entity,
    key: u64,
    region: InteractionRegion,
    minerals: u32,
    accepts_new: bool,
    slots_used: usize,
    last_consumer: Option<u64>,
}

#[derive(Default)]
struct RotationQueue {
    sites: Vec<StockedSite>,
    waiting: Vec<WaitingDefender>,
    releasing: Vec<ForecastDefender>,
    non_candidate_deaths: Vec<f32>,
    active: Vec<ScheduledPulse>,
    living: u32,
}

impl RotationQueue {
    fn forecast(
        &mut self,
        navigation: &Navigation,
        tuning: &Tuning,
        targets: &HashSet<Entity>,
        forecast: ServiceForecast,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Vec<Entity> {
        let mut supported = Vec::new();
        let mut credited = vec![0; self.sites.len()];
        let mut now = 0.;
        loop {
            if !allow_work() {
                return supported;
            }
            let capacity = defender_rotation_capacity(self.living) as usize;
            // A pulse after N ticks of work finishes before the next admission at N.
            // Combat identity orders simultaneous work on the final mineral.
            self.active
                .sort_unstable_by_key(|p| p.defender.priority.combat_key);
            for pulse in &mut self.active {
                if !allow_work() {
                    return supported;
                }
                let site = &mut self.sites[pulse.site];
                if site.minerals == 0 || pulse.at > now {
                    continue;
                }
                if pulse.defender.needs_first_pulse
                    && pulse.timely
                    && targets.contains(&pulse.defender.state.entity)
                    && (!matches!(forecast, ServiceForecast::Frontline)
                        || (supported.len() < capacity
                            && credited[pulse.site] < tuning.charge.max_defenders_per_charger))
                {
                    supported.push(pulse.defender.state.entity);
                    if supported.len() == targets.len()
                        || matches!(forecast, ServiceForecast::Frontline)
                            && supported.len() == capacity
                        || matches!(forecast, ServiceForecast::Planning { open_slots }
                            if supported.len() == open_slots)
                        || matches!(forecast, ServiceForecast::Withdrawal { .. })
                    {
                        return supported;
                    }
                    credited[pulse.site] += 1;
                }
                pulse.consume(&mut site.minerals, &tuning.charge);
                if site.minerals == 0 {
                    site.last_consumer = Some(pulse.defender.priority.combat_key);
                }
            }
            if self
                .sites
                .iter()
                .all(|site| !site.accepts_new || site.minerals == 0)
                || !self.has_pending_target(now, tuning, targets, &forecast)
            {
                break;
            }
            if self
                .release_finished(now, navigation, tuning, allow_work)
                .is_none()
            {
                return supported;
            }
            if self
                .admit(now, navigation, tuning, &forecast, allow_work)
                .is_none()
            {
                return supported;
            }
            if matches!(forecast, ServiceForecast::Frontline)
                && supported.len() >= defender_rotation_capacity(self.living) as usize
                || !self.has_pending_target(now, tuning, targets, &forecast)
            {
                break;
            }
            let Some(next) = self
                .waiting
                .iter()
                .map(|w| w.low_at)
                .chain(self.active.iter().map(|p| p.at))
                .chain(self.waiting.iter().map(|w| w.admission_deadline))
                .chain(self.releasing.iter().map(|defender| defender.charge_tick))
                .chain(self.non_candidate_deaths.iter().copied())
                .filter(|&when| when > now && when.is_finite())
                .min_by(f32::total_cmp)
            else {
                break;
            };
            now = next;
        }
        supported
    }

    fn release_finished(
        &mut self,
        now: f32,
        navigation: &Navigation,
        tuning: &Tuning,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<()> {
        let mut exhausted = false;
        self.active.retain_mut(|pulse| {
            let site = &mut self.sites[pulse.site];
            if exhausted || !pulse.complete && site.last_consumer.is_none() {
                return true;
            }
            // Travellers already passed arrival, and earlier workers already
            // checked stock. Both still occupy their slot at this admission.
            let delayed = !pulse.complete
                && site.last_consumer.is_some_and(|consumer| {
                    pulse.work_from > now || pulse.defender.priority.combat_key < consumer
                });
            let release = if delayed { now + 1. } else { now };
            let Some(position) = pulse.position_at_release(
                now,
                release,
                site.region,
                navigation,
                tuning,
                allow_work,
            ) else {
                exhausted = true;
                return true;
            };
            let defender = &mut pulse.defender;
            defender.state.position = position;
            defender.state.charge.current = defender.charge_at(release, &tuning.charge);
            defender.charge_tick = release;
            defender.priority.duty = DefenderRotationDuty::Staged;
            self.releasing.push(*defender);
            site.slots_used -= 1;
            false
        });
        if exhausted {
            return None;
        }
        self.releasing.retain(|defender| {
            if defender.charge_tick <= now {
                self.waiting.push(defender.wait(tuning));
                false
            } else {
                true
            }
        });
        Some(())
    }

    fn has_pending_target(
        &self,
        now: f32,
        tuning: &Tuning,
        targets: &HashSet<Entity>,
        forecast: &ServiceForecast,
    ) -> bool {
        let requested = |defender: &ForecastDefender| {
            defender.needs_first_pulse && targets.contains(&defender.state.entity)
        };
        let can_rebook = |defender: &ForecastDefender| {
            matches!(forecast, ServiceForecast::Withdrawal { .. })
                || now < defender.charge_tick + charge_window(defender.state.charge, tuning).0
        };
        self.releasing.iter().any(requested)
            || self
                .waiting
                .iter()
                .any(|waiting| requested(&waiting.defender) && can_rebook(&waiting.defender))
            || self.active.iter().any(|pulse| {
                requested(&pulse.defender)
                    && (pulse.timely && pulse.at.is_finite() || can_rebook(&pulse.defender))
            })
    }

    fn admit(
        &mut self,
        now: f32,
        navigation: &Navigation,
        tuning: &Tuning,
        forecast: &ServiceForecast,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<()> {
        let before = self.non_candidate_deaths.len() + self.waiting.len();
        self.non_candidate_deaths.retain(|&death| death > now);
        self.waiting
            .retain(|candidate| candidate.admission_deadline > now);
        self.living -= (before - self.non_candidate_deaths.len() - self.waiting.len()) as u32;
        let occupied = self.active.len() + self.releasing.len();
        let places = (defender_rotation_capacity(self.living) as usize).saturating_sub(occupied);
        if places == 0 {
            return Some(());
        }
        let mut candidates = Vec::new();
        for (index, candidate) in self.waiting.iter().enumerate() {
            if !allow_work() {
                return None;
            }
            if candidate.low_at <= now {
                let charge = candidate.defender.charge_at(now + 1., &tuning.charge);
                candidates.push((
                    index,
                    DefenderRotationCandidate {
                        charge,
                        ..candidate.defender.priority
                    },
                ));
            }
        }
        candidates.sort_unstable_by(|(_, a), (_, b)| a.priority(b));
        let mut admitted = Vec::new();
        for (index, _) in candidates {
            if admitted.len() == places {
                break;
            }
            let waiting = &self.waiting[index];
            let mut defender = waiting.defender;
            if let Some((site, trip)) = self
                .nearest_site(navigation, tuning, defender.state.position, allow_work)
                .ok()?
            {
                // A fresh assignment adds movement after this tick's movement phase,
                // even if the Defender is already at the pad.
                let arrival = now + trip.ticks.ceil().max(1.);
                let at = first_pulse_after_arrival(arrival, &tuning.charge);
                let timely = match forecast {
                    ServiceForecast::Withdrawal { .. } => true,
                    _ => {
                        at <= defender.charge_tick + charge_window(defender.state.charge, tuning).0
                    }
                };
                defender.empty_life = defender.empty_life.min(waiting.admission_deadline - now);
                self.active.push(ScheduledPulse {
                    defender,
                    site,
                    at,
                    departure: now,
                    arrival,
                    trip: Some(trip),
                    work_from: arrival + 1.,
                    timely,
                    complete: false,
                });
                self.sites[site].slots_used += 1;
                admitted.push(index);
            }
        }
        admitted.sort_unstable();
        for index in admitted.into_iter().rev() {
            self.waiting.swap_remove(index);
        }
        Some(())
    }

    fn nearest_site(
        &self,
        navigation: &Navigation,
        tuning: &Tuning,
        position: Vec2,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Result<Option<(usize, Trip)>, ()> {
        let mut nearest: Option<(Trip, u64, usize)> = None;
        for (index, site) in self.sites.iter().enumerate() {
            if !allow_work() {
                return Err(());
            }
            if !site.accepts_new
                || site.minerals == 0
                || site.slots_used >= tuning.charge.max_defenders_per_charger as usize
            {
                continue;
            }
            let Some(trip) = try_route_to(
                navigation,
                position,
                site.region,
                f32::INFINITY,
                tuning,
                allow_work,
            )?
            else {
                continue;
            };
            if nearest.as_ref().is_none_or(|(best, key, ..)| {
                trip.ticks
                    .total_cmp(&best.ticks)
                    .then(site.key.cmp(key))
                    .is_lt()
            }) {
                nearest = Some((trip, site.key, index));
            }
        }
        Ok(nearest.map(|(trip, _, index)| (index, trip)))
    }
}

impl ScheduledPulse {
    fn position_at_release(
        &self,
        now: f32,
        release: f32,
        region: InteractionRegion,
        navigation: &Navigation,
        tuning: &Tuning,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<Vec2> {
        let position = self.defender.state.position;
        if now >= self.arrival {
            return Some(match &self.trip {
                Some(trip) => trip.endpoint,
                None if region.contains(position) => position,
                None => region.approach(position),
            });
        }
        let elapsed = release - self.departure;
        if !self.arrival.is_finite() || elapsed <= 0. {
            return Some(position);
        }
        // RemainingTravel supplies the live trip's duration. Resolve the geometry
        // only when dry stock interrupts that trip before arrival.
        let estimated;
        let trip = if let Some(trip) = &self.trip {
            trip
        } else {
            estimated = route_to(
                navigation,
                position,
                region,
                f32::INFINITY,
                tuning,
                allow_work,
            );
            let Some(trip) = &estimated else {
                return allow_work().then_some(position);
            };
            trip
        };
        trip.position_after(position, elapsed * tuning.logistics.bot_speed, allow_work)
    }

    fn consume(&mut self, minerals: &mut u32, tuning: &ChargeTuning) {
        *minerals = minerals.saturating_sub(tuning.material_per_pulse);
        let defender = &mut self.defender;
        let charge = &defender.state.charge;
        let filled = (defender.charge_at(self.at, tuning) + tuning.per_pulse).min(charge.max);
        self.complete = filled >= charge.max;
        defender.state.charge.current = filled;
        defender.charge_tick = self.at;
        defender.needs_first_pulse = false;
        self.at += f32::from(tuning.pulse_interval_ticks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_of_an_empty_target_finishes_without_admission_work() {
        let tuning = Tuning::default();
        let defender = Entity::from_bits(1);
        let charger = Entity::from_bits(2);
        let empty = ForecastDefender {
            state: ChargerServiceDefender {
                entity: defender,
                position: Vec2::splat(150.0),
                charge: Charge {
                    current: 0.0,
                    ..default()
                },
            },
            priority: DefenderRotationCandidate {
                entity: defender,
                combat_key: defender.to_bits(),
                charge: 0.0,
                duty: DefenderRotationDuty::Staged,
            },
            charge_tick: 0.0,
            empty_life: 10.0,
            needs_first_pulse: true,
        };
        let mut queue = RotationQueue {
            sites: vec![StockedSite {
                entity: charger,
                key: charger.to_bits(),
                region: InteractionRegion::structure(&Transform::default()),
                minerals: tuning.charge.material_per_pulse,
                accepts_new: true,
                slots_used: 0,
                last_consumer: None,
            }],
            waiting: vec![empty.wait(&tuning)],
            living: 1,
            ..default()
        };
        let mut work = 0;
        let supported = queue.forecast(
            &Navigation::new(&IntentGrid::new(2, 2), Vec::new()),
            &tuning,
            &HashSet::from([defender]),
            ServiceForecast::Handoff,
            &mut || {
                work += 1;
                work <= 1
            },
        );
        assert!(supported.is_empty());
        assert_eq!(work, 1);
    }

    #[test]
    fn incomplete_forecast_preserves_credited_first_pulse() {
        let tuning = Tuning::default();
        let region = InteractionRegion::structure(&Transform::default());
        let charger = Entity::from_bits(3);
        let credited = Entity::from_bits(1);
        let later = Entity::from_bits(2);
        let active = [(credited, 0.0), (later, 10.0)].map(|(entity, at)| ScheduledPulse {
            defender: ForecastDefender {
                state: ChargerServiceDefender {
                    entity,
                    position: region.approach(Vec2::X * 100.0),
                    charge: Charge::default(),
                },
                priority: DefenderRotationCandidate {
                    entity,
                    combat_key: entity.to_bits(),
                    charge: tuning.charge.max_charge,
                    duty: DefenderRotationDuty::Staged,
                },
                charge_tick: 0.0,
                empty_life: f32::INFINITY,
                needs_first_pulse: true,
            },
            site: 0,
            at,
            departure: 0.0,
            arrival: 0.0,
            trip: None,
            work_from: 0.0,
            timely: true,
            complete: false,
        });
        let mut queue = RotationQueue {
            sites: vec![StockedSite {
                entity: charger,
                key: charger.to_bits(),
                region,
                minerals: 2 * tuning.charge.material_per_pulse,
                accepts_new: true,
                slots_used: 2,
                last_consumer: None,
            }],
            active: active.into(),
            living: 4,
            ..default()
        };
        let mut offered = 0;
        let result = queue.forecast(
            &Navigation::new(&IntentGrid::new(2, 2), Vec::new()),
            &tuning,
            &HashSet::from([credited, later]),
            ServiceForecast::Handoff,
            &mut || {
                offered += 1;
                offered <= 2
            },
        );
        assert_eq!(offered, 3);
        assert_eq!(result, [credited]);
    }

    #[test]
    fn completed_frontline_forecast_does_not_spend_work_on_dry_release() {
        let tuning = Tuning::default();
        let pulse = |id, arrival, work_from, at| {
            let entity = Entity::from_bits(id);
            ScheduledPulse {
                defender: ForecastDefender {
                    state: ChargerServiceDefender {
                        entity,
                        position: Vec2::X * 200.,
                        charge: Charge::default(),
                    },
                    priority: DefenderRotationCandidate {
                        entity,
                        combat_key: id,
                        charge: tuning.charge.max_charge,
                        duty: DefenderRotationDuty::Staged,
                    },
                    charge_tick: 0.,
                    empty_life: f32::INFINITY,
                    needs_first_pulse: true,
                },
                site: 0,
                at,
                departure: 0.,
                arrival,
                trip: None,
                work_from,
                timely: true,
                complete: false,
            }
        };
        let active = vec![pulse(1, 0., 0., 1.), pulse(2, 100., 101., 220.)];
        let expected = active[0].defender.state.entity;
        let targets = active.iter().map(|p| p.defender.state.entity).collect();
        let sites = [(3, 0., 2), (4, 500., 0)]
            .map(|(id, x, slots_used)| StockedSite {
                entity: Entity::from_bits(id),
                key: id,
                region: InteractionRegion::structure(&Transform::from_xyz(x, 0., 0.)),
                minerals: 1,
                accepts_new: true,
                slots_used,
                last_consumer: None,
            })
            .into();
        let mut queue = RotationQueue {
            sites,
            active,
            // The population has fallen since the two rotations were admitted.
            living: 2,
            ..default()
        };
        let mut work = 0;
        let supported = queue.forecast(
            &Navigation::new(&IntentGrid::new(4, 4), Vec::new()),
            &tuning,
            &targets,
            ServiceForecast::Frontline,
            &mut || {
                work += 1;
                work <= 6
            },
        );
        assert_eq!(supported, [expected]);
    }

    #[test]
    fn withdrawal_admission_skips_a_defender_due_to_die_before_rotation() {
        let expired = Entity::from_bits(1);
        let survivor = Entity::from_bits(2);
        let charger = Entity::from_bits(3);
        let region = InteractionRegion::structure(&Transform::default());
        let position = region.approach(Vec2::splat(200.0));
        let tuning = Tuning::default();
        let waiting = [expired, survivor].map(|entity| {
            ForecastDefender {
                state: ChargerServiceDefender {
                    entity,
                    position,
                    charge: Charge {
                        current: 0.,
                        max: tuning.charge.max_charge,
                    },
                },
                priority: DefenderRotationCandidate {
                    entity,
                    combat_key: entity.to_bits(),
                    charge: 0.,
                    duty: DefenderRotationDuty::Staged,
                },
                charge_tick: 0.,
                empty_life: if entity == expired { 2. } else { 3. },
                needs_first_pulse: true,
            }
            .wait(&tuning)
        });
        let mut booked = waiting[0].defender;
        booked.state.entity = Entity::from_bits(4);
        booked.priority.entity = booked.state.entity;
        booked.priority.combat_key = booked.state.entity.to_bits();
        booked.state.charge.current = tuning.charge.max_charge;
        booked.empty_life = f32::INFINITY;
        let minerals = 2 * tuning.charge.material_per_pulse;
        let mut queue = RotationQueue {
            sites: vec![StockedSite {
                entity: charger,
                key: charger.to_bits(),
                region,
                minerals,
                accepts_new: true,
                slots_used: 1,
                last_consumer: None,
            }],
            waiting: waiting.into(),
            active: vec![ScheduledPulse {
                defender: booked,
                site: 0,
                at: 1.,
                departure: 0.,
                arrival: 0.,
                trip: None,
                work_from: 0.,
                timely: false,
                complete: false,
            }],
            living: 3,
            ..default()
        };
        let actual = queue.forecast(
            &Navigation::new(&IntentGrid::new(4, 4), Vec::new()),
            &tuning,
            &HashSet::from([survivor]),
            ServiceForecast::Withdrawal { hold_site: None },
            &mut || true,
        );
        assert_eq!(actual, [survivor]);
    }
}
