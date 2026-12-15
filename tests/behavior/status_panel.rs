//! The status panel's Defender figures in a simulated match: Garrisons and
//! the Reserve against their targets, and the Wave line, for a clear
//! Objective, a contested one being gathered for and one a Wave is out
//! against, as the player sees them and as a spectator does.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{BrushSelection, IntentGrid},
    nanobot::{SwarmId, Waves},
    session::SessionRules,
    tuning::Tuning,
    ui::NanoswarmUiSetupPlugin,
};

#[path = "../common/mod.rs"]
mod common;

const WEST: IVec2 = IVec2::new(0, 1);
const MIDDLE: IVec2 = IVec2::new(1, 1);
/// The player's Muster Cell for the Objective east of it.
const MUSTER: IVec2 = IVec2::new(2, 1);
/// The cell the player claims, and in some scenes the opponent holds.
const OBJECTIVE: IVec2 = IVec2::new(3, 1);

/// The player holds and claims WEST, MIDDLE and MUSTER, and claims
/// OBJECTIVE, which the opponent holds if `contested`. Posts are never
/// reviewed, so every Defender is in the Reserve or a Wave. The game's HUD
/// shows the panel.
fn scene(contested: bool) -> App {
    let mut app = common::sim_app_with_held_ground();
    app.add_plugins((
        bevy::app::TaskPoolPlugin::default(),
        bevy::asset::AssetPlugin::default(),
        bevy::diagnostic::FrameCountPlugin,
    ))
    .init_asset::<Font>()
    .init_asset_loader::<bevy::text::FontLoader>()
    .init_resource::<ButtonInput<KeyCode>>()
    .init_resource::<BrushSelection>()
    .add_plugins(NanoswarmUiSetupPlugin);
    app.insert_resource(IntentGrid::new(32, 32));
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = u32::MAX;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    common::hold_cells(&mut app, swarm, &[WEST, MIDDLE, MUSTER]);
    if contested {
        common::hold_cells(&mut app, opponent, &[OBJECTIVE]);
    }
    common::claim_cells(&mut app, SwarmId::PLAYER, [WEST, MIDDLE, MUSTER, OBJECTIVE]);
    advance(&mut app, 12);
    app
}

fn advance(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

/// `count` player Defenders that never move, standing in `cell`.
fn stationary_in(app: &mut App, cell: IVec2, count: usize) {
    for index in 0..count {
        let offset = Vec2::new((index % 8) as f32 * 24.0 - 84.0, (index / 8) as f32 * 24.0);
        common::spawn_stationary_defender_at(
            app,
            common::cell_world_center(cell) + offset,
            SwarmId::PLAYER,
        );
    }
}

/// The text of each panel shown, its spans included.
fn shown_panels(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    let spans = world
        .query::<(Entity, &TextSpan)>()
        .iter(world)
        .map(|(entity, span)| (entity, span.0.clone()))
        .collect::<Vec<_>>();
    world
        .query::<(&Text, &Node, Option<&Children>)>()
        .iter(world)
        .filter(|(_, node, _)| node.display != Display::None)
        .map(|(text, _, children)| {
            let mut shown = text.0.clone();
            for child in children.into_iter().flatten() {
                if let Some((_, span)) = spans.iter().find(|(entity, _)| entity == child) {
                    shown.push_str(span);
                }
            }
            shown
        })
        .filter(|shown| shown.contains("Defenders: "))
        .collect()
}

fn player_panel(app: &mut App) -> String {
    let panels = shown_panels(app);
    assert_eq!(panels.len(), 1, "{panels:?}");
    panels.into_iter().next().unwrap()
}

#[test]
fn a_clear_objective_shows_garrisons_and_the_reserve_and_no_wave() {
    let mut app = scene(false);
    stationary_in(&mut app, MIDDLE, 3);
    advance(&mut app, 2);

    let panel = player_panel(&mut app);
    assert!(
        panel.contains("\n  Garrisons: 0 / 12\n  Reserve: 3 / 4\n"),
        "a Garrison of four for each of three held claims, four for the pending one: {panel}"
    );
    assert!(!panel.contains("Wave"), "{panel}");
}

#[test]
fn a_contested_objective_shows_the_reserve_gathering_for_its_wave() {
    let mut app = scene(true);
    stationary_in(&mut app, MUSTER, 5);
    stationary_in(&mut app, MIDDLE, 2);
    advance(&mut app, 2);

    let panel = player_panel(&mut app);
    assert!(
        panel.contains("\n  Reserve: 7 / 12\n  Wave: gathering 5 / 9\n"),
        "the Reserve target is the Wave target, twelve; five of the nine that set it out \
         have gathered: {panel}"
    );
}

#[test]
fn a_wave_out_shows_how_many_of_it_are_alive() {
    let mut app = scene(true);
    stationary_in(&mut app, MUSTER, 9);
    advance(&mut app, 2);
    assert!(
        app.world()
            .resource::<Waves>()
            .out(SwarmId::PLAYER)
            .is_some()
    );

    let panel = player_panel(&mut app);
    assert!(
        panel.contains("\n  Reserve: 0 / 12\n  Wave: out, 9 alive, gathering 0 / 9\n"),
        "the Wave line shows its living members and the next group's gathered Reserve: {panel}"
    );
}

#[test]
fn a_spectator_sees_each_swarms_figures_under_its_name() {
    let mut app = scene(true);
    stationary_in(&mut app, MUSTER, 5);
    app.world_mut().resource_mut::<SessionRules>().player_swarm = None;
    advance(&mut app, 2);

    let panels = shown_panels(&mut app);
    assert_eq!(panels.len(), 2, "one panel for each swarm: {panels:?}");
    let player = panels
        .iter()
        .find(|panel| panel.starts_with("Swarm 0\n"))
        .expect("the player's swarm has a panel");
    assert!(
        player.contains("\n  Reserve: 5 / 12\n  Wave: gathering 5 / 9\n"),
        "{player}"
    );
    let opponent = panels
        .iter()
        .find(|panel| !panel.starts_with("Swarm 0\n"))
        .unwrap();
    assert!(
        opponent.contains("\n  Garrisons: 0 / 0\n  Reserve: 0 / 0\n"),
        "the opponent claims nothing and has no Defenders: {opponent}"
    );
    assert!(!opponent.contains("Wave"), "{opponent}");
}
