//! Integration tests for issue #7: Gather Zones with physical resource pickup.
//!
//! Covers the four behaviors the issue calls out as acceptance criteria:
//! extraction, small-load carrying, depletion persistence, and
//! reactivation. The tests drive a minimal Bevy `App` (no rendering,
//! no zone material) and assert ECS state directly: resource amounts on
//! deposits, worker load components, and IntentGrid layers.
//!
//! Tests are organised as a vertical-slice TDD loop. Each test isolates
//! one behavior so failures point at a single contract:
//!   1. `worker_extracts_one_unit_per_tick_when_at_deposit` -- extraction
//!   2. `worker_fills_small_load_then_head_to_stockpile` -- small load cap
//!   3. `worker_delivers_carry_to_nearest_stockpile` -- physical delivery
//!   4. `gather_intent_persists_after_deposit_depletes` -- persistence
//!   5. `idle_worker_reactivates_when_deposit_refills` -- reactivation
//!   6. `idle_worker_chooses_gather_via_autonomy_scoring` -- scoring wires in
//!   7. `haulers_do_not_extract_directly` -- type-fit gating

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Cargo, Commitment, DirectMovementComponent, ExtractProgress, GatherAssignment, NanobotType,
        ReturningToStockpile, SoftWorkSlots, SwarmId, WorkerLoad, best_candidate,
    },
    resources::{ResourceDeposit, Stockpile},
};

#[path = "../common/mod.rs"]
mod common;

const CELL_SIZE: f32 = ZONE_BLOCK_SIZE;

/// Where these tests put a Source Stockpile by hand, clear of a 32-unit
/// deposit.
const SOURCE_STOCKPILE_OFFSET: Vec2 = Vec2::new(96.0, 0.0);

fn build_app() -> App {
    common::sim_app_with_gather()
}

#[test]
fn arrivals_cannot_start_a_third_worker_on_a_deposit() {
    let mut app = build_app();
    let center = common::cell_world_center(IVec2::ZERO);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: center,
            amount: 1_000,
            capacity: 1_000,
            radius: 32.0,
        },
    );
    common::spawn_stockpile(&mut app, center + Vec2::Y * 180.0, 0, 1000);
    let workers = [Vec2::X, Vec2::NEG_X, Vec2::NEG_Y].map(|side| {
        let worker = common::spawn_worker_at(&mut app, center + side * 68.0);
        app.world_mut()
            .entity_mut(worker)
            .insert(GatherAssignment::new(IVec2::ZERO, deposit));
        worker
    });
    for _ in 0..20 {
        app.update();
    }
    assert_eq!(
        workers
            .iter()
            .filter(|&&worker| app.world().get::<ExtractProgress>(worker).is_some())
            .count(),
        2
    );
}

fn mine_with_three_work_positions() -> (App, Entity, [Vec2; 4]) {
    let mut app = build_app();
    app.world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .deposit_work_positions = 3;
    let center = common::cell_world_center(IVec2::ZERO);
    let owner = common::spawn_swarm_at(&mut app, center);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: center,
            amount: 1_000,
            capacity: 1_000,
            radius: 64.0,
        },
    );
    common::spawn_owned_source(&mut app, owner, center + Vec2::Y * 210.0, 0, 1_000);
    assert!(app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Gather,
        SwarmId::PLAYER,
    ));
    let work_ring = [Vec2::X, Vec2::NEG_X, Vec2::NEG_Y, Vec2::Y].map(|side| center + side * 100.0);
    (app, deposit, work_ring)
}

#[test]
fn three_work_positions_bind_allocation_and_arrival() {
    let (mut app, deposit, positions) = mine_with_three_work_positions();
    let workers = positions.map(|position| common::spawn_worker_at(&mut app, position));
    for _ in 0..60 {
        app.update();
        let world = app.world();
        assert!(
            workers
                .iter()
                .filter(|&&worker| world.get::<GatherAssignment>(worker).is_some())
                .count()
                <= 3,
            "allocation must never give the fourth worker a gather assignment"
        );
    }
    let world = app.world();
    let arrivals = workers.map(|worker| world.get::<ExtractProgress>(worker).is_some());
    assert_eq!(arrivals.iter().filter(|&&arrived| arrived).count(), 3);

    // Bypass allocation for the surplus Worker to check the arrival gate itself.
    let surplus = arrivals.iter().position(|&arrived| !arrived).unwrap();
    let fourth = workers[surplus];
    app.world_mut()
        .entity_mut(fourth)
        .insert(Transform::from_translation(positions[surplus].extend(0.0)))
        .insert(GatherAssignment::new(IVec2::ZERO, deposit));
    for _ in 0..12 {
        app.update();
        assert!(app.world().get::<ExtractProgress>(fourth).is_none());
    }
}

#[test]
fn lowering_work_positions_lets_current_loads_finish_before_admitting_new_workers() {
    let (mut app, deposit, positions) = mine_with_three_work_positions();
    let incumbents = [positions[0], positions[1], positions[2]].map(|position| {
        let worker = common::spawn_worker_at(&mut app, position);
        app.world_mut()
            .entity_mut(worker)
            .insert(GatherAssignment::new(IVec2::ZERO, deposit));
        worker
    });
    for _ in 0..120 {
        app.update();
        if incumbents.iter().all(|&worker| {
            app.world()
                .get::<ExtractProgress>(worker)
                .is_some_and(|progress| progress.collected > 0)
        }) {
            break;
        }
    }
    let world = app.world();
    for worker in incumbents {
        assert!(
            world
                .get::<ExtractProgress>(worker)
                .is_some_and(|progress| progress.collected > 0)
        );
    }
    let carry = world.resource::<Tuning>().logistics.worker_carry_capacity;
    app.world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .deposit_work_positions = 1;
    let newcomer = common::spawn_worker_at(&mut app, positions[3]);
    app.world_mut()
        .entity_mut(newcomer)
        .insert(GatherAssignment::new(IVec2::ZERO, deposit));
    let mut finished = [false; 3];
    let mut admitted_after_drain = false;
    for _ in 0..900 {
        app.update();
        let world = app.world();
        for (index, worker) in incumbents.into_iter().enumerate() {
            finished[index] |= world.get::<ExtractProgress>(worker).is_none()
                && world
                    .get::<Cargo>(worker)
                    .is_some_and(|cargo| cargo.amount == carry);
            if !finished[index] {
                assert!(
                    world.get::<ExtractProgress>(worker).is_some(),
                    "the current load must finish"
                );
            }
        }
        let still_finishing = finished.iter().filter(|&&done| !done).count();
        let extracting = incumbents
            .into_iter()
            .chain([newcomer])
            .filter(|&worker| world.get::<ExtractProgress>(worker).is_some())
            .count();
        assert!(extracting <= still_finishing.max(1));
        admitted_after_drain |= still_finishing == 0 && extracting == 1;
        if admitted_after_drain {
            break;
        }
    }
    assert_eq!(finished, [true; 3]);
    assert!(
        admitted_after_drain,
        "one Worker can gather after the old loads finish"
    );
}

#[test]
fn worker_extracts_one_unit_after_one_material_work_interval() {
    // Tracer bullet: a worker assigned to a deposit and standing on
    // it extracts one mineral per material-work interval, draining the
    // deposit and building an ExtractProgress component.
    //
    // The worker also needs a usable Source Stockpile nearby
    // (issue #23); the test pre-spawns one so the gather arrive
    // system inserts `ExtractProgress` rather than waiting for
    // the demand system to plan a new Source Stockpile.
    let mut app = build_app();
    let deposit_pos = Vec2::new(100.0, 0.0);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 10,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let _stockpile =
        common::spawn_stockpile(&mut app, deposit_pos + SOURCE_STOCKPILE_OFFSET, 0, 1000);
    let worker = common::spawn_worker_at(&mut app, deposit_pos - Vec2::new(68.0, 0.0));

    // Pre-seed a GatherAssignment so the test isolates extraction
    // from the assignment algorithm. The assignment algorithm has its
    // own test below.
    app.world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(IVec2::new(0, 0), deposit));

    for _ in 0..120 {
        app.update();
        if app.world().get::<ExtractProgress>(worker).is_some() {
            break;
        }
    }
    for _ in 0..common::material_pulse_ticks(app.world(), 1) - 1 {
        app.update();
    }
    assert_eq!(
        app.world()
            .entity(deposit)
            .get::<ResourceDeposit>()
            .unwrap()
            .amount,
        10,
        "a partial work interval must not move a mineral"
    );
    app.update();

    let world = app.world();
    let deposit = world.entity(deposit).get::<ResourceDeposit>().unwrap();
    let progress = world
        .entity(worker)
        .get::<ExtractProgress>()
        .expect("worker should start ExtractProgress when at deposit");
    assert_eq!(
        deposit.amount,
        10 - Tuning::default().logistics.worker_extract_per_pulse,
        "deposit loses one unit after a full material-work interval"
    );
    assert_eq!(
        progress.collected,
        Tuning::default().logistics.worker_extract_per_pulse,
        "ExtractProgress records the completed material-work pulse"
    );
}

#[test]
fn worker_fills_small_load_then_head_to_stockpile() {
    // A Worker carries a small load (WORKER_CARRY_CAPACITY units).
    // Once the load is full, the worker must transition to Carrying
    // and head to the nearest stockpile -- not continue extracting
    // past the cap.
    let mut app = build_app();
    let deposit_pos = Vec2::new(100.0, 0.0);
    let stockpile_pos = Vec2::new(200.0, 0.0);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let stockpile = common::spawn_stockpile(&mut app, stockpile_pos, 0, 100);
    let worker = common::spawn_worker_at(&mut app, deposit_pos - Vec2::new(68.0, 0.0));

    app.world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(IVec2::new(0, 0), deposit));

    for _ in 0..1_000 {
        app.update();
        if app.world().get::<ReturningToStockpile>(worker).is_some() {
            break;
        }
    }

    let world = app.world();
    let load = world
        .entity(worker)
        .get::<WorkerLoad>()
        .expect("worker should have a WorkerLoad after the load is full");
    assert_eq!(
        load.amount,
        Tuning::default().logistics.worker_carry_capacity,
        "small load caps at Tuning::default().logistics.worker_carry_capacity"
    );

    // The worker must be heading to the stockpile.
    let returning = world
        .entity(worker)
        .get::<ReturningToStockpile>()
        .expect("full load triggers ReturningToStockpile");
    assert_eq!(
        returning.stockpile, stockpile,
        "worker heads to the nearest stockpile"
    );

    // ExtractProgress is gone; it has been rolled into WorkerLoad.
    assert!(
        world.entity(worker).get::<ExtractProgress>().is_none(),
        "ExtractProgress should be cleared when the load is full"
    );

    // The deposit was drained for at most WORKER_CARRY_CAPACITY units
    // (the cap), not more.
    let deposit = world.entity(deposit).get::<ResourceDeposit>().unwrap();
    assert_eq!(
        deposit.amount,
        100 - Tuning::default().logistics.worker_carry_capacity,
        "deposit loses exactly Tuning::default().logistics.worker_carry_capacity units, no more"
    );
}

#[test]
fn worker_delivers_carry_to_nearest_stockpile() {
    // When the worker reaches the stockpile, the load is dropped
    // into it and the worker becomes idle again -- not stuck in a
    // Carrying state. The dropped amount matches what the worker
    // was carrying.
    let mut app = build_app();
    let deposit_pos = Vec2::new(100.0, 0.0);
    let stockpile_pos = Vec2::new(244.0, 0.0); // Separate footprints, within delivery search radius
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let stockpile = common::spawn_stockpile(&mut app, stockpile_pos, 0, 100);
    let worker = common::spawn_worker_at(&mut app, deposit_pos - Vec2::new(68.0, 0.0));

    app.world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(IVec2::new(0, 0), deposit));

    // Fill the load. MATERIAL_WORK_TICKS_PER_UNIT ticks per mineral at the
    // deposit (no travel), plus one more for the transition.
    for _ in 0..1_000 {
        app.update();
        if app
            .world()
            .entity(worker)
            .get::<ExtractProgress>()
            .is_none()
            && app.world().entity(worker).get::<WorkerLoad>().is_some()
        {
            break;
        }
    }
    // Allow the exterior route around the deposit, and stop at delivery.
    for _ in 0..1_000 {
        app.update();
        if app
            .world()
            .entity(stockpile)
            .get::<Stockpile>()
            .unwrap()
            .amount
            >= Tuning::default().logistics.worker_carry_capacity
        {
            break;
        }
    }

    let world = app.world();
    let stockpile_state = world.entity(stockpile).get::<Stockpile>().unwrap();
    assert!(
        stockpile_state.amount >= Tuning::default().logistics.worker_carry_capacity,
        "stockpile should receive the worker's load; got {}",
        stockpile_state.amount
    );

    // WorkerLoad is removed on successful delivery, not just
    // zeroed.
    assert!(
        world.entity(worker).get::<WorkerLoad>().is_none(),
        "WorkerLoad should be removed after delivery"
    );
    assert!(
        world.entity(worker).get::<ReturningToStockpile>().is_none(),
        "ReturningToStockpile should be removed after delivery"
    );
}

#[test]
fn worker_delivery_reissues_movement_when_timeout_strips_dmc_before_arrival() {
    // Regression: `ProgressChecker` can remove `DirectMovementComponent`
    // when congestion leaves a worker with too little progress for long
    // enough. Delivery must not interpret that as arrival unless the
    // worker is actually on the stockpile footprint. If still outside,
    // it must re-issue movement instead of leaving the worker carrying
    // forever with no movement command.
    let mut app = build_app();
    let worker_pos = Vec2::new(100.0, 0.0);
    let stockpile_pos = Vec2::new(300.0, 0.0);
    let stockpile = common::spawn_stockpile(&mut app, stockpile_pos, 0, 100);
    let worker = common::spawn_worker_at(&mut app, worker_pos);

    app.world_mut().entity_mut(worker).insert((
        WorkerLoad {
            kind: top_down_2d_rts_prototype_nano_swarm::resources::ResourceKind::Minerals,
            amount: Tuning::default().logistics.worker_carry_capacity,
        },
        ReturningToStockpile { stockpile },
    ));

    app.update();

    let dmc = app
        .world()
        .entity(worker)
        .get::<DirectMovementComponent>()
        .expect("worker still outside stockpile should resume movement after DMC timeout");
    assert!((dmc.xy - Vec2::new(232.0, 0.0)).length() < 0.001);
    assert!(
        app.world().entity(worker).get::<WorkerLoad>().is_some(),
        "worker keeps load while resuming delivery"
    );
    assert!(
        app.world()
            .entity(worker)
            .get::<ReturningToStockpile>()
            .is_some(),
        "worker keeps delivery target while resuming movement"
    );
}

#[test]
fn idle_worker_reactivates_when_deposit_refills() {
    // When a deposit is refilled, an idle worker on the same cell
    // must re-engage with the new extraction. The Gather Zone
    // itself was never cleared, so the worker's reactivation is the
    // visible end of the "persist + reactivate" contract.
    let mut app = build_app();
    let deposit_pos = Vec2::new(100.0, 0.0);
    let stockpile_pos = Vec2::new(244.0, 0.0);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 4,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let stockpile = common::spawn_stockpile(&mut app, stockpile_pos, 0, 1000);
    let worker = common::spawn_worker_at(&mut app, deposit_pos - Vec2::new(68.0, 0.0));

    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        assert!(grid.paint(
            IVec2::new(0, 0),
            IntentKind::Gather,
            top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmId::PLAYER
        ));
    }

    // Finish extraction and the exterior delivery route before refilling.
    for _ in 0..1_000 {
        app.update();
        if app
            .world()
            .entity(stockpile)
            .get::<Stockpile>()
            .unwrap()
            .amount
            == 4
        {
            break;
        }
    }
    assert_eq!(
        app.world()
            .entity(stockpile)
            .get::<Stockpile>()
            .unwrap()
            .amount,
        4
    );
    assert!(app.world().entity(worker).get::<WorkerLoad>().is_none());
    {
        let deposit_state = app
            .world()
            .entity(deposit)
            .get::<ResourceDeposit>()
            .unwrap();
        assert_eq!(
            deposit_state.amount, 0,
            "deposit is fully drained at the end of the depletion phase"
        );
    }

    // Refill the deposit. Pre-position the worker at the deposit
    // so the test does not depend on the bot's travel time to
    // reach it -- the contract is "refill triggers re-engagement",
    // not "refill triggers a long walk back".
    app.world_mut()
        .entity_mut(worker)
        .get_mut::<Transform>()
        .unwrap()
        .translation = (deposit_pos - Vec2::new(68.0, 0.0)).extend(0.0);
    app.world_mut()
        .entity_mut(deposit)
        .get_mut::<ResourceDeposit>()
        .unwrap()
        .amount = 8;

    for _ in 0..1_000 {
        app.update();
        if app.world().get::<ResourceDeposit>(deposit).unwrap().amount < 8 {
            break;
        }
    }
    let deposit_state = app
        .world()
        .entity(deposit)
        .get::<ResourceDeposit>()
        .unwrap();
    assert!(
        deposit_state.amount < 8,
        "idle worker must re-engage: deposit drained from 8 to {}",
        deposit_state.amount
    );
}

#[test]
fn idle_worker_chooses_gather_via_autonomy_scoring() {
    // The autonomy scoring from issue #6 must drive gather work for
    // idle workers: an idle worker on a Gather-painted cell with a
    // deposit in it must be assigned a GatherAssignment that points
    // at the deposit.
    let mut app = build_app();
    let cell = IVec2::new(2, 0);
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        assert!(grid.paint(
            cell,
            IntentKind::Gather,
            top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmId::PLAYER
        ));
    }
    let cell_world_center = common::cell_world_center(cell);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: cell_world_center,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    // Pre-spawn a usable Source Stockpile near the deposit so
    // the gather arrive system can insert `ExtractProgress`
    // and the assignment is the only thing under test
    // (issue #23 Source Stockpile flow has its own tests).
    let _stockpile = common::spawn_stockpile(
        &mut app,
        cell_world_center + SOURCE_STOCKPILE_OFFSET,
        0,
        1000,
    );
    // Place the worker close to the cell so the assignment system
    // picks it (the scoring is global, but the test wants the
    // assignment to clearly land on this cell).
    let worker = common::spawn_worker_at(&mut app, cell_world_center + Vec2::new(0.0, -100.0));

    // Sanity: the global scoring function picks this cell for an
    // idle Worker; this is the contract the assignment system
    // consumes.
    {
        let grid = app.world().resource::<IntentGrid>();
        let slots = app.world().resource::<SoftWorkSlots>();
        let picked = best_candidate(
            grid,
            NanobotType::Worker,
            Commitment::Idle,
            cell_world_center,
            slots,
            CELL_SIZE,
            &[IntentKind::Gather],
            SwarmId::PLAYER,
        )
        .expect("Gather cell must be a candidate");
        assert_eq!(picked.cell, cell);
        assert_eq!(picked.kind, IntentKind::Gather);
    }

    // Drive the assignment system; the worker should end up with a
    // GatherAssignment pointing at the deposit in the gather cell.
    for _ in 0..60 {
        app.update();
    }

    let assignment = app
        .world()
        .entity(worker)
        .get::<GatherAssignment>()
        .expect("idle worker should receive a GatherAssignment from the assignment system");
    assert_eq!(assignment.deposit, deposit);
    assert_eq!(assignment.cell, cell);
}

#[test]
fn haulers_do_not_extract_directly() {
    // Haulers fit Build and Corridor but not Gather. They must not
    // be assigned gather work by the assignment system even if a
    // Gather cell exists with a deposit in it. This is the type-fit
    // contract for Gather extraction.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        assert!(grid.paint(
            cell,
            IntentKind::Gather,
            top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmId::PLAYER
        ));
    }
    let cell_world_center = common::cell_world_center(cell);
    let _deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: cell_world_center,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let hauler = common::spawn_hauler_at(&mut app, cell_world_center);

    for _ in 0..5 {
        app.update();
    }

    assert!(
        app.world()
            .entity(hauler)
            .get::<GatherAssignment>()
            .is_none(),
        "haulers must not be assigned gather work -- type fit is zero for Gather"
    );
    let deposit = app
        .world()
        .entity(_deposit)
        .get::<ResourceDeposit>()
        .unwrap();
    assert_eq!(
        deposit.amount, 100,
        "deposit is untouched because no worker engaged"
    );
}
