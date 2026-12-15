//! Scripted playtest for the visible mouse-painting regression
//! (issue #18). Drives the full capture -> brush -> mirror chain
//! and asserts deterministic ECS state on the visible side of the
//! render mirror.

use bevy::{
    camera::{CameraProjection, RenderTargetInfo},
    prelude::*,
    render::storage::ShaderStorageBuffer,
};
use top_down_2d_rts_prototype_nano_swarm::{
    MAP_HEIGHT, MAP_WIDTH, ZONE_BLOCK_SIZE,
    fly_camera::{CameraZoom2d, FlyCamera2d, camera_2d_movement_system},
    intent::{
        BrushSelection, IntentGrid, IntentKind, brush_key_for_kind, brush_selection_keyboard_system,
    },
    materials::{BackgroundMaterial, update_paint_grid},
    nanobot::{MatchOutcome, SwarmId, world_to_cell},
    navigation::{Navigation, Obstacle, RouteOutcome},
    reachability::SwarmReachabilityMap,
    session::SessionRules,
    ui::{UiHandling, check_ui_interaction},
    zones::{
        BrushFeedback, BrushHover, ZoneMaterial, ZoneMaterialHandleComponent, ZonePointData,
        mirror_intent_to_zone_material_system, zone_brush_system,
    },
};

#[path = "../common/mod.rs"]
mod common;

use common::cell_world_center;

fn build_app() -> App {
    // No `DefaultPlugins`: the headless schedule has no render world
    // and no window, and the swarm simulation plugins pull in
    // resources the brush does not read.
    let grid = IntentGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32);
    let reachability = SwarmReachabilityMap::new(&grid, [], [(SwarmId::PLAYER, Vec2::ZERO)])
        .expect("the empty paint-playtest map has a reachable player home");
    let mut app = App::new();
    app.add_plugins(bevy::time::TimePlugin)
        .add_plugins(top_down_2d_rts_prototype_nano_swarm::scenario::ScenarioPlugin)
        .insert_resource(UiHandling::default())
        .init_resource::<BrushSelection>()
        .init_resource::<BrushFeedback>()
        .insert_resource(grid)
        .insert_resource(reachability)
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<Assets<ZoneMaterial>>()
        .init_resource::<Assets<ShaderStorageBuffer>>()
        .add_systems(
            Update,
            (brush_selection_keyboard_system, check_ui_interaction).chain(),
        )
        .add_systems(
            PostUpdate,
            (zone_brush_system, mirror_intent_to_zone_material_system).chain(),
        );
    app
}

fn install_dividing_rock_wall(app: &mut App) {
    let grid = app.world().resource::<IntentGrid>();
    let reachability = SwarmReachabilityMap::new(
        grid,
        [Obstacle::Rectangle {
            center: Vec2::new(ZONE_BLOCK_SIZE / 2.0, 0.0),
            half: Vec2::new(36.0, 8_000.0),
        }],
        [(SwarmId::PLAYER, Vec2::new(-252.0, 36.0))],
    )
    .expect("the player home remains clear on the left of the test wall");
    app.insert_resource(reachability);
}

fn spawn_window(app: &mut App) -> Entity {
    app.world_mut()
        .spawn(Window {
            resolution: (1280, 720).into(),
            ..default()
        })
        .id()
}

fn set_cursor(app: &mut App, window: Entity, cursor: Vec2) {
    let world = app.world_mut();
    let mut entity = world.entity_mut(window);
    let mut window_ref = entity
        .get_mut::<Window>()
        .expect("window entity must carry a Window component");
    window_ref.set_cursor_position(Some(cursor));
}

/// Spawn a [`Camera2d`] at `world_pos`. The render graph does not
/// run in the headless test schedule, so we pre-fill
/// `computed.target_info`; otherwise `viewport_to_world_2d` returns
/// an error and the brush silently no-ops.
fn spawn_camera(app: &mut App, world_pos: Vec2) -> Entity {
    let entity = app
        .world_mut()
        .spawn((
            Camera2d,
            Transform::from_translation(world_pos.extend(0.0)),
            GlobalTransform::default(),
        ))
        .id();
    let mut entity_ref = app.world_mut().entity_mut(entity);
    let mut camera = entity_ref
        .get_mut::<Camera>()
        .expect("Camera2d spawn must include a Camera component");
    camera.computed.target_info = Some(RenderTargetInfo {
        physical_size: UVec2::new(1280, 720),
        scale_factor: 1.0,
    });
    let mut projection = OrthographicProjection::default_2d();
    projection.update(1280.0, 720.0);
    camera.computed.clip_from_view = projection.get_clip_from_view();
    entity
}

/// Spawn a [`ZoneMaterial`] matching the production setup plus the
/// `ZoneMaterialHandleComponent` the mirror system reads.
fn spawn_zone_material(app: &mut App) -> Entity {
    // `resource_scope` lets us hold the two ResMuts at once and
    // delegate the buffer + material wiring to `ZoneMaterial::new`.
    let handle = app.world_mut().resource_scope(
        |world, mut buffers: Mut<'_, Assets<ShaderStorageBuffer>>| {
            let mut zone_mats = world
                .get_resource_mut::<Assets<ZoneMaterial>>()
                .expect("Assets<ZoneMaterial> must be initialised before spawning a zone material");
            zone_mats.add(ZoneMaterial::new(MAP_WIDTH, MAP_HEIGHT, &mut buffers))
        },
    );
    app.world_mut()
        .spawn(ZoneMaterialHandleComponent { handle })
        .id()
}

fn press_key(app: &mut App, key: KeyCode) {
    let mut keyboard = ButtonInput::<KeyCode>::default();
    keyboard.press(key);
    app.insert_resource(keyboard);
    app.update();
}

fn press_mouse(app: &mut App, button: MouseButton) {
    let mut input = ButtonInput::<MouseButton>::default();
    input.press(button);
    app.insert_resource(input);
}

fn clear_mouse(app: &mut App) {
    app.insert_resource(ButtonInput::<MouseButton>::default());
}

/// Read the [`ZonePointData`] the mirror pass wrote for `cell`.
fn zone_cell(app: &App, material_entity: Entity, cell: IVec2) -> ZonePointData {
    let zone_handle = app
        .world()
        .entity(material_entity)
        .get::<ZoneMaterialHandleComponent>()
        .expect("zone material entity must keep its handle")
        .handle
        .clone();
    let zone_mats = app.world().resource::<Assets<ZoneMaterial>>();
    let zone_mat = zone_mats
        .get(&zone_handle)
        .expect("zone material must still be alive after the mirror pass");
    zone_mat
        .shown_at(cell)
        .expect("the cell must be on the overlay")
}

/// The overlay of one cell where the player sees only their own `kinds`.
fn own_orders(kinds: &[IntentKind]) -> ZonePointData {
    ZonePointData {
        first: kinds.iter().fold(0, |mask, kind| mask | kind.bit()),
        second: 0,
    }
}

#[test]
fn scripted_mouse_paint_writes_visible_zone_overlay_at_cursor() {
    // Frame 0: set up world, camera, window, cursor, zone material.
    // The cursor sits at the world origin (the screen centre for the
    // 1280x720 viewport with the camera at the origin); the brush
    // maps that to the (0, 0) cell of the intent grid.
    let mut app = build_app();
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_camera(&mut app, Vec2::ZERO);
    let material_entity = spawn_zone_material(&mut app);

    // The default brush is Gather; rely on the resource contract.
    assert_eq!(
        app.world().resource::<BrushSelection>().kind,
        IntentKind::Gather,
        "default brush must be Gather"
    );

    // Same frame the player holds left mouse the chain fires in
    // production order: capture -> brush -> mirror.
    press_mouse(&mut app, MouseButton::Left);
    app.update();

    let cursor_cell = IVec2::new(0, 0);
    {
        let grid = app.world().resource::<IntentGrid>();
        let cell = grid
            .cell(cursor_cell)
            .expect("cursor cell must be inside the intent grid");
        assert!(
            cell.has(IntentKind::Gather),
            "Gather must be active at the cursor cell after the player paints"
        );
        for kind in IntentKind::ALL {
            if kind == IntentKind::Gather {
                continue;
            }
            assert!(
                !cell.has(kind),
                "no other intent layer must be active after a Gather paint"
            );
        }
    }

    assert_eq!(
        zone_cell(&app, material_entity, cursor_cell),
        own_orders(&[IntentKind::Gather]),
        "ZoneMaterial must mirror only the painted Gather layer"
    );
}

/// Point `camera` at `centre` with orthographic `zoom`, keeping the
/// projection the brush reads in step.
fn set_view(app: &mut App, camera: Entity, centre: Vec2, zoom: f32) {
    let mut projection = OrthographicProjection {
        scale: zoom,
        ..OrthographicProjection::default_2d()
    };
    projection.update(1280.0, 720.0);
    let clip_from_view = projection.get_clip_from_view();
    let mut entity = app.world_mut().entity_mut(camera);
    entity.get_mut::<Transform>().unwrap().translation = centre.extend(0.0);
    *entity.get_mut::<Projection>().unwrap() = Projection::Orthographic(projection);
    entity.get_mut::<CameraZoom2d>().unwrap().zoom = zoom;
    entity.get_mut::<Camera>().unwrap().computed.clip_from_view = clip_from_view;
}

/// The window position of `world` seen through `camera`.
fn on_screen(app: &App, camera: Entity, world: Vec2) -> Vec2 {
    let centre = app
        .world()
        .get::<Transform>(camera)
        .unwrap()
        .translation
        .truncate();
    let Projection::Orthographic(projection) = app.world().get::<Projection>(camera).unwrap()
    else {
        panic!("the game camera is orthographic");
    };
    (world - centre) / projection.scale * Vec2::new(1.0, -1.0) + Vec2::new(640.0, 360.0)
}

#[test]
fn an_objective_marker_takes_no_clicks_drags_or_pans_at_close_and_far_zoom() {
    use bevy::window::PrimaryWindow;
    use top_down_2d_rts_prototype_nano_swarm::{
        MainCamera,
        nanobot::{Objective, Objectives},
        objective_markers::{
            MarkerKind, ObjectiveMarker, ObjectiveMarkerLayerPlugin, ObjectiveMarkerMaterial,
        },
    };
    let objective = Objective {
        cell: IVec2::new(2, 1),
        contested: true,
        hostile_defenders: 0,
        muster: IVec2::new(1, 1),
    };
    for zoom in [1.2, 12.0] {
        let mut app = build_app();
        app.add_plugins((
            bevy::asset::AssetPlugin::default(),
            ObjectiveMarkerLayerPlugin,
        ))
        .init_asset::<Mesh>()
        .init_asset::<ObjectiveMarkerMaterial>()
        .init_resource::<Objectives>()
        .add_systems(
            Update,
            camera_2d_movement_system.after(check_ui_interaction),
        );
        app.world_mut()
            .resource_mut::<Objectives>()
            .set(SwarmId::PLAYER, Some(objective));
        let window = spawn_window(&mut app);
        app.world_mut().entity_mut(window).insert(PrimaryWindow);
        let camera = spawn_camera(&mut app, Vec2::ZERO);
        app.world_mut().entity_mut(camera).insert((
            MainCamera,
            FlyCamera2d::default(),
            CameraZoom2d::default(),
        ));
        // Off the marker's centre, so that the click must find it on screen.
        let view = cell_world_center(objective.cell) - Vec2::new(90.0, -60.0) * zoom;
        set_view(&mut app, camera, view, zoom);
        set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
        app.update();

        let (centre, visibility) = app
            .world_mut()
            .query::<(&ObjectiveMarker, &Transform, &Visibility)>()
            .iter(app.world())
            .find(|(marker, ..)| matches!(marker.kind, MarkerKind::Objective(_)))
            .map(|(_, transform, visibility)| (transform.translation.truncate(), *visibility))
            .expect("the Objective has a marker");
        assert_eq!(world_to_cell(centre), objective.cell, "zoom {zoom}");
        assert_ne!(visibility, Visibility::Hidden, "zoom {zoom}");
        let marker_on_screen = on_screen(&app, camera, centre);

        // A click on the marker's drawn centre paints the cell under it.
        set_cursor(&mut app, window, marker_on_screen);
        press_mouse(&mut app, MouseButton::Left);
        app.update();
        clear_mouse(&mut app);
        app.update();
        let painted = |app: &App, cell| {
            app.world()
                .resource::<IntentGrid>()
                .cell(cell)
                .is_some_and(|cell| cell.has_owned(IntentKind::Gather, SwarmId::PLAYER))
        };
        assert!(
            painted(&app, objective.cell),
            "zoom {zoom}: the click paints"
        );

        // A drag from the Muster Cell's marker across the Objective's paints
        // every cell it crosses.
        let cell_px = ZONE_BLOCK_SIZE / zoom;
        let marker = objective.cell;
        let (west, east) = (marker - IVec2::X, marker + IVec2::X);
        app.world_mut().resource_mut::<IntentGrid>().erase(
            marker,
            IntentKind::Gather,
            SwarmId::PLAYER,
        );
        let centre = cell_world_center(marker);
        let start = on_screen(&app, camera, centre) - Vec2::X * cell_px;
        set_cursor(&mut app, window, start);
        press_mouse(&mut app, MouseButton::Left);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear_just_pressed(MouseButton::Left);
        let end = on_screen(&app, camera, centre) + Vec2::X * cell_px;
        set_cursor(&mut app, window, end);
        app.update();
        clear_mouse(&mut app);
        app.update();
        for cell in [west, marker, east] {
            assert!(painted(&app, cell), "zoom {zoom}: the drag paints {cell}");
        }

        // A pan started on the marker drags the view by the cursor.
        let grabbed = on_screen(&app, camera, centre);
        set_cursor(&mut app, window, grabbed);
        press_mouse(&mut app, MouseButton::Middle);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear_just_pressed(MouseButton::Middle);
        set_cursor(&mut app, window, grabbed + Vec2::new(-60.0, 25.0));
        app.update();
        assert!(
            on_screen(&app, camera, centre).abs_diff_eq(grabbed + Vec2::new(-60.0, 25.0), 0.01),
            "zoom {zoom}: the grabbed point follows the cursor"
        );
    }
}

#[test]
fn scripted_mouse_paint_off_world_does_not_touch_zone_overlay() {
    // The grid is `MAP_WIDTH x MAP_HEIGHT` cells centred on the
    // origin. Place the camera far past the world edge so the
    // cursor (screen centre) projects off-grid; the brush's
    // bounds check must then drop the input.
    let mut app = build_app();
    let window = spawn_window(&mut app);
    let far_world = Vec2::new((MAP_WIDTH as f32 / 2.0 + 100.0) * ZONE_BLOCK_SIZE, 0.0);
    spawn_camera(&mut app, far_world);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    let material_entity = spawn_zone_material(&mut app);

    press_mouse(&mut app, MouseButton::Left);
    app.update();

    let grid = app.world().resource::<IntentGrid>();
    assert_eq!(grid.render_dirty_count(), 0);

    assert_eq!(
        zone_cell(&app, material_entity, IVec2::new(0, 0)),
        ZonePointData::default()
    );
}

#[test]
fn scripted_mouse_paint_accepts_partial_ground_and_skips_isolated_cells() {
    let mut app = build_app();
    app.insert_resource(IntentGrid::new(8, 8));
    install_dividing_rock_wall(&mut app);
    let target = IVec2::new(1, 0);
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    let camera = spawn_camera(&mut app, cell_world_center(target));

    assert!(
        !app.world().resource::<SwarmReachabilityMap>().contains(
            SwarmId::PLAYER,
            target,
            app.world().resource::<IntentGrid>()
        ),
        "the test wall must isolate the target before the brush runs"
    );

    app.update();
    assert_eq!(
        app.world().resource::<BrushFeedback>().hover,
        Some(BrushHover {
            cell: target,
            accepts_action: false,
        }),
        "hover must mark the unreachable target before the click"
    );
    assert!(!app.world().resource::<BrushFeedback>().unreachable);

    press_mouse(&mut app, MouseButton::Left);
    app.update();

    assert!(
        app.world().resource::<BrushFeedback>().unreachable,
        "a refused paint stroke must raise the unreachable-cell notice"
    );
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(target)
            .expect("target remains inside the test map")
            .is_empty(),
        "the brush must not create intent behind an impassable rock wall"
    );
    assert_eq!(app.world().resource::<IntentGrid>().revision(), 0);

    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    app.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation = cell_world_center(IVec2::ZERO).extend(0.0);
    app.update();
    assert_eq!(
        app.world().resource::<BrushFeedback>().hover,
        Some(BrushHover {
            cell: IVec2::ZERO,
            accepts_action: true,
        })
    );
    press_mouse(&mut app, MouseButton::Left);
    app.update();

    let selected = app.world().resource::<BrushSelection>().kind;
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(IVec2::ZERO)
            .unwrap()
            .has_owned(selected, SwarmId::PLAYER)
    );
}

#[test]
fn scripted_mouse_paint_accepts_ground_through_narrow_rock_openings() {
    let cases = [
        (
            Vec2::new(-252.0, 36.0),
            vec![Obstacle::Rectangle {
                center: Vec2::new(534.25, 0.0),
                half: Vec2::new(500.0, 8_000.0),
            }],
        ),
        (
            Vec2::new(-400.0, 60.0),
            vec![
                Obstacle::Rectangle {
                    center: Vec2::new(512.0, -1_033.0),
                    half: Vec2::new(512.0, 1_015.0),
                },
                Obstacle::Rectangle {
                    center: Vec2::new(512.0, 1_051.0),
                    half: Vec2::new(512.0, 997.0),
                },
            ],
        ),
        (
            Vec2::new(-800.0, -20.0),
            vec![
                rock_rectangle(Vec2::new(-161.0, -5_000.0), Vec2::new(-159.0, -26.4)),
                rock_rectangle(Vec2::new(-161.0, 42.4), Vec2::new(-159.0, 5_000.0)),
                rock_rectangle(Vec2::new(0.0, -5_000.0), Vec2::new(1_024.0, -24.0)),
                rock_rectangle(Vec2::new(0.0, 56.0), Vec2::new(1_024.0, 5_000.0)),
            ],
        ),
        (
            Vec2::new(-500.0, 500.0),
            vec![
                rock_rectangle(Vec2::new(-18.1, -5_000.0), Vec2::new(-17.9, -0.27)),
                rock_rectangle(Vec2::new(-18.1, 68.27), Vec2::new(-17.9, 5_000.0)),
                rock_rectangle(Vec2::new(0.0, -5_000.0), Vec2::new(1_024.0, -9.0)),
                rock_rectangle(Vec2::new(0.0, 67.0), Vec2::new(1_024.0, 5_000.0)),
            ],
        ),
    ];
    let painted = cases.map(|(home, obstacles)| {
        let mut app = build_app();
        let grid = IntentGrid::new(8, 8);
        let navigation = Navigation::new(&grid, obstacles.clone());
        let reachability = SwarmReachabilityMap::new(&grid, obstacles, [(SwarmId::PLAYER, home)])
            .expect("the home is clear outside the rock formations");
        app.insert_resource(grid).insert_resource(reachability);
        let window = spawn_window(&mut app);
        set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
        spawn_camera(&mut app, cell_world_center(IVec2::ZERO));

        press_mouse(&mut app, MouseButton::Left);
        app.update();

        let grid = app.world().resource::<IntentGrid>();
        let painted = grid
            .cell(IVec2::ZERO)
            .unwrap()
            .has_owned(IntentKind::Gather, SwarmId::PLAYER);
        let witness = app
            .world()
            .resource::<SwarmReachabilityMap>()
            .reachable_point(SwarmId::PLAYER, IVec2::ZERO, grid);
        let can_route = witness.is_some_and(|point| {
            world_to_cell(point) == IVec2::ZERO
                && matches!(
                    navigation.route(home, point, grid, SwarmId::PLAYER, false),
                    RouteOutcome::Found(_)
                )
        });
        (painted, can_route)
    });
    assert_eq!(
        painted,
        [(true, true); 4],
        "the brush paints each tile and the reported ground has a body-clear route"
    );
}

fn rock_rectangle(min: Vec2, max: Vec2) -> Obstacle {
    Obstacle::Rectangle {
        center: (min + max) / 2.0,
        half: (max - min) / 2.0,
    }
}

#[test]
fn scripted_layer_switch_then_paint_writes_second_layer_at_same_cell() {
    // Switch the active brush via the keyboard (the seam the
    // player uses) and paint a different layer on top of the
    // first. The mirror must keep both bits set in the same cell;
    // this is the overlap contract.
    let mut app = build_app();
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_camera(&mut app, Vec2::ZERO);
    let material_entity = spawn_zone_material(&mut app);

    press_mouse(&mut app, MouseButton::Left);
    app.update();
    clear_mouse(&mut app);

    press_key(
        &mut app,
        brush_key_for_kind(IntentKind::Defend).expect("Defend must have a key binding"),
    );
    assert_eq!(
        app.world().resource::<BrushSelection>().kind,
        IntentKind::Defend,
        "pressing 3 must switch the active layer to Defend"
    );

    press_mouse(&mut app, MouseButton::Left);
    app.update();
    clear_mouse(&mut app);

    let grid = app.world().resource::<IntentGrid>();
    let cell = grid
        .cell(IVec2::new(0, 0))
        .expect("cursor cell must be inside the intent grid");
    assert!(cell.has(IntentKind::Gather));
    assert!(cell.has(IntentKind::Defend));

    assert_eq!(
        zone_cell(&app, material_entity, IVec2::new(0, 0)),
        own_orders(&[IntentKind::Gather, IntentKind::Defend])
    );
}

#[test]
fn scripted_right_mouse_erase_clears_visible_bit_at_cursor() {
    // Right mouse erases the active layer. The same frame's mirror
    // pass must clear the bit; otherwise a phantom pixel would
    // survive the erase.
    let mut app = build_app();
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_camera(&mut app, Vec2::ZERO);
    let material_entity = spawn_zone_material(&mut app);

    press_mouse(&mut app, MouseButton::Left);
    app.update();
    clear_mouse(&mut app);

    // One right-click frame clears binary Gather paint immediately.
    press_mouse(&mut app, MouseButton::Right);
    app.update();
    clear_mouse(&mut app);

    let grid = app.world().resource::<IntentGrid>();
    let cell = grid
        .cell(IVec2::new(0, 0))
        .expect("cursor cell must be inside the intent grid");
    assert!(
        !cell.has(IntentKind::Gather),
        "Gather must be removed from the cell after a one-frame right-click"
    );

    assert_eq!(
        zone_cell(&app, material_entity, IVec2::new(0, 0)),
        ZonePointData::default()
    );
}

#[test]
fn fast_mouse_strokes_paint_and_erase_every_crossed_cell() {
    let mut app = build_app();
    let window = spawn_window(&mut app);
    spawn_camera(&mut app, Vec2::new(0.0, 256.0));
    app.update();

    for (button, left, right, painted) in [
        (MouseButton::Left, 90.0, 1190.0, true),
        (MouseButton::Right, 1190.0, 90.0, false),
    ] {
        set_cursor(&mut app, window, Vec2::new(left, 360.0));
        press_mouse(&mut app, button);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear_just_pressed(button);
        set_cursor(&mut app, window, Vec2::new(right, 360.0));
        app.update();

        let grid = app.world().resource::<IntentGrid>();
        for x in -2..=1 {
            assert_eq!(
                grid.cell(IVec2::new(x, 0))
                    .unwrap()
                    .has_owned(IntentKind::Gather, SwarmId::PLAYER),
                painted,
                "stroke must visit cell ({x}, 0)"
            );
        }
        clear_mouse(&mut app);
        app.update();
    }
}

#[test]
fn home_does_not_erase_the_cells_between_camera_views() {
    let mut app = build_app();
    app.add_systems(
        Update,
        camera_2d_movement_system.after(check_ui_interaction),
    );
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    let start = IVec2::new(4, 0);
    let camera = spawn_camera(&mut app, cell_world_center(start));
    app.world_mut().entity_mut(camera).insert((
        FlyCamera2d {
            home: cell_world_center(IVec2::ZERO),
            ..default()
        },
        CameraZoom2d::default(),
    ));
    for x in 0..=4 {
        app.world_mut().resource_mut::<IntentGrid>().paint(
            IVec2::new(x, 0),
            IntentKind::Gather,
            SwarmId::PLAYER,
        );
    }
    press_mouse(&mut app, MouseButton::Right);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear_just_pressed(MouseButton::Right);
    press_key(&mut app, KeyCode::Home);

    let grid = app.world().resource::<IntentGrid>();
    for x in 0..=4 {
        assert_eq!(
            grid.cell(IVec2::new(x, 0))
                .unwrap()
                .has_owned(IntentKind::Gather, SwarmId::PLAYER),
            x != 0 && x != 4,
            "Home should preserve intermediate paint at ({x}, 0)"
        );
    }
}

#[test]
fn scripted_player_erase_preserves_enemy_paint_at_cursor() {
    let mut app = build_app();
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_camera(&mut app, Vec2::ZERO);
    let material_entity = spawn_zone_material(&mut app);
    let enemy = SwarmId(11);
    let cell = IVec2::ZERO;

    assert!(
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(cell, IntentKind::Gather, enemy)
    );
    app.update();

    press_mouse(&mut app, MouseButton::Right);
    app.update();
    clear_mouse(&mut app);

    let grid = app.world().resource::<IntentGrid>();
    let painted_cell = grid.cell(cell).expect("cursor cell must be in bounds");
    assert_eq!(
        painted_cell.owners(IntentKind::Gather).collect::<Vec<_>>(),
        vec![enemy],
        "player erase must preserve enemy-owned Gather paint"
    );
    assert_eq!(
        zone_cell(&app, material_entity, cell),
        ZonePointData::default(),
        "enemy paint must stay hidden from the player"
    );
}

#[test]
fn scripted_player_paints_and_erases_independent_overlap_for_every_kind() {
    let mut app = build_app();
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_camera(&mut app, Vec2::ZERO);
    let material_entity = spawn_zone_material(&mut app);
    let enemy = SwarmId(11);
    let cursor_cell = IVec2::ZERO;

    for kind in IntentKind::ALL {
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(cursor_cell, kind, enemy);
        press_key(
            &mut app,
            brush_key_for_kind(kind).expect("each intent has a brush key"),
        );
        press_mouse(&mut app, MouseButton::Left);
        app.update();
        clear_mouse(&mut app);

        let painted = app
            .world()
            .resource::<IntentGrid>()
            .cell(cursor_cell)
            .unwrap();
        assert!(
            painted.has_owned(kind, SwarmId::PLAYER),
            "player {kind:?} must be added over enemy paint"
        );
        assert!(painted.has_owned(kind, enemy), "enemy {kind:?} must remain");
        assert_eq!(
            zone_cell(&app, material_entity, cursor_cell),
            own_orders(&[kind]),
            "overlay must show only the player's {kind:?}"
        );

        press_mouse(&mut app, MouseButton::Right);
        app.update();
        clear_mouse(&mut app);

        let painted = app
            .world()
            .resource::<IntentGrid>()
            .cell(cursor_cell)
            .unwrap();
        assert!(
            !painted.has_owned(kind, SwarmId::PLAYER),
            "erase must remove player {kind:?}"
        );
        assert!(
            painted.has_owned(kind, enemy),
            "erase must preserve enemy {kind:?}"
        );
        assert_eq!(
            zone_cell(&app, material_entity, cursor_cell),
            ZonePointData::default(),
            "overlay must hide the remaining enemy {kind:?}"
        );
    }
}

#[test]
fn overlay_follows_a_viewer_change_without_new_paint() {
    let mut app = build_app();
    let material_entity = spawn_zone_material(&mut app);
    let cell = IVec2::ZERO;
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(cell, IntentKind::Defend, SwarmId(11));
    app.update();
    assert_eq!(
        zone_cell(&app, material_entity, cell),
        ZonePointData::default()
    );

    app.world_mut().resource_mut::<SessionRules>().player_swarm = None;
    app.update();
    assert_eq!(
        zone_cell(&app, material_entity, cell),
        ZonePointData {
            first: 0,
            second: IntentKind::Defend.bit(),
        },
        "a spectator sees enemy paint that was hidden from the player"
    );

    app.world_mut().resource_mut::<SessionRules>().player_swarm = Some(SwarmId::PLAYER);
    app.update();
    assert_eq!(
        zone_cell(&app, material_entity, cell),
        ZonePointData::default()
    );
}

#[test]
fn scripted_world_paint_is_blocked_after_match_outcome() {
    let mut app = build_app();
    app.insert_resource(MatchOutcome::Winner(SwarmId::PLAYER));
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_camera(&mut app, Vec2::ZERO);
    spawn_zone_material(&mut app);

    press_mouse(&mut app, MouseButton::Left);
    app.update();

    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(IVec2::ZERO)
            .unwrap()
            .is_empty(),
        "terminal match outcome must block further world paint",
    );
}

#[test]
fn scripted_paint_at_world_corner_lands_in_corner_cell() {
    // Catches a regression in `get_zone_pos_from_world` that would
    // shift every paint towards the origin.
    let mut app = build_app();
    let window = spawn_window(&mut app);
    // Place the camera at the world corner's cell centre so a
    // cursor at the screen centre projects exactly to that cell.
    let corner_cell = IVec2::new(-(MAP_WIDTH as i32) / 2, -(MAP_HEIGHT as i32) / 2);
    spawn_camera(&mut app, cell_world_center(corner_cell));
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    let material_entity = spawn_zone_material(&mut app);

    press_mouse(&mut app, MouseButton::Left);
    app.update();

    assert_eq!(
        zone_cell(&app, material_entity, corner_cell),
        own_orders(&[IntentKind::Gather])
    );

    let grid = app.world().resource::<IntentGrid>();
    let cell = grid
        .cell(corner_cell)
        .expect("corner cell must be inside the intent grid");
    assert!(
        cell.has(IntentKind::Gather),
        "world-corner paint must activate Gather in the corner cell"
    );
}

#[test]
fn scripted_cell_preview_and_guides_follow_pointer_actions() {
    let mut app = build_app();
    app.init_resource::<Assets<BackgroundMaterial>>()
        .add_systems(PostUpdate, update_paint_grid.after(zone_brush_system));
    let ground = app
        .world_mut()
        .resource_mut::<Assets<BackgroundMaterial>>()
        .add(BackgroundMaterial::default());
    let window = spawn_window(&mut app);
    spawn_camera(&mut app, Vec2::ZERO);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_zone_material(&mut app);
    let visible = |app: &App| {
        app.world()
            .resource::<Assets<BackgroundMaterial>>()
            .get(&ground)
            .unwrap()
            .paint_grid
            .x
            > 0.5
    };

    app.update();
    assert!(!visible(&app), "idle ground must have no cell guides");
    assert_eq!(
        app.world().resource::<BrushFeedback>().hover,
        Some(BrushHover {
            cell: IVec2::ZERO,
            accepts_action: true,
        }),
        "the cursor cell must be visible before pressing a button"
    );
    set_cursor(&mut app, window, Vec2::new(575.0, 360.0));
    app.update();
    assert_eq!(
        app.world().resource::<BrushFeedback>().hover.unwrap().cell,
        IVec2::new(-1, 0),
        "the preview must follow the cursor across a cell edge"
    );
    press_mouse(&mut app, MouseButton::Left);
    app.update();
    assert!(visible(&app), "painting must show cell guides");
    clear_mouse(&mut app);
    app.update();
    assert!(!visible(&app), "releasing the brush must hide cell guides");
    press_mouse(&mut app, MouseButton::Right);
    app.update();
    assert!(visible(&app), "erasing must also show cell guides");
    let control = app
        .world_mut()
        .spawn((
            Node::default(),
            bevy::ui::RelativeCursorPosition {
                cursor_over: true,
                normalized: None,
            },
        ))
        .id();
    app.update();
    assert!(!visible(&app), "UI capture must suppress cell guides");
    assert!(app.world().resource::<BrushFeedback>().hover.is_none());
    app.world_mut().despawn(control);
    app.insert_resource(MatchOutcome::Winner(SwarmId::PLAYER));
    app.update();
    assert!(
        !visible(&app),
        "finished matches must not show paint guides"
    );
    assert!(app.world().resource::<BrushFeedback>().hover.is_none());
    app.insert_resource(MatchOutcome::InProgress);
    app.insert_resource(SessionRules {
        player_swarm: None,
        ..default()
    });
    app.update();
    assert!(
        !visible(&app),
        "spectator clicks must not show paint guides"
    );
    assert!(app.world().resource::<BrushFeedback>().hover.is_none());
}

#[test]
fn ai_battle_spectator_cannot_paint_or_erase() {
    use top_down_2d_rts_prototype_nano_swarm::scenario_selection::{Scenario, ScenarioSelection};
    let mut app = build_app();
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::AiBattle;
    app.insert_resource(selection);
    let window = spawn_window(&mut app);
    set_cursor(&mut app, window, Vec2::new(640.0, 360.0));
    spawn_camera(&mut app, Vec2::ZERO);
    spawn_zone_material(&mut app);
    press_mouse(&mut app, MouseButton::Left);
    app.update();
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(IVec2::ZERO)
            .unwrap()
            .is_empty()
    );
    clear_mouse(&mut app);
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Gather,
        SwarmId::PLAYER,
    );
    press_mouse(&mut app, MouseButton::Right);
    app.update();
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(IVec2::ZERO)
            .unwrap()
            .has_owned(IntentKind::Gather, SwarmId::PLAYER)
    );
}

#[test]
fn ai_battle_agent_map_actions_are_rejected_without_modifying_intent() {
    use top_down_2d_rts_prototype_nano_swarm::{
        agent_control::{
            AgentCommand, AgentControlCorePlugin, AgentRequest, ProtocolIntent, ProtocolMapAction,
            RequestId,
        },
        scenario_selection::{Scenario, ScenarioSelection},
    };
    let mut app = common::minimal_app();
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::AiBattle;
    app.insert_resource(selection);
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Gather,
        SwarmId::PLAYER,
    );
    for action in [ProtocolMapAction::Paint, ProtocolMapAction::Erase] {
        let reply = control
            .submit(AgentRequest {
                id: RequestId::Number(1),
                command: AgentCommand::MapApply {
                    action,
                    intent: ProtocolIntent::Gather,
                    x: 0,
                    y: 0,
                    swarm: None,
                },
            })
            .unwrap();
        app.update();
        let response = reply.recv().unwrap();
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, "spectator_only");
        assert!(
            app.world()
                .resource::<IntentGrid>()
                .cell(IVec2::ZERO)
                .unwrap()
                .has_owned(IntentKind::Gather, SwarmId::PLAYER)
        );
    }
}
