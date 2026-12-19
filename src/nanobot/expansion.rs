//! Where a Production Facility pays: the flow of minerals at each Source
//! Stockpile, and the Haulers a facility beside it would save.

use std::collections::{HashMap, VecDeque};

use bevy::prelude::*;

use super::haul_quota::haulers_for_flow;
use crate::tuning::{LogisticsTuning, Tuning};

use super::{Swarm, SwarmId};

const WINDOW_SECONDS: u64 = 20;
const WINDOW_TICKS: u64 = WINDOW_SECONDS * crate::SIMULATION_HZ as u64;

/// Minerals Workers dropped at each Source Stockpile over the last measuring
/// window.
#[derive(Default, Resource)]
pub struct ExpansionHistory {
    tick: u64,
    drops: VecDeque<(u64, SwarmId, Entity, u32)>,
    replenishment: HashMap<(SwarmId, Entity), u64>,
}

impl ExpansionHistory {
    pub(crate) fn record_dropoff(&mut self, swarm: SwarmId, source: Entity, amount: u32) {
        // Gather delivery runs before observation in the same fixed tick.
        self.drops.push_back((self.tick + 1, swarm, source, amount));
        *self.replenishment.entry((swarm, source)).or_default() += u64::from(amount);
    }

    /// Minerals a second Workers recently dropped at `source`.
    pub(crate) fn drop_rate(&self, swarm: SwarmId, source: Entity) -> f32 {
        self.replenishment
            .get(&(swarm, source))
            .map_or(0.0, |&minerals| minerals as f32 / WINDOW_SECONDS as f32)
    }
}

pub(crate) fn observe_expansion_supply(
    mut history: ResMut<ExpansionHistory>,
    _swarms: Query<Entity, With<Swarm>>,
) {
    history.tick += 1;
    let tick = history.tick;
    while let Some(&(then, swarm, source, amount)) = history.drops.front() {
        if tick - then < WINDOW_TICKS {
            break;
        }
        history.drops.pop_front();
        let key = (swarm, source);
        let remaining = history.replenishment[&key] - u64::from(amount);
        if remaining == 0 {
            history.replenishment.remove(&key);
        } else {
            history.replenishment.insert(key, remaining);
        }
    }
}

/// One Source Stockpile whose flow a facility beside it could carry.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FlowSource {
    pub transform: Transform,
    /// Minerals a second the flow brings: recent drop-offs plus what Workers
    /// in the free Work Positions beside it could add, at most one
    /// facility's spending.
    pub rate: f32,
    /// The Haulers' route to the nearest operational facility, if any.
    pub route_to_facility: Option<f32>,
    /// Facilities operate but no route joins this Source to any of them.
    pub cut_off: bool,
}

impl FlowSource {
    /// Haulers a facility `route` from this Source would save, with slack.
    pub fn saved_haulers(&self, route: f32, logistics: &LogisticsTuning) -> f32 {
        let Some(current) = self.route_to_facility else {
            // A flow no route carries to a facility is wholly saved by one
            // beside it, which outranks any finite saving.
            return if self.cut_off { f32::INFINITY } else { 0.0 };
        };
        (haulers_for_flow(logistics, self.rate, current)
            - haulers_for_flow(logistics, self.rate, route))
            * logistics.haul_slack.max(0.0)
    }

    /// Whether the minerals `saved` Haulers cost reach `facility_margin`
    /// times the facility's Build Cost.
    pub fn pays(saved: f32, tuning: &Tuning) -> bool {
        saved > 0.0
            && saved * tuning.production.cycle_cost(super::NanobotType::Hauler) as f32
                >= tuning.production.facility_margin
                    * tuning.construction.production_facility_cost as f32
    }
}
