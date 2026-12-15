//! The growth is drawn from held ground and Power Network members alone, for
//! both swarms, on the simulation clock, and its data is rebuilt only when
//! ground changes.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    growth::{Colour, GroundHistory, GrowthField, GrowthStatePlugin},
    intent::{IntentGrid, IntentKind},
    nanobot::{
        MaintenancePlugin, PowerPlugin, SwarmId, configure_structure_paint, nav_cell_center,
    },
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
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16)).add_plugins((
        PowerPlugin,
        MaintenancePlugin,
        GrowthStatePlugin,
    ));
    configure_structure_paint(&mut app);
    app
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
        .cell(cell)
        .expect("held")
        .cover(now(app))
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
