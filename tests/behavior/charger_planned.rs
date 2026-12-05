//! Integration tests for Charger planning and the Planned Charger lifecycle:
//! a swarm plans a Charger in its Build paint where the radius would cover
//! enough of its Defenders that no Charger radius covers, keeps at most one
//! unfinished plan, and a Worker builds it into a Charger that Haulers stock
//! and that charges Defenders within its radius.

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        BUILDING_FOOTPRINT_PADDING, BUILDING_FOOTPRINT_RADIUS, Charge, ChargePlugin, Charger,
        MaintenancePlugin, OwnerSwarm, PlannedKind, PlannedStructure, PlannedStructureClaim, Swarm,
        SwarmId, SwarmMember, completed_visual_color, planned_visual_color,
    },
    resources::{ResourceKind, ResourceLedger},
};

#[path = "../common/mod.rs"]
mod common;

/// Enough Charger planning reviews to settle a decision.
const REVIEW_TICKS: usize = 300;

fn build_app() -> App {
    common::sim_app_with_charge_planned()
}

fn planning_app() -> App {
    let mut app = common::minimal_app();
    app.add_plugins(ChargePlugin);
    app
}

fn paint_build(app: &mut App, cell: IVec2, swarm: SwarmId) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    assert!(grid.paint(cell, IntentKind::Build, swarm));
}

fn charger_plans(world: &mut World) -> Vec<(Entity, PlannedStructure, Vec2, Option<Entity>)> {
    world
        .query::<(Entity, &PlannedStructure, &Transform, Option<&OwnerSwarm>)>()
        .iter(world)
        .filter(|(_, plan, ..)| plan.kind == PlannedKind::Charger)
        .map(|(entity, plan, transform, owner)| {
            (
                entity,
                *plan,
                transform.translation.truncate(),
                owner.map(|owner| owner.0),
            )
        })
        .collect()
}

fn run_until_planned(app: &mut App, plans: usize) {
    for _ in 0..REVIEW_TICKS {
        app.update();
        if charger_plans(app.world_mut()).len() >= plans {
            break;
        }
    }
}

fn charger_count(world: &mut World) -> usize {
    world.query::<&Charger>().iter(world).count()
}

/// A swarm with a far-away Worker to check site access, Build paint on `cell`,
/// and `defenders` of its Defenders around the cell center.
fn uncovered_group(defenders: usize) -> (App, Entity, IVec2) {
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    paint_build(&mut app, cell, SwarmId::PLAYER);
    common::spawn_defender_group(
        &mut app,
        SwarmId::PLAYER,
        common::cell_world_center(cell),
        defenders,
    );
    (app, swarm, cell)
}

#[test]
fn uncovered_defenders_plan_a_charger_in_build_paint_whose_radius_covers_them() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let (mut app, swarm, cell) = uncovered_group(minimum);

    run_until_planned(&mut app, 1);

    let plans = charger_plans(app.world_mut());
    assert_eq!(plans.len(), 1);
    let (_, plan, position, owner) = &plans[0];
    assert_eq!(
        plan.cell, cell,
        "the plan stands in the swarm's Build paint"
    );
    assert_eq!(*owner, Some(swarm));
    let radius = Tuning::default().charge.charging_radius;
    let world = app.world_mut();
    for transform in world
        .query::<(&Transform, &Charge)>()
        .iter(world)
        .map(|(transform, _)| transform)
    {
        assert!(transform.translation.truncate().distance(*position) <= radius);
    }
    assert_eq!(charger_count(app.world_mut()), 0);
}

#[test]
fn fewer_uncovered_defenders_than_the_minimum_plan_no_charger() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let (mut app, ..) = uncovered_group(minimum - 1);

    for _ in 0..REVIEW_TICKS {
        app.update();
    }

    assert!(charger_plans(app.world_mut()).is_empty());
}

#[test]
fn defenders_within_a_built_chargers_radius_plan_no_charger() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let (mut app, swarm, cell) = uncovered_group(minimum);
    let charger = common::spawn_operational_charger_at(&mut app, cell, 0);
    app.world_mut()
        .entity_mut(charger)
        .insert(OwnerSwarm(swarm));

    for _ in 0..REVIEW_TICKS {
        app.update();
    }

    assert!(
        charger_plans(app.world_mut()).is_empty(),
        "even an empty Charger's radius covers its Defenders"
    );
}

#[test]
fn a_swarm_keeps_one_unfinished_charger_plan_and_the_best_site_wins() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let smaller = IVec2::new(0, 0);
    let larger = IVec2::new(3, 0);
    paint_build(&mut app, smaller, SwarmId::PLAYER);
    paint_build(&mut app, larger, SwarmId::PLAYER);
    common::spawn_defender_group(
        &mut app,
        SwarmId::PLAYER,
        common::cell_world_center(smaller),
        minimum,
    );
    common::spawn_defender_group(
        &mut app,
        SwarmId::PLAYER,
        common::cell_world_center(larger),
        minimum + 1,
    );

    run_until_planned(&mut app, 1);
    for _ in 0..REVIEW_TICKS {
        app.update();
    }

    let plans = charger_plans(app.world_mut());
    assert_eq!(
        plans.len(),
        1,
        "the uncovered group waits for the first plan"
    );
    assert_eq!(
        plans[0].1.cell, larger,
        "the site covering more Defenders wins"
    );
}

#[test]
fn each_swarm_plans_only_in_its_own_build_paint_for_its_own_defenders() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_id = SwarmId(11);
    let opponent_builder = common::spawn_worker_at(&mut app, Vec2::new(1024.0, -1024.0));
    app.world_mut()
        .entity_mut(opponent_builder)
        .insert(SwarmMember::new(opponent_id));
    let opponent = app
        .world_mut()
        .spawn((Swarm {}, opponent_id, Transform::default()))
        .id();
    let player_cell = IVec2::new(-1, 0);
    let opponent_cell = IVec2::new(1, 0);
    paint_build(&mut app, player_cell, SwarmId::PLAYER);
    paint_build(&mut app, opponent_cell, opponent_id);
    common::spawn_defender_group(
        &mut app,
        SwarmId::PLAYER,
        common::cell_world_center(player_cell),
        minimum,
    );
    common::spawn_defender_group(
        &mut app,
        opponent_id,
        common::cell_world_center(opponent_cell),
        minimum,
    );

    run_until_planned(&mut app, 2);

    let placements = charger_plans(app.world_mut())
        .into_iter()
        .map(|(_, plan, _, owner)| (owner, plan.cell))
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        placements,
        std::collections::HashSet::from([
            (Some(player), player_cell),
            (Some(opponent), opponent_cell)
        ])
    );
}

#[test]
fn defend_paint_does_not_host_a_charger_plan() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(cell, IntentKind::Defend, SwarmId::PLAYER);
    common::spawn_defender_group(
        &mut app,
        SwarmId::PLAYER,
        common::cell_world_center(cell),
        minimum,
    );

    for _ in 0..REVIEW_TICKS {
        app.update();
    }

    assert!(charger_plans(app.world_mut()).is_empty());
}

#[test]
fn a_charger_plan_avoids_a_deposit_in_build_paint() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let (mut app, _, cell) = uncovered_group(minimum);
    let center = common::cell_world_center(cell);
    let deposit_radius = 32.0;
    common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: center,
            amount: 20,
            capacity: 20,
            radius: deposit_radius,
        },
    );

    run_until_planned(&mut app, 1);

    let plans = charger_plans(app.world_mut());
    let (_, _, position, _) = plans.first().expect("uncovered Defenders plan a Charger");
    assert!(
        position.distance(center)
            >= deposit_radius + BUILDING_FOOTPRINT_RADIUS + BUILDING_FOOTPRINT_PADDING,
        "planned Charger must not overlap the Resource Deposit",
    );
}

#[test]
fn a_new_charger_plan_is_planned_and_claimed_on_a_later_allocation_pass() {
    let minimum = Tuning::default().charge.charger_min_uncovered_defenders as usize;
    let mut app = build_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    paint_build(&mut app, cell, SwarmId::PLAYER);
    common::spawn_defender_group(
        &mut app,
        SwarmId::PLAYER,
        common::cell_world_center(cell),
        minimum,
    );
    let worker = common::spawn_worker_at(&mut app, common::cell_world_center(cell));

    run_until_planned(&mut app, 1);
    let (plan, _, _, owner) = charger_plans(app.world_mut())
        .pop()
        .expect("uncovered Defenders plan a Charger");
    assert_eq!(owner, Some(swarm));
    assert!(
        app.world()
            .entity(worker)
            .get::<PlannedStructureClaim>()
            .is_none(),
        "the new plan must not be claimed during the creation tick"
    );
    let world = app.world_mut();
    let sprite = world
        .get::<Sprite>(plan)
        .expect("Planned Charger has a sprite");
    assert_eq!(sprite.color, planned_visual_color());

    for _ in 0..20 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(plan)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    assert_eq!(
        app.world()
            .get::<PlannedStructureClaim>(worker)
            .map(|claim| claim.target),
        Some(plan),
        "regional acquisition claims the plan once its budgeted route resolves"
    );
}

#[test]
fn a_completed_planned_charger_charges_defenders_within_its_radius() {
    let mut app = build_app();
    app.add_plugins(MaintenancePlugin);
    let cell = IVec2::ZERO;
    let cell_center = common::cell_world_center(cell);
    let swarm = common::spawn_swarm_at(&mut app, cell_center);
    paint_build(&mut app, cell, SwarmId::PLAYER);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    let _worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    let defender = common::spawn_defender_at(&mut app, cell_center - Vec2::X * 200.0);

    let build_ticks = 1 + Tuning::default().construction.work_ticks as usize + 1;
    for _ in 0..build_ticks + 100 {
        app.update();
        if app.world().get::<PlannedStructure>(plan).is_none() {
            break;
        }
    }
    // Completed Chargers begin empty; stocking is covered below.
    app.world_mut()
        .get_mut::<Charger>(plan)
        .expect("the plan completes into a Charger")
        .amount = 20;
    app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.1;

    for _ in 0..Tuning::default().charge.pulse_interval_ticks {
        app.update();
    }

    assert_eq!(
        app.world().get::<Charge>(defender).unwrap().current,
        Tuning::default().charge.max_charge
    );
    assert!(app.world().get::<Charger>(plan).unwrap().amount < 20);
}

#[test]
fn idle_worker_claims_planned_charger() {
    // Acceptance: "One Worker builds the Planned Charger
    // to completion." The "claim" half of the contract:
    // an idle Worker at the planned cell receives a
    // `PlannedStructureClaim` aimed at the plan, and the
    // plan records the worker as its `active_worker`.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let cell_center = common::cell_world_center(cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    let worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);

    for _ in 0..20 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(plan)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    let world = app.world();
    let claim = world
        .entity(worker)
        .get::<PlannedStructureClaim>()
        .expect("idle worker must claim the planned Charger");
    assert_eq!(claim.target, plan);
    let planned = world.entity(plan).get::<PlannedStructure>().unwrap();
    assert_eq!(
        planned.active_worker(),
        Some(worker),
        "planned Charger must record the worker as active_worker"
    );
}

#[test]
fn only_one_worker_claims_a_planned_charger() {
    // "Other Workers do not work on an already claimed
    // Planned Structure" (issue #21's reservation
    // contract carries over to the new Charger kind).
    // Two idle workers, one planned Charger: exactly one
    // worker holds the claim.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let cell_center = common::cell_world_center(cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    let worker_a = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    let worker_b = common::spawn_worker_at(&mut app, cell_center - Vec2::X * 68.0);

    for _ in 0..20 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(plan)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    let world = app.world();
    let planned = world.entity(plan).get::<PlannedStructure>().unwrap();
    let active = planned
        .active_worker()
        .expect("planned Charger must be claimed");
    assert!(
        active == worker_a || active == worker_b,
        "active worker must be one of the two idle workers"
    );
    let claim_count = (world
        .entity(worker_a)
        .get::<PlannedStructureClaim>()
        .is_some() as u32)
        + (world
            .entity(worker_b)
            .get::<PlannedStructureClaim>()
            .is_some() as u32);
    assert_eq!(
        claim_count, 1,
        "exactly one worker must hold the planned Charger claim; got {claim_count}"
    );
}

#[test]
fn worker_builds_planned_charger_to_completion() {
    // Acceptance: "One Worker builds the Planned Charger
    // to completion." A Worker at the cell claims the
    // plan, spends `Tuning::default().construction.work_ticks` ticks of
    // worker time, and the plan promotes to an empty
    // `Charger`. The visual flips to the completed color.
    // `OwnerSwarm` remains through promotion.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let cell_center = common::cell_world_center(cell);
    let swarm = common::spawn_swarm_at(&mut app, cell_center);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    // OwnerSwarm is normally stamped by the auto-creation
    // system; for this test-driven flow we stamp it
    // ourselves so the promotion path's preservation
    // contract is exercised.
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    let _worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    let ledger_before = app
        .world()
        .resource::<ResourceLedger>()
        .total_for(SwarmId::PLAYER, ResourceKind::Minerals);

    // Allow queued access validation after the Worker finishes construction.
    let build_ticks = 1 + Tuning::default().construction.work_ticks as usize + 1;
    for _ in 0..build_ticks + 100 {
        app.update();
        if app.world().get::<PlannedStructure>(plan).is_none() {
            break;
        }
    }

    let world = app.world();
    // The plan is gone, replaced by a real Charger.
    assert!(
        world.entity(plan).get::<PlannedStructure>().is_none(),
        "PlannedStructure must be removed on completion"
    );
    let charger = world
        .entity(plan)
        .get::<Charger>()
        .expect("completion must replace PlannedStructure with a Charger");
    assert_eq!(
        charger.cell, cell,
        "completed Charger must record the plan's cell"
    );
    assert_eq!(charger.amount, 0, "completed Charger must start empty");
    assert!(
        !charger.has_supply(),
        "empty completed Charger cannot supply charge"
    );
    assert_eq!(
        world
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        ledger_before,
        "Charger completion must not seed the resource ledger",
    );
    // Visual flipped to the completed color.
    let sprite = world
        .entity(plan)
        .get::<Sprite>()
        .expect("completed Charger must carry a Sprite");
    assert_eq!(
        sprite.color,
        completed_visual_color(),
        "completed Charger must use the completed visual color"
    );
    // OwnerSwarm is preserved through the promotion.
    let owner = world
        .entity(plan)
        .get::<OwnerSwarm>()
        .expect("OwnerSwarm must be preserved on Charger promotion");
    assert_eq!(
        owner.0, swarm,
        "completed Charger must keep the plan's OwnerSwarm"
    );
}

#[test]
fn hauler_delivers_to_completed_planned_charger() {
    // Acceptance: "Charger logistics support through
    // physical resources remains intact after
    // completion." A Hauler can deliver minerals to a
    // completed Charger that was originally planned and
    // built by a Worker. The logistics chain does not
    // care whether the charger was seeded directly or
    // promoted from a plan.
    let mut app = build_app();
    let cell = IVec2::new(2, 0);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell_center = common::cell_world_center(cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    let _worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    // Terminal legs source only from same-swarm Sink stockpiles.
    let source_pos = Vec2::new(120.0, 0.0);
    let source = common::spawn_sink_stockpile(&mut app, source_pos, 1000, 1000);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    let _hauler = common::spawn_hauler_at(&mut app, source_pos + Vec2::X * 68.0);

    // Build the plan first.
    let build_ticks = 1 + Tuning::default().construction.work_ticks as usize + 1;
    for _ in 0..build_ticks {
        app.update();
    }

    // Drive enough ticks for the hauler to walk to the
    // deposit, load, walk to the charger, and deliver.
    // The distance is ~120 world units; at bot_speed
    // 5.0 the hauler needs ~25 ticks for the one-way
    // trip. 500 is a safe margin.
    for _ in 0..4_000 {
        app.update();
    }

    let world = app.world_mut();
    let amount = {
        let mut q = world.query::<&Charger>();
        let charger = q.iter(world).next().expect("completed Charger must exist");
        charger.amount
    };
    assert!(
        amount > 0,
        "hauler must deliver minerals to initially empty completed Charger; got {amount}"
    );
}
