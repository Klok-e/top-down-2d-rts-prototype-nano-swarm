//! Held Cells, largest groups, and withering.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        Filament, HeldCell, HeldGround, HeldGroundPlugin, MaintenanceAssignment, MaintenancePlugin,
        MaintenanceProgress, OwnerSwarm, PlannedKind, PlannedStructure, Structure,
        StructureClearing, StructureKind, SwarmId, configure_structure_lifecycle, nav_cell_center,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);
/// The player's first Filament stands on navigation cell (5, 1) in claim cell (0, 0);
/// its Filaments run east through (6, 1) to (7, 1) in claim cell (1, 0).
const PLAYER_HOME_LINE: IVec2 = IVec2::new(5, 1);
const PLAYER_LINK: IVec2 = IVec2::new(6, 1);
const PLAYER_REACH: IVec2 = IVec2::new(7, 1);
/// The opponent's first Filament stands on navigation cell (9, 8) in claim cell (1, 1);
/// its Filaments run south through (9, 7) to (9, 6) in claim cell (1, 0).
const OPPONENT_HOME_LINE: IVec2 = IVec2::new(9, 8);
const OPPONENT_LINK: IVec2 = IVec2::new(9, 7);
const OPPONENT_REACH: IVec2 = IVec2::new(9, 6);
const HOME: IVec2 = IVec2::ZERO;
const SHARED: IVec2 = IVec2::X;
const OPPONENT_HOME: IVec2 = IVec2::ONE;

fn hold_with_one_filament_each(app: &mut App, swarm: Entity, cells: &[IVec2]) -> Vec<Entity> {
    claim(app, SwarmId::PLAYER, cells.iter().copied());
    cells
        .iter()
        .map(|&cell| common::spawn_filament(app, swarm, common::cell_world_center(cell)))
        .collect()
}

#[test]
fn a_corner_stays_live_when_its_wire_is_cut_but_the_cells_still_touch() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    claim(
        &mut app,
        SwarmId::PLAYER,
        [HOME, SHARED, IVec2::Y, IVec2::ONE],
    );
    let mut square = common::hold_cells(&mut app, swarm, &[HOME, SHARED, IVec2::Y, IVec2::ONE]);
    app.update();
    assert_eq!(held(&app, IVec2::ONE), holding(SwarmId::PLAYER, false));

    // The fixture's wire to the far corner runs through SHARED.
    square.release(&mut app, SHARED);
    app.update();
    assert_eq!(held(&app, IVec2::ONE), holding(SwarmId::PLAYER, false));
}

#[test]
fn the_largest_group_stays_live_on_a_tie_and_switches_when_overtaken() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let bridge = IVec2::new(0, 1);
    let west: Vec<_> = (-5..0)
        .flat_map(|x| (0..3).map(move |y| IVec2::new(x, y)))
        .collect();
    let east: Vec<_> = (1..6)
        .flat_map(|x| (0..3).map(move |y| IVec2::new(x, y)))
        .filter(|&cell| cell != IVec2::new(5, 2))
        .collect();
    let west_lines = hold_with_one_filament_each(&mut app, swarm, &west);
    hold_with_one_filament_each(&mut app, swarm, &east);
    let bridge_line = hold_with_one_filament_each(&mut app, swarm, &[bridge])[0];
    app.update();
    app.world_mut().despawn(bridge_line);
    app.update();
    assert_eq!(held(&app, west[2]), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, east[0]), holding(SwarmId::PLAYER, true));
    app.world_mut().despawn(west_lines[0]);
    app.update();
    assert_eq!(held(&app, west[2]), holding(SwarmId::PLAYER, false));
    app.world_mut().despawn(west_lines[1]);
    app.update();
    assert_eq!(held(&app, east[0]), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, west[2]), holding(SwarmId::PLAYER, true));
    assert!(!live(&app, west_lines[2]));
}

#[test]
fn an_equal_split_keeps_the_part_with_more_completed_structures() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let lines = hold_with_one_filament_each(&mut app, swarm, &[IVec2::NEG_X, HOME, SHARED]);
    app.world_mut().spawn((
        OwnerSwarm(swarm),
        Transform::from_translation(common::cell_world_center(SHARED).extend(0.0)),
        Structure::new(StructureKind::Basic),
    ));
    app.update();
    app.world_mut().despawn(lines[1]);
    app.update();
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, IVec2::NEG_X), holding(SwarmId::PLAYER, true));
}

/// Hold `bridge` and the two cells beside it, then cut the bridge: the two
/// halves are equal in size, standing and structures. Returns which of
/// `first` and `second` stays live.
fn live_half_after_an_equal_split(bridge: IVec2, first: IVec2, second: IVec2) -> IVec2 {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let lines = hold_with_one_filament_each(&mut app, swarm, &[first, bridge, second]);
    app.update();
    app.world_mut().despawn(lines[1]);
    app.update();
    let live = [first, second]
        .into_iter()
        .filter(|&cell| held(&app, cell) == holding(SwarmId::PLAYER, false))
        .collect::<Vec<_>>();
    assert_eq!(live.len(), 1, "exactly one half stays live: {live:?}");
    live[0]
}

#[test]
fn an_equal_split_keeps_the_part_holding_the_lowest_row_then_the_lowest_column() {
    // The lowest row wins even when the other part holds a lower column.
    let bridge = IVec2::new(0, 1);
    let (low_row, low_column) = (IVec2::new(0, 0), IVec2::new(-1, 1));
    assert_eq!(
        live_half_after_an_equal_split(bridge, low_row, low_column),
        low_row
    );
    assert_eq!(
        live_half_after_an_equal_split(bridge, low_column, low_row),
        low_row
    );

    // On one row the lowest column wins.
    let bridge = IVec2::ZERO;
    let (west, east) = (IVec2::NEG_X, IVec2::X);
    assert_eq!(live_half_after_an_equal_split(bridge, west, east), west);
    assert_eq!(live_half_after_an_equal_split(bridge, east, west), west);
}

#[test]
fn cells_touching_only_at_a_corner_are_separate_groups() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    hold_with_one_filament_each(&mut app, swarm, &[IVec2::ONE, HOME]);
    app.update();
    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, IVec2::ONE), holding(SwarmId::PLAYER, true));
}

#[test]
fn releasing_a_bridge_cuts_off_its_cell_and_the_smaller_group_at_once() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let east = IVec2::new(2, 0);
    hold_with_one_filament_each(&mut app, swarm, &[IVec2::NEG_X, HOME, SHARED, east]);
    app.update();
    erase_claim(&mut app, SwarmId::PLAYER, SHARED);
    app.update();
    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, true));
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, true));
}

#[test]
fn touching_live_ground_again_resets_withering() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let east = IVec2::new(2, 0);
    let cells = [IVec2::NEG_X, HOME, SHARED, east];
    let lines = hold_with_one_filament_each(&mut app, swarm, &cells);
    app.world_mut()
        .resource_mut::<Tuning>()
        .filament
        .wither_ticks = 4;
    app.update();
    for _ in 0..2 {
        erase_claim(&mut app, SwarmId::PLAYER, SHARED);
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(held(&app, east), holding(SwarmId::PLAYER, true));
        claim(&mut app, SwarmId::PLAYER, [SHARED]);
        app.update();
        assert!(live(&app, lines[3]));
    }
    erase_claim(&mut app, SwarmId::PLAYER, SHARED);
    for _ in 0..4 {
        app.update();
    }
    assert!(app.world().get_entity(lines[3]).is_err());
    assert_eq!(held(&app, east), None);
}

fn ground_app() -> App {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(ClaimGrid::new(16, 16))
        .add_plugins((HeldGroundPlugin, MaintenancePlugin));
    configure_structure_lifecycle(&mut app);
    app
}

fn claim(app: &mut App, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
    for cell in cells {
        grid.claim(cell, swarm);
    }
}

fn erase_claim(app: &mut App, swarm: SwarmId, cell: IVec2) {
    assert!(
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .release(cell, swarm)
    );
}

fn filament(app: &mut App, owner: Entity, cell: IVec2) -> Entity {
    common::spawn_filament(app, owner, nav_cell_center(cell))
}

fn held(app: &App, cell: IVec2) -> Option<HeldCell> {
    app.world().resource::<HeldGround>().cell(cell)
}

fn live(app: &App, filament: Entity) -> bool {
    app.world().resource::<HeldGround>().is_live(filament)
}

fn holding(holder: SwarmId, cut_off: bool) -> Option<HeldCell> {
    Some(HeldCell { holder, cut_off })
}

struct Line {
    reach: Entity,
}

fn player_ground(app: &mut App, swarm: Entity) -> Line {
    claim(app, SwarmId::PLAYER, [HOME, SHARED]);
    common::spawn_filament(app, swarm, nav_cell_center(PLAYER_HOME_LINE));
    filament(app, swarm, PLAYER_LINK);
    Line {
        reach: filament(app, swarm, PLAYER_REACH),
    }
}

fn opponent_ground(app: &mut App) -> Line {
    let swarm = common::spawn_opponent_swarm_with_nanobots(app, Vec2::splat(2_000.0), &[]);
    assert_eq!(app.world().get::<SwarmId>(swarm), Some(&OPPONENT));
    claim(app, OPPONENT, [SHARED, OPPONENT_HOME]);
    common::spawn_filament(app, swarm, nav_cell_center(OPPONENT_HOME_LINE));
    filament(app, swarm, OPPONENT_LINK);
    Line {
        reach: filament(app, swarm, OPPONENT_REACH),
    }
}

#[test]
fn of_two_swarms_the_first_holder_keeps_the_cell_while_it_qualifies() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let player = player_ground(&mut app, swarm);
    app.update();
    opponent_ground(&mut app);
    app.update();
    assert!(live(&app, player.reach));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));

    erase_claim(&mut app, SwarmId::PLAYER, SHARED);
    app.update();
    assert_eq!(
        held(&app, SHARED),
        holding(SwarmId::PLAYER, true),
        "the first holder keeps the cell while its Filament qualifies, cut off or not"
    );

    app.world_mut().despawn(player.reach);
    app.update();
    assert_eq!(
        held(&app, SHARED),
        None,
        "the competing Filament was removed"
    );
}

#[test]
fn an_intruding_filament_is_removed_from_a_cell_another_swarm_holds() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    opponent_ground(&mut app);
    app.update();
    assert_eq!(held(&app, SHARED), holding(OPPONENT, false));

    // An intruding Filament never displaces the holder.
    claim(&mut app, SwarmId::PLAYER, [HOME, SHARED]);
    common::spawn_filament(&mut app, swarm, nav_cell_center(PLAYER_HOME_LINE));
    let reach = filament(&mut app, swarm, PLAYER_REACH);
    app.update();
    assert!(app.world().get_entity(reach).is_err());
    assert_eq!(held(&app, SHARED), holding(OPPONENT, false));
    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
}

#[test]
fn filaments_completed_on_the_same_tick_give_the_cell_to_the_lower_id() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    // The opponent's structures come first in entity order.
    opponent_ground(&mut app);
    player_ground(&mut app, swarm);

    app.update();

    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));
}

#[test]
fn ground_includes_a_filament_completed_during_the_tick() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    claim(&mut app, SwarmId::PLAYER, [HOME, SHARED]);
    common::spawn_filament(&mut app, swarm, nav_cell_center(PLAYER_HOME_LINE));
    filament(&mut app, swarm, PLAYER_LINK);
    let center = nav_cell_center(PLAYER_REACH);
    let plan = app
        .world_mut()
        .spawn((
            OwnerSwarm(swarm),
            PlannedStructure::new(PlannedKind::Filament, SHARED).with_work_remaining(0),
            StructureClearing::awaiting_validation(center + Vec2::Y * 72.0),
            PlannedKind::Filament.footprint_transform(center.extend(0.0)),
        ))
        .id();
    app.update();

    assert!(
        app.world().get::<Filament>(plan).is_some(),
        "the plan completes during this tick"
    );
    assert!(live(&app, plan));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));
}

#[test]
fn a_withering_filament_receives_no_maintenance() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let line = player_ground(&mut app, swarm);
    app.update();
    erase_claim(&mut app, SwarmId::PLAYER, SHARED);
    app.world_mut()
        .get_mut::<Structure>(line.reach)
        .unwrap()
        .health = 50;
    let worker = common::spawn_worker_at(&mut app, nav_cell_center(PLAYER_REACH) + Vec2::Y * 72.0);

    for _ in 0..120 {
        app.update();
    }
    assert!(!live(&app, line.reach));
    assert_eq!(
        app.world().get::<Structure>(line.reach).unwrap().health,
        50,
        "nobody repairs a withering Filament"
    );
    assert!(app.world().get::<MaintenanceAssignment>(worker).is_none());

    claim(&mut app, SwarmId::PLAYER, [SHARED]);
    for _ in 0..240 {
        app.update();
    }
    let max = app.world().resource::<Tuning>().filament.filament_health;
    assert_eq!(
        app.world().get::<Structure>(line.reach).unwrap().health,
        max,
        "Workers repair it once it is live"
    );
}

#[test]
fn coming_to_hold_a_cell_cancels_other_swarms_plans() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_swarm =
        common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    claim(&mut app, OPPONENT, [SHARED]);
    let center = nav_cell_center(IVec2::new(9, 3));
    let plan = app
        .world_mut()
        .spawn((
            OwnerSwarm(opponent_swarm),
            PlannedStructure::new(PlannedKind::Filament, SHARED),
            PlannedKind::Filament.footprint_transform(center.extend(0.0)),
        ))
        .id();
    app.update();
    app.update();
    assert!(app.world().get_entity(plan).is_ok());

    player_ground(&mut app, swarm);
    app.update();

    assert_eq!(
        held(&app, SHARED),
        holding(SwarmId::PLAYER, false),
        "the tick awards the cell"
    );
    assert!(
        app.world().get_entity(plan).is_err(),
        "the plan is cancelled in the tick that awards the cell"
    );
}

#[test]
fn a_filament_cut_off_this_tick_receives_no_maintenance_this_tick() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let line = player_ground(&mut app, swarm);
    app.update();
    app.world_mut()
        .get_mut::<Structure>(line.reach)
        .unwrap()
        .health = 50;
    let worker = common::spawn_worker_at(&mut app, nav_cell_center(PLAYER_REACH) + Vec2::Y * 72.0);
    let mut working = false;
    for _ in 0..120 {
        app.update();
        working = app
            .world()
            .get::<MaintenanceProgress>(worker)
            .is_some_and(|progress| progress.target == line.reach);
        if working {
            break;
        }
    }
    assert!(working, "a Worker is maintaining the live Filament");
    let health = app.world().get::<Structure>(line.reach).unwrap().health;

    erase_claim(&mut app, SwarmId::PLAYER, SHARED);
    app.update();

    assert!(!live(&app, line.reach), "the Filament is cut off");
    assert_eq!(
        app.world().get::<Structure>(line.reach).unwrap().health,
        health,
        "the tick that cuts a Filament off repairs nothing"
    );
}
