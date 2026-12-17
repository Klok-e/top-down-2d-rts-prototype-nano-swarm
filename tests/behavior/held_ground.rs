//! Held Cells, wire networks, Rejoin, and withering.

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

use common::HeldCellsFixture;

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

/// Claim `cells` for the player and lay its wire through them: the first cell
/// holds the wire's start, and each later cell shares an edge with an earlier
/// one.
fn hold(app: &mut App, swarm: Entity, cells: &[IVec2]) -> HeldCellsFixture {
    claim(app, SwarmId::PLAYER, cells.iter().copied());
    common::hold_cells(app, swarm, cells)
}

fn settle(app: &mut App) {
    for _ in 0..12 {
        app.update();
    }
}

/// The player's planned Filaments, replaced by completed ones.
fn build_plans(app: &mut App, owner: Entity) -> usize {
    let world = app.world_mut();
    let plans = world
        .query_filtered::<(Entity, &Transform), With<PlannedStructure>>()
        .iter(world)
        .map(|(entity, transform)| (entity, transform.translation.truncate()))
        .collect::<Vec<_>>();
    for &(plan, position) in &plans {
        app.world_mut().despawn(plan);
        common::spawn_filament(app, owner, position);
    }
    plans.len()
}

#[test]
fn a_corner_whose_wire_is_cut_is_cut_off_until_a_rejoin_through_the_next_cell_is_built() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let mut square = hold(&mut app, swarm, &[HOME, SHARED, IVec2::Y, IVec2::ONE]);
    app.update();
    assert_eq!(held(&app, IVec2::ONE), holding(SwarmId::PLAYER, false));

    // The fixture's wire to the far corner runs through SHARED.
    square.release(&mut app, SHARED);
    app.update();
    assert_eq!(
        held(&app, IVec2::ONE),
        holding(SwarmId::PLAYER, true),
        "the cells still touch, but the wire does not"
    );
    assert_eq!(held(&app, IVec2::Y), holding(SwarmId::PLAYER, false));

    settle(&mut app);
    let plans = build_plans(&mut app, swarm);
    assert!(plans > 0, "a path through the neighbouring cell is planned");
    settle(&mut app);
    assert_eq!(held(&app, IVec2::ONE), holding(SwarmId::PLAYER, false));
}

#[test]
fn wire_destroyed_inside_a_held_cell_is_planned_again_and_the_ground_beyond_is_cut_off_meanwhile() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let east = IVec2::new(2, 0);
    let mut row = hold(&mut app, swarm, &[HOME, SHARED, east]);
    app.update();
    // Two pieces of SHARED's wire are destroyed; the cell keeps the rest.
    let pieces = row.filaments[&SHARED].clone();
    assert!(pieces.len() >= 3);
    app.world_mut().despawn(pieces[pieces.len() / 2]);
    app.update();
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));
    assert_eq!(
        held(&app, east),
        holding(SwarmId::PLAYER, true),
        "the ground beyond the break is cut off"
    );
    settle(&mut app);
    let planned = app
        .world_mut()
        .query_filtered::<(), With<PlannedStructure>>()
        .iter(app.world())
        .count();
    assert_eq!(planned, 1, "the destroyed piece is planned again");
    build_plans(&mut app, swarm);
    settle(&mut app);
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, false));
    row.release(&mut app, east);
}

#[test]
fn a_built_stretch_beyond_an_unbuilt_one_is_cut_off_and_turns_live_when_the_pieces_between_are_built()
 {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let east = IVec2::new(2, 0);
    claim(&mut app, SwarmId::PLAYER, [HOME, SHARED, east]);
    // Built wire along a row of navigation cells across two cells, a gap of
    // planned wire, and built wire beyond it in the third cell.
    let nav_row = |x| nav_cell_center(IVec2::new(x, 2));
    for x in 1..=10 {
        common::spawn_filament(&mut app, swarm, nav_row(x));
    }
    let far = (15..=17)
        .map(|x| common::spawn_filament(&mut app, swarm, nav_row(x)))
        .collect::<Vec<_>>();
    let gap = (11..=14)
        .map(|x| {
            app.world_mut()
                .spawn((
                    PlannedStructure::new(PlannedKind::Filament, HOME),
                    OwnerSwarm(swarm),
                    PlannedKind::Filament.footprint_transform(nav_row(x).extend(0.0)),
                ))
                .id()
        })
        .collect::<Vec<_>>();
    app.update();
    assert!(
        far.iter().all(|&piece| !live(&app, piece)),
        "wire beyond the unbuilt stretch is not connected"
    );
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, true));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));

    for (x, plan) in (11..=14).zip(gap) {
        app.world_mut().despawn(plan);
        common::spawn_filament(&mut app, swarm, nav_row(x));
    }
    app.update();
    assert!(far.iter().all(|&piece| live(&app, piece)));
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, false));
}

#[test]
fn the_network_standing_in_most_cells_is_live_a_tie_keeps_the_incumbent_and_a_larger_one_overtakes_it()
 {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let (west, bridge, east) = (IVec2::new(-2, 0), IVec2::ZERO, IVec2::new(2, 0));
    let mut row = hold(
        &mut app,
        swarm,
        &[bridge, IVec2::NEG_X, west, IVec2::X, east],
    );
    app.update();
    row.release(&mut app, bridge);
    app.update();
    // An exact tie of two cells each: both parts were live, nothing else
    // separates them, so the lowest column stays.
    assert_eq!(held(&app, west), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, true));

    // The cut-off side grows to three cells and overtakes the incumbent.
    claim(&mut app, SwarmId::PLAYER, [IVec2::new(3, 0)]);
    row.extend(&mut app, east, IVec2::new(3, 0));
    app.update();
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, west), holding(SwarmId::PLAYER, true));

    // The old side grows to three: a tie, which the incumbent keeps.
    claim(&mut app, SwarmId::PLAYER, [IVec2::new(-3, 0)]);
    row.extend(&mut app, west, IVec2::new(-3, 0));
    app.update();
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, west), holding(SwarmId::PLAYER, true));
}

#[test]
fn an_equal_split_keeps_the_part_with_more_completed_structures() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let mut row = hold(&mut app, swarm, &[HOME, IVec2::NEG_X, SHARED]);
    app.world_mut().spawn((
        OwnerSwarm(swarm),
        Transform::from_translation(common::cell_world_center(SHARED).extend(0.0)),
        Structure::new(StructureKind::Basic),
    ));
    app.update();
    row.release(&mut app, HOME);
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
    let mut row = hold(&mut app, swarm, &[bridge, first, second]);
    app.update();
    row.release(&mut app, bridge);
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
fn wires_that_touch_only_at_a_corner_are_separate_networks() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    claim(&mut app, SwarmId::PLAYER, [HOME]);
    let a = [(2, 2), (3, 2), (4, 2)].map(|(x, y)| filament(&mut app, swarm, IVec2::new(x, y)));
    let b = filament(&mut app, swarm, IVec2::new(5, 3));
    app.update();
    assert!(a.iter().all(|&piece| live(&app, piece)));
    assert!(!live(&app, b), "a diagonal neighbour does not join");
    let joined = filament(&mut app, swarm, IVec2::new(5, 2));
    app.update();
    assert!(
        live(&app, b) && live(&app, joined),
        "an edge neighbour does"
    );
}

#[test]
fn releasing_a_claim_cuts_off_the_wire_beyond_it_and_its_own_wire_joins_nothing() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let east = IVec2::new(2, 0);
    let row = hold(&mut app, swarm, &[HOME, IVec2::NEG_X, SHARED, east]);
    app.update();
    erase_claim(&mut app, SwarmId::PLAYER, SHARED);
    app.update();
    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, true));
    assert_eq!(held(&app, east), holding(SwarmId::PLAYER, true));
    assert!(
        row.filaments[&SHARED]
            .iter()
            .all(|&piece| !live(&app, piece)),
        "wire in an unclaimed cell joins nothing"
    );
    assert!(row.filaments[&east].iter().all(|&piece| !live(&app, piece)));
}

#[test]
fn touching_live_ground_again_resets_withering() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let east = IVec2::new(2, 0);
    let row = hold(&mut app, swarm, &[HOME, IVec2::NEG_X, SHARED, east]);
    let last = row.filaments[&east][0];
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
        assert!(live(&app, last));
    }
    erase_claim(&mut app, SwarmId::PLAYER, SHARED);
    for _ in 0..4 {
        app.update();
    }
    assert!(app.world().get_entity(last).is_err());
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
    common::refuse_automatic_claims(&mut app, SwarmId::PLAYER);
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
