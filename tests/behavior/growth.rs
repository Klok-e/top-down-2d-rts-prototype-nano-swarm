//! The growth is drawn from held ground alone, for both swarms, on the
//! simulation clock, with the look the tuning sets; its data is rebuilt and
//! uploaded only when ground changes.

use bevy::{prelude::*, render::storage::ShaderStorageBuffer};
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    growth::{
        Colour, GroundHistory, GrowthField, GrowthLayerPlugin, GrowthMaterial, GrowthStatePlugin,
    },
    nanobot::{
        HeldGroundPlugin, MaintenancePlugin, SwarmId, configure_structure_lifecycle,
        nav_cell_center,
    },
    tuning::{Tuning, TuningJournal, TuningRevision, TuningStore, set_value},
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);
/// The player's home Filament stands in claim cell (0, 0); its Filaments run east
/// into claim cell (1, 0).
const PLAYER_HOME_FILAMENT: IVec2 = IVec2::new(5, 1);
const PLAYER_LINK: IVec2 = IVec2::new(6, 1);
const PLAYER_REACH: IVec2 = IVec2::new(7, 1);
/// The opponent's home Filament and Filament stand in claim cell (1, 2).
const OPPONENT_HOME_FILAMENT: IVec2 = IVec2::new(9, 15);
const OPPONENT_REACH: IVec2 = IVec2::new(9, 14);
const HOME: IVec2 = IVec2::ZERO;
const REACH_CELL: IVec2 = IVec2::X;
const OPPONENT_HOME: IVec2 = IVec2::new(1, 2);
/// Painted by the opponent, held by nobody.
const PAINTED_ONLY: IVec2 = IVec2::new(3, 3);

fn growth_app() -> App {
    let mut app = simulation_app();
    app.add_plugins(GrowthStatePlugin);
    app
}

/// A growth app that also keeps the growth's material and buffers current,
/// without a renderer.
fn layer_app() -> App {
    let mut app = simulation_app();
    app.add_plugins(bevy::asset::AssetPlugin::default())
        .init_asset::<Mesh>()
        .init_asset::<ShaderStorageBuffer>()
        .init_asset::<GrowthMaterial>()
        .add_plugins(GrowthLayerPlugin);
    app
}

fn simulation_app() -> App {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(ClaimGrid::new(16, 16))
        .add_plugins((HeldGroundPlugin, MaintenancePlugin));
    configure_structure_lifecycle(&mut app);
    app
}

fn growth_material(app: &mut App) -> GrowthMaterial {
    let handle = app
        .world_mut()
        .query::<&MeshMaterial2d<GrowthMaterial>>()
        .single(app.world())
        .expect("one growth layer")
        .0
        .clone();
    app.world()
        .resource::<Assets<GrowthMaterial>>()
        .get(&handle)
        .expect("the growth material exists")
        .clone()
}

/// How much of `cell` the shader covers: the cover the field stores at the
/// pace the material gives the shader.
fn cover_drawn(app: &mut App, cell: IVec2) -> f32 {
    let pace = growth_material(app).pace();
    app.world()
        .resource::<GroundHistory>()
        .cell(cell)
        .expect("held")
        .cover(now(app), pace)
}

/// Claim `cells` for `swarm`: Filaments stand only on their swarm's claims.
fn claim(app: &mut App, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
    for cell in cells {
        grid.claim(cell, swarm);
    }
}

fn both_swarms(app: &mut App) {
    let player = common::spawn_swarm_at(app, Vec2::ZERO);
    claim(app, SwarmId::PLAYER, [HOME, REACH_CELL]);
    common::spawn_filament(app, player, nav_cell_center(PLAYER_HOME_FILAMENT));
    common::spawn_filament(app, player, nav_cell_center(PLAYER_LINK));
    common::spawn_filament(app, player, nav_cell_center(PLAYER_REACH));

    let opponent = common::spawn_opponent_swarm_with_nanobots(app, Vec2::splat(2_000.0), &[]);
    assert_eq!(app.world().get::<SwarmId>(opponent), Some(&OPPONENT));
    claim(app, OPPONENT, [OPPONENT_HOME]);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(PAINTED_ONLY, OPPONENT);
    common::spawn_filament(app, opponent, nav_cell_center(OPPONENT_HOME_FILAMENT));
    common::spawn_filament(app, opponent, nav_cell_center(OPPONENT_REACH));
}

fn now(app: &App) -> f32 {
    app.world().resource::<Time<Fixed>>().elapsed_secs()
}

fn release(app: &mut App, cell: IVec2) {
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(cell, SwarmId::PLAYER);
}

fn cover(app: &App, cell: IVec2) -> f32 {
    app.world()
        .resource::<GroundHistory>()
        .cover(cell, now(app))
        .expect("held")
}

#[test]
fn the_growth_shows_both_swarms_ground_from_held_ground_and_never_from_paint() {
    let mut app = growth_app();
    both_swarms(&mut app);

    app.update();

    let field = app.world().resource::<GrowthField>();
    assert_eq!(field.shown_at(HOME), Some((Colour::Player, false)));
    assert_eq!(field.shown_at(REACH_CELL), Some((Colour::Player, false)));
    assert_eq!(field.shown_at(OPPONENT_HOME), Some((Colour::Other, false)));
    assert_eq!(
        field.shown_at(PAINTED_ONLY),
        None,
        "paint alone grows nothing"
    );
    assert!(field.trunk_at(PLAYER_HOME_FILAMENT).unwrap().live);
    let reach = field
        .trunk_at(PLAYER_REACH)
        .expect("a live Filament is a trunk");
    assert!(reach.live);
    assert_eq!(
        field.trunk_at(OPPONENT_REACH).map(|trunk| trunk.colour),
        Some(Colour::Other)
    );
}

#[test]
fn ground_spreads_from_when_it_is_held_and_withers_from_when_it_is_cut_off() {
    let mut app = growth_app();
    both_swarms(&mut app);
    app.update();
    let held_at = now(&app);
    assert_eq!(
        app.world()
            .resource::<GroundHistory>()
            .cell(REACH_CELL)
            .map(|cell| cell.since),
        Some(held_at)
    );
    for _ in 0..60 {
        app.update();
    }
    let spread = cover(&app, REACH_CELL);
    assert!((0.0..1.0).contains(&spread) && spread > 0.05, "{spread}");

    release(&mut app, REACH_CELL);
    app.update();
    let cut_at = now(&app);
    let field = app.world().resource::<GrowthField>();
    assert_eq!(field.shown_at(REACH_CELL), Some((Colour::Player, true)));
    assert!(
        !field.trunk_at(PLAYER_REACH).unwrap().live,
        "a withering Filament carries no light"
    );
    for _ in 0..60 {
        app.update();
    }
    let withered = cover(&app, REACH_CELL);
    assert!(
        withered < spread && withered > spread - 0.1,
        "cut-off ground draws back slowly from where it had grown: {withered} after {spread}"
    );
    assert!(now(&app) > cut_at);

    claim(&mut app, SwarmId::PLAYER, [REACH_CELL]);
    app.update();
    let rejoined = cover(&app, REACH_CELL);
    assert!(
        (rejoined - withered).abs() < 0.05,
        "rejoined ground grows back from where it was: {rejoined} after {withered}"
    );
    assert!(
        app.world()
            .resource::<GrowthField>()
            .trunk_at(PLAYER_REACH)
            .unwrap()
            .live
    );
}

#[test]
fn the_growth_data_is_rebuilt_when_ground_changes_and_not_every_frame() {
    let mut app = growth_app();
    both_swarms(&mut app);
    app.update();
    let built = app.world().resource_ref::<GrowthField>().last_changed();

    for _ in 0..10 {
        app.update();
    }
    assert_eq!(
        app.world().resource_ref::<GrowthField>().last_changed(),
        built,
        "steady ground keeps its data"
    );

    release(&mut app, REACH_CELL);
    app.update();
    assert_ne!(
        app.world().resource_ref::<GrowthField>().last_changed(),
        built
    );
}

#[test]
fn a_live_change_of_the_wither_time_moves_no_cover() {
    let mut app = layer_app();
    both_swarms(&mut app);
    for _ in 0..60 {
        app.update();
    }
    release(&mut app, REACH_CELL);
    for _ in 0..60 {
        app.update();
    }
    let before = cover_drawn(&mut app, REACH_CELL);

    app.world_mut()
        .resource_mut::<Tuning>()
        .filament
        .wither_ticks /= 6;
    app.update();
    let after = cover_drawn(&mut app, REACH_CELL);
    assert!(
        (after - before).abs() < 0.01,
        "a new wither time carries on from the cover drawn: {after} after {before}"
    );

    for _ in 0..30 {
        app.update();
    }
    let withered = cover_drawn(&mut app, REACH_CELL);
    assert!(withered < after - 0.03, "{withered} after {after}");
    claim(&mut app, SwarmId::PLAYER, [REACH_CELL]);
    app.update();
    let rejoined = cover_drawn(&mut app, REACH_CELL);
    assert!(
        (rejoined - withered).abs() < 0.01,
        "rejoined ground grows back from the cover drawn: {rejoined} after {withered}"
    );
}

/// A scratch balance directory for tuning edits, which write the balance file.
struct BalanceDirectory(std::path::PathBuf);

impl Drop for BalanceDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_key_of_the_look_reaches_the_drawn_growth_through_a_live_edit() {
    let directory = BalanceDirectory(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".tmp")
            .join(format!("growth-tuning-{}", std::process::id())),
    );
    std::fs::create_dir_all(&directory.0).unwrap();
    let mut app = layer_app();
    app.init_resource::<TuningJournal>()
        .init_resource::<TuningRevision>()
        .insert_resource(TuningStore::new(directory.0.join("balance.ron")));
    both_swarms(&mut app);
    for _ in 0..30 {
        app.update();
    }
    let filling = cover_drawn(&mut app, REACH_CELL);
    assert!((0.0..1.0).contains(&filling), "{filling}");

    let edits = [
        ("growth.thread_brightness", 25.0),
        ("growth.wash_brightness", 3.0),
        ("growth.wire_brightness", 70.0),
        ("growth.withering_wire_brightness", 15.0),
        ("growth.capture_seconds", 20.0),
        ("growth.capture_strength", 12.0),
        ("growth.wither_strength", 40.0),
        ("growth.interior_wire_dimming", 30.0),
        ("growth.interior_growth_dimming", 20.0),
    ];
    for (key, value) in edits {
        set_value(app.world_mut(), key, value).unwrap();
    }
    app.update();

    let drawn = Tuning {
        growth: growth_material(&mut app).look(),
        ..default()
    };
    for (key, value) in edits {
        let shown = drawn.get(key).unwrap();
        assert!((shown - value).abs() < 1e-4, "{key}: {shown}");
    }
    let refilled = cover_drawn(&mut app, REACH_CELL);
    assert!(
        (refilled - filling).abs() < 0.02,
        "a new capture time carries on from the cover drawn: {refilled} after {filling}"
    );
}

fn uploaded(app: &mut App) -> Vec<Vec<u8>> {
    let material = growth_material(app);
    let buffers = app.world().resource::<Assets<ShaderStorageBuffer>>();
    material
        .buffers()
        .into_iter()
        .map(|handle| buffers.get(handle).unwrap().data.clone().unwrap())
        .collect()
}

fn field_bytes(app: &App) -> Vec<Vec<u8>> {
    let field = app.world().resource::<GrowthField>();
    [field.cell_words(), field.nav_words(), field.near_words()]
        .into_iter()
        .map(|words| words.iter().flat_map(|word| word.to_le_bytes()).collect())
        .collect()
}

#[test]
fn the_growth_buffers_carry_the_field_after_each_change() {
    let mut app = layer_app();
    both_swarms(&mut app);
    app.update();
    let first = uploaded(&mut app);
    assert!(
        first == field_bytes(&app),
        "the buffers carry the built field"
    );

    release(&mut app, REACH_CELL);
    app.update();
    let second = uploaded(&mut app);
    assert!(second != first, "the cut changes the field");
    assert!(
        second == field_bytes(&app),
        "the buffers carry the field after the cut"
    );
}
