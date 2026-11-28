use super::*;
use crate::nanobot::empty_charge_death_tick;
use std::collections::HashSet;

pub(crate) enum ServiceForecast {
    Frontline,
    Handoff,
    Withdrawal { hold_site: Option<Entity> },
}

struct WaitingDefender {
    defender: ChargerServiceDefender,
    priority: DefenderRotationCandidate,
    low_at: f32,
    admission_deadline: f32,
}

struct ScheduledPulse {
    entity: Entity,
    key: u64,
    site: usize,
    at: f32,
    first: bool,
    charge_before: f32,
    max_charge: f32,
    timely: bool,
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
    }

    pub(crate) fn timely_defenders_at(
        &self,
        swarm: SwarmId,
        grid: &IntentGrid,
        defenders: &[Entity],
        accepts: impl Fn(Entity) -> bool,
        forecast: ServiceForecast,
        allow_work: impl FnMut() -> bool,
    ) -> Vec<Entity> {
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
    ) -> Vec<Entity> {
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
    ) -> Vec<Entity> {
        if defenders.is_empty() {
            return Vec::new();
        }
        let targets: HashSet<_> = defenders.iter().copied().collect();
        let recovery_site = match forecast {
            ServiceForecast::Withdrawal { hold_site, .. } => hold_site,
            _ => None,
        };
        let mut sites = self.stocked_sites_with_navigation(
            navigation,
            swarm,
            grid,
            recovery_site,
            &mut allow_work,
        );
        if let Some(defender) = sites.iter().find_map(|site| {
            site.first_existing_pulse
                .filter(|defender| targets.contains(defender))
        }) {
            return vec![defender];
        }
        let mut releases: Vec<_> = sites
            .iter()
            .flat_map(|site| &site.occupied_slots)
            .copied()
            .collect();
        let mut waiting = Vec::new();
        let mut living = 0;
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
            living += 1;
            if let Some(target) = assigned
                .map(|a| a.charger)
                .or_else(|| progress.map(|p| p.charger))
            {
                if !sites.iter().any(|s| s.entity == target) {
                    releases.push(1.0);
                }
                continue;
            }
            if routing {
                continue;
            }
            let defender = ChargerServiceDefender {
                entity,
                position: position.translation.truncate(),
                charge: *charge,
            };
            let (_, low_at) = charge_window(defender, &self.tuning);
            if low_at.is_finite() {
                let admission_deadline = if matches!(forecast, ServiceForecast::Withdrawal { .. }) {
                    health.map_or(f32::INFINITY, |health| {
                        empty_charge_death_tick(
                            charge.current,
                            health.current,
                            empty_charge.map_or(0, |progress| progress.ticks_elapsed),
                            &self.tuning.charge,
                        )
                    })
                } else {
                    f32::INFINITY
                };
                waiting.push(WaitingDefender {
                    defender,
                    low_at: low_at.ceil(),
                    admission_deadline,
                    priority: DefenderRotationCandidate {
                        entity,
                        combat_key: combat_key(entity, identity),
                        charge: defender.charge.current,
                        duty: if responding {
                            DefenderRotationDuty::Tactical
                        } else {
                            DefenderRotationDuty::Staged
                        },
                    },
                });
            }
        }
        sites.retain(|site| accepts(site.entity));
        if sites.is_empty() {
            return Vec::new();
        }
        let mut queue = RotationQueue {
            sites,
            waiting,
            releases,
            active: Vec::new(),
            capacity: defender_rotation_capacity(living) as usize,
        };
        queue.forecast(
            navigation,
            &self.tuning,
            &targets,
            forecast,
            &mut allow_work,
        )
    }
}

struct RotationQueue {
    sites: Vec<ServiceSite>,
    waiting: Vec<WaitingDefender>,
    releases: Vec<f32>,
    active: Vec<ScheduledPulse>,
    capacity: usize,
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
            if !allow_work()
                || self
                    .admit(now, navigation, tuning, &forecast, allow_work)
                    .is_none()
            {
                return Vec::new();
            }
            let mut released = false;
            // Work follows admission. Combat identity determines who gets the last
            // mineral when competitors arrive together.
            self.active.sort_unstable_by_key(|p| p.key);
            for pulse in &mut self.active {
                if !allow_work() {
                    return Vec::new();
                }
                let site = &mut self.sites[pulse.site];
                if site.minerals == 0 || pulse.at > now {
                    continue;
                }
                if pulse.first
                    && pulse.timely
                    && targets.contains(&pulse.entity)
                    && (!matches!(forecast, ServiceForecast::Frontline)
                        || (supported.len() < self.capacity
                            && credited[pulse.site] < tuning.charge.max_defenders_per_charger))
                {
                    supported.push(pulse.entity);
                    credited[pulse.site] += 1;
                }
                pulse.consume(&mut site.minerals, &tuning.charge);
            }
            self.active.retain(|pulse| {
                if self.sites[pulse.site].minerals == 0 || !pulse.at.is_finite() {
                    self.sites[pulse.site].slots_used -= 1;
                    released = true;
                    false
                } else {
                    true
                }
            });
            if supported.len() == targets.len()
                || matches!(forecast, ServiceForecast::Frontline)
                    && supported.len() == self.capacity
                || !self
                    .waiting
                    .iter()
                    .any(|w| targets.contains(&w.defender.entity))
                    && !self
                        .active
                        .iter()
                        .any(|p| p.first && targets.contains(&p.entity))
                || self.sites.iter().all(|s| s.minerals == 0)
            {
                break;
            }
            let Some(next) = self
                .waiting
                .iter()
                .map(|w| w.low_at)
                .chain(self.active.iter().map(|p| p.at))
                .chain(self.releases.iter().copied())
                .chain(released.then_some(now + 1.))
                .filter(|&when| when > now && when.is_finite())
                .min_by(f32::total_cmp)
            else {
                break;
            };
            now = next;
        }
        supported
    }

    fn admit(
        &mut self,
        now: f32,
        navigation: &Navigation,
        tuning: &Tuning,
        forecast: &ServiceForecast,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Option<()> {
        self.releases.retain(|&release| release > now);
        for site in &mut self.sites {
            site.occupied_slots.retain(|&release| release > now);
        }
        let places = self
            .capacity
            .saturating_sub(self.releases.len() + self.active.len());
        if places == 0 {
            return Some(());
        }
        let mut candidates = Vec::new();
        for (index, candidate) in self.waiting.iter().enumerate() {
            if !allow_work() {
                return None;
            }
            if candidate.low_at <= now && now < candidate.admission_deadline {
                let charge = (candidate.defender.charge.current
                    - tuning.charge.drain_per_tick * now)
                    .max(0.);
                candidates.push((
                    index,
                    DefenderRotationCandidate {
                        charge,
                        ..candidate.priority
                    },
                ));
            }
        }
        candidates.sort_unstable_by(|(_, a), (_, b)| a.priority(b));
        let mut admitted = Vec::new();
        for (index, candidate) in candidates.into_iter().take(places) {
            let defender = self.waiting[index].defender;
            if let Some((site, travel)) =
                self.nearest_site(navigation, tuning, defender.position, allow_work)
            {
                let at = first_pulse_after_arrival(now + travel, &tuning.charge);
                let timely = match forecast {
                    ServiceForecast::Withdrawal { .. } => true,
                    _ => at <= charge_window(defender, tuning).0,
                };
                self.active.push(ScheduledPulse {
                    entity: defender.entity,
                    key: candidate.combat_key,
                    site,
                    at,
                    first: true,
                    charge_before: (defender.charge.current - at * tuning.charge.drain_per_tick)
                        .max(0.),
                    max_charge: defender.charge.max,
                    timely,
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
    ) -> Option<(usize, f32)> {
        let mut nearest: Option<(f32, u64, usize)> = None;
        for (index, site) in self.sites.iter().enumerate() {
            if !allow_work() {
                return None;
            }
            if site.minerals == 0
                || site.occupied_slots.len() + site.slots_used
                    >= tuning.charge.max_defenders_per_charger as usize
            {
                continue;
            }
            if let Some(trip) = route_to(
                navigation,
                position,
                site.region,
                f32::INFINITY,
                tuning,
                allow_work,
            ) {
                let travel = trip.ticks;
                if nearest.is_none_or(|(best, key, ..)| {
                    travel.total_cmp(&best).then(site.key.cmp(&key)).is_lt()
                }) {
                    nearest = Some((travel, site.key, index));
                }
            }
        }
        nearest.map(|(travel, _, index)| (index, travel.ceil()))
    }
}

impl ScheduledPulse {
    fn consume(&mut self, minerals: &mut u32, tuning: &crate::tuning::ChargeTuning) {
        *minerals = minerals.saturating_sub(tuning.material_per_pulse);
        let filled = (self.charge_before + tuning.per_pulse).min(self.max_charge);
        self.first = false;
        if filled >= self.max_charge {
            self.at = f32::INFINITY;
        } else {
            let interval = f32::from(tuning.pulse_interval_ticks);
            self.charge_before = (filled - interval * tuning.drain_per_tick).max(0.);
            self.at += interval;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withdrawal_admission_skips_a_defender_due_to_die_before_rotation() {
        let expired = Entity::from_bits(1);
        let survivor = Entity::from_bits(2);
        let charger = Entity::from_bits(3);
        let region = InteractionRegion::structure(&Transform::default());
        let position = region.approach(Vec2::splat(200.0));
        let tuning = Tuning::default();
        let waiting = [expired, survivor].map(|entity| WaitingDefender {
            defender: ChargerServiceDefender {
                entity,
                position,
                charge: Charge {
                    current: 0.0,
                    max: tuning.charge.max_charge,
                },
            },
            priority: DefenderRotationCandidate {
                entity,
                combat_key: entity.to_bits(),
                charge: 0.0,
                duty: DefenderRotationDuty::Staged,
            },
            low_at: 0.0,
            admission_deadline: if entity == expired { 0.0 } else { 1.0 },
        });
        let minerals = tuning.charge.material_per_pulse;
        let mut queue = RotationQueue {
            sites: vec![ServiceSite::pending(
                charger, region, minerals, 0.0, 0.0, minerals,
            )],
            waiting: waiting.into(),
            releases: Vec::new(),
            active: Vec::new(),
            capacity: 1,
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
