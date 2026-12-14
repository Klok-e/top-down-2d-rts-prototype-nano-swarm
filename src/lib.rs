#![recursion_limit = "256"]

#[cfg(not(unix))]
compile_error!("nano-swarm supports only Unix: its agent control interface is always on");

pub mod agent_control;
pub mod ai;
pub mod ai_battle;
pub mod battle_statistics;
pub mod brush_policy;
pub mod building;
pub mod deposit_presentation;
pub mod fly_camera;
pub mod growth;
pub mod intent;
pub mod materials;
pub mod nanobot;
pub mod navigation;
pub mod navigation_runtime;
pub mod perf;
pub mod physical_world;
pub mod reachability;
pub mod resources;
pub mod runtime;
pub mod scenario;
pub mod scenario_selection;
pub mod session;
pub mod session_lifecycle;
pub mod spatial;
pub mod strategic_runtime;
pub mod structure_overlay;
pub mod structure_sprites;
pub mod tactical_overlay;
pub mod terrain;
pub mod terrain_presentation;
pub mod tuning;
pub mod ui;
mod user_config;
pub mod zones;

use ai::AiPlugin;
use anyhow::Result;
use bevy::{
    app::TerminalCtrlCHandlerPlugin,
    camera::{ClearColorConfig, RenderTarget},
    log::LogPlugin,
    post_process::bloom::{Bloom, BloomCompositeMode, BloomPrefilter},
    prelude::*,
    render::{
        RenderPlugin,
        pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::{TextureFormat, TextureUsages},
        storage::ShaderStorageBuffer,
    },
    sprite_render::{Material2dPlugin, MeshMaterial2d},
    window::{
        ExitCondition, Window, WindowLevel, WindowMode, WindowPlugin, WindowResizeConstraints,
        WindowResolution,
    },
    winit::WinitPlugin,
};
use fly_camera::{Camera2dFlyPlugin, CameraZoom2d, FlyCamera2d};
use intent::IntentGrid;
use materials::BackgroundMaterial;
use nanobot::{
    CombatPlugin, NanobotPlugin, NanobotPresentationPlugin, PlannedStructurePlugin,
    PopulationDemandPlugin, ProductionPlugin, RegionalAllocationPlugin, StrategicControllerPlugin,
    SwarmEliminationPlugin,
};
use resources::ResourceLedger;
use structure_overlay::StructureOverlayPlugin;
use structure_sprites::StructureSprites;
use tactical_overlay::TacticalOverlayPlugin;
use ui::NanoswarmUiSetupPlugin;
use zones::{ZoneMaterial, ZoneMaterialHandleComponent, ZonesPlugin};

/// Logical window size used for the primary window.
///
/// Kept fixed (min == max) so tiling Wayland compositors such as sway
/// float the window on map instead of tiling it. sway's `wants_floating`
/// predicate floats a view when `min_width > 0 && min_height > 0 &&
/// (min_width == max_width || min_height == max_height)`, evaluated from the
/// xdg-shell `set_min_size`/`set_max_size` hints (Wayland native) or the X11
/// `WM_NORMAL_HINTS` size hints (XWayland). Bevy's winit backend forwards
/// `WindowResizeConstraints` to both, so pinning the size triggers floating
/// on either path. See sway `sway/desktop/xdg_shell.c::wants_floating` and
/// `sway/desktop/xwayland.c::wants_floating`.
const PRIMARY_WINDOW_WIDTH: f32 = 1280.0;
const PRIMARY_WINDOW_HEIGHT: f32 = 720.0;

fn primary_window_config(config_directory: Option<&std::path::Path>) -> Window {
    let size_constraints = WindowResizeConstraints {
        min_width: PRIMARY_WINDOW_WIDTH,
        min_height: PRIMARY_WINDOW_HEIGHT,
        max_width: PRIMARY_WINDOW_WIDTH,
        max_height: PRIMARY_WINDOW_HEIGHT,
    };
    Window {
        name: Some("nano-swarm".into()),
        mode: WindowMode::Windowed,
        resolution: WindowResolution::new(
            PRIMARY_WINDOW_WIDTH as u32,
            PRIMARY_WINDOW_HEIGHT as u32,
        ),
        resize_constraints: size_constraints,
        window_level: WindowLevel::AlwaysOnTop,
        present_mode: user_config::present_mode(config_directory),
        ..default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presentation {
    Windowed,
    Offscreen { width: u32, height: u32 },
    SimulationOnly,
}

#[derive(Debug, Component)]
pub struct MainCamera;

#[derive(Resource, Default)]
struct PresentationTarget(Option<Handle<Image>>);

fn offscreen_render_plugin() -> RenderPlugin {
    RenderPlugin {
        synchronous_pipeline_compilation: true,
        ..default()
    }
}

pub fn build_app() -> App {
    build_app_with_presentation(Presentation::Windowed)
}

pub fn build_app_with_presentation(presentation: Presentation) -> App {
    build_app_with_tuning(presentation, tuning::default_path()).expect("cannot load game tuning")
}

pub fn build_app_with_tuning(
    presentation: Presentation,
    path: impl AsRef<std::path::Path>,
) -> Result<App, String> {
    build_app_with_logging(presentation, path, false)
}

fn build_app_with_logging(
    presentation: Presentation,
    path: impl AsRef<std::path::Path>,
    headless_logging: bool,
) -> Result<App, String> {
    let (store, values) = tuning::TuningStore::load(path.as_ref().to_path_buf())?;
    let mut app = App::new();
    app.insert_resource(values)
        .insert_resource(store)
        .init_resource::<tuning::TuningRevision>()
        .init_resource::<tuning::TuningJournal>()
        .insert_resource(tuning::TuningReconciliation(vec![
            nanobot::reconcile_economy_tuning,
            nanobot::reconcile_combat_tuning,
            nanobot::reconcile_charge_tuning,
            nanobot::reconcile_power_tuning,
            nanobot::reconcile_logistics_tuning,
            nanobot::allocation::reconcile_autonomy_tuning,
            strategic_runtime::reconcile_controller_tuning,
            nanobot::reconcile_combat_presentation_tuning,
            fly_camera::reconcile_camera_tuning,
        ]));
    if headless_logging && presentation != Presentation::Windowed {
        // Bevy creates system spans when systems are registered.
        app.add_plugins(LogPlugin::default());
    }
    let target = match presentation {
        Presentation::Windowed => {
            app.add_plugins(DefaultPlugins.set(WindowPlugin {
                primary_window: Some(primary_window_config(user_config::directory().as_deref())),
                ..default()
            }));
            None
        }
        Presentation::Offscreen { width, height } => {
            app.add_plugins(
                DefaultPlugins
                    .set(WindowPlugin {
                        primary_window: None,
                        exit_condition: ExitCondition::DontExit,
                        ..default()
                    })
                    .set(offscreen_render_plugin())
                    // Process-global handlers are installed by the runtime.
                    .disable::<LogPlugin>()
                    .disable::<TerminalCtrlCHandlerPlugin>()
                    // Manual offscreen updates render in lockstep with readback.
                    .disable::<PipelinedRenderingPlugin>()
                    .disable::<WinitPlugin>(),
            );
            let mut image =
                Image::new_target_texture(width, height, TextureFormat::bevy_default(), None);
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            Some(app.world_mut().resource_mut::<Assets<Image>>().add(image))
        }
        Presentation::SimulationOnly => {
            app.add_plugins((TaskPoolPlugin::default(), bevy::time::TimePlugin))
                .insert_resource(battle_statistics::BattleStatisticsConfig {
                    simulation_only: true,
                    ..default()
                })
                .insert_resource(StructureSprites::from_single_handle(Handle::default()));
            None
        }
    };
    let renders = presentation != Presentation::SimulationOnly;
    app.insert_resource(fixed_simulation_time())
        .add_plugins(scenario::ScenarioPlugin)
        .insert_resource(virtual_simulation_time())
        .insert_resource(IntentGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32))
        .init_resource::<ResourceLedger>()
        .init_resource::<nanobot::OpponentSwarmIdAlloc>();
    if renders {
        app.insert_resource(PresentationTarget(target))
            .add_plugins(Material2dPlugin::<BackgroundMaterial>::default())
            .add_plugins(terrain_presentation::TerrainPresentationPlugin)
            .add_plugins(deposit_presentation::DepositPresentationPlugin)
            .add_plugins(NanoswarmUiSetupPlugin)
            .add_plugins(ui::scenario_menu::ScenarioMenuPlugin)
            .add_plugins(ZonesPlugin::default());
    }
    app.add_plugins(session_lifecycle::SessionLifecyclePlugin)
        .add_plugins(NanobotPlugin::default());
    if renders {
        app.add_plugins((NanobotPresentationPlugin, growth::GrowthPlugin));
    }
    nanobot::structure_lifecycle::configure_structure_paint(&mut app);
    app
        // GatherPlugin must come after NanobotPlugin: the gather
        // chain orders itself behind `move_velocity_system`, which
        // only exists once NanobotPlugin is registered.
        .add_plugins(nanobot::GatherPlugin)
        // HaulPlugin chains after `move_velocity_system`, which is
        // registered by NanobotPlugin above. The arrival signal the
        // hauler systems wait for is the same one the gather chain
        // uses, so they only need to run after the movement step.
        .add_plugins(nanobot::HaulPlugin)
        // The legacy `BuildPlugin` (issue #10's `BuildSite` /
        // `Structure` auto-creation) is intentionally NOT
        // registered. After the four Planned Structure
        // migration issues (#25 Source Stockpile, #26 Sink
        // Stockpile, #27 Production Facility, #28 Charger)
        // every demand-driven support structure lives on
        // the `PlannedStructurePlugin` lifecycle. Issue #29
        // removed the remaining "spontaneous Build-paint
        // spawn" path -- a Build cell now plans a Sink
        // Stockpile through the planned-structure chain,
        // and never spawns a legacy `BuildSite`. The
        // `BuildSite` and `BuildPlugin` types still exist
        // in the codebase for the unit tests in
        // `src/nanobot/build.rs`; the `Structure` type
        // also stays because the maintenance test fixtures
        // spawn `Structure` entities directly to drive the
        // maintenance chain. No production system
        // auto-spawns any of them.
        .add_plugins(PlannedStructurePlugin)
        // MaintenancePlugin chains after planned-structure work so maintenance
        // can reset condition before degradation. Completed Stockpiles,
        // Production Facilities, Chargers, and power structures receive the shared `Structure`
        // condition sidecar and participate in this lifecycle.
        .add_plugins(nanobot::MaintenancePlugin)
        // ProductionPlugin chains after `move_velocity_system`
        // for the same reason; auto-creation runs last in its
        // own chain so it sees the post-pick / post-work state
        // before deciding to spawn a new facility.
        .add_plugins(ProductionPlugin)
        // Match outcomes observe completed creation and death cleanup each tick.
        .add_plugins(SwarmEliminationPlugin)
        .add_plugins(battle_statistics::BattleStatisticsPlugin)
        // ChargePlugin drains Charge, pulses Chargers, and marks Defenders inside a
        // Charger radius before combat reads them.
        .add_plugins(nanobot::ChargePlugin)
        // Power networks settle before Chargers pulse and facilities produce.
        .add_plugins(nanobot::PowerPlugin)
        // Combat consumes territory-wide responses and Charge-scaled stats.
        .add_plugins(CombatPlugin)
        // The authored opponent changes only its own Defend intent; normal
        // allocation and role systems execute the resulting pressure.
        .add_plugins(StrategicControllerPlugin)
        // Single allocator for regional work and territory-wide Defender responses.
        .add_plugins(RegionalAllocationPlugin)
        // Typed workload chooses required capacity and automatic production order.
        .add_plugins(PopulationDemandPlugin)
        .add_plugins(AiPlugin);
    if renders {
        app.add_plugins(StructureOverlayPlugin)
            .add_observer(structure_sprites::attach_footprint_outline)
            .add_plugins(TacticalOverlayPlugin)
            .add_plugins(Camera2dFlyPlugin)
            .add_systems(Startup, setup_things_startup.pipe(error_handler))
            .add_systems(PostUpdate, update_main_camera_bloom);
    }
    #[cfg(feature = "perf-trace")]
    if app.is_plugin_added::<LogPlugin>() {
        perf::trace_main_world_frames(&mut app);
    }
    Ok(app)
}

pub fn run() {
    build_app().run();
}

/// Fixed gameplay simulation frequency. Rendering and input remain frame-driven.
pub const SIMULATION_HZ: f64 = 60.0;

/// Maximum simulation steps consumed by one rendered frame. Capping catch-up
/// prevents an overloaded frame from causing a self-sustaining lag spiral.
pub const MAX_SIMULATION_STEPS_PER_FRAME: u32 = 4;

/// Canonical fixed clock shared by runtime and deterministic tests.
pub fn fixed_simulation_time() -> Time<Fixed> {
    Time::<Fixed>::from_hz(SIMULATION_HZ)
}

/// Virtual clock with bounded fixed-step catch-up.
pub fn virtual_simulation_time() -> Time<Virtual> {
    Time::<Virtual>::from_max_delta(
        fixed_simulation_time().timestep() * MAX_SIMULATION_STEPS_PER_FRAME,
    )
}

pub const MAP_WIDTH: u32 = 1000;
pub const MAP_HEIGHT: u32 = 1000;
pub const ZONE_BLOCK_SIZE: f32 = 512.;

/// Z-translation for the floor, behind the intent grid and terrain.
pub const BACKGROUND_OVERLAY_Z: f32 = -100.0;

/// Z-translation for the player-intent zone mesh. Sits above the
/// background and below the gameplay sprites so the semi-transparent
/// zone shader is visible and the swarm always renders in front of
/// paint.
pub const ZONE_OVERLAY_Z: f32 = -99.0;

/// Z-translation for gameplay sprites (resource deposits, production
/// facilities, nanobot visuals). Higher than the zone overlay so the
/// swarm renders in front of the player's paint.
pub const GAMEPLAY_SPRITE_Z: f32 = 1.0;

/// Startup camera zoom shared by [`CameraZoom2d`] and the orthographic projection.
pub const DEFAULT_CAMERA_ZOOM: f32 = 2.0;

/// Place the Intent Zone mesh above the floor and below the terrain.
pub fn zone_overlay_transform(width: f32, height: f32) -> Transform {
    Transform::from_translation(Vec3::new(0.0, 0.0, ZONE_OVERLAY_Z))
        .with_scale(Vec3::new(width, height, 1.0))
}

fn update_main_camera_bloom(
    tuning: Res<tuning::Tuning>,
    mut cameras: Query<&mut Bloom, With<MainCamera>>,
) {
    if tuning.is_changed() {
        for mut bloom in &mut cameras {
            bloom.intensity = tuning.presentation.bloom_intensity;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn setup_things_startup(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut bg_mats: ResMut<Assets<BackgroundMaterial>>,
    mut zone_mats: ResMut<Assets<ZoneMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut buffers: ResMut<Assets<ShaderStorageBuffer>>,
    presentation_target: Res<PresentationTarget>,
    tuning: Res<tuning::Tuning>,
) -> Result<()> {
    let handle = zone_mats.add(ZoneMaterial::new(MAP_WIDTH, MAP_HEIGHT, &mut buffers));
    let is_offscreen = presentation_target.0.is_some();
    let render_target = presentation_target
        .0
        .clone()
        .map(RenderTarget::from)
        .unwrap_or_default();
    let mut camera = commands.spawn((
        MainCamera,
        Camera2d,
        Bloom {
            intensity: tuning.presentation.bloom_intensity,
            low_frequency_boost: 0.0,
            prefilter: BloomPrefilter {
                threshold: 1.0,
                threshold_softness: 0.0,
            },
            composite_mode: BloomCompositeMode::Additive,
            ..default()
        },
        Camera {
            clear_color: ClearColorConfig::Custom(Color::srgb(0.025, 0.032, 0.04)),
            ..default()
        },
        render_target,
        Projection::Orthographic(OrthographicProjection {
            scale: DEFAULT_CAMERA_ZOOM,
            ..OrthographicProjection::default_2d()
        }),
    ));
    if is_offscreen {
        camera.insert(IsDefaultUiCamera);
    }
    camera
        .insert(FlyCamera2d {
            accel: tuning.presentation.camera_accel,
            max_speed: tuning.presentation.camera_max_speed,
            friction: tuning.presentation.camera_friction,
            ..default()
        })
        .insert(CameraZoom2d {
            zoom_speed: tuning.presentation.camera_zoom_speed,
            ..default()
        })
        .insert(ZoneMaterialHandleComponent {
            handle: handle.clone(),
        });

    commands.insert_resource(StructureSprites::load(&asset_server));

    // background
    commands.spawn((
        Mesh2d(meshes.add(scenario::map_floor_mesh())),
        MeshMaterial2d(bg_mats.add(BackgroundMaterial::default())),
        Transform::from_xyz(0.0, 0.0, BACKGROUND_OVERLAY_Z),
    ));

    // zones
    commands.spawn((
        Mesh2d(meshes.add(Mesh::from(Rectangle::default()))),
        MeshMaterial2d(handle),
        zone_overlay_transform(
            MAP_WIDTH as f32 * ZONE_BLOCK_SIZE,
            MAP_HEIGHT as f32 * ZONE_BLOCK_SIZE,
        ),
    ));
    Ok(())
}

fn error_handler(In(result): In<Result<()>>) {
    if let Err(err) = result {
        println!("encountered an error {:?}", err);
    }
}

#[cfg(test)]
mod overlay_transform_tests {
    //! Pins the overlay draw-order contract: z lives on
    //! `translation.z` (the field Bevy 2D reads for draw order), the
    //! mesh scale keeps `z = 1.0`, and the zone overlay draws in
    //! front of the background and behind the gameplay sprites.

    use approx::assert_abs_diff_eq;

    use super::*;

    #[test]
    fn virtual_clock_bounds_fixed_step_catch_up() {
        let expected = fixed_simulation_time().timestep() * MAX_SIMULATION_STEPS_PER_FRAME;
        assert_eq!(virtual_simulation_time().max_delta(), expected);
    }

    #[test]
    fn primary_window_defaults_to_mailbox_presentation() {
        let window = primary_window_config(None);
        assert_eq!(window.mode, WindowMode::Windowed);
        assert_eq!(window.window_level, WindowLevel::AlwaysOnTop);
        assert_eq!(window.present_mode, bevy::window::PresentMode::Mailbox);
    }

    #[test]
    fn primary_window_pins_size_so_sway_floats_it() {
        // sway floats a view when min_width > 0 && min_height > 0 &&
        // (min_width == max_width || min_height == max_height). Pinning the
        // window size satisfies that on both Wayland native (xdg-shell size
        // hints) and XWayland (WM_NORMAL_HINTS).
        let window = primary_window_config(None);
        let c = window.resize_constraints;
        assert!(c.min_width > 0.0 && c.min_height > 0.0);
        assert_abs_diff_eq!(c.min_width, c.max_width, epsilon = 1e-5);
        assert_abs_diff_eq!(c.min_height, c.max_height, epsilon = 1e-5);
        assert_eq!(window.name.as_deref(), Some("nano-swarm"));
    }

    #[test]
    fn offscreen_rendering_requests_synchronous_pipeline_creation() {
        assert!(offscreen_render_plugin().synchronous_pipeline_compilation);
    }

    #[test]
    fn zone_overlay_transform_uses_translation_z_above_background() {
        let zone = zone_overlay_transform(1024.0, 2048.0);
        assert_abs_diff_eq!(zone.translation.z, ZONE_OVERLAY_Z, epsilon = 1e-5);
        assert!(
            zone.translation.z > BACKGROUND_OVERLAY_Z,
            "zone overlay must draw in front of the background \
             (zone z={} must be greater than background z={})",
            zone.translation.z,
            BACKGROUND_OVERLAY_Z
        );
        assert_abs_diff_eq!(zone.scale.z, 1.0, epsilon = 1e-5);
    }

    #[test]
    fn zone_overlay_transform_sits_below_gameplay_sprite_z() {
        // Gameplay sprites (resource deposit, production facility,
        // nanobot visuals) all sit at `GAMEPLAY_SPRITE_Z`. The zone overlay
        // must stay below that so the swarm renders in front of the
        // player's paint.
        let zone = zone_overlay_transform(1024.0, 2048.0);
        assert!(
            zone.translation.z < GAMEPLAY_SPRITE_Z,
            "zone overlay must draw behind gameplay sprites \
             (zone z={} must be less than gameplay z={})",
            zone.translation.z,
            GAMEPLAY_SPRITE_Z
        );
    }
}
