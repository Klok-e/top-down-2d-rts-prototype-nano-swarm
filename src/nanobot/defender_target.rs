//! The Defender Target: the number of Defenders a swarm's controller asks for.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use super::{Swarm, SwarmId};
use crate::tuning::Tuning;

/// Each swarm's Defender Target. A swarm's target is set when the swarm
/// appears, to `defender_target_start` unless a setup has set it already, so a
/// change of that key reaches a swarm at the start of its next match.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct DefenderTargets {
    targets: BTreeMap<SwarmId, u32>,
    /// Swarms whose driver has set the target through agent control.
    driven: BTreeSet<SwarmId>,
}

impl DefenderTargets {
    /// The target of `swarm`, if it has one.
    pub fn get(&self, swarm: SwarmId) -> Option<u32> {
        self.targets.get(&swarm).copied()
    }

    /// Set the target of `swarm`: the write path of the player's keys, agent
    /// control and the scripted plans.
    pub fn set(&mut self, swarm: SwarmId, count: u32) {
        self.targets.insert(swarm, count);
    }

    /// Set the target of `swarm` as its driver outside the game does through
    /// agent control. From then on the game never writes it for a swarm left
    /// to a driver.
    pub fn set_by_driver(&mut self, swarm: SwarmId, count: u32) {
        self.set(swarm, count);
        self.driven.insert(swarm);
    }

    /// Whether the driver of `swarm` has set its target in this match.
    pub fn is_driven(&self, swarm: SwarmId) -> bool {
        self.driven.contains(&swarm)
    }

    /// Raise or lower the target of `swarm` by `step`, never below zero.
    /// Returns the new target.
    pub fn step(&mut self, swarm: SwarmId, raise: bool, step: u32, start: u32) -> u32 {
        let current = self.get(swarm).unwrap_or(start);
        let next = if raise {
            current.saturating_add(step)
        } else {
            current.saturating_sub(step)
        };
        self.set(swarm, next);
        next
    }
}

/// Give a swarm that appears the starting target, unless its setup set one.
pub fn start_defender_target(
    added: On<Add, Swarm>,
    swarms: Query<&SwarmId>,
    mut targets: ResMut<DefenderTargets>,
    tuning: Res<Tuning>,
) {
    if let Ok(&swarm) = swarms.get(added.entity) {
        targets
            .targets
            .entry(swarm)
            .or_insert(tuning.combat.defender_target_start);
    }
}
