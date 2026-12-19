//! The buttons above a swarm's Strongholds and the cells it attacks: the
//! player's own show a share or the Attack's living members and clear or
//! cancel it when clicked; another swarm's do not show to the player, and a
//! spectator sees every swarm's without a button.

use bevy::{
    camera::{CameraProjection, RenderTargetInfo},
    prelude::*,
    ui::RelativeCursorPosition,
};
use top_down_2d_rts_prototype_nano_swarm::{
    MAP_HEIGHT, MAP_WIDTH,
    claim::ClaimGrid,
    nanobot::{Attacks, HeldGround, MatchOutcome, StrongholdMember, Strongholds, SwarmId},
    reachability::SwarmReachabilityMap,
    replay::MatchOrder,
    session::SessionRules,
    session_lifecycle::SessionGeneration,
    tuning::Tuning,
    ui::{NanoswarmUiSetupPlugin, Pill, PillKind},
    zones::{BrushFeedback, StrongholdGesture, stronghold_gesture_system, zone_brush_system},
};

#[path = "../common/mod.rs"]
mod common;

const PLAYER: SwarmId = SwarmId::PLAYER;
const OPPONENT: SwarmId = SwarmId(1);
const WEST: IVec2 = IVec2::new(0, 1);
const EAST: IVec2 = IVec2::new(1, 1);
/// The cell the opponent holds.
const ENEMY: IVec2 = IVec2::new(2, 1);

/// The player holds WEST and EAST with a 20% Stronghold in WEST whose four
/// Defenders are standing there, and has ordered an Attack on ENEMY. The
/// opponent holds ENEMY with a Stronghold of its own.
fn scene() -> App {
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
    common::hold_cells(&mut app, swarm, &[WEST, EAST]);
    common::hold_cells(&mut app, opponent, &[ENEMY]);
    common::claim_cells(&mut app, PLAYER, [WEST, EAST]);
    for _ in 0..12 {
        app.update();
    }
    app.world_mut().spawn(Window {
        resolution: (1280, 720).into(),
        ..default()
    });
    let camera = app
        .world_mut()
        .spawn((
            Camera2d,
            Transform::from_translation(common::cell_world_center(EAST).extend(0.0)),
            GlobalTransform::default(),
        ))
        .id();
    let mut entity = app.world_mut().entity_mut(camera);
    let mut camera = entity.get_mut::<Camera>().unwrap();
    camera.computed.target_info = Some(RenderTargetInfo {
        physical_size: UVec2::new(1280, 720),
        scale_factor: 1.0,
    });
    let mut projection = OrthographicProjection::default_2d();
    projection.update(1280.0, 720.0);
    camera.computed.clip_from_view = projection.get_clip_from_view();
    for index in 0..4 {
        let defender = common::spawn_stationary_defender_at(
            &mut app,
            common::cell_world_center(WEST) + Vec2::new(index as f32 * 24.0 - 36.0, 0.0),
            PLAYER,
        );
        app.world_mut()
            .entity_mut(defender)
            .insert(StrongholdMember { cell: WEST });
    }
    app.world_mut()
        .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
            let ground = world.resource::<HeldGround>();
            strongholds.set(ground, PLAYER, WEST, 20).unwrap();
            strongholds.set(ground, OPPONENT, ENEMY, 10).unwrap();
        });
    advance(&mut app, 3);
    app.world_mut()
        .resource_scope(|world, mut attacks: Mut<Attacks>| {
            attacks
                .order(
                    world.resource::<Strongholds>(),
                    world.resource::<HeldGround>(),
                    PLAYER,
                    WEST,
                    ENEMY,
                )
                .unwrap();
        });
    advance(&mut app, 3);
    app
}

fn advance(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

/// The pills shown: entity, kind, swarm, cell, label and whether the cross shows.
fn shown(app: &mut App) -> Vec<(Entity, PillKind, SwarmId, IVec2, String, bool)> {
    let world = app.world_mut();
    let pills = world
        .query::<(Entity, &Pill, &Node, &Children)>()
        .iter(world)
        .filter(|(_, _, node, _)| node.display != Display::None)
        .map(|(entity, pill, _, children)| {
            (entity, pill.kind, pill.swarm, pill.cell, children.to_vec())
        })
        .collect::<Vec<_>>();
    let mut shown = pills
        .into_iter()
        .map(|(entity, kind, swarm, cell, children)| {
            let label = world.get::<Text>(children[1]).unwrap().0.clone();
            let cross = world.get::<Node>(children[2]).unwrap().display != Display::None;
            (entity, kind, swarm, cell, label, cross)
        })
        .collect::<Vec<_>>();
    shown.sort_by_key(|item| (item.2.0, item.1 == PillKind::Attack, item.3.x, item.3.y));
    shown
}

fn click(app: &mut App, pill: Entity) {
    app.world_mut()
        .entity_mut(pill)
        .insert(Interaction::Pressed);
    advance(app, 3);
}

#[test]
fn the_player_sees_a_button_above_each_of_their_strongholds_and_attacks_and_not_the_opponents() {
    let mut app = scene();
    let shown = shown(&mut app);
    let summary = shown
        .iter()
        .map(|(_, kind, swarm, cell, label, cross)| (*kind, *swarm, *cell, label.as_str(), *cross))
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        [
            (PillKind::Stronghold, PLAYER, WEST, "20%", true),
            (PillKind::Attack, PLAYER, ENEMY, "4/4", true),
        ]
    );
}

#[test]
fn the_buttons_are_made_at_startup_and_reused() {
    let mut app = scene();
    let count = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&Pill>().iter(world).count()
    };
    let before = count(&mut app);
    assert_eq!(before, 120, "twenty for each of three swarms, of each kind");
    app.world_mut()
        .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
            strongholds
                .set(world.resource::<HeldGround>(), PLAYER, EAST, 5)
                .unwrap();
        });
    advance(&mut app, 5);
    assert_eq!(count(&mut app), before);
    assert_eq!(shown(&mut app).len(), 3);
}

#[test]
fn clicking_a_strongholds_button_clears_its_share_and_so_its_attack() {
    let mut app = scene();
    common::record_orders(&mut app);
    let pill = shown(&mut app)[0].0;
    click(&mut app, pill);
    assert_eq!(
        common::logged_orders(&app),
        [MatchOrder::ClearStronghold(WEST)]
    );
    let world = app.world();
    assert!(world.resource::<Strongholds>().get(PLAYER, WEST).is_none());
    assert!(
        world
            .resource::<Attacks>()
            .target_of(PLAYER, WEST)
            .is_none()
    );
    assert_eq!(world.resource::<Attacks>().counts(PLAYER).cancelled, 1);
    assert!(
        shown_swarms(&mut app).is_empty(),
        "no button is left for the player"
    );
}

fn shown_swarms(app: &mut App) -> Vec<SwarmId> {
    shown(app).into_iter().map(|item| item.2).collect()
}

#[test]
fn clicking_an_attacks_button_cancels_it_and_keeps_the_stronghold() {
    let mut app = scene();
    common::record_orders(&mut app);
    let attacked = shown(&mut app)[1].3;
    let pill = shown(&mut app)[1].0;
    click(&mut app, pill);
    assert_eq!(
        common::logged_orders(&app),
        [MatchOrder::CancelAttack(attacked)]
    );
    let world = app.world();
    assert!(
        world
            .resource::<Attacks>()
            .target_of(PLAYER, WEST)
            .is_none()
    );
    assert_eq!(world.resource::<Attacks>().counts(PLAYER).cancelled, 1);
    assert_eq!(
        world
            .resource::<Strongholds>()
            .get(PLAYER, WEST)
            .unwrap()
            .share,
        20
    );
    assert_eq!(shown(&mut app).len(), 1);
}

#[test]
fn a_spectator_sees_every_swarms_buttons_and_cannot_click_them() {
    let mut app = scene();
    app.insert_resource(SessionRules {
        player_swarm: None,
        ..SessionRules::default()
    });
    advance(&mut app, 2);
    let shown_now = shown(&mut app);
    let summary = shown_now
        .iter()
        .map(|(_, kind, swarm, cell, label, cross)| (*kind, swarm.0, *cell, label.as_str(), *cross))
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        [
            (PillKind::Stronghold, 0, WEST, "20%", false),
            (PillKind::Attack, 0, ENEMY, "4/4", false),
            (PillKind::Stronghold, 1, ENEMY, "10%", false),
        ]
    );
    for (pill, ..) in shown_now {
        click(&mut app, pill);
    }
    let world = app.world();
    assert_eq!(
        world
            .resource::<Strongholds>()
            .get(PLAYER, WEST)
            .unwrap()
            .share,
        20
    );
    assert_eq!(
        world
            .resource::<Strongholds>()
            .get(OPPONENT, ENEMY)
            .unwrap()
            .share,
        10
    );
    assert!(
        world
            .resource::<Attacks>()
            .target_of(PLAYER, WEST)
            .is_some()
    );
}

#[test]
fn a_button_over_a_cell_off_screen_is_not_shown() {
    let mut app = scene();
    let camera = {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<Camera2d>>()
            .single(world)
            .unwrap()
    };
    app.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation = Vec3::new(40_000.0, 40_000.0, 0.0);
    advance(&mut app, 2);
    assert!(shown(&mut app).is_empty());
}

/// The scene with the player's mouse gestures and brush, as the game runs
/// them, and the cursor over the free cell north of EAST.
fn scene_with_brush() -> (App, IVec2) {
    let mut app = scene();
    let grid = ClaimGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32);
    let reachability = SwarmReachabilityMap::new(&grid, [], [(PLAYER, Vec2::ZERO)])
        .expect("the empty map has a reachable player home");
    app.insert_resource(reachability)
        .insert_resource(MatchOutcome::InProgress)
        .init_resource::<SessionGeneration>()
        .init_resource::<BrushFeedback>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_systems(
            PostUpdate,
            (stronghold_gesture_system, zone_brush_system).chain(),
        );
    app.insert_resource(grid);
    common::claim_cells(&mut app, PLAYER, [WEST, EAST]);
    let free = EAST + IVec2::Y;
    let looking = common::cell_world_center(free);
    let camera = app
        .world_mut()
        .query_filtered::<Entity, With<Camera2d>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation = looking.extend(0.0);
    let window = app
        .world_mut()
        .query_filtered::<Entity, With<Window>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .get_mut::<Window>(window)
        .unwrap()
        .set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    advance(&mut app, 2);
    (app, free)
}

fn frame(app: &mut App) {
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
}

fn claimed(app: &App, cell: IVec2) -> bool {
    app.world()
        .resource::<ClaimGrid>()
        .is_claimed_by(cell, PLAYER)
}

#[test]
fn a_press_on_a_button_held_for_frames_acts_and_claims_nothing() {
    let (mut app, free) = scene_with_brush();
    let pill = shown(&mut app)[0].0;
    // The press begins on the button: it is hovered and pressed.
    app.world_mut().entity_mut(pill).insert((
        Interaction::Pressed,
        RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::ZERO),
        },
    ));
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    frame(&mut app);
    assert!(
        app.world()
            .resource::<Strongholds>()
            .get(PLAYER, WEST)
            .is_none(),
        "the button acted"
    );
    // The button is gone from the next frame, and the left button stays down
    // over a free cell.
    app.world_mut()
        .entity_mut(pill)
        .insert((Interaction::None, RelativeCursorPosition::default()));
    for _ in 0..8 {
        frame(&mut app);
    }
    assert!(!claimed(&app, free), "the held press painted nothing");
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    for _ in 0..3 {
        frame(&mut app);
    }
    assert!(!claimed(&app, free), "nor did its release");

    // The next press paints as before.
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    frame(&mut app);
    frame(&mut app);
    assert!(claimed(&app, free));
}

#[test]
fn targeting_ends_when_its_button_clears_the_stronghold() {
    let (mut app, _) = scene_with_brush();
    let pill = shown(&mut app)[0].0;
    app.world_mut()
        .resource_mut::<StrongholdGesture>()
        .targeting = Some(WEST);
    advance(&mut app, 2);
    assert_eq!(
        app.world().resource::<StrongholdGesture>().targeting,
        Some(WEST)
    );
    click(&mut app, pill);
    assert!(
        app.world()
            .resource::<Strongholds>()
            .get(PLAYER, WEST)
            .is_none()
    );
    assert!(
        app.world()
            .resource::<StrongholdGesture>()
            .targeting
            .is_none()
    );
}

#[test]
fn a_refusal_from_a_button_click_shows() {
    let (mut app, _) = scene_with_brush();
    // A click on a button whose Stronghold is already gone is refused.
    let pill = shown(&mut app)[0].0;
    app.world_mut()
        .resource_mut::<Strongholds>()
        .clear(PLAYER, WEST)
        .unwrap();
    app.world_mut()
        .entity_mut(pill)
        .insert(Interaction::Pressed);
    app.update();
    assert!(
        app.world().resource::<BrushFeedback>().notice.is_some(),
        "the notice reaches the panel in the frame of the click"
    );
}
