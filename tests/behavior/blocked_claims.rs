//! Blocked claims: a claim of the controller's that wire cannot reach from
//! live ground through the swarm's own cells is told from one that only waits
//! for the claims before it.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    claim::{ClaimClass, ClaimGrid},
    nanobot::{
        GrowingCells, HeldGroundPlugin, MaintenancePlugin, PendingClaims, SwarmId,
        configure_structure_lifecycle,
    },
};

#[path = "../common/mod.rs"]
mod common;

const PLAYER: SwarmId = SwarmId::PLAYER;

fn cell(x: i32, y: i32) -> IVec2 {
    IVec2::new(x, y)
}

/// The player holds and claims `cells` through wire, with `workers` idle
/// Workers.
fn swarm_on(cells: &[IVec2], workers: usize) -> (App, Entity) {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(ClaimGrid::new(16, 16))
        .add_plugins((HeldGroundPlugin, MaintenancePlugin));
    configure_structure_lifecycle(&mut app);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::claim_cells(&mut app, PLAYER, cells.iter().copied());
    common::hold_cells(&mut app, swarm, cells);
    for _ in 0..workers {
        common::spawn_worker_at(&mut app, Vec2::new(-3_000.0, -3_000.0));
    }
    (app, swarm)
}

/// Rock along the whole edge that `a` and `b` share, so that no wire crosses
/// it.
fn close_edge(app: &mut App, a: IVec2, b: IVec2) {
    let centre = (common::cell_world_center(a) + common::cell_world_center(b)) / 2.0;
    let half = if a.x == b.x {
        Vec2::new(ZONE_BLOCK_SIZE / 2.0, 40.0)
    } else {
        Vec2::new(40.0, ZONE_BLOCK_SIZE / 2.0)
    };
    common::spawn_rock_rectangle(app, centre, half);
}

fn review(app: &mut App) {
    for _ in 0..12 {
        app.update();
    }
}

fn growing(app: &App) -> &[IVec2] {
    app.world().resource::<GrowingCells>().get(PLAYER)
}

fn waiting(app: &App) -> &[IVec2] {
    app.world().resource::<PendingClaims>().waiting(PLAYER)
}

fn blocked(app: &App) -> &[IVec2] {
    app.world().resource::<PendingClaims>().blocked(PLAYER)
}

#[test]
fn a_claim_whose_edge_with_live_ground_is_closed_by_rock_is_blocked_with_those_behind_it() {
    let (mut app, _) = swarm_on(&[cell(0, 0)], 0);
    close_edge(&mut app, cell(0, 0), cell(1, 0));
    common::claim_cells(&mut app, PLAYER, [cell(1, 0), cell(2, 0)]);
    review(&mut app);
    assert!(growing(&app).is_empty());
    assert_eq!(blocked(&app), [cell(1, 0), cell(2, 0)]);
    assert!(waiting(&app).is_empty());
}

#[test]
fn a_claim_touching_live_ground_only_by_a_corner_is_blocked() {
    let (mut app, _) = swarm_on(&[cell(0, 0)], 0);
    common::claim_cells(&mut app, PLAYER, [cell(1, 1)]);
    review(&mut app);
    assert_eq!(blocked(&app), [cell(1, 1)]);
}

#[test]
fn claims_in_a_chain_behind_one_that_grows_are_waiting() {
    let (mut app, _) = swarm_on(&[cell(0, 0)], 0);
    common::claim_cells(&mut app, PLAYER, (1..=4).map(|x| cell(x, 0)));
    review(&mut app);
    assert_eq!(growing(&app), [cell(1, 0)]);
    assert_eq!(waiting(&app), [cell(2, 0), cell(3, 0), cell(4, 0)]);
    assert!(blocked(&app).is_empty());
}

#[test]
fn a_claim_in_the_chain_that_rock_parts_from_the_one_before_it_is_blocked() {
    let (mut app, _) = swarm_on(&[cell(0, 0)], 0);
    close_edge(&mut app, cell(2, 0), cell(3, 0));
    common::claim_cells(&mut app, PLAYER, (1..=4).map(|x| cell(x, 0)));
    review(&mut app);
    assert_eq!(waiting(&app), [cell(2, 0)]);
    assert_eq!(blocked(&app), [cell(3, 0), cell(4, 0)]);
}

#[test]
fn the_swarms_own_claims_are_neither_waiting_nor_blocked() {
    let (mut app, _) = swarm_on(&[cell(0, 0)], 0);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim_as(cell(1, 1), PLAYER, ClaimClass::Automatic);
    review(&mut app);
    assert!(waiting(&app).is_empty() && blocked(&app).is_empty());
}

#[test]
fn a_claim_stops_being_blocked_when_the_controller_claims_the_way_or_releases_it() {
    let (mut app, _) = swarm_on(&[cell(0, 0)], 0);
    common::claim_cells(&mut app, PLAYER, [cell(1, 1), cell(-1, -1)]);
    review(&mut app);
    assert_eq!(blocked(&app), [cell(-1, -1), cell(1, 1)]);
    common::claim_cells(&mut app, PLAYER, [cell(1, 0)]);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(cell(-1, -1), PLAYER);
    review(&mut app);
    assert_eq!(waiting(&app), [cell(1, 1)]);
    assert!(blocked(&app).is_empty());
}
