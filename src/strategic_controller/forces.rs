//! Defender strength by cell for local force comparisons.

use bevy::prelude::IVec2;

use super::{BotState, Observation, TerrainGraph, world_to_cell};
use crate::{
    nanobot::{NanobotType, SwarmId, charge_strength_multiplier},
    tuning::ChargeTuning,
};

/// Combat strength of one Defender: its health share scaled by Charge.
pub(super) fn fighter_strength(bot: &BotState, charge: &ChargeTuning) -> f32 {
    let health = bot.health.min(bot.max_health) as f32 / bot.max_health.max(1) as f32;
    health * charge_strength_multiplier(bot.charge, charge)
}

#[derive(Debug, Clone)]
pub(super) struct Forces {
    min: IVec2,
    size: IVec2,
    own: Vec<f32>,
    hostile: Vec<f32>,
    /// Strength of own Defenders free to stage or fight.
    pub(super) available: f32,
    pub(super) own_total: f32,
    pub(super) hostile_total: f32,
    pub(super) own_count: usize,
    /// Mean Charge share of own available Defenders.
    pub(super) mean_charge: f32,
}

impl Forces {
    pub(super) fn observe(
        owner: SwarmId,
        observation: &Observation<'_>,
        terrain: &TerrainGraph,
    ) -> Self {
        let cells: Vec<_> = terrain.open_cells().collect();
        let min = cells
            .iter()
            .copied()
            .reduce(IVec2::min)
            .unwrap_or(IVec2::ZERO);
        let max = cells.iter().copied().reduce(IVec2::max).unwrap_or(min);
        let size = max - min + IVec2::ONE;
        let mut forces = Self {
            min,
            size,
            own: vec![0.0; (size.x * size.y) as usize],
            hostile: vec![0.0; (size.x * size.y) as usize],
            available: 0.0,
            own_total: 0.0,
            hostile_total: 0.0,
            own_count: 0,
            mean_charge: 0.0,
        };
        let mut available = 0usize;
        for bot in observation.bots {
            if bot.kind != NanobotType::Defender || bot.health == 0 {
                continue;
            }
            let strength = fighter_strength(bot, observation.charge);
            let index = forces.index(world_to_cell(bot.position));
            if bot.owner == owner {
                forces.own_total += strength;
                forces.own_count += 1;
                if bot.available {
                    forces.available += strength;
                    forces.mean_charge +=
                        bot.charge / observation.charge.max_charge.max(f32::EPSILON);
                    available += 1;
                }
                if let Some(index) = index {
                    forces.own[index] += strength;
                }
            } else {
                forces.hostile_total += strength;
                if let Some(index) = index {
                    forces.hostile[index] += strength;
                }
            }
        }
        forces.mean_charge /= available.max(1) as f32;
        forces
    }

    fn index(&self, cell: IVec2) -> Option<usize> {
        let local = cell - self.min;
        (local.x >= 0 && local.y >= 0 && local.x < self.size.x && local.y < self.size.y)
            .then(|| (local.y * self.size.x + local.x) as usize)
    }

    fn sum(&self, values: &[f32], cell: IVec2, radius: i32) -> f32 {
        let mut total = 0.0;
        for y in -radius..=radius {
            for x in -radius..=radius {
                if let Some(index) = self.index(cell + IVec2::new(x, y)) {
                    total += values[index];
                }
            }
        }
        total
    }

    /// Own Defender strength within `radius` cells (Chebyshev) of `cell`.
    pub(super) fn own_near(&self, cell: IVec2, radius: i32) -> f32 {
        self.sum(&self.own, cell, radius)
    }

    /// Hostile Defender strength within `radius` cells (Chebyshev) of `cell`.
    pub(super) fn hostile_near(&self, cell: IVec2, radius: i32) -> f32 {
        self.sum(&self.hostile, cell, radius)
    }
}
