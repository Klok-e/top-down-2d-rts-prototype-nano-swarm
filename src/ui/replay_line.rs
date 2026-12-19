//! The line that tells the viewer that the match is a replay and whether it
//! still agrees with the recorded one.

use bevy::prelude::*;

use super::{ui_interaction_system::NoPointerCapture, ui_setup::FontsResource};
use crate::replay::ReplayPlayback;

#[derive(Component)]
pub struct ReplayLine;

pub(super) fn update_replay_line(
    mut commands: Commands,
    playback: Option<Res<ReplayPlayback>>,
    fonts: Res<FontsResource>,
    mut lines: Query<(Entity, &mut Text, &mut TextColor), With<ReplayLine>>,
) {
    let Some(playback) = playback else {
        for (line, ..) in &lines {
            commands.entity(line).despawn();
        }
        return;
    };
    let text = playback.line();
    let color = if playback.first_mismatch().is_some() {
        Color::srgb(1.0, 0.45, 0.4)
    } else {
        Color::WHITE
    };
    if let Ok((_, mut shown, mut shown_color)) = lines.single_mut() {
        if shown.0 != text {
            shown.0 = text;
        }
        shown_color.set_if_neq(TextColor(color));
        return;
    }
    commands.spawn((
        ReplayLine,
        NoPointerCapture,
        Text::new(text),
        TextFont {
            font: fonts.font.clone(),
            font_size: 20.0,
            ..default()
        },
        TextColor(color),
        TextLayout::new_with_justify(Justify::Center),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(10.0),
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
    ));
}
