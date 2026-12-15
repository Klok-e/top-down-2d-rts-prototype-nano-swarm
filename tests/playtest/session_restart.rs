use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use bevy::time::TimeUpdateStrategy;
use bevy::{
    asset::AssetPlugin,
    input::{
        ButtonState, InputPlugin,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
    render::storage::ShaderStorageBuffer,
    ui::RelativeCursorPosition,
};
use top_down_2d_rts_prototype_nano_swarm::{
    DEFAULT_CAMERA_ZOOM, MAP_HEIGHT, MAP_WIDTH, MainCamera, ZONE_BLOCK_SIZE,
    ai_battle::{AiBattleConfig, AiBattleLayout},
    battle_statistics::{BattleRun, BattleStatisticsConfig, BattleStatisticsPlugin, RunStatus},
    building::ProcessingFacility,
    fly_camera::{CameraZoom2d, FlyCamera2d},
    growth::{Colour, GroundHistory, GrowthField, GrowthStatePlugin},
    intent::{BrushSelection, IntentGrid, IntentKind, brush_selection_keyboard_system},
    nanobot::{
        HeldGround, MaintenancePlugin, MatchOutcome, Nanobot, OpponentSwarmIdAlloc, PowerPlugin,
        StrategicController, StrategicControllerPlugin, Swarm, SwarmEliminationPlugin, SwarmId,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger},
    scenario::{OPPONENT_CELL, PLAYER_CELL, PLAYER_DEPOSIT_CELL, cell_origin},
    scenario_selection::{Scenario, ScenarioSelection},
    session::SessionRules,
    session_lifecycle::{SessionEntity, SessionGeneration, SessionLifecyclePlugin, StartScenario},
    strategic_runtime::ControllerTelemetry,
    tuning::Tuning,
    ui::{
        FontsResource,
        intent_layer_panel::{
            IntentLayerButton, PaintingDisabledNotice, intent_layer_button_click_system,
            setup_intent_layer_panel, update_intent_layer_panel_highlight,
        },
        scenario_menu::{MenuAction, ScenarioMenu, ScenarioMenuPlugin},
    },
    zones::{
        ZoneMaterial, ZoneMaterialHandleComponent, ZonePointData,
        mirror_intent_to_zone_material_system,
    },
};

#[path = "../common/mod.rs"]
mod common;

struct TemporaryDirectory(PathBuf);

impl TemporaryDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "nano-session-restart-playtest-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Resource, Default)]
struct SimulatedTicks(u32);

fn session_app(statistics_root: &Path) -> (App, Entity) {
    let (mut app, camera) = unstarted_session_app(statistics_root);
    app.update();
    (app, camera)
}

/// The session application before its first update starts the scenario.
fn unstarted_session_app(statistics_root: &Path) -> (App, Entity) {
    let mut app = common::minimal_app();
    app.insert_resource(IntentGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32))
        .insert_resource(ScenarioSelection::load(
            statistics_root.join("scenario.json"),
        ))
        .insert_resource(BattleStatisticsConfig::default())
        .init_resource::<OpponentSwarmIdAlloc>()
        .init_resource::<SimulatedTicks>()
        .init_resource::<BrushSelection>()
        .insert_resource(FontsResource { font: default() })
        .add_plugins(TaskPoolPlugin::default())
        .add_plugins(AssetPlugin::default())
        .init_asset::<Image>()
        .add_plugins(InputPlugin)
        .add_plugins(ScenarioMenuPlugin)
        .add_plugins(SessionLifecyclePlugin)
        .add_plugins(StrategicControllerPlugin)
        .add_plugins(SwarmEliminationPlugin)
        .add_plugins(BattleStatisticsPlugin)
        .add_systems(Startup, setup_intent_layer_panel)
        .add_systems(
            Update,
            (
                brush_selection_keyboard_system,
                intent_layer_button_click_system,
                update_intent_layer_panel_highlight,
            )
                .chain(),
        )
        .add_systems(FixedUpdate, |mut ticks: ResMut<SimulatedTicks>| {
            ticks.0 += 1
        });

    let camera = app
        .world_mut()
        .spawn((
            MainCamera,
            Transform::from_translation(cell_origin(PLAYER_CELL).extend(0.0)),
            Projection::Orthographic(OrthographicProjection {
                scale: DEFAULT_CAMERA_ZOOM,
                ..OrthographicProjection::default_2d()
            }),
            CameraZoom2d {
                zoom_speed: 0.15,
                zoom_min_max: (1.0, 100.0),
                zoom: DEFAULT_CAMERA_ZOOM,
            },
            FlyCamera2d::default(),
        ))
        .id();
    (app, camera)
}

fn count<T: Component>(world: &mut World) -> usize {
    world
        .query_filtered::<Entity, With<T>>()
        .iter(world)
        .count()
}

fn assert_scenario_shape(app: &mut App, scenario: Scenario) {
    let (swarms, nanobots, facilities, deposits, controllers) = match scenario {
        Scenario::Standard => (2, 18, 2, 6, 1),
        Scenario::Sandbox => (1, 9, 1, 6, 0),
        Scenario::AiBattle => (2, 18, 2, 6, 2),
    };
    assert_eq!(
        app.world().resource::<ScenarioSelection>().current,
        scenario
    );
    assert_eq!(
        app.world().resource::<SessionRules>().scenario_name,
        scenario.definition().rules.scenario_name
    );
    assert_eq!(count::<Swarm>(app.world_mut()), swarms);
    assert_eq!(count::<Nanobot>(app.world_mut()), nanobots);
    assert_eq!(count::<ProcessingFacility>(app.world_mut()), facilities);
    assert_eq!(count::<ResourceDeposit>(app.world_mut()), deposits);
    assert_eq!(count::<StrategicController>(app.world_mut()), controllers);
}

fn request_start(app: &mut App, scenario: Scenario) {
    app.world_mut().write_message(StartScenario(scenario));
    app.update();
}

fn assert_standard_opponent_decides_within_one_second(app: &mut App) {
    let opponent = app
        .world_mut()
        .query_filtered::<&SwarmId, (With<Swarm>, With<StrategicController>)>()
        .single(app.world())
        .copied()
        .expect("Standard starts one controlled opponent swarm");
    let deadline = app.world().resource::<Time<Fixed>>().elapsed() + Duration::from_secs(1);
    while app.world().resource::<Time<Fixed>>().elapsed() < deadline {
        app.update();
        if app
            .world()
            .resource::<ControllerTelemetry>()
            .profiles()
            .get(&opponent.0)
            .is_some_and(|profile| profile.reviews > 0)
        {
            return;
        }
    }

    let generation = app.world().resource::<SessionGeneration>().0;
    let profiles = app.world().resource::<ControllerTelemetry>().profiles();
    panic!(
        "the normal Standard opponent did not decide within one simulated second in session {generation}: {:?}",
        profiles.get(&opponent.0)
    );
}

fn has_label(world: &mut World, label: &str) -> bool {
    world
        .query::<&Text>()
        .iter(world)
        .any(|text| text.0.contains(label))
}

fn click(app: &mut App, action: MenuAction) {
    let button = app
        .world_mut()
        .query::<(Entity, &MenuAction)>()
        .iter(app.world())
        .find_map(|(entity, candidate)| (*candidate == action).then_some(entity))
        .expect("menu action is wired to a button");
    app.world_mut()
        .entity_mut(button)
        .insert(Interaction::Pressed);
    app.update();
    app.world_mut().entity_mut(button).insert(Interaction::None);
}

#[test]
fn menu_start_replaces_the_match_and_keeps_the_application_shell() {
    let output = TemporaryDirectory::new();
    let (mut app, camera) = session_app(output.path());
    assert_scenario_shape(&mut app, Scenario::Standard);
    assert_eq!(app.world().resource::<SessionGeneration>().0, 0);

    app.world_mut().resource_mut::<ScenarioMenu>().toggle();
    app.update();
    click(&mut app, MenuAction::Select(Scenario::Sandbox));
    click(&mut app, MenuAction::Start);

    assert_scenario_shape(&mut app, Scenario::Sandbox);
    assert_eq!(app.world().resource::<SessionGeneration>().0, 1);
    assert!(!app.world().resource::<ScenarioMenu>().open);
    assert!(
        app.world().get_entity(camera).is_ok(),
        "the application camera must survive a session replacement"
    );
    let ticks = app.world().resource::<SimulatedTicks>().0;
    app.update();
    assert!(
        app.world().resource::<SimulatedTicks>().0 > ticks,
        "the freshly started session must resume simulation"
    );
}

/// Run one frame in which no fixed tick runs.
fn update_without_a_fixed_tick(app: &mut App) {
    let ticks = app.world().resource::<SimulatedTicks>().0;
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.update();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        app.world().resource::<Time<Fixed>>().timestep(),
    ));
    assert_eq!(app.world().resource::<SimulatedTicks>().0, ticks);
}

fn held_cells(app: &App, swarm: SwarmId) -> Vec<IVec2> {
    app.world()
        .resource::<HeldGround>()
        .held_cells(swarm)
        .into_iter()
        .map(|(cell, _)| cell)
        .collect()
}

#[test]
fn held_ground_follows_the_session_before_its_first_fixed_tick() {
    let output = TemporaryDirectory::new();
    let (mut app, _) = unstarted_session_app(output.path());
    app.add_plugins((PowerPlugin, MaintenancePlugin));
    let opponent = SwarmId(1);

    update_without_a_fixed_tick(&mut app);
    assert_scenario_shape(&mut app, Scenario::Standard);
    assert!(held_cells(&app, SwarmId::PLAYER).contains(&PLAYER_CELL));
    assert!(held_cells(&app, opponent).contains(&OPPONENT_CELL));

    for _ in 0..3 {
        app.update();
    }
    app.world_mut()
        .write_message(StartScenario(Scenario::Sandbox));
    update_without_a_fixed_tick(&mut app);

    assert_scenario_shape(&mut app, Scenario::Sandbox);
    assert!(
        held_cells(&app, opponent).is_empty(),
        "the previous match's ground is gone"
    );
    assert!(held_cells(&app, SwarmId::PLAYER).contains(&PLAYER_CELL));
}

/// The kinds of each row of paint at `cell` and whether each row's swarm
/// holds it, as the zone shader decodes the word last uploaded there.
fn paint_seen_by_the_shader(
    app: &App,
    overlay: &Handle<ZoneMaterial>,
    cell: IVec2,
) -> ((u32, u32), (bool, bool)) {
    let constant = |name: &str| -> u32 {
        let prefix = format!("const {name}: u32 = ");
        include_str!("../../assets/shaders/zone_shader.wgsl")
            .lines()
            .find_map(|line| line.strip_prefix(&prefix)?.strip_suffix("u;")?.parse().ok())
            .unwrap_or_else(|| panic!("the zone shader defines {name}"))
    };
    let world = app.world();
    let word = world
        .resource::<Assets<ZoneMaterial>>()
        .get(overlay)
        .expect("the intent overlay material exists")
        .uploaded_at(world.resource::<Assets<ShaderStorageBuffer>>(), cell)
        .expect("the cell is on the map");
    let kinds = constant("KINDS");
    (
        (word & kinds, word >> constant("SECOND_SHIFT") & kinds),
        (
            word & constant("FIRST_HOLDS") != 0,
            word & constant("SECOND_HOLDS") != 0,
        ),
    )
}

#[test]
fn growth_and_paint_follow_the_session_before_its_first_fixed_tick() {
    let output = TemporaryDirectory::new();
    let (mut app, _) = unstarted_session_app(output.path());
    app.add_plugins((PowerPlugin, MaintenancePlugin, GrowthStatePlugin));
    let overlay = add_intent_overlay(&mut app);
    let unheld = PLAYER_CELL + IVec2::new(0, -3);

    update_without_a_fixed_tick(&mut app);
    let field = app.world().resource::<GrowthField>();
    assert_eq!(field.shown_at(PLAYER_CELL), Some((Colour::Player, false)));
    assert_eq!(field.shown_at(OPPONENT_CELL), Some((Colour::Other, false)));
    let ((kinds, _), held) = paint_seen_by_the_shader(&app, &overlay, PLAYER_CELL);
    assert!(kinds & u32::from(IntentKind::Defend.bit()) != 0);
    assert_eq!(held, (true, false), "the player's claim is drawn as held");

    for _ in 0..3 {
        app.update();
    }
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(unheld, IntentKind::Gather, SwarmId::PLAYER);
    app.update();
    assert_eq!(
        paint_seen_by_the_shader(&app, &overlay, unheld),
        ((IntentKind::Gather.bit().into(), 0), (false, false)),
        "Gather where the player holds nothing is drawn as switched off"
    );

    app.world_mut()
        .write_message(StartScenario(Scenario::Sandbox));
    update_without_a_fixed_tick(&mut app);

    assert_scenario_shape(&mut app, Scenario::Sandbox);
    let field = app.world().resource::<GrowthField>();
    assert_eq!(
        field.shown_at(OPPONENT_CELL),
        None,
        "the previous match's ground is gone"
    );
    assert_eq!(field.shown_at(PLAYER_CELL), Some((Colour::Player, false)));
    let now = app.world().resource::<Time<Fixed>>().elapsed_secs();
    assert_eq!(
        app.world()
            .resource::<GroundHistory>()
            .cover(PLAYER_CELL, now),
        Some(0.0),
        "the new session's ground grows from bare"
    );
    assert_eq!(
        paint_seen_by_the_shader(&app, &overlay, PLAYER_CELL).1,
        (true, false)
    );
}

#[test]
fn intent_panel_tracks_the_scenario_and_disables_controls_when_the_match_ends() {
    let output = TemporaryDirectory::new();
    let (mut app, _) = session_app(output.path());
    assert_eq!(
        count::<IntentLayerButton>(app.world_mut()),
        IntentKind::COUNT
    );
    assert!(!painting_disabled_notice_shown(app.world_mut()));
    let buttons = app
        .world_mut()
        .query::<(Entity, &IntentLayerButton, &RelativeCursorPosition)>()
        .iter(app.world())
        .map(|(entity, button, _)| (button.kind, entity))
        .collect::<std::collections::HashMap<_, _>>();

    press_intent_button(&mut app, buttons[&IntentKind::Defend]);
    assert_eq!(
        app.world().resource::<BrushSelection>().kind,
        IntentKind::Defend
    );

    *app.world_mut().resource_mut::<MatchOutcome>() = MatchOutcome::Winner(SwarmId(1));
    press_intent_button(&mut app, buttons[&IntentKind::Build]);
    assert_eq!(
        app.world().resource::<BrushSelection>().kind,
        IntentKind::Defend
    );
    app.world_mut().write_message(KeyboardInput {
        key_code: KeyCode::Digit4,
        logical_key: Key::Character("4".into()),
        state: ButtonState::Pressed,
        text: Some("4".into()),
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    app.update();
    assert_eq!(
        app.world().resource::<BrushSelection>().kind,
        IntentKind::Defend
    );
    assert!(painting_disabled_notice_shown(app.world_mut()));
    assert!(!has_label(app.world_mut(), "3: Defend"));

    request_start(&mut app, Scenario::AiBattle);

    assert_eq!(count::<IntentLayerButton>(app.world_mut()), 0);
    assert!(!has_label(app.world_mut(), "Painting disabled"));

    request_start(&mut app, Scenario::Standard);

    assert_eq!(
        count::<IntentLayerButton>(app.world_mut()),
        IntentKind::COUNT
    );
    assert!(has_label(app.world_mut(), "3: Defend"));
    assert!(!painting_disabled_notice_shown(app.world_mut()));
}

fn painting_disabled_notice_shown(world: &mut World) -> bool {
    world
        .query_filtered::<&Node, With<PaintingDisabledNotice>>()
        .iter(world)
        .any(|node| node.display != Display::None)
}

fn press_intent_button(app: &mut App, button: Entity) {
    app.world_mut()
        .entity_mut(button)
        .insert(Interaction::Pressed);
    app.update();
    app.world_mut().entity_mut(button).insert(Interaction::None);
}

#[test]
fn intent_overlay_shows_enemy_paint_only_to_spectators() {
    let output = TemporaryDirectory::new();
    let (mut app, _) = session_app(output.path());
    let overlay = add_intent_overlay(&mut app);
    app.update();
    assert_intent_overlay(&app, &overlay, false);

    request_start(&mut app, Scenario::AiBattle);
    assert_intent_overlay(&app, &overlay, true);

    request_start(&mut app, Scenario::Standard);
    assert_intent_overlay(&app, &overlay, false);

    *app.world_mut().resource_mut::<MatchOutcome>() = MatchOutcome::Winner(SwarmId::PLAYER);
    app.update();
    assert_intent_overlay(&app, &overlay, false);
}

fn add_intent_overlay(app: &mut App) -> Handle<ZoneMaterial> {
    app.init_asset::<ShaderStorageBuffer>()
        .init_asset::<ZoneMaterial>()
        .add_systems(PostUpdate, mirror_intent_to_zone_material_system);
    let handle =
        app.world_mut()
            .resource_scope(|world, mut buffers: Mut<Assets<ShaderStorageBuffer>>| {
                world
                    .resource_mut::<Assets<ZoneMaterial>>()
                    .add(ZoneMaterial::new(MAP_WIDTH, MAP_HEIGHT, &mut buffers))
            });
    app.world_mut().spawn(ZoneMaterialHandleComponent {
        handle: handle.clone(),
    });
    handle
}

/// Every map cell shows the player swarm's orders, and other swarms' orders
/// only to a spectator.
fn assert_intent_overlay(app: &App, overlay: &Handle<ZoneMaterial>, spectator: bool) {
    let world = app.world();
    let overlay = world
        .resource::<Assets<ZoneMaterial>>()
        .get(overlay)
        .expect("the intent overlay material exists");
    let mut enemy_cells = 0;
    for (point, cell) in world.resource::<IntentGrid>().iter_cells() {
        let owned_by = |player: bool| {
            IntentKind::ALL
                .into_iter()
                .filter(|&kind| {
                    cell.owners(kind)
                        .any(|owner| (owner == SwarmId::PLAYER) == player)
                })
                .fold(0, |mask, kind| mask | kind.bit())
        };
        let enemy = owned_by(false);
        enemy_cells += usize::from(enemy != 0);
        assert_eq!(
            overlay.shown_at(point),
            Some(ZonePointData {
                first: owned_by(true),
                second: if spectator { enemy } else { 0 },
            }),
            "overlay at {point}"
        );
    }
    assert!(enemy_cells > 0, "the scenario must include enemy paint");
}

#[test]
fn standard_opponent_decides_after_startup_and_restart() {
    let output = TemporaryDirectory::new();
    let (mut app, _) = session_app(output.path());

    assert_standard_opponent_decides_within_one_second(&mut app);
    request_start(&mut app, Scenario::Sandbox);
    assert_scenario_shape(&mut app, Scenario::Sandbox);
    request_start(&mut app, Scenario::Standard);
    assert_standard_opponent_decides_within_one_second(&mut app);
}

#[test]
fn session_restarts_keep_current_shared_tuning() {
    let output = TemporaryDirectory::new();
    let (mut app, _) = session_app(output.path());
    let mut deliberate = Tuning::default();
    deliberate.construction.work_ticks = 73;
    deliberate.combat.attack_interval_ticks = 11;
    deliberate.held_ground.held_attack_bonus = 0.7;
    app.insert_resource(deliberate.clone());

    assert_eq!(*app.world().resource::<Tuning>(), deliberate);

    request_start(&mut app, Scenario::AiBattle);
    assert_eq!(*app.world().resource::<Tuning>(), deliberate);

    request_start(&mut app, Scenario::Sandbox);
    assert_eq!(*app.world().resource::<Tuning>(), deliberate);

    request_start(&mut app, Scenario::AiBattle);
    assert_eq!(*app.world().resource::<Tuning>(), deliberate);

    request_start(&mut app, Scenario::Standard);
    assert_eq!(*app.world().resource::<Tuning>(), deliberate);
}

#[test]
fn restarting_clears_mutated_session_state_and_rebuilds_the_selected_scenario() {
    let output = TemporaryDirectory::new();
    let (mut app, camera) = session_app(output.path());
    assert_home_visible(&app, camera, PLAYER_CELL, PLAYER_DEPOSIT_CELL);
    let opening_camera = app.world().get::<Transform>(camera).unwrap().translation;
    let stale_runtime_bot = app.world_mut().spawn(Nanobot {}).id();
    assert!(
        app.world()
            .entity(stale_runtime_bot)
            .contains::<SessionEntity>(),
        "runtime-spawned gameplay entities must automatically join the session lifetime"
    );
    app.world_mut()
        .resource_mut::<ResourceLedger>()
        .add(ResourceKind::Minerals, 73);
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::new(100, 100),
        IntentKind::Corridor,
        SwarmId::PLAYER,
    );
    *app.world_mut().resource_mut::<MatchOutcome>() = MatchOutcome::Draw;
    {
        let mut entity = app.world_mut().entity_mut(camera);
        entity.get_mut::<Transform>().unwrap().translation += Vec3::new(900.0, -400.0, 0.0);
        entity.get_mut::<CameraZoom2d>().unwrap().zoom = 17.0;
        entity.get_mut::<FlyCamera2d>().unwrap().velocity = Vec2::new(8.0, 3.0);
        let Projection::Orthographic(mut projection) =
            entity.get_mut::<Projection>().unwrap().clone()
        else {
            panic!("fixture camera is orthographic")
        };
        projection.scale = 17.0;
        entity.insert(Projection::Orthographic(projection));
    }

    request_start(&mut app, Scenario::Standard);

    assert_scenario_shape(&mut app, Scenario::Standard);
    assert_eq!(app.world().resource::<SessionGeneration>().0, 1);
    assert!(app.world().get_entity(stale_runtime_bot).is_err());
    let starting_station_stock = app
        .world()
        .resource::<Tuning>()
        .power
        .power_station_capacity;
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total(ResourceKind::Minerals),
        2 * starting_station_stock
    );
    assert!(
        !app.world()
            .resource::<IntentGrid>()
            .cell(IVec2::new(100, 100))
            .unwrap()
            .has(IntentKind::Corridor)
    );
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    let camera_entity = app.world().entity(camera);
    assert_eq!(
        camera_entity.get::<Transform>().unwrap().translation,
        opening_camera
    );
    assert_eq!(
        camera_entity.get::<CameraZoom2d>().unwrap().zoom,
        DEFAULT_CAMERA_ZOOM
    );
    assert_eq!(
        camera_entity.get::<FlyCamera2d>().unwrap().velocity,
        Vec2::ZERO
    );
    let Projection::Orthographic(projection) = camera_entity.get::<Projection>().unwrap() else {
        panic!("fixture camera is orthographic")
    };
    assert_eq!(projection.scale, DEFAULT_CAMERA_ZOOM);

    app.world_mut().resource_mut::<AiBattleConfig>().layout = AiBattleLayout::Flanks;
    request_start(&mut app, Scenario::AiBattle);
    assert_scenario_shape(&mut app, Scenario::AiBattle);
    assert_eq!(app.world().resource::<SessionGeneration>().0, 2);
    assert_home_visible(&app, camera, IVec2::new(0, 2), IVec2::new(-1, 1));
}

fn assert_home_visible(app: &App, camera: Entity, home: IVec2, deposit: IVec2) {
    let center = app
        .world()
        .get::<Transform>(camera)
        .unwrap()
        .translation
        .truncate();
    let zoom = app.world().get::<CameraZoom2d>(camera).unwrap().zoom;
    let viewport_half = Vec2::new(400.0, 300.0) * zoom;
    for cell in [home, deposit] {
        let outer_edges = (cell_origin(cell) - center).abs() + Vec2::splat(ZONE_BLOCK_SIZE / 2.0);
        assert!(
            outer_edges.cmple(viewport_half).all(),
            "opening view clips cell {cell}"
        );
    }
}

#[test]
fn replacing_an_ai_battle_starts_a_fresh_recording() {
    let output = TemporaryDirectory::new();
    let (mut app, _) = session_app(output.path());
    request_start(&mut app, Scenario::AiBattle);
    *app.world_mut().resource_mut::<MatchOutcome>() = MatchOutcome::Winner(SwarmId::PLAYER);
    app.update();
    assert_eq!(
        app.world().resource::<BattleRun>().summary.status,
        RunStatus::Completed
    );

    request_start(&mut app, Scenario::AiBattle);
    let replacement = &app.world().resource::<BattleRun>().summary;
    assert_eq!(replacement.status, RunStatus::InProgress);
    assert!(replacement.outcome.is_none());

    request_start(&mut app, Scenario::Sandbox);
    assert!(!app.world().contains_resource::<BattleRun>());
    assert_scenario_shape(&mut app, Scenario::Sandbox);
}
