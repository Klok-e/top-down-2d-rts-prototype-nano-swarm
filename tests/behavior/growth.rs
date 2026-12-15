//! The growth is drawn from held ground and Power Network members alone, for
//! both swarms, on the simulation clock, and its data is rebuilt and uploaded
//! only when ground or the members change.

use bevy::{prelude::*, render::storage::ShaderStorageBuffer};
use top_down_2d_rts_prototype_nano_swarm::{
    growth::{
        Colour, GroundHistory, GrowthField, GrowthLayerPlugin, GrowthMaterial, GrowthStatePlugin,
    },
    intent::{IntentGrid, IntentKind},
    nanobot::{
        HeldGround, MaintenancePlugin, OwnerSwarm, PlannedKind, PowerPlugin, ProductionFacility,
        Structure, StructureKind, SwarmId, configure_structure_paint, nav_cell_center,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);
/// The player's Root stands in intent cell (0, 0); its Filaments run east
/// into intent cell (1, 0).
const PLAYER_ROOT: IVec2 = IVec2::new(5, 1);
const PLAYER_LINK: IVec2 = IVec2::new(6, 1);
const PLAYER_REACH: IVec2 = IVec2::new(7, 1);
/// The opponent's Root and Filament stand in intent cell (1, 2).
const OPPONENT_ROOT: IVec2 = IVec2::new(9, 15);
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
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins((PowerPlugin, MaintenancePlugin));
    configure_structure_paint(&mut app);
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

/// How much of `cell` the shader covers: the cover the field stores with the
/// wither time the material gives the shader.
fn cover_drawn(app: &mut App, cell: IVec2) -> f32 {
    let wither_seconds = growth_material(app).wither_seconds();
    app.world()
        .resource::<GroundHistory>()
        .cell(cell)
        .expect("held")
        .cover(now(app), wither_seconds)
}

/// Claim `cells` for `swarm`: Filaments stand only on their swarm's claims.
fn claim(app: &mut App, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    for cell in cells {
        grid.paint(cell, IntentKind::Defend, swarm);
    }
}

struct Ground {
    link: Entity,
}

fn both_swarms(app: &mut App) -> (Entity, Ground) {
    let player = common::spawn_swarm_at(app, Vec2::ZERO);
    claim(app, SwarmId::PLAYER, [HOME, REACH_CELL]);
    common::spawn_root(app, player, nav_cell_center(PLAYER_ROOT));
    let link = common::spawn_filament(app, player, nav_cell_center(PLAYER_LINK));
    common::spawn_filament(app, player, nav_cell_center(PLAYER_REACH));

    let opponent = common::spawn_opponent_swarm_with_nanobots(app, Vec2::splat(2_000.0), &[]);
    assert_eq!(app.world().get::<SwarmId>(opponent), Some(&OPPONENT));
    claim(app, OPPONENT, [OPPONENT_HOME]);
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(PAINTED_ONLY, IntentKind::Defend, OPPONENT);
    common::spawn_root(app, opponent, nav_cell_center(OPPONENT_ROOT));
    common::spawn_filament(app, opponent, nav_cell_center(OPPONENT_REACH));
    (player, Ground { link })
}

fn now(app: &App) -> f32 {
    app.world().resource::<Time<Fixed>>().elapsed_secs()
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
    let root = field.trunk_at(PLAYER_ROOT).expect("the Root is drawn");
    assert!(root.root && root.live);
    let reach = field
        .trunk_at(PLAYER_REACH)
        .expect("a live Filament is a trunk");
    assert!(reach.live && reach.depth == 2);
    assert_eq!(
        field.trunk_at(OPPONENT_REACH).map(|trunk| trunk.colour),
        Some(Colour::Other)
    );
}

#[test]
fn ground_spreads_from_when_it_is_held_and_withers_from_when_it_is_cut_off() {
    let mut app = growth_app();
    let (player, ground) = both_swarms(&mut app);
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
    assert!((0.0..1.0).contains(&spread) && spread > 0.2, "{spread}");

    app.world_mut().despawn(ground.link);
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

    common::spawn_filament(&mut app, player, nav_cell_center(PLAYER_LINK));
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
    let (_, ground) = both_swarms(&mut app);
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

    app.world_mut().despawn(ground.link);
    app.update();
    assert_ne!(
        app.world().resource_ref::<GrowthField>().last_changed(),
        built
    );
}

#[test]
fn a_live_change_of_the_wither_time_moves_no_cover() {
    let mut app = layer_app();
    let (player, ground) = both_swarms(&mut app);
    for _ in 0..60 {
        app.update();
    }
    app.world_mut().despawn(ground.link);
    for _ in 0..60 {
        app.update();
    }
    let before = cover_drawn(&mut app, REACH_CELL);

    app.world_mut().resource_mut::<Tuning>().power.wither_ticks /= 6;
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
    common::spawn_filament(&mut app, player, nav_cell_center(PLAYER_LINK));
    app.update();
    let rejoined = cover_drawn(&mut app, REACH_CELL);
    assert!(
        (rejoined - withered).abs() < 0.01,
        "rejoined ground grows back from the cover drawn: {rejoined} after {withered}"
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
    let (_, ground) = both_swarms(&mut app);
    app.update();
    let first = uploaded(&mut app);
    assert!(
        first == field_bytes(&app),
        "the buffers carry the built field"
    );

    app.world_mut().despawn(ground.link);
    app.update();
    let second = uploaded(&mut app);
    assert!(second != first, "the cut changes the field");
    assert!(
        second == field_bytes(&app),
        "the buffers carry the field after the cut"
    );
}

/// A Production Facility on navigation cells (8..=10, 0..=2), in the
/// player's intent cell (1, 0).
fn spawn_facility(app: &mut App, owner: Entity) -> Entity {
    app.world_mut().resource_mut::<IntentGrid>().paint(
        REACH_CELL,
        IntentKind::Build,
        SwarmId::PLAYER,
    );
    app.world_mut()
        .spawn((
            ProductionFacility::new(),
            Structure::new(StructureKind::Basic),
            OwnerSwarm(owner),
            PlannedKind::ProductionFacility
                .footprint_transform(nav_cell_center(IVec2::new(9, 1)).extend(0.0)),
        ))
        .id()
}

#[test]
fn the_light_crosses_operating_members_alone_and_follows_one_that_stops() {
    let mut app = growth_app();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    claim(&mut app, SwarmId::PLAYER, [HOME, REACH_CELL]);
    common::spawn_root(&mut app, player, nav_cell_center(PLAYER_ROOT));
    // From the Root east to the facility, then around it to its far side.
    for cell in [
        (6, 1),
        (7, 1),
        (7, 2),
        (7, 3),
        (8, 3),
        (9, 3),
        (10, 3),
        (11, 3),
        (11, 2),
        (11, 1),
    ] {
        common::spawn_filament(&mut app, player, nav_cell_center(cell.into()));
    }
    spawn_facility(&mut app, player);
    let far_side = IVec2::new(11, 1);
    for _ in 0..3 {
        app.update();
    }
    let depth = |app: &App| {
        let trunk = app
            .world()
            .resource::<GrowthField>()
            .trunk_at(far_side)
            .unwrap();
        assert!(trunk.live);
        trunk.depth
    };
    assert_eq!(depth(&app), 6, "the path crosses the operating facility");
    let ground_changed = app.world().resource_ref::<HeldGround>().last_changed();

    app.world_mut().resource_mut::<IntentGrid>().erase(
        REACH_CELL,
        IntentKind::Build,
        SwarmId::PLAYER,
    );
    app.update();
    assert_eq!(
        app.world().resource_ref::<HeldGround>().last_changed(),
        ground_changed,
        "the loop keeps the far side held"
    );
    assert_eq!(
        depth(&app),
        10,
        "the path goes around a facility that stopped"
    );
}
