//! The Defender Target: the number of Defenders a swarm's controller asks for.

use std::collections::BTreeMap;

use bevy::prelude::*;

use super::{Swarm, SwarmId};
use crate::tuning::Tuning;

/// Each swarm's Defender Target. A swarm's target is set when the swarm
/// appears, to `defender_target_start`, so a change of that key reaches a swarm
/// at the start of its next match.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct DefenderTargets(BTreeMap<SwarmId, u32>);

impl DefenderTargets {
    /// The target of `swarm`, if it has one.
    pub fn get(&self, swarm: SwarmId) -> Option<u32> {
        self.0.get(&swarm).copied()
    }

    /// Set the target of `swarm`: the write path of the player's keys, agent
    /// control and the scripted plans.
    pub fn set(&mut self, swarm: SwarmId, count: u32) {
        self.0.insert(swarm, count);
    }

    /// Raise or lower the target of `swarm` by `step`, never below zero.
    pub fn step(&mut self, swarm: SwarmId, raise: bool, step: u32, start: u32) {
        let current = self.get(swarm).unwrap_or(start);
        let next = if raise {
            current.saturating_add(step)
        } else {
            current.saturating_sub(step)
        };
        self.set(swarm, next);
    }

    pub(super) fn start(&mut self, swarm: SwarmId, start: u32) {
        self.0.entry(swarm).or_insert(start);
    }
}

/// Give each swarm that has appeared the starting target.
pub fn start_defender_targets_system(
    mut targets: ResMut<DefenderTargets>,
    tuning: Res<Tuning>,
    swarms: Query<&SwarmId, Added<Swarm>>,
) {
    for &swarm in &swarms {
        targets.start(swarm, tuning.combat.defender_target_start);
    }
}
