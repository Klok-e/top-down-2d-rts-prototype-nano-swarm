//! Automatic Claims: a swarm with no Growing Cell claims the clear cell that
//! touches its own ground on most edges, once for each idle Worker.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::{ClaimAction, ClaimClass, ClaimGrid},
    nanobot::{
        AutomaticClaims, Cargo, Commitment, GatherAssignment, HeldGroundPlugin,
        MaintenanceAssignment, MaintenancePlugin, PlannedKind, PlannedStructure,
        PlannedStructureClaim, SpareGathering, SwarmId, configure_structure_lifecycle,
        world_to_cell,
    },
    navigation::Obstacle,
    reachability::{SwarmReachabilityMap, apply_reachable_claim},
    resources::ResourceKind,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);

fn cell(x: i32, y: i32) -> IVec2 {
    IVec2::new(x, y)
}

/// The player holds and claims `cells` through wire, with `workers` idle
/// Workers and a grid of `size` by `size` cells.
fn swarm_on(cells: &[IVec2], workers: usize, size: i32) -> (App, Entity) {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(ClaimGrid::new(size, size))
        .add_plugins((HeldGroundPlugin, MaintenancePlugin));
    configure_structure_lifecycle(&mut app);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::claim_cells(&mut app, SwarmId::PLAYER, cells.iter().copied());
    common::hold_cells(&mut app, swarm, cells);
    for _ in 0..workers {
        common::spawn_worker_at(&mut app, Vec2::new(-3_000.0, -3_000.0));
    }
    (app, swarm)
}

fn review(app: &mut App) {
    for _ in 0..12 {
        app.update();
    }
}

fn claimed(app: &App, swarm: SwarmId) -> Vec<IVec2> {
    app.world()
        .resource::<ClaimGrid>()
        .claimed_by(swarm)
        .collect()
}

/// The claims `swarm` has beyond `before`, by row then column.
fn gained(app: &App, swarm: SwarmId, before: &[IVec2]) -> Vec<IVec2> {
    claimed(app, swarm)
        .into_iter()
        .filter(|cell| !before.contains(cell))
        .collect()
}

#[test]
fn a_notch_touching_three_own_cells_is_claimed_before_a_candidate_touching_one() {
    // A U of ground around (1, 1); every other candidate touches one cell
    // and the lowest row would be (0, -1).
    let held = [cell(0, 0), cell(1, 0), cell(2, 0), cell(0, 1), cell(2, 1)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    review(&mut app);
    assert_eq!(gained(&app, SwarmId::PLAYER, &held), vec![cell(1, 1)]);
}

#[test]
fn the_edge_of_the_map_counts_as_the_swarms_own_ground() {
    // The grid spans -2..2: (1, 0) stands at its east edge, so (1, 1) touches
    // the map's edge twice and the live cell once, where (1, -1) touches it
    // once and the live cell once.
    let held = [cell(1, 0)];
    let (mut app, _) = swarm_on(&held, 1, 4);
    review(&mut app);
    assert_eq!(gained(&app, SwarmId::PLAYER, &held), vec![cell(1, 1)]);
}

#[test]
fn rock_the_swarm_cannot_reach_counts_as_its_own_ground() {
    let held = [cell(1, 0)];
    let (mut app, _) = swarm_on(&held, 1, 8);
    // Rock fills the whole of (2, 1) and (1, 2), beside the candidate (1, 1).
    let rocks = [cell(2, 1), cell(1, 2)].map(|rock| {
        let centre = common::cell_world_center(rock);
        common::spawn_rock_rectangle(&mut app, centre, Vec2::splat(300.0));
        Obstacle::Rectangle {
            center: centre,
            half: Vec2::splat(300.0),
        }
    });
    let reachability = SwarmReachabilityMap::new(
        app.world().resource::<ClaimGrid>(),
        rocks,
        [(SwarmId::PLAYER, common::cell_world_center(cell(1, 0)))],
    )
    .unwrap();
    app.insert_resource(reachability);
    review(&mut app);
    assert_eq!(gained(&app, SwarmId::PLAYER, &held), vec![cell(1, 1)]);
}

#[test]
fn an_exact_tie_goes_to_the_lowest_row_then_the_lowest_column() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 3, 16);
    review(&mut app);
    // Three Workers, three claims in one review, each counting for the next.
    assert_eq!(
        gained(&app, SwarmId::PLAYER, &held),
        vec![cell(0, -1), cell(-1, 0), cell(1, 0)]
    );
}

#[test]
fn a_cell_claimed_in_a_review_gets_its_plan_in_that_review() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    review(&mut app);
    let planned = app
        .world_mut()
        .query::<(&PlannedStructure, &Transform)>()
        .iter(app.world())
        .filter(|(plan, _)| plan.kind == PlannedKind::Filament)
        .map(|(_, transform)| world_to_cell(transform.translation.truncate()))
        .collect::<Vec<_>>();
    assert!(
        planned.contains(&cell(0, -1)),
        "the Filament plan stands in the claimed cell: {planned:?}"
    );
}

#[test]
fn nothing_is_claimed_while_a_growing_cell_remains() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 3, 16);
    // A claim of the player's own beside the ground is a Growing Cell.
    common::claim_cells(&mut app, SwarmId::PLAYER, [cell(1, 0)]);
    review(&mut app);
    assert_eq!(
        gained(&app, SwarmId::PLAYER, &held),
        vec![cell(1, 0)],
        "only the claim the controller made"
    );
}

#[test]
fn with_no_idle_worker_nothing_is_claimed() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 0, 16);
    review(&mut app);
    assert!(gained(&app, SwarmId::PLAYER, &held).is_empty());
    assert_eq!(
        app.world()
            .resource::<AutomaticClaims>()
            .made(SwarmId::PLAYER),
        0
    );
}

#[test]
fn a_cell_another_swarm_holds_is_never_claimed_and_a_claim_on_it_stops_nothing() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(4_000.0), &[]);
    common::claim_cells(&mut app, OPPONENT, [cell(0, -1)]);
    common::hold_cells(&mut app, opponent, &[cell(0, -1)]);
    // The player claims the opponent's cell too: it is no Growing Cell.
    common::claim_cells(&mut app, SwarmId::PLAYER, [cell(0, -1)]);
    review(&mut app);
    let gained = gained(&app, SwarmId::PLAYER, &[cell(0, 0), cell(0, -1)]);
    assert_eq!(
        gained,
        vec![cell(-1, 0)],
        "the cell the opponent holds is skipped"
    );
}

#[test]
fn a_released_cell_is_not_claimed_again_until_the_controller_claims_it_or_another_swarm_has_held_it()
 {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    // The controller released every cell beside the ground.
    let beside = [cell(0, -1), cell(-1, 0), cell(1, 0), cell(0, 1)];
    {
        let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
        for cell in beside {
            grid.claim(cell, SwarmId::PLAYER);
            grid.release(cell, SwarmId::PLAYER);
        }
    }
    review(&mut app);
    assert!(gained(&app, SwarmId::PLAYER, &held).is_empty());

    // The controller claims one again and releases it: refused again.
    {
        let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
        grid.claim(cell(0, -1), SwarmId::PLAYER);
        grid.release(cell(0, -1), SwarmId::PLAYER);
    }
    review(&mut app);
    assert!(gained(&app, SwarmId::PLAYER, &held).is_empty());

    // Another swarm comes to hold it, and then loses it.
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(4_000.0), &[]);
    common::claim_cells(&mut app, OPPONENT, [cell(0, -1)]);
    let wire = common::hold_cells(&mut app, opponent, &[cell(0, -1)]);
    review(&mut app);
    for piece in wire.filaments.into_values().flatten() {
        app.world_mut().despawn(piece);
    }
    review(&mut app);
    assert_eq!(
        gained(&app, SwarmId::PLAYER, &held),
        vec![cell(0, -1)],
        "held by another swarm since, only that cell is claimed again"
    );
}

#[test]
fn an_automatic_claim_is_served_in_claim_order_and_can_be_released() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    let earlier = cell(3, 3);
    common::claim_cells(&mut app, SwarmId::PLAYER, [earlier]);
    // The earlier claim is out of reach of the ground: no Growing Cell.
    review(&mut app);
    let auto = gained(&app, SwarmId::PLAYER, &[cell(0, 0), earlier])
        .pop()
        .expect("an Automatic Claim was made");
    let later = cell(-3, -3);
    common::claim_cells(&mut app, SwarmId::PLAYER, [later]);
    let grid = app.world().resource::<ClaimGrid>();
    let order = |cell| grid.claim_order(SwarmId::PLAYER, cell).unwrap();
    assert!(
        order(earlier) < order(later) && order(later) < order(auto),
        "the controller's claims are served before the swarm's own, oldest first"
    );

    // It is an ordinary claim: releasing it removes it and it stays released.
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(auto, SwarmId::PLAYER);
    review(&mut app);
    assert!(!claimed(&app, SwarmId::PLAYER).contains(&auto));
}

#[test]
fn the_claims_made_are_counted_per_swarm() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 2, 16);
    review(&mut app);
    let counts = app.world().resource::<AutomaticClaims>();
    assert_eq!(counts.made(SwarmId::PLAYER), 2);
    assert_eq!(counts.made(OPPONENT), 0);
}

/// The cells of the Filament plans made, in the order they were made.
#[derive(Resource, Default)]
struct PlanLog(Vec<IVec2>);

fn log_plan(
    added: On<Add, PlannedStructure>,
    plans: Query<(&PlannedStructure, &Transform)>,
    mut log: ResMut<PlanLog>,
) {
    let (plan, transform) = plans.get(added.entity).unwrap();
    if plan.kind == PlannedKind::Filament {
        log.0.push(world_to_cell(transform.translation.truncate()));
    }
}

#[test]
fn claims_made_in_one_review_are_planned_in_the_order_they_were_chosen() {
    // A U of ground: the notch (1, 1) touches three own cells and is chosen
    // first, then (0, -1), which row order puts first.
    let held = [cell(0, 0), cell(1, 0), cell(2, 0), cell(0, 1), cell(2, 1)];
    let (mut app, _) = swarm_on(&held, 2, 16);
    app.init_resource::<PlanLog>().add_observer(log_plan);
    review(&mut app);
    let grid = app.world().resource::<ClaimGrid>();
    let order = |cell| grid.claim_order(SwarmId::PLAYER, cell).unwrap();
    assert!(
        order(self::cell(1, 1)) < order(self::cell(0, -1)),
        "the grid makes the notch the older claim"
    );
    let planned = &app.world().resource::<PlanLog>().0;
    let first = |wanted| planned.iter().position(|&cell| cell == wanted);
    assert!(
        first(cell(1, 1)).expect("the notch is planned")
            < first(cell(0, -1)).expect("so is the other"),
        "the older claim is served first: {planned:?}"
    );
}

#[test]
fn busy_workers_are_not_idle() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    let far = Vec2::new(-3_000.0, -3_000.0);
    let target = app.world_mut().spawn_empty().id();
    // Gathering within the quota, carrying, on upkeep, on a wire job, and a
    // gatherer that only carries the marker of a spare trip.
    let busy = [
        common::spawn_worker_at(&mut app, far),
        common::spawn_worker_at(&mut app, far),
        common::spawn_worker_at(&mut app, far),
        common::spawn_worker_at(&mut app, far),
        common::spawn_worker_at(&mut app, far),
    ];
    // The workers stand on one spot and only the one with the lowest simulation identity is not
    // held back there, so it is the one a job that stays valid: a spare gatherer. The others keep
    // their jobs while they wait.
    let world = app.world_mut();
    world.entity_mut(busy[0]).insert((
        Commitment::Working,
        SpareGathering,
        Cargo::empty(ResourceKind::Minerals),
    ));
    world
        .entity_mut(busy[1])
        .insert(GatherAssignment::new(cell(5, 5), target));
    world.entity_mut(busy[2]).insert((
        Commitment::Carrying,
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 5,
        },
    ));
    world.entity_mut(busy[3]).insert(MaintenanceAssignment {
        cell: cell(5, 5),
        target,
    });
    world.entity_mut(busy[4]).insert(PlannedStructureClaim {
        cell: cell(5, 5),
        target,
    });
    review(&mut app);
    assert_eq!(
        gained(&app, SwarmId::PLAYER, &held).len(),
        1,
        "only the one idle Worker claims"
    );
    assert_eq!(
        app.world()
            .resource::<AutomaticClaims>()
            .idle_workers(SwarmId::PLAYER),
        1
    );
}

#[test]
fn another_swarms_growing_cell_does_not_stop_this_swarm_claiming() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(4_000.0), &[]);
    let theirs = [cell(6, 6)];
    common::claim_cells(&mut app, OPPONENT, theirs);
    common::hold_cells(&mut app, opponent, &theirs);
    // Their own claim beside their ground is their Growing Cell.
    common::claim_cells(&mut app, OPPONENT, [cell(7, 6)]);
    review(&mut app);
    assert_eq!(gained(&app, SwarmId::PLAYER, &held).len(), 1);
}

#[test]
fn a_pending_cell_nothing_can_grow_into_does_not_stop_automatic_claims() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    // The player's claim beside the ground is filled with rock, so no free
    // navigation cell is in it and no swarm holds it.
    let pending = cell(1, 0);
    common::claim_cells(&mut app, SwarmId::PLAYER, [pending]);
    common::spawn_rock_rectangle(
        &mut app,
        common::cell_world_center(pending),
        Vec2::splat(300.0),
    );
    review(&mut app);
    assert_eq!(
        gained(&app, SwarmId::PLAYER, &[cell(0, 0), pending]).len(),
        1,
        "a cell nothing can grow into is no Growing Cell"
    );
}

#[test]
fn a_release_through_a_controllers_path_refuses_the_cell() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 1, 16);
    let reachability = SwarmReachabilityMap::new(
        app.world().resource::<ClaimGrid>(),
        [],
        [(SwarmId::PLAYER, common::cell_world_center(cell(0, 0)))],
    )
    .unwrap();
    let released = cell(0, -1);
    {
        let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
        for action in [ClaimAction::Claim, ClaimAction::Release] {
            apply_reachable_claim(&mut grid, &reachability, SwarmId::PLAYER, released, action)
                .unwrap();
        }
    }
    review(&mut app);
    assert_eq!(
        gained(&app, SwarmId::PLAYER, &held),
        vec![cell(-1, 0)],
        "the released cell is the lowest row, and is left alone"
    );
}

#[test]
fn a_claim_an_attack_made_is_grown_into_first_and_the_controllers_before_the_automatic_claims() {
    // Six held cells in a row, ten Automatic Claims beside them, then a claim
    // by the controller and one by an Attack that won, both made later.
    let held = (0..6).map(|x| cell(x, 0)).collect::<Vec<_>>();
    let (mut app, _) = swarm_on(&held, 0, 16);
    app.init_resource::<PlanLog>().add_observer(log_plan);
    let automatic = (0..6)
        .map(|x| cell(x, 1))
        .chain((0..4).map(|x| cell(x, -1)))
        .collect::<Vec<_>>();
    let (by_hand, by_attack) = (cell(4, -1), cell(5, -1));
    {
        let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
        for &cell in &automatic {
            grid.claim_as(cell, SwarmId::PLAYER, ClaimClass::Automatic);
        }
        grid.claim(by_hand, SwarmId::PLAYER);
        grid.claim_as(by_attack, SwarmId::PLAYER, ClaimClass::Attack);
    }
    review(&mut app);
    let planned = app.world().resource::<PlanLog>().0.clone();
    let at = |wanted: IVec2| {
        planned
            .iter()
            .position(|&cell| cell == wanted)
            .unwrap_or_else(|| panic!("{wanted} is planned: {planned:?}"))
    };
    assert!(at(by_attack) < at(by_hand), "{planned:?}");
    assert!(
        automatic.iter().all(|&cell| at(by_hand) < at(cell)),
        "{planned:?}"
    );
    assert!(
        at(automatic[0]) < at(automatic[9]),
        "oldest first within the class: {planned:?}"
    );
}

#[test]
fn a_claim_keeps_its_class_and_the_controller_claiming_an_automatic_claim_makes_it_its_own() {
    let mut grid = ClaimGrid::new(8, 8);
    let (first, second) = (cell(0, 0), cell(1, 0));
    grid.claim_as(first, SwarmId::PLAYER, ClaimClass::Automatic);
    grid.claim_as(second, SwarmId::PLAYER, ClaimClass::Automatic);
    assert_eq!(
        grid.claim_class(SwarmId::PLAYER, first),
        Some(ClaimClass::Automatic)
    );
    grid.claim(first, SwarmId::PLAYER);
    assert_eq!(
        grid.claim_class(SwarmId::PLAYER, first),
        Some(ClaimClass::Controller)
    );
    // Claiming again by the swarm itself changes nothing, and neither does an
    // Attack's claim on the controller's.
    grid.claim_as(first, SwarmId::PLAYER, ClaimClass::Automatic);
    grid.claim_as(first, SwarmId::PLAYER, ClaimClass::Attack);
    assert_eq!(
        grid.claim_class(SwarmId::PLAYER, first),
        Some(ClaimClass::Controller)
    );
    // An Attack's claim on an Automatic Claim makes it the Attack's, in its place.
    grid.claim_as(second, SwarmId::PLAYER, ClaimClass::Attack);
    let order = |cell| grid.claim_order(SwarmId::PLAYER, cell).unwrap();
    assert!(order(second) < order(first));
}

#[test]
fn a_claim_of_any_class_is_withdrawn_when_another_swarm_comes_to_hold_its_cell() {
    let held = [cell(0, 0)];
    let (mut app, _) = swarm_on(&held, 0, 16);
    let theirs = [cell(3, 5), cell(4, 5), cell(5, 5)];
    {
        let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
        grid.claim_as(theirs[0], SwarmId::PLAYER, ClaimClass::Automatic);
        grid.claim_as(theirs[1], SwarmId::PLAYER, ClaimClass::Controller);
        grid.claim_as(theirs[2], SwarmId::PLAYER, ClaimClass::Attack);
    }
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(4_000.0), &[]);
    common::claim_cells(&mut app, OPPONENT, theirs);
    common::hold_cells(&mut app, opponent, &theirs);
    review(&mut app);
    let grid = app.world().resource::<ClaimGrid>();
    for cell in theirs {
        assert!(!grid.is_claimed_by(cell, SwarmId::PLAYER), "{cell}");
        assert!(grid.is_claimed_by(cell, OPPONENT), "their own claim stands");
        assert!(
            !grid.is_refused(cell, SwarmId::PLAYER),
            "nothing is refused to the swarm's Automatic Claims: it may want {cell} back"
        );
    }
}
