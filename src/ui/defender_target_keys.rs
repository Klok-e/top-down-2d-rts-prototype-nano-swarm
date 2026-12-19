//! The keys that change the player's Defender Target.

use bevy::prelude::*;

use super::{scenario_menu::ScenarioMenu, tuning_panel::TuningEditor};
use crate::{
    nanobot::DefenderTargets,
    replay::{MatchOrder, MatchRecorder, OrderSource},
    session::SessionRules,
    tuning::Tuning,
};

/// Defenders one press of `=` or `-` adds or removes.
pub const TARGET_STEP: u32 = 10;
/// Defenders one press adds or removes with Shift held.
pub const TARGET_STEP_SHIFT: u32 = 50;

/// `=` and the numeric keypad's `+` raise the player's target; `-` and the
/// keypad's `-` lower it, never below zero. The keys do nothing while a text
/// field of the tuning panel has them, while the menu is open, or in a match
/// with no player.
pub fn defender_target_keys_system(
    keys: Res<ButtonInput<KeyCode>>,
    editor: Option<Res<TuningEditor>>,
    menu: Option<Res<ScenarioMenu>>,
    rules: Res<SessionRules>,
    tuning: Res<Tuning>,
    mut targets: ResMut<DefenderTargets>,
    mut recorder: Option<ResMut<MatchRecorder>>,
) {
    let Some(player) = rules.player_swarm else {
        return;
    };
    if editor.is_some_and(|editor| editor.keyboard_captured())
        || menu.is_some_and(|menu| menu.blocks_world_input)
    {
        return;
    }
    let step = if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        TARGET_STEP_SHIFT
    } else {
        TARGET_STEP
    };
    for (raise, pressed) in [
        (true, [KeyCode::Equal, KeyCode::NumpadAdd]),
        (false, [KeyCode::Minus, KeyCode::NumpadSubtract]),
    ] {
        if keys.any_just_pressed(pressed) {
            let target = targets.step(player, raise, step, tuning.combat.defender_target_start);
            if let Some(recorder) = &mut recorder {
                recorder.record(
                    player,
                    OrderSource::Player,
                    MatchOrder::DefenderTarget(target),
                );
            }
        }
    }
}
