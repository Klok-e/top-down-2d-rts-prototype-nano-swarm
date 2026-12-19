//! Blocked claims: a claim of the controller's that wire cannot reach from
//! live ground through the swarm's own cells is told from one that only waits
//! for the claims before it, and the swarm's Automatic Claims go first to the
//! cells that open a way to it.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    claim::{ClaimClass, ClaimGrid},
    nanobot::{
        BlockedReason, GrowingCells, HeldGround, HeldGroundPlugin, MaintenancePlugin,
        PendingClaims, SwarmId, configure_structure_lifecycle,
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

fn blocked(app: &App) -> Vec<IVec2> {
    app.world()
        .resource::<PendingClaims>()
        .blocked(PLAYER)
        .iter()
        .map(|claim| claim.cell)
        .collect()
}

fn reasons(app: &App) -> Vec<(IVec2, BlockedReason)> {
    app.world()
        .resource::<PendingClaims>()
        .blocked(PLAYER)
        .iter()
        .map(|claim| (claim.cell, claim.reason))
        .collect()
}

/// The cells the swarm claimed for itself, oldest first.
fn automatic(app: &App) -> Vec<IVec2> {
    let grid = app.world().resource::<ClaimGrid>();
    let mut cells = grid
        .claimed_by(PLAYER)
        .filter(|&cell| grid.claim_class(PLAYER, cell) == Some(ClaimClass::Automatic))
        .collect::<Vec<_>>();
    cells.sort_by_key(|&cell| grid.claim_age(PLAYER, cell));
    cells
}

/// Ground of five cells with a notch at (-1, 1), which touches three of them:
/// what the swarm claims first when it claims for itself alone.
const NOTCHED: [IVec2; 5] = [
    IVec2::new(0, 0),
    IVec2::new(0, 1),
    IVec2::new(-1, 0),
    IVec2::new(-2, 0),
    IVec2::new(-2, 1),
];
const NOTCH: IVec2 = IVec2::new(-1, 1);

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

#[test]
fn the_swarm_first_claims_the_cell_that_opens_a_side_way_to_a_blocked_claim_which_then_grows() {
    let (mut app, swarm) = swarm_on(&NOTCHED, 1);
    close_edge(&mut app, cell(0, 0), cell(1, 0));
    common::claim_cells(&mut app, PLAYER, [cell(1, 0)]);
    review(&mut app);
    assert_eq!(automatic(&app), [cell(1, 1)], "the way in, not the notch");
    assert_eq!(growing(&app), [cell(1, 1)]);
    common::build_planned_filaments(&mut app, swarm);
    review(&mut app);
    assert_eq!(growing(&app), [cell(1, 0)]);
    assert!(blocked(&app).is_empty());
}

#[test]
fn the_swarm_opens_a_way_to_a_claim_that_touches_its_ground_only_by_a_corner() {
    let (mut app, swarm) = swarm_on(&NOTCHED, 1);
    common::claim_cells(&mut app, PLAYER, [cell(1, 2)]);
    review(&mut app);
    assert_eq!(
        automatic(&app),
        [cell(1, 1)],
        "of the two cells beside both, which cost the same, the lower row"
    );
    common::build_planned_filaments(&mut app, swarm);
    review(&mut app);
    assert_eq!(growing(&app), [cell(1, 2)]);
}

#[test]
fn a_way_is_claimed_a_cell_at_a_time_and_the_other_idle_workers_claim_elsewhere() {
    let (mut app, swarm) = swarm_on(&NOTCHED, 2);
    common::claim_cells(&mut app, PLAYER, [cell(3, 0)]);
    review(&mut app);
    assert_eq!(automatic(&app), [cell(1, 0), NOTCH]);
    assert_eq!(blocked(&app), [cell(3, 0)]);
    common::build_planned_filaments(&mut app, swarm);
    review(&mut app);
    assert_eq!(automatic(&app)[2], cell(2, 0));
    common::build_planned_filaments(&mut app, swarm);
    review(&mut app);
    assert_eq!(growing(&app), [cell(3, 0)]);
}

#[test]
fn claims_blocked_apart_from_one_another_each_get_their_next_cell_before_any_claim_elsewhere() {
    let (mut app, _) = swarm_on(&NOTCHED, 3);
    common::claim_cells(&mut app, PLAYER, [cell(3, 0), cell(0, 3), cell(0, 4)]);
    review(&mut app);
    assert_eq!(automatic(&app), [cell(0, 2), cell(1, 0), NOTCH]);
}

#[test]
fn the_way_to_the_nearest_blocked_claim_is_opened_first() {
    let (mut app, _) = swarm_on(&[cell(0, 0)], 1);
    common::claim_cells(&mut app, PLAYER, [cell(0, -4), cell(3, 0)]);
    review(&mut app);
    assert_eq!(automatic(&app), [cell(1, 0)]);
}

#[test]
fn a_claim_walled_in_by_rock_stays_blocked_and_the_swarm_claims_elsewhere() {
    let (mut app, _) = swarm_on(&NOTCHED, 1);
    let walled = cell(1, 0);
    for beside in [cell(0, 0), cell(2, 0), cell(1, 1), cell(1, -1)] {
        close_edge(&mut app, walled, beside);
    }
    common::claim_cells(&mut app, PLAYER, [walled]);
    review(&mut app);
    assert_eq!(reasons(&app), [(walled, BlockedReason::WalledIn)]);
    assert_eq!(automatic(&app), [NOTCH], "nothing is claimed for it");
}

#[test]
fn a_claim_whose_only_way_is_a_released_cell_stays_blocked_and_the_cell_is_not_claimed() {
    let (mut app, swarm) = swarm_on(&NOTCHED, 1);
    let (claim, way) = (cell(1, 0), cell(1, 1));
    for beside in [cell(0, 0), cell(2, 0), cell(1, -1)] {
        close_edge(&mut app, claim, beside);
    }
    common::claim_cells(&mut app, PLAYER, [claim, way]);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(way, PLAYER);
    review(&mut app);
    assert_eq!(reasons(&app), [(claim, BlockedReason::WayReleased)]);
    assert_eq!(automatic(&app), [NOTCH]);
    common::build_planned_filaments(&mut app, swarm);
    review(&mut app);
    assert!(!automatic(&app).contains(&way), "the refusal stands");
    assert_eq!(blocked(&app), [claim]);

    // Claimed again by the controller, the way is open.
    common::claim_cells(&mut app, PLAYER, [way]);
    review(&mut app);
    assert!(growing(&app).contains(&way));
    assert_eq!(waiting(&app), [claim]);
}

#[test]
fn a_claim_whose_only_way_is_a_held_cell_the_controller_released_says_so_while_its_wire_withers() {
    let way = cell(1, 1);
    let held = NOTCHED.into_iter().chain([way]).collect::<Vec<_>>();
    let (mut app, _) = swarm_on(&held, 1);
    let claim = cell(1, 0);
    for beside in [cell(0, 0), cell(2, 0), cell(1, -1)] {
        close_edge(&mut app, claim, beside);
    }
    common::claim_cells(&mut app, PLAYER, [claim]);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(way, PLAYER);
    review(&mut app);
    assert!(app.world().resource::<HeldGround>().is_held_by(way, PLAYER));
    assert_eq!(reasons(&app), [(claim, BlockedReason::WayReleased)]);
}

#[test]
fn forty_scattered_blocked_claims_all_get_their_way_opened_over_time() {
    let (mut app, swarm) = swarm_on(&[cell(0, 0)], 40);
    let scattered = (-5..=5)
        .flat_map(|y| (-5..=5).map(move |x| cell(x, y)))
        .filter(|at| (at.x + at.y) % 2 == 0 && *at != cell(0, 0))
        .take(40)
        .collect::<Vec<_>>();
    common::claim_cells(&mut app, PLAYER, scattered.iter().copied());
    review(&mut app);
    assert_eq!(blocked(&app).len() + waiting(&app).len(), 40);
    for _ in 0..20 {
        common::build_planned_filaments(&mut app, swarm);
        review(&mut app);
    }
    let ground = app.world().resource::<HeldGround>();
    for claim in scattered {
        assert!(ground.is_held_by(claim, PLAYER), "{claim} is reached");
    }
}

#[test]
fn a_claim_enclosed_by_another_swarms_ground_gets_no_way() {
    let (mut app, _) = swarm_on(&NOTCHED, 1);
    let claim = cell(4, 4);
    let around = [
        cell(3, 4),
        cell(3, 5),
        cell(4, 5),
        cell(5, 5),
        cell(5, 4),
        cell(5, 3),
        cell(4, 3),
    ];
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(4_000.0), &[]);
    common::claim_cells(&mut app, SwarmId(1), around);
    common::hold_cells(&mut app, opponent, &around);
    common::claim_cells(&mut app, PLAYER, [claim]);
    review(&mut app);
    assert_eq!(reasons(&app), [(claim, BlockedReason::WalledIn)]);
    assert_eq!(automatic(&app), [NOTCH]);
}

#[test]
fn no_way_is_claimed_while_the_swarm_has_a_growing_cell_or_no_idle_worker() {
    let (mut app, _) = swarm_on(&NOTCHED, 1);
    common::claim_cells(&mut app, PLAYER, [cell(1, 2), NOTCH]);
    review(&mut app);
    assert!(automatic(&app).is_empty(), "the notch is growing");
    assert_eq!(reasons(&app), [(cell(1, 2), BlockedReason::NoWay)]);

    let (mut app, _) = swarm_on(&NOTCHED, 0);
    common::claim_cells(&mut app, PLAYER, [cell(1, 2)]);
    review(&mut app);
    assert!(automatic(&app).is_empty());
}
