//! The status panel's Defender figures in a simulated match: Garrisons, each
//! Stronghold with its share, the Defenders standing in it and those it has
//! called, and each Attack with its living members and those that set out, as
//! the player sees them and as a spectator does.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{Attacks, HeldGround, StrongholdMember, Strongholds, SwarmId},
    session::SessionRules,
    tuning::Tuning,
    ui::NanoswarmUiSetupPlugin,
};

#[path = "../common/mod.rs"]
mod common;

const WEST: IVec2 = IVec2::new(0, 1);
const MIDDLE: IVec2 = IVec2::new(1, 1);
/// The player's cell on the border.
const BORDER: IVec2 = IVec2::new(2, 1);
/// The cell the opponent holds.
const ENEMY: IVec2 = IVec2::new(3, 1);

/// The player holds and claims WEST, MIDDLE and BORDER, and the opponent
/// holds ENEMY. Posts are never reviewed, so every Defender is as the test
/// makes it. The game's HUD shows the panel.
fn scene() -> App {
    scene_holding(&[WEST, MIDDLE, BORDER])
}

/// The player holds `cells`, a chain from the first, and the opponent holds ENEMY.
fn scene_holding(cells: &[IVec2]) -> App {
    let mut app = common::sim_app_with_held_ground();
    app.add_plugins((
        bevy::app::TaskPoolPlugin::default(),
        bevy::asset::AssetPlugin::default(),
        bevy::diagnostic::FrameCountPlugin,
    ))
    .init_asset::<Font>()
    .init_asset_loader::<bevy::text::FontLoader>()
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(NanoswarmUiSetupPlugin);
    app.insert_resource(ClaimGrid::new(32, 32));
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = u32::MAX;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    common::hold_cells(&mut app, swarm, cells);
    common::hold_cells(&mut app, opponent, &[ENEMY]);
    common::claim_cells(&mut app, SwarmId::PLAYER, cells.iter().copied());
    advance(&mut app, 12);
    app
}

fn advance(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

/// `count` player Defenders that never move, standing in `cell`; those of a
/// Stronghold in `called_by` are called by it.
fn stationary_in(app: &mut App, cell: IVec2, count: usize, called_by: Option<IVec2>) {
    for index in 0..count {
        let offset = Vec2::new((index % 8) as f32 * 24.0 - 84.0, (index / 8) as f32 * 24.0);
        let defender = common::spawn_stationary_defender_at(
            app,
            common::cell_world_center(cell) + offset,
            SwarmId::PLAYER,
        );
        if let Some(cell) = called_by {
            app.world_mut()
                .entity_mut(defender)
                .insert(StrongholdMember { cell });
        }
    }
}

fn stronghold(app: &mut App, cell: IVec2, share: u32) {
    app.world_mut()
        .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
            strongholds
                .set(world.resource::<HeldGround>(), SwarmId::PLAYER, cell, share)
                .unwrap();
        });
}

fn attack(app: &mut App, from: IVec2, target: IVec2) {
    app.world_mut()
        .resource_scope(|world, mut attacks: Mut<Attacks>| {
            attacks
                .order(
                    world.resource::<Strongholds>(),
                    world.resource::<HeldGround>(),
                    SwarmId::PLAYER,
                    from,
                    target,
                )
                .unwrap();
        });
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
        .filter(|shown| shown.contains("\nDefenders "))
        .collect()
}

fn player_panel(app: &mut App) -> String {
    let panels = shown_panels(app);
    assert_eq!(panels.len(), 1, "{panels:?}");
    panels.into_iter().next().unwrap()
}

#[test]
fn with_no_stronghold_the_panel_shows_the_garrisons_alone() {
    let mut app = scene();
    stationary_in(&mut app, MIDDLE, 3, None);
    advance(&mut app, 2);

    let panel = player_panel(&mut app);
    assert!(
        panel.contains("\n  Garrisons: 3\n\n"),
        "three Defenders on posts: {panel}"
    );
    assert!(
        !panel.contains("Stronghold") && !panel.contains("Attack"),
        "{panel}"
    );
}

#[test]
fn a_stronghold_shows_its_share_the_defenders_standing_in_it_and_those_it_called() {
    let mut app = scene();
    stronghold(&mut app, BORDER, 20);
    // Five called, two of them standing in the Stronghold's cell, among
    // seven Defenders.
    stationary_in(&mut app, BORDER, 2, Some(BORDER));
    stationary_in(&mut app, WEST, 3, Some(BORDER));
    stationary_in(&mut app, MIDDLE, 2, None);
    advance(&mut app, 2);

    let panel = player_panel(&mut app);
    assert!(
        panel.contains("\n  Garrisons: 2\n  S cell share standing/called\n  S 2,1 20% 2/5\n\n"),
        "{panel}"
    );
}

#[test]
fn an_attack_out_shows_how_many_of_it_are_alive_and_how_many_set_out() {
    let mut app = scene();
    stronghold(&mut app, BORDER, 50);
    stationary_in(&mut app, BORDER, 4, Some(BORDER));
    advance(&mut app, 2);
    attack(&mut app, BORDER, ENEMY);
    advance(&mut app, 2);
    // One of the four dies.
    let member = app
        .world_mut()
        .query::<(
            Entity,
            &top_down_2d_rts_prototype_nano_swarm::nanobot::WaveMember,
        )>()
        .iter(app.world())
        .next()
        .map(|(entity, _)| entity)
        .unwrap();
    app.world_mut().despawn(member);
    advance(&mut app, 2);

    let panel = player_panel(&mut app);
    assert!(
        panel.contains(
            "\n  S 2,1 50% 0/3\n  A from>target alive/set out stage\n  A 2,1>3,1 3/4 walking\n"
        ),
        "{panel}"
    );
}

#[test]
fn a_spectator_sees_each_swarms_figures_under_its_name() {
    let mut app = scene();
    stronghold(&mut app, BORDER, 20);
    stationary_in(&mut app, BORDER, 5, Some(BORDER));
    app.world_mut().resource_mut::<SessionRules>().player_swarm = None;
    advance(&mut app, 2);

    let panels = shown_panels(&mut app);
    assert_eq!(panels.len(), 2, "one panel for each swarm: {panels:?}");
    let player = panels
        .iter()
        .find(|panel| panel.starts_with("Swarm 0\n"))
        .expect("the player's swarm has a panel");
    assert!(player.contains("\n  S 2,1 20% 5/5\n"), "{player}");
    let opponent = panels
        .iter()
        .find(|panel| !panel.starts_with("Swarm 0\n"))
        .unwrap();
    assert!(
        opponent.contains("\n  Garrisons: 0\n"),
        "the opponent has no Defenders: {opponent}"
    );
    assert!(!opponent.contains("Stronghold"), "{opponent}");
}

#[test]
fn twenty_strongholds_and_an_attack_keep_the_panel_inside_the_screenshot_window() {
    // A row of twenty cells, the fourth of which lies north of ENEMY.
    let row = (0..20).map(|x| IVec2::new(x, 2)).collect::<Vec<_>>();
    let border = ENEMY + IVec2::Y;
    let mut app = scene_holding(&row);
    for &cell in &row {
        stronghold(&mut app, cell, 5);
    }
    stationary_in(&mut app, border, 2, Some(border));
    advance(&mut app, 2);
    attack(&mut app, border, ENEMY);
    advance(&mut app, 2);

    let panel = player_panel(&mut app);
    assert!(
        panel.contains("  +"),
        "past the limit the rest are counted: {panel}"
    );
    assert!(panel.contains(" more"), "{panel}");
    for line in panel.lines() {
        assert!(
            line.chars().count() <= 32,
            "a line fits the 272 px panel: {line:?}"
        );
    }
    // The panel's text is 16 px type; its lines stay within the 720 px the
    // screenshot cases use.
    let height = panel.lines().count() as f32 * 16.0 * 1.3;
    assert!(height < 720.0, "{height} px for {panel}");
}

#[test]
fn the_defenders_out_in_skirmish_parties_are_shown() {
    let mut app = scene();
    advance(&mut app, 2);
    assert!(
        !player_panel(&mut app).contains("Skirmishing"),
        "none is out: no line"
    );
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = 20;
    stationary_in(&mut app, BORDER, 20, None);
    advance(&mut app, 30);
    let panel = player_panel(&mut app);
    assert!(
        panel.contains("\n  Garrisons: 20\n  Skirmishing: 1\n"),
        "a party member is still a Garrison: {panel}"
    );
}
