//! Held ground: the Root holds its cell, live Filaments hold theirs, a cell
//! cut off from the Root stays held, a Filament that has never been live holds
//! nothing, and a cell keeps its first holder. A Filament needs its swarm's
//! claim on the cell it stands in and withers away when cut off for too long.
//! The Root ignores paint and has its own health.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Filament, HeldCell, HeldGround, MaintenanceAssignment, MaintenancePlugin,
        MaintenanceProgress, OwnerSwarm, PlannedKind, PlannedStructure, PowerNetworks, PowerPlugin,
        Root, Structure, StructureClearing, StructureKind, SwarmId, configure_structure_paint,
        nav_cell_center,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);
/// The player's Root stands on navigation cell (5, 1) in intent cell (0, 0);
/// its Filaments run east through (6, 1) to (7, 1) in intent cell (1, 0).
const PLAYER_ROOT: IVec2 = IVec2::new(5, 1);
const PLAYER_LINK: IVec2 = IVec2::new(6, 1);
const PLAYER_REACH: IVec2 = IVec2::new(7, 1);
/// The opponent's Root stands on navigation cell (9, 8) in intent cell (1, 1);
/// its Filaments run south through (9, 7) to (9, 6) in intent cell (1, 0).
const OPPONENT_ROOT: IVec2 = IVec2::new(9, 8);
const OPPONENT_LINK: IVec2 = IVec2::new(9, 7);
const OPPONENT_REACH: IVec2 = IVec2::new(9, 6);
const HOME: IVec2 = IVec2::ZERO;
const SHARED: IVec2 = IVec2::X;
const OPPONENT_HOME: IVec2 = IVec2::ONE;

fn ground_app() -> App {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins((PowerPlugin, MaintenancePlugin));
    configure_structure_paint(&mut app);
    app
}

fn claim(app: &mut App, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    for cell in cells {
        grid.paint(cell, IntentKind::Defend, swarm);
    }
}

fn erase_claim(app: &mut App, swarm: SwarmId, cell: IVec2) {
    assert!(
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .erase(cell, IntentKind::Defend, swarm)
    );
}

fn operational(app: &App, structure: Entity) -> bool {
    app.world()
        .get::<Structure>(structure)
        .is_some_and(Structure::is_operational)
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
    link: Entity,
    reach: Entity,
}

fn player_ground(app: &mut App, swarm: Entity) -> Line {
    claim(app, SwarmId::PLAYER, [HOME, SHARED]);
    common::spawn_root(app, swarm, nav_cell_center(PLAYER_ROOT));
    Line {
        link: filament(app, swarm, PLAYER_LINK),
        reach: filament(app, swarm, PLAYER_REACH),
    }
}

fn opponent_ground(app: &mut App) -> Line {
    let swarm = common::spawn_opponent_swarm_with_nanobots(app, Vec2::splat(2_000.0), &[]);
    assert_eq!(app.world().get::<SwarmId>(swarm), Some(&OPPONENT));
    claim(app, OPPONENT, [SHARED, OPPONENT_HOME]);
    common::spawn_root(app, swarm, nav_cell_center(OPPONENT_ROOT));
    Line {
        link: filament(app, swarm, OPPONENT_LINK),
        reach: filament(app, swarm, OPPONENT_REACH),
    }
}

#[test]
fn the_root_and_the_live_filaments_of_its_network_hold_their_cells() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let line = player_ground(&mut app, swarm);

    app.update();

    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));
    assert!(live(&app, line.link) && live(&app, line.reach));
    assert_eq!(held(&app, OPPONENT_HOME), None);
}

#[test]
fn a_filament_cut_from_the_root_withers_and_its_cell_is_cut_off_but_still_held() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let line = player_ground(&mut app, swarm);
    app.update();

    app.world_mut().despawn(line.link);
    app.update();

    assert!(!live(&app, line.reach), "the cut Filament withers");
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, true));
    assert_eq!(
        held(&app, HOME),
        holding(SwarmId::PLAYER, false),
        "the Root keeps its own cell live"
    );

    let rejoined = filament(&mut app, swarm, PLAYER_LINK);
    app.update();
    assert!(live(&app, rejoined) && live(&app, line.reach));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));
}

#[test]
fn a_power_station_other_than_the_root_holds_nothing_and_makes_no_filament_live() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let isolated = IVec2::new(2, 0);
    claim(&mut app, SwarmId::PLAYER, [HOME, SHARED, isolated]);
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        assert!(grid.paint(isolated, IntentKind::Build, SwarmId::PLAYER));
    }
    let root_line = Line {
        link: filament(&mut app, swarm, PLAYER_LINK),
        reach: filament(&mut app, swarm, PLAYER_REACH),
    };
    common::spawn_root(&mut app, swarm, nav_cell_center(PLAYER_ROOT));
    let station =
        common::spawn_power_station(&mut app, swarm, nav_cell_center(IVec2::new(16, 2)), 40);
    let beside = filament(&mut app, swarm, IVec2::new(17, 2));
    app.update();

    assert!(operational(&app, station), "the station is completed");
    assert_eq!(
        held(&app, isolated),
        None,
        "a Power Station other than the Root holds no cell"
    );
    assert!(
        !live(&app, beside),
        "a Power Station other than the Root makes no Filament live"
    );

    // Join the station's network to the Root: the cell becomes live ground.
    let mut bridge = Vec::new();
    for x in 8..=15 {
        bridge.push(filament(&mut app, swarm, IVec2::new(x, 1)));
    }
    bridge.push(filament(&mut app, swarm, IVec2::new(15, 2)));
    app.update();
    assert!(live(&app, beside));
    assert_eq!(held(&app, isolated), holding(SwarmId::PLAYER, false));

    // Cut the network from the Root. The station still holds minerals and
    // stays connected to the Filaments east of the cut, but it is not a Root.
    app.world_mut().despawn(root_line.link);
    app.update();
    assert!(operational(&app, station));
    assert!(!live(&app, beside), "the station keeps no Filament live");
    assert_eq!(
        held(&app, isolated),
        holding(SwarmId::PLAYER, true),
        "the station does not keep cut-off ground alive"
    );
}

#[test]
fn a_filament_that_has_never_been_live_holds_nothing() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    claim(&mut app, SwarmId::PLAYER, [HOME, SHARED]);
    let stray = filament(&mut app, swarm, PLAYER_REACH);

    app.update();

    assert!(!live(&app, stray));
    assert_eq!(held(&app, SHARED), None, "no Root, so never live");

    common::spawn_root(&mut app, swarm, nav_cell_center(PLAYER_ROOT));
    app.update();
    assert_eq!(
        held(&app, SHARED),
        None,
        "a Root elsewhere does not make an unjoined Filament live"
    );
}

#[test]
fn of_two_swarms_the_first_holder_keeps_the_cell_while_it_qualifies() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let player = player_ground(&mut app, swarm);
    let opponent = opponent_ground(&mut app);
    app.update();
    assert!(live(&app, player.reach) && live(&app, opponent.reach));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));

    app.world_mut().despawn(player.link);
    app.update();
    app.update();
    assert!(live(&app, opponent.reach));
    assert_eq!(
        held(&app, SHARED),
        holding(SwarmId::PLAYER, true),
        "the first holder keeps the cell while its Filament qualifies, cut off or not"
    );

    app.world_mut().despawn(player.reach);
    app.update();
    assert_eq!(
        held(&app, SHARED),
        holding(OPPONENT, false),
        "the other swarm takes the cell once the first holder stops qualifying"
    );
}

#[test]
fn a_filament_that_has_never_been_live_is_removed_from_a_cell_another_swarm_holds() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    opponent_ground(&mut app);
    app.update();
    assert_eq!(held(&app, SHARED), holding(OPPONENT, false));

    // A reach with no link never joins the Root's network.
    claim(&mut app, SwarmId::PLAYER, [HOME, SHARED]);
    common::spawn_root(&mut app, swarm, nav_cell_center(PLAYER_ROOT));
    let reach = filament(&mut app, swarm, PLAYER_REACH);
    app.update();
    assert!(app.world().get_entity(reach).is_err());
    assert_eq!(held(&app, SHARED), holding(OPPONENT, false));
    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
}

#[test]
fn filaments_of_two_swarms_first_live_on_the_same_tick_give_the_cell_to_the_lower_id() {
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
    common::spawn_root(&mut app, swarm, nav_cell_center(PLAYER_ROOT));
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
fn ground_drops_a_root_that_collapses_during_the_tick() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    claim(&mut app, SwarmId::PLAYER, [HOME, SHARED]);
    let root = common::spawn_root(&mut app, swarm, nav_cell_center(PLAYER_ROOT));
    let reach = filament(&mut app, swarm, PLAYER_REACH);
    filament(&mut app, swarm, PLAYER_LINK);
    app.update();
    assert!(live(&app, reach));
    let maintenance = app.world().resource::<Tuning>().maintenance.clone();
    let mut condition = app.world_mut().get_mut::<Structure>(root).unwrap();
    condition.health = 1;
    condition.ticks_since_maintained = maintenance.buffer_ticks;

    for _ in 0..=maintenance.degradation_interval_ticks {
        app.update();
        if app.world().get_entity(root).is_err() {
            assert!(!live(&app, reach), "the Root is gone this tick");
            assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, true));
            assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, true));
            return;
        }
    }
    panic!("the Root collapses");
}

#[test]
fn the_root_operates_and_receives_maintenance_with_no_paint_under_it() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let root = common::spawn_root(&mut app, swarm, nav_cell_center(PLAYER_ROOT));
    app.update();
    let threshold = app.world().resource::<Tuning>().maintenance.needs_threshold;
    app.world_mut()
        .get_mut::<Structure>(root)
        .unwrap()
        .ticks_since_maintained = threshold;
    let worker = common::spawn_worker_at(&mut app, nav_cell_center(PLAYER_ROOT) + Vec2::X * 150.0);

    let mut maintained = false;
    for _ in 0..120 {
        app.update();
        let assignment = app.world().get::<MaintenanceAssignment>(worker);
        let progress = app.world().get::<MaintenanceProgress>(worker);
        maintained |= assignment.is_some_and(|assignment| assignment.target == root)
            || progress.is_some_and(|progress| progress.target == root);
    }

    let condition = app.world().get::<Structure>(root).unwrap();
    assert!(condition.is_operational(), "the Root ignores paint");
    assert!(
        app.world()
            .resource::<PowerNetworks>()
            .network_of(root)
            .is_some_and(|network| network.powered && network.stations.contains(&root)),
        "the Root powers its network"
    );
    assert!(maintained, "a Worker maintains the unpainted Root");
    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
}

#[test]
fn the_root_has_root_health() {
    let mut app = ground_app();
    app.world_mut().resource_mut::<Tuning>().power.root_health = 2_500;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let root = common::spawn_power_station(&mut app, swarm, nav_cell_center(PLAYER_ROOT), 40);
    app.world_mut().entity_mut(root).insert(Root);
    app.update();

    let condition = app.world().get::<Structure>(root).unwrap();
    assert_eq!(condition.kind, StructureKind::Root);
    assert_eq!(condition.health, 2_500);
}

#[test]
fn a_filament_needs_its_swarms_claim_on_the_cell_it_stands_in() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        for cell in [HOME, SHARED] {
            grid.paint(cell, IntentKind::Build, SwarmId::PLAYER);
        }
    }
    common::spawn_root(&mut app, swarm, nav_cell_center(PLAYER_ROOT));
    let link = filament(&mut app, swarm, PLAYER_LINK);
    let reach = filament(&mut app, swarm, PLAYER_REACH);
    app.update();
    app.update();
    assert!(
        !operational(&app, link),
        "Build paint does not hold a Filament"
    );
    assert_eq!(held(&app, SHARED), None);

    // The reach straddles both cells but stands in SHARED.
    claim(&mut app, SwarmId::PLAYER, [SHARED]);
    app.update();
    app.update();
    assert!(operational(&app, reach) && !operational(&app, link));
    assert!(
        !live(&app, reach),
        "it reaches the Root only through the link"
    );

    claim(&mut app, SwarmId::PLAYER, [HOME]);
    app.update();
    app.update();
    assert!(live(&app, link) && live(&app, reach));
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, false));

    erase_claim(&mut app, SwarmId::PLAYER, HOME);
    app.update();
    app.update();
    assert!(!operational(&app, link), "the link stops operating at once");
    assert!(
        !live(&app, reach),
        "what reached the Root through it withers"
    );
    assert_eq!(held(&app, SHARED), holding(SwarmId::PLAYER, true));
    assert_eq!(
        held(&app, HOME),
        holding(SwarmId::PLAYER, false),
        "the Root ignores paint"
    );

    claim(&mut app, SwarmId::PLAYER, [HOME]);
    app.update();
    app.update();
    assert!(
        live(&app, link) && live(&app, reach),
        "repainting rejoins it"
    );
}

#[test]
fn a_filament_withering_for_wither_ticks_is_removed_unless_it_lives_again_first() {
    let mut app = ground_app();
    let wither_ticks = 30;
    app.world_mut().resource_mut::<Tuning>().power.wither_ticks = wither_ticks;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let line = player_ground(&mut app, swarm);
    app.update();

    app.world_mut().despawn(line.link);
    for _ in 1..wither_ticks {
        app.update();
    }
    assert!(app.world().get_entity(line.reach).is_ok());
    let link = filament(&mut app, swarm, PLAYER_LINK);
    for _ in 0..wither_ticks * 2 {
        app.update();
    }
    assert!(live(&app, line.reach), "living again restarts the count");

    erase_claim(&mut app, SwarmId::PLAYER, HOME);
    for _ in 1..wither_ticks {
        app.update();
    }
    assert!(app.world().get_entity(line.reach).is_ok());
    assert!(app.world().get_entity(link).is_ok());
    app.update();
    assert!(app.world().get_entity(line.reach).is_err(), "withered away");
    assert!(app.world().get_entity(link).is_err());
    assert_eq!(held(&app, SHARED), None);
    assert_eq!(held(&app, HOME), holding(SwarmId::PLAYER, false));
}

#[test]
fn a_withering_filament_receives_no_maintenance() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let line = player_ground(&mut app, swarm);
    app.update();
    // Without the home claim the link stops operating, and no Filament may
    // be laid there to rejoin the reach.
    erase_claim(&mut app, SwarmId::PLAYER, HOME);
    app.world_mut()
        .get_mut::<Structure>(line.reach)
        .unwrap()
        .health = 50;
    let worker = common::spawn_worker_at(&mut app, nav_cell_center(PLAYER_REACH) + Vec2::Y * 72.0);

    for _ in 0..120 {
        app.update();
    }
    assert!(operational(&app, line.reach) && !live(&app, line.reach));
    assert_eq!(
        app.world().get::<Structure>(line.reach).unwrap().health,
        50,
        "nobody repairs a withering Filament"
    );
    assert!(app.world().get::<MaintenanceAssignment>(worker).is_none());

    claim(&mut app, SwarmId::PLAYER, [HOME]);
    for _ in 0..240 {
        app.update();
    }
    let max = app.world().resource::<Tuning>().power.filament_health;
    assert_eq!(
        app.world().get::<Structure>(line.reach).unwrap().health,
        max,
        "Workers repair it once it is live"
    );
}

#[test]
fn coming_to_hold_a_cell_cancels_other_swarms_plans_and_never_live_filaments_there() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_swarm =
        common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    claim(&mut app, OPPONENT, [SHARED]);
    let stray = filament(&mut app, opponent_swarm, IVec2::new(10, 3));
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
    assert!(app.world().get_entity(plan).is_ok() && app.world().get_entity(stray).is_ok());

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
    assert!(
        app.world().get_entity(stray).is_err(),
        "the never-live Filament is removed in the tick that awards the cell"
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

    app.world_mut().despawn(line.link);
    app.update();

    assert!(!live(&app, line.reach), "the Filament is cut off");
    assert_eq!(
        app.world().get::<Structure>(line.reach).unwrap().health,
        health,
        "the tick that cuts a Filament off repairs nothing"
    );
}
