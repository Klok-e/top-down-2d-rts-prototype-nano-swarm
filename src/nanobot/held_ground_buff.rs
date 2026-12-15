//! The Held Ground buff: a Defender fights stronger while it stands on its
//! swarm's live ground. Nothing carries over when it leaves live ground or the
//! ground under it is cut off.

use bevy::prelude::*;

use crate::nanobot::NanobotType;
use crate::nanobot::combat::damage_divisor;
use crate::nanobot::components::{Nanobot, SwarmMember};
use crate::nanobot::gather::world_to_cell;
use crate::nanobot::held_ground::HeldGround;
use crate::tuning::{HeldGroundTuning, Tuning};

/// Marks a living Defender standing on its swarm's live ground.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct HeldGroundBuff;

/// Recompute the buff from each Defender's current position and its swarm's
/// published live ground.
#[allow(clippy::type_complexity)]
pub fn held_ground_buff_system(
    mut commands: Commands,
    ground: Option<Res<HeldGround>>,
    defenders: Query<
        (
            Entity,
            &Transform,
            &SwarmMember,
            &NanobotType,
            Has<HeldGroundBuff>,
        ),
        With<Nanobot>,
    >,
) {
    for (entity, transform, member, kind, has_buff) in &defenders {
        let buffed = *kind == NanobotType::Defender
            && ground.as_deref().is_some_and(|ground| {
                ground.is_live_ground(world_to_cell(transform.translation.truncate()), member.0)
            });
        match (buffed, has_buff) {
            (true, false) => {
                commands.entity(entity).insert(HeldGroundBuff);
            }
            (false, true) => {
                commands.entity(entity).remove::<HeldGroundBuff>();
            }
            _ => {}
        }
    }
}

/// Multiplier on base attack for a Defender with or without the buff.
pub fn attack_multiplier(buffed: bool, tuning: &HeldGroundTuning) -> f32 {
    1.0 + if buffed {
        tuning.held_attack_bonus
    } else {
        0.0
    }
}

/// Multiplier on base defense for a Defender with or without the buff.
pub fn defense_multiplier(buffed: bool, tuning: &HeldGroundTuning) -> f32 {
    1.0 + if buffed {
        tuning.held_defense_bonus
    } else {
        0.0
    }
}

pub fn effective_attack(buffed: bool, tuning: &Tuning) -> f32 {
    tuning.combat.base_attack * attack_multiplier(buffed, &tuning.held_ground)
}

pub fn effective_defense(buffed: bool, tuning: &Tuning) -> f32 {
    tuning.combat.base_defense * defense_multiplier(buffed, &tuning.held_ground)
}

/// Fighting strength relative to a Defender at base strength: the damage it
/// deals times the damage it withstands.
pub fn defender_strength_multiplier(buffed: bool, tuning: &Tuning) -> f32 {
    attack_multiplier(buffed, &tuning.held_ground)
        * damage_divisor(effective_defense(buffed, tuning))
        / damage_divisor(tuning.combat.base_defense)
}

#[cfg(test)]
mod tests {
    use approx::assert_abs_diff_eq;

    use super::*;

    #[test]
    fn the_buff_raises_attack_and_defense_but_does_not_stack() {
        let tuning = Tuning::default();
        let base_attack = tuning.combat.base_attack;
        let base_defense = tuning.combat.base_defense;
        assert_abs_diff_eq!(effective_attack(false, &tuning), base_attack);
        assert_abs_diff_eq!(effective_attack(true, &tuning), base_attack * 1.5);
        assert_abs_diff_eq!(effective_defense(false, &tuning), base_defense);
        assert_abs_diff_eq!(effective_defense(true, &tuning), base_defense * 1.5);
    }

    #[test]
    fn buffed_strength_is_one_and_seven_eighths_of_base() {
        let tuning = Tuning::default();
        assert_abs_diff_eq!(defender_strength_multiplier(false, &tuning), 1.0);
        assert_abs_diff_eq!(
            defender_strength_multiplier(true, &tuning),
            1.5 * damage_divisor(tuning.combat.base_defense * 1.5)
                / damage_divisor(tuning.combat.base_defense),
        );
    }
}
