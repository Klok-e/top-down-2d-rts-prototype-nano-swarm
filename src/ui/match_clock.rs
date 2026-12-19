//! The match clock at the top right of the view, in every session.

use bevy::prelude::*;

use super::ui_setup::FontsResource;
use crate::watch::{MatchLength, ReachedSpeed, WatchSpeed, WatchedSession, clock_text};

#[derive(Component)]
pub struct MatchClockText;

pub(super) fn setup_match_clock(mut commands: Commands, fonts: Res<FontsResource>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(8.0),
                right: Val::Px(8.0),
                padding: UiRect::axes(Val::Px(12.0), Val::Px(6.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.03, 0.04, 0.05, 0.85)),
        ))
        .with_child((
            Text::default(),
            TextFont {
                font: fonts.font.clone(),
                font_size: 20.0,
                ..default()
            },
            TextColor(Color::WHITE),
            MatchClockText,
        ));
}

pub(super) fn update_match_clock(
    fixed: Res<Time<Fixed>>,
    time: Res<Time<Virtual>>,
    length: Option<Res<MatchLength>>,
    watched: Option<Res<WatchedSession>>,
    speed: Option<Res<WatchSpeed>>,
    reached: Option<Res<ReachedSpeed>>,
    mut texts: Query<&mut Text, With<MatchClockText>>,
) {
    let watched = watched.and(speed).map(|speed| {
        let mut speed = *speed;
        if time.is_paused() {
            speed.pause();
        }
        (speed, reached.and_then(|reached| reached.get()))
    });
    let length = length.map(|length| fixed.timestep().mul_f64(length.0 as f64));
    let next = clock_text(fixed.elapsed(), length, watched);
    for mut text in &mut texts {
        if text.0 != next {
            text.0.clone_from(&next);
        }
    }
}
