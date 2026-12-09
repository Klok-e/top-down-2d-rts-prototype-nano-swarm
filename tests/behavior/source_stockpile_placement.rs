//! Integration tests for issue #24: Source Stockpile placement rules.
//!
//! The placement rules are:
//!   1. Candidate placements are generated around the deposit
//!      at a configured Source Stockpile distance.
//!   2. Placement uses deterministic jitter that is stable
//!      across ticks.
//!   3. Candidate centers must be inside the owning swarm's
//!      Gather Zone.
//!   4. Candidates overlapping existing structures are
//!      rejected.
//!   5. Candidates overlapping Planned Structures are rejected.
//!   6. Candidate rejection includes padding between footprints.
//!   7. Candidate scoring prefers the haul/base/Build Zone
//!      direction when available.
//!   8. If no valid candidate exists, no Planned Source
//!      Stockpile is created.
//!   9. Candidates leave every Work Position of each deposit
//!      open.
//!
//! The pure-helper contracts (ring generation, jitter stability,
//! zone containment, overlap rejection, padding, haul-direction
//! bias) are covered by the unit tests in
//! `src/nanobot/placement.rs`. The integration tests below
//! verify the demand system runs the algorithm correctly and
//! observes the "no overlapping fallback" half of the contract
//! when the algorithm returns None.

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        GatherAssignment, OwnerSwarm, PlannedKind, PlannedStructure, SOURCE_STOCKPILE_PADDING,
        STOP_THRESHOLD, SwarmId, completed_visual_color, source_stockpile_ring_radius,
    },
    navigation::{BODY_RADIUS, Obstacle},
    resources::{ResourceKind, Stockpile, StockpileRole},
    scenario::STARTING_WORK_RADIUS,
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

/// Bounded real-time wait for the demand pipeline to settle at 60 Hz.
const DEMAND_TICK_BUDGET: u32 = 600;
/// Shipped construction work plus bounded allocation and travel time.
fn plan_completion_tick_budget() -> u32 {
    Tuning::default().construction.work_ticks + 600
}

fn build_app() -> App {
    common::sim_app_with_gather_planned()
}

fn paint_gather(app: &mut App, cell: IVec2) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    assert!(grid.paint(cell, IntentKind::Gather, SwarmId::PLAYER));
}

fn paint_build(app: &mut App, cell: IVec2) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    assert!(grid.paint(cell, IntentKind::Build, SwarmId::PLAYER));
}

fn spawn_swarm_and_worker(app: &mut App, worker_pos: Vec2) -> (Entity, Entity) {
    let swarm = common::spawn_swarm_at(app, worker_pos);
    let worker = common::spawn_worker_at(app, worker_pos);
    (swarm, worker)
}

/// World position of the planned Source Stockpile, if one
/// exists. Returns `None` when the demand system did not plan
/// (which is the "no valid candidate" half of the contract).
fn planned_source_stockpile_position(app: &mut App) -> Option<Vec2> {
    let world = app.world_mut();
    world
        .query::<(&PlannedStructure, &Transform)>()
        .iter(world)
        .find(|(p, _)| p.kind == PlannedKind::SourceStockpile)
        .map(|(_, t)| t.translation.truncate())
}

#[test]
fn candidate_placements_lie_on_the_configured_ring() {
    // Acceptance: "Candidate placements are generated around
    // the deposit at the configured Source Stockpile
    // distance." Every viable candidate (and therefore the
    // chosen one) sits on the placement ring at
    // [`source_stockpile_ring_radius`] from the
    // deposit, plus a deterministic jitter of up to
    // [`SOURCE_STOCKPILE_JITTER_AMPLITUDE`].
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    paint_gather(&mut app, cell);
    let deposit_pos = common::cell_world_center(cell);
    let (_swarm, _worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -100.0));
    let _deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );

    for _ in 0..DEMAND_TICK_BUDGET {
        app.update();
        if planned_source_stockpile_position(&mut app).is_some() {
            break;
        }
    }

    let pos = planned_source_stockpile_position(&mut app)
        .expect("Planned Source Stockpile must be created for a gather-overlapped deposit");
    let min = pos - Vec2::splat(36.0);
    assert!((min / 72.0 - (min / 72.0).round()).length() < 0.001);
    assert!(min.min_element() >= 0.0 && (min + Vec2::splat(72.0)).max_element() <= 512.0);
    let distance = (pos - deposit_pos).length();
    let ring = source_stockpile_ring_radius(32.0);
    let spread = common::farthest_source_stockpile_distance(32.0) - ring;
    let (min_d, max_d) = (ring - spread, ring + spread);
    assert!(
        (min_d..=max_d).contains(&distance),
        "planned position must be near the placement ring after jitter and whole-cell snapping; \
         got distance={distance}, expected in [{min_d}, {max_d}]"
    );
}

#[test]
fn placement_jitter_is_stable_across_ticks() {
    // Acceptance: "Placement uses deterministic jitter that
    // is stable across ticks." Two demand runs with the same
    // swarm state produce the same planned position. We
    // model the "later tick" by removing the planned
    // structure (without changing the swarm) and re-running
    // the demand system; the new plan lands at the same
    // position.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    paint_gather(&mut app, cell);
    let deposit_pos = common::cell_world_center(cell);
    let (_swarm, _worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -100.0));
    let _deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );

    for _ in 0..DEMAND_TICK_BUDGET {
        app.update();
        if planned_source_stockpile_position(&mut app).is_some() {
            break;
        }
    }
    let pos_first = planned_source_stockpile_position(&mut app)
        .expect("first planning pass must produce a Planned Source Stockpile");

    // Remove the planned structure and re-run. The new
    // pass sees the same deposit, gather cell, and obstacle
    // list, so the chosen position must match.
    {
        let world = app.world_mut();
        let mut q = world.query::<(Entity, &PlannedStructure)>();
        let to_remove: Vec<Entity> = q
            .iter(world)
            .filter(|(_, p)| p.kind == PlannedKind::SourceStockpile)
            .map(|(e, _)| e)
            .collect();
        for e in to_remove {
            world.despawn(e);
        }
    }

    for _ in 0..DEMAND_TICK_BUDGET {
        app.update();
        if planned_source_stockpile_position(&mut app).is_some() {
            break;
        }
    }
    let pos_second = planned_source_stockpile_position(&mut app)
        .expect("second planning pass must produce a Planned Source Stockpile");

    assert_eq!(
        pos_first, pos_second,
        "placement must be a pure function of the swarm state, not the tick counter"
    );
}

#[test]
fn candidates_outside_the_gather_zone_are_rejected() {
    // Acceptance: "Candidate centers must be inside the
    // owning swarm's Gather Zone." The deposit lives in a
    // Gather-painted cell, but the swarm's only Gather
    // paint is on a different cell. The ring candidates
    // around the deposit land in the deposit's cell, which
    // is not in the gather list, so every candidate is
    // rejected and no planned structure emerges.
    //
    // The test inserts a [`GatherAssignment`] by hand so the
    // demand system actually processes the deposit; otherwise
    // the assignment system would route the worker to the
    // (empty) gather cell and the demand system would never
    // see the deposit.
    let mut app = build_app();
    let deposit_cell = IVec2::new(0, 0);
    // Use an in-bounds gather cell at (-2, 0). The ring
    // candidates around the deposit stay in the deposit's
    // cell (0, 0), which is not in the gather list.
    let gather_cell = IVec2::new(-2, 0);
    paint_gather(&mut app, gather_cell);
    let deposit_pos = common::cell_world_center(deposit_cell);
    let (_swarm, worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -100.0));
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    app.world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(gather_cell, deposit));

    for _ in 0..DEMAND_TICK_BUDGET {
        app.update();
    }

    let planned_count = {
        let world = app.world_mut();
        world
            .query::<&PlannedStructure>()
            .iter(world)
            .filter(|p| p.kind == PlannedKind::SourceStockpile)
            .count()
    };
    assert_eq!(
        planned_count, 0,
        "no Planned Source Stockpile must be created when no candidate is in the gather zone"
    );
}

#[test]
fn haul_direction_bias_picks_aligned_candidate() {
    // Acceptance: "Candidate scoring prefers the
    // haul/base/Build Zone direction when available." A
    // Build-painted cell east of the deposit makes "east"
    // the preferred haul direction, and the algorithm picks
    // the angle-0 (east) candidate.
    //
    // This test uses `sim_app_with_gather` (without the
    // PlannedStructurePlugin) so painting a Build cell
    // does not also auto-spawn a Planned Structure at the
    // Build cell's center -- the demand system is the only
    // source of the planned structure under test, so the
    // chosen position unambiguously reflects the haul-
    // direction bias.
    let mut app = common::sim_app_with_gather();
    let cell = IVec2::new(0, 0);
    paint_gather(&mut app, cell);
    let deposit_pos = common::cell_world_center(cell);
    // The Build cell is two cells east of the deposit so
    // the haul direction is unambiguously east.
    let build_cell = IVec2::new(2, 0);
    paint_build(&mut app, build_cell);
    let (_swarm, _worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -100.0));
    let _deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );

    for _ in 0..DEMAND_TICK_BUDGET {
        app.update();
    }

    let pos = planned_source_stockpile_position(&mut app)
        .expect("Planned Source Stockpile must be created");
    let offset = pos - deposit_pos;
    // The east candidate's x offset is the ring radius;
    // the algorithm must pick a position with a positive
    // (eastward) x offset, and its magnitude must be near
    // the ring radius (within jitter).
    assert!(
        offset.x > 0.0,
        "haul direction east must pick an eastward candidate; got offset={offset:?}"
    );
    let expected_mag = source_stockpile_ring_radius(32.0);
    let spread = common::farthest_source_stockpile_distance(32.0) - expected_mag;
    let actual_mag = offset.length();
    assert!(
        (actual_mag - expected_mag).abs() <= spread,
        "chosen position must be near the ring after jitter and whole-cell snapping; got magnitude={actual_mag}, \
         expected near {expected_mag}"
    );
}

#[test]
fn no_planned_source_stockpile_when_gather_cell_is_wrong() {
    // Acceptance: "If no valid candidate exists, no
    // Planned Source Stockpile is created." The demand
    // system calls the placement algorithm with the swarm's
    // Gather cells; when the deposit is not in any gather
    // cell, the algorithm rejects every candidate and
    // returns None. The demand system must not spawn a
    // planned structure as a fallback.
    //
    // This test uses `sim_app_with_gather` to avoid the
    // auto-creation of planned structures in Build cells,
    // so the only planned structure (if any) is the one
    // the demand system tries to plan.
    //
    // The test inserts a [`GatherAssignment`] by hand so the
    // demand system actually processes the deposit; otherwise
    // the assignment system would route the worker to the
    // (empty) gather cell and the demand system would never
    // see the deposit.
    let mut app = common::sim_app_with_gather();
    let deposit_cell = IVec2::new(0, 0);
    let gather_cell = IVec2::new(-2, 0);
    paint_gather(&mut app, gather_cell);
    let deposit_pos = common::cell_world_center(deposit_cell);
    let (_swarm, worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -100.0));
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    app.world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(gather_cell, deposit));

    for _ in 0..5 {
        app.update();
    }

    let planned_count = {
        let world = app.world_mut();
        world
            .query::<(&PlannedStructure, &Transform)>()
            .iter(world)
            .filter(|(p, _)| p.kind == PlannedKind::SourceStockpile)
            .count()
    };
    assert_eq!(
        planned_count, 0,
        "no Planned Source Stockpile must be created when placement returns None"
    );
}

#[test]
fn placement_replaces_planned_structure_with_completed_stockpile() {
    // The end-to-end happy path with the new placement:
    // a Planned Source Stockpile is created, a Worker
    // builds it, and the visual flips to the completed
    // color. This pins the "placement still works in the
    // full plan-build-gather-deliver flow" half of the
    // contract.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    paint_gather(&mut app, cell);
    let deposit_pos = common::cell_world_center(cell);
    let (_swarm, _worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -100.0));
    let _deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );

    // Drive long enough for the build to complete and
    // the worker to start gathering. We do not pin a
    // specific number of ticks; we just check the
    // post-build state.
    for _ in 0..plan_completion_tick_budget() {
        app.update();
    }

    let world = app.world_mut();
    let mut q = world.query::<(&Stockpile, &Sprite)>();
    let (_stockpile, sprite) = q
        .iter(world)
        .next()
        .expect("a completed Source Stockpile must exist after the build");
    assert_eq!(
        sprite.color,
        completed_visual_color(),
        "completed visual must be the completed color"
    );
}

#[test]
fn no_floating_planned_source_stockpile_after_demand_satisfied() {
    // Once the build finishes, the demand system must
    // not pile a second Planned Source Stockpile on top
    // of the completed one. The "has any near Source
    // Stockpile" check sees the completed stockpile and
    // the demand system stays quiet.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    paint_gather(&mut app, cell);
    let deposit_pos = common::cell_world_center(cell);
    let (_swarm, _worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -100.0));
    let _deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );

    // Drive long enough for the build to finish.
    for _ in 0..plan_completion_tick_budget() {
        app.update();
    }

    let world = app.world_mut();
    let planned_count = world
        .query::<&PlannedStructure>()
        .iter(world)
        .filter(|p| p.kind == PlannedKind::SourceStockpile)
        .count();
    assert_eq!(
        planned_count, 0,
        "no Planned Source Stockpile must remain after the build completes"
    );
    let stockpile_count = world.query::<&Stockpile>().iter(world).count();
    assert_eq!(
        stockpile_count, 1,
        "exactly one completed Source Stockpile must exist after the build"
    );
}

/// Plans Source Stockpiles for `deposit` one after another, each
/// replaced by a full Source so the deposit asks for the next, until
/// no candidate is left. Returns the Sources' transforms.
fn fill_with_full_sources(
    app: &mut App,
    swarm: Entity,
    worker: Entity,
    cell: IVec2,
    deposit: Entity,
) -> Vec<Transform> {
    let mut sources = Vec::new();
    loop {
        if app.world().get::<GatherAssignment>(worker).is_none() {
            app.world_mut()
                .entity_mut(worker)
                .insert(GatherAssignment::new(cell, deposit));
        }
        let mut planned = None;
        for _ in 0..DEMAND_TICK_BUDGET {
            app.update();
            let world = app.world_mut();
            planned = world
                .query::<(Entity, &PlannedStructure, &Transform)>()
                .iter(world)
                .find(|(_, plan, _)| plan.kind == PlannedKind::SourceStockpile)
                .map(|(entity, _, transform)| (entity, *transform));
            if planned.is_some() {
                break;
            }
        }
        let Some((plan, transform)) = planned else {
            return sources;
        };
        app.world_mut().despawn(plan);
        app.world_mut().spawn((
            Stockpile {
                kind: ResourceKind::Minerals,
                amount: 60,
                capacity: 60,
                radius: 32.0,
            },
            StockpileRole::Source,
            OwnerSwarm(swarm),
            transform,
        ));
        sources.push(transform);
        assert!(
            sources.len() <= 8,
            "the placement ring has eight candidates"
        );
    }
}

fn spawn_scenario_deposit(app: &mut App, world_pos: Vec2) -> Entity {
    common::spawn_deposit(
        app,
        common::DepositFixture {
            world_pos,
            amount: 100,
            capacity: 1000,
            radius: STARTING_WORK_RADIUS,
        },
    )
}

fn assert_work_ring_open(deposit_pos: Vec2, sources: &[Transform]) {
    // Work Positions lie between these distances from the deposit's center.
    let nearest = STARTING_WORK_RADIUS + BODY_RADIUS;
    for distance in [nearest, nearest + 2.0 * STOP_THRESHOLD] {
        for degree in 0..360 {
            let position = deposit_pos + Vec2::from_angle((degree as f32).to_radians()) * distance;
            for source in sources {
                assert!(
                    Obstacle::structure(source).admits_body(position),
                    "the Source Stockpile at {} blocks the Work Position at {position}",
                    source.translation
                );
            }
        }
    }
}

#[test]
fn source_stockpiles_leave_every_work_position_open() {
    // Rule 9. Sources planned around a scenario deposit stay
    // clear of the bodies on its Work Positions, and the
    // deposit's own Gather cell still holds several.
    let mut app = common::sim_app_with_gather();
    let cell = IVec2::new(0, 0);
    paint_gather(&mut app, cell);
    let deposit_pos = common::cell_world_center(cell);
    let (swarm, worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -200.0));
    let deposit = spawn_scenario_deposit(&mut app, deposit_pos);

    let sources = fill_with_full_sources(&mut app, swarm, worker, cell, deposit);
    assert!(
        sources.len() >= 4,
        "only {} Source Stockpiles fit in the deposit's cell",
        sources.len()
    );
    assert_work_ring_open(deposit_pos, &sources);
}

#[test]
fn source_stockpiles_leave_a_neighbouring_deposits_work_ring_open() {
    // Rule 9 for a second deposit in the same Gather cell: the
    // Sources planned for one deposit stay off the other's Work
    // Positions too.
    let mut app = common::sim_app_with_gather();
    let cell = IVec2::new(0, 0);
    paint_gather(&mut app, cell);
    let deposit_pos = common::cell_world_center(cell);
    let neighbour_pos = deposit_pos + Vec2::new(0.0, 230.0);
    let (swarm, worker) = spawn_swarm_and_worker(&mut app, deposit_pos + Vec2::new(0.0, -200.0));
    let deposit = spawn_scenario_deposit(&mut app, deposit_pos);
    spawn_scenario_deposit(&mut app, neighbour_pos);

    let sources = fill_with_full_sources(&mut app, swarm, worker, cell, deposit);
    assert!(!sources.is_empty(), "the deposit must still get a Source");
    assert_work_ring_open(deposit_pos, &sources);
    assert_work_ring_open(neighbour_pos, &sources);
}

#[test]
fn placement_padding_is_positive() {
    // Pin the tuning assumption: padding must be a
    // positive value, otherwise the rejection threshold
    // degenerates to the no-padding case. A future tuning
    // pass that sets it to 0 would silently break the
    // "padding between footprints" half of the contract.
    const { assert!(SOURCE_STOCKPILE_PADDING > 0.0) };
}
