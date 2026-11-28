use super::SwarmSample;
use crate::{
    intent::IntentGrid,
    nanobot::{
        Charge, ChargerAssignment, ChargerProgress, DefenderRout, Health, Nanobot, NanobotType,
        SwarmId, SwarmMember,
        charger_service::{ChargerService, planning_charge_threshold},
    },
    navigation::Navigation,
    tuning::Tuning,
};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::collections::BTreeMap;

const WORK_PER_SAMPLE: usize = 40_000;

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub(super) struct ChargerServiceObservation<'w, 's> {
    tuning: Res<'w, Tuning>,
    grid: Option<Res<'w, IntentGrid>>,
    navigation: Option<Res<'w, Navigation>>,
    service: Option<ChargerService<'w, 's>>,
    cache: Local<'s, Option<(u64, Navigation)>>,
    defenders: Query<
        'w,
        's,
        (
            Entity,
            &'static SwarmMember,
            &'static NanobotType,
            &'static Charge,
            Option<&'static Health>,
        ),
        (
            With<Nanobot>,
            With<Transform>,
            Without<ChargerAssignment>,
            Without<ChargerProgress>,
            Without<DefenderRout>,
        ),
    >,
}

impl ChargerServiceObservation<'_, '_> {
    pub(super) fn record(mut self, swarms: &mut BTreeMap<u32, SwarmSample>) {
        let threshold = planning_charge_threshold(&self.tuning);
        let mut demand = BTreeMap::<SwarmId, Vec<Entity>>::new();
        for (entity, owner, kind, charge, health) in &self.defenders {
            if *kind == NanobotType::Defender
                && charge.current <= threshold
                && health.is_none_or(|health| health.current > 0)
            {
                demand.entry(owner.0).or_default().push(entity);
            }
        }

        let work_per_swarm = WORK_PER_SAMPLE / swarms.len().max(1);
        for (id, sample) in swarms {
            let swarm = SwarmId(*id);
            let defenders = demand.get(&swarm).map_or(&[][..], Vec::as_slice);
            sample.near_term_charge_demand_defenders = defenders.len() as u64;
            if defenders.is_empty() {
                sample.timely_charger_service_defenders = Some(0);
                continue;
            }
            let (Some(grid), Some(navigation), Some(service)) =
                (&self.grid, &self.navigation, &self.service)
            else {
                continue;
            };
            if sample.chargers_supplied == 0 {
                sample.timely_charger_service_defenders = Some(0);
                continue;
            }

            let identity = navigation.clearance_identity();
            if self
                .cache
                .as_ref()
                .is_none_or(|(cached, _)| *cached != identity)
            {
                *self.cache = Some((identity, navigation.isolated_geometry()));
            }
            let (_, navigation) = self.cache.as_ref().unwrap();
            let mut remaining = work_per_swarm;
            let timely =
                service.observe_timely_defenders(navigation, grid, swarm, defenders, || {
                    if remaining == 0 {
                        sample.charger_service_work_exhausted = true;
                        return false;
                    }
                    remaining -= 1;
                    true
                });
            if !sample.charger_service_work_exhausted {
                sample.timely_charger_service_defenders = Some(timely.len() as u64);
            }
        }
    }
}
