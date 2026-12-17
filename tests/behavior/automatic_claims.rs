//! Automatic Claims: a swarm with no Growing Cell claims the clear cell that
//! touches its own ground on most edges, once for each idle Worker.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        AutomaticClaims, HeldGroundPlugin, MaintenancePlugin, PlannedKind, PlannedStructure,
        SwarmId, configure_structure_lifecycle, world_to_cell,
    },
    navigation::Obstacle,
    reachability::SwarmReachabilityMap,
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
    assert!(order(earlier) < order(auto) && order(auto) < order(later));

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
