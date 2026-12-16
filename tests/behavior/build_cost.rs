//! Build Costs: Workers build a Planned Structure only after its minerals
//! arrive, Haulers deliver them like a terminal refill, gathering Workers pay a
//! planned Source Stockpile directly, completion uses the minerals up, a
//! cancelled plan loses them, and a cost edit reprices only untouched plans.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    battle_statistics::BattleCounters,
    claim::ClaimGrid,
    nanobot::{
        Cargo, HaulerAssignment, LogisticsReservation, OwnerSwarm, PlannedKind, PlannedStructure,
        PlannedStructurePlugin, ProductionFacility, SwarmId, configure_structure_lifecycle,
        reconcile_economy_tuning, reconcile_logistics_tuning,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile},
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

fn swarm_minerals(app: &App) -> u32 {
    app.world()
        .resource::<ResourceLedger>()
        .total_for(SwarmId::PLAYER, ResourceKind::Minerals)
}

/// Fails if any Worker holds a plan whose Build Cost has not fully arrived.
fn assert_no_unpaid_construction(app: &mut App) {
    let world = app.world_mut();
    for plan in world.query::<&PlannedStructure>().iter(world) {
        assert!(
            plan.is_paid() || plan.active_worker().is_none(),
            "a Worker took {:?} with {} of {} minerals",
            plan.kind,
            plan.minerals(),
            plan.mineral_cost(),
        );
    }
}

/// A swarm with a stocked Source Stockpile, a Hauler, a Worker, and a
/// Production Facility plan costing 10 minerals. Returns `(source, plan)`.
fn planned_with_supply(app: &mut App) -> (Entity, Entity) {
    let swarm = common::spawn_swarm_at(app, Vec2::ZERO);
    let plan_cell = IVec2::new(2, 0);
    let plan_center = common::cell_world_center(plan_cell);
    let source =
        common::spawn_owned_source(app, swarm, plan_center - Vec2::new(400.0, 0.0), 20, 150);
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        20,
    );
    common::spawn_hauler_at(app, plan_center - Vec2::new(350.0, 80.0));
    common::spawn_worker_at(app, plan_center + Vec2::new(0.0, 120.0));
    let plan = common::spawn_planned_structure_of_kind_at_cell(
        app,
        plan_cell,
        PlannedKind::ProductionFacility,
    );
    let mut entity = app.world_mut().entity_mut(plan);
    entity.insert(OwnerSwarm(swarm));
    let mut state = entity.get_mut::<PlannedStructure>().unwrap();
    *state = state.with_mineral_cost(10).with_work_budget(60);
    (source, plan)
}

fn haul_app() -> App {
    let mut app = common::sim_app_with_gather_haul();
    app.add_plugins(PlannedStructurePlugin)
        .init_resource::<BattleCounters>();
    app
}

fn carrying_nothing(app: &mut App) -> bool {
    let world = app.world_mut();
    world
        .query::<&Cargo>()
        .iter(world)
        .all(|cargo| cargo.amount == 0)
}

#[test]
fn haulers_deliver_a_build_cost_before_a_worker_builds_and_completion_uses_it_up() {
    let mut app = haul_app();
    let (source, plan) = planned_with_supply(&mut app);

    for _ in 0..6000 {
        app.update();
        assert_no_unpaid_construction(&mut app);
        if app.world().get::<ProductionFacility>(plan).is_some() && carrying_nothing(&mut app) {
            break;
        }
    }

    assert!(
        app.world().get::<ProductionFacility>(plan).is_some(),
        "the paid plan was built"
    );
    assert_eq!(
        app.world().get::<Stockpile>(source).unwrap().amount,
        10,
        "a Hauler took a full load, paid exactly the Build Cost and returned the rest"
    );
    assert_eq!(
        swarm_minerals(&app),
        10,
        "the Production Facility used its 10 minerals up"
    );
    assert_eq!(
        app.world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .construction_minerals_spent,
        10
    );
}

#[test]
fn a_full_load_pays_a_build_cost_then_tops_up_the_next_terminal_and_returns_the_rest() {
    let mut app = haul_app();
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.logistics.hauler_transfer_per_pulse = 5;
        tuning.logistics.material_work_ticks = 5;
    }
    let tuning = app.world().resource::<Tuning>().clone();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let plan_cell = IVec2::new(2, 0);
    let plan_center = common::cell_world_center(plan_cell);
    let source = common::spawn_owned_source(
        &mut app,
        swarm,
        plan_center - Vec2::new(400.0, 0.0),
        100,
        150,
    );
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        100,
    );
    let hauler = common::spawn_hauler_at(&mut app, plan_center - Vec2::new(350.0, 80.0));
    let plan = common::spawn_planned_structure_of_kind_at_cell(
        &mut app,
        plan_cell,
        PlannedKind::ProductionFacility,
    );
    let mut entity = app.world_mut().entity_mut(plan);
    entity.insert(OwnerSwarm(swarm));
    let mut state = entity.get_mut::<PlannedStructure>().unwrap();
    *state = state.with_mineral_cost(3);

    let mut claim = None;
    for _ in 0..600 {
        app.update();
        claim = app.world().get::<LogisticsReservation>(hauler).copied();
        if claim.is_some() {
            break;
        }
    }
    let claim = claim.expect("the Hauler took the Build Cost delivery");
    let load = tuning.logistics.hauler_carry_capacity;
    assert_eq!(
        (claim.destination, claim.amount, claim.destination_remaining),
        (plan, load, 3),
        "a full load, of which the plan claims only its Build Cost"
    );

    // A Production Facility beyond the plan has room for part of the rest.
    let station_room = 10;
    let station = common::spawn_facility_with_hopper(
        &mut app,
        swarm,
        plan_center + Vec2::new(300.0, 0.0),
        tuning.production.input_capacity - station_room,
    );
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        tuning.production.input_capacity - station_room,
    );
    let mut loaded = false;
    for _ in 0..3000 {
        app.update();
        let cargo = app.world().get::<Cargo>(hauler).map(|cargo| cargo.amount);
        loaded |= cargo.is_some_and(|amount| amount > 0);
        if loaded && cargo.is_none() {
            break;
        }
    }

    let world = app.world();
    assert_eq!(world.get::<PlannedStructure>(plan).unwrap().minerals(), 3);
    assert_eq!(
        world
            .get::<ProductionFacility>(station)
            .unwrap()
            .input_amount,
        tuning.production.input_capacity,
        "the rest topped up the next terminal with room"
    );
    assert_eq!(
        world.get::<Stockpile>(source).unwrap().amount,
        100 - 3 - station_room,
        "what no terminal could take went back to a Stockpile"
    );
    assert_eq!(
        swarm_minerals(&app),
        100 + tuning.production.input_capacity - station_room,
        "carried minerals were not lost"
    );
}

#[test]
fn a_hauler_bound_for_a_cancelled_plan_returns_its_load() {
    let mut app = haul_app();
    let (source, plan) = planned_with_supply(&mut app);
    let carrying_to_plan = |app: &mut App| {
        let world = app.world_mut();
        world
            .query::<(&Cargo, &HaulerAssignment)>()
            .iter(world)
            .any(|(cargo, trip)| cargo.amount > 0 && trip.sink == plan)
    };
    let mut loaded = false;
    for _ in 0..2000 {
        app.update();
        if carrying_to_plan(&mut app) {
            loaded = true;
            break;
        }
    }
    assert!(loaded, "a Hauler set off with the plan's minerals");

    app.world_mut().entity_mut(plan).despawn();
    for _ in 0..4000 {
        app.update();
        if carrying_nothing(&mut app) {
            break;
        }
    }

    assert_eq!(
        app.world().get::<Stockpile>(source).unwrap().amount,
        20,
        "the load went back to its Stockpile"
    );
    assert_eq!(swarm_minerals(&app), 20, "carried minerals were not lost");
}

#[test]
fn losing_the_ground_under_a_part_paid_plan_loses_its_minerals() {
    let mut app = common::sim_app_with_held_ground();
    app.add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedStructurePlugin);
    configure_structure_lifecycle(&mut app);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::new(1, 1);
    assert!(
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(cell, SwarmId::PLAYER)
    );
    let holder = common::hold_cell(&mut app, swarm, cell);
    app.update();
    let plan = common::spawn_planned_structure_of_kind_at_cell(
        &mut app,
        cell,
        PlannedKind::ProductionFacility,
    );
    let mut state =
        PlannedStructure::new(PlannedKind::ProductionFacility, cell).with_mineral_cost(10);
    state.receive_minerals(6);
    app.world_mut()
        .entity_mut(plan)
        .insert((state, OwnerSwarm(swarm)));
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        6,
    );

    app.update();
    assert!(
        app.world().get_entity(plan).is_ok(),
        "the plan on held ground stands"
    );
    assert_eq!(swarm_minerals(&app), 6);

    app.world_mut().despawn(holder);
    // Held ground is published after the check of the tick that loses it.
    app.update();
    app.update();

    assert!(
        app.world().get_entity(plan).is_err(),
        "losing its ground cancels the plan"
    );
    assert_eq!(swarm_minerals(&app), 0, "its delivered minerals are lost");
}

/// More than one Worker load, so a Source Stockpile plan is paid in parts.
fn two_load_source_cost() -> u32 {
    Tuning::default().logistics.worker_carry_capacity + 2
}

/// A lone Worker beside a deposit on Gather paint, in a swarm without a
/// Stockpile, so it pays a planned Source Stockpile costing `cost` with what
/// it gathers. Returns the deposit.
fn lone_gatherer(app: &mut App, cost: u32) -> Entity {
    app.world_mut()
        .resource_mut::<Tuning>()
        .construction
        .source_stockpile_cost = cost;
    let cell = IVec2::ZERO;
    assert!(
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(cell, SwarmId::PLAYER)
    );
    let deposit_pos = common::cell_world_center(cell);
    common::spawn_swarm_at(app, deposit_pos);
    common::spawn_worker_at(app, deposit_pos + Vec2::new(0.0, -100.0));
    common::spawn_deposit(
        app,
        common::DepositFixture {
            world_pos: deposit_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    )
}

/// Runs until a Worker carries a full load bound for a planned Source
/// Stockpile, and returns that plan.
fn plan_with_a_full_load_on_the_way(app: &mut App) -> Entity {
    let load = Tuning::default().logistics.worker_carry_capacity;
    for _ in 0..3000 {
        app.update();
        let world = app.world_mut();
        let plan = world
            .query::<(&Cargo, &LogisticsReservation)>()
            .iter(world)
            .find(|(cargo, claim)| {
                cargo.amount == load && world.get::<PlannedStructure>(claim.destination).is_some()
            })
            .map(|(_, claim)| claim.destination);
        if let Some(plan) = plan {
            return plan;
        }
    }
    panic!("no Worker set off with a full load for a planned Source Stockpile");
}

fn has_stockpile(app: &mut App) -> bool {
    let world = app.world_mut();
    world.query::<&Stockpile>().iter(world).next().is_some()
}

#[test]
fn workers_pay_a_planned_source_stockpile_with_the_minerals_they_gather() {
    let mut app = common::sim_app_with_gather_planned();
    let cost = two_load_source_cost();
    let deposit = lone_gatherer(&mut app, cost);

    let mut paid_in_part = false;
    for _ in 0..Tuning::default().construction.work_ticks + 3000 {
        app.update();
        assert_no_unpaid_construction(&mut app);
        let world = app.world_mut();
        paid_in_part |= world
            .query::<&PlannedStructure>()
            .iter(world)
            .any(|plan| plan.minerals() > 0 && !plan.is_paid());
        if has_stockpile(&mut app) {
            break;
        }
    }

    assert!(paid_in_part, "gathered minerals went into the plan");
    let world = app.world_mut();
    assert_eq!(
        world.query::<&Stockpile>().iter(world).count(),
        1,
        "the paid Source Stockpile was built"
    );
    let gathered = 100 - world.get::<ResourceDeposit>(deposit).unwrap().amount;
    assert_eq!(
        swarm_minerals(&app) + cost,
        gathered,
        "the swarm holds all it gathered except the cost the Stockpile used up"
    );
}

#[test]
fn a_build_cost_edit_reprices_only_plans_no_mineral_has_reached_or_been_promised_to() {
    let mut world = World::new();
    let mut old = Tuning::default();
    old.construction.production_facility_cost = 10;
    let mut new = old.clone();
    new.construction.production_facility_cost = 15;
    let plan = |minerals| {
        let mut plan =
            PlannedStructure::with_tuning(PlannedKind::ProductionFacility, IVec2::ZERO, &old);
        plan.receive_minerals(minerals);
        plan
    };
    let untouched = world.spawn(plan(0)).id();
    let part_paid = world.spawn(plan(6)).id();
    let promised = world.spawn(plan(0)).id();
    let half_built = world
        .spawn(plan(10).with_work_remaining(PlannedKind::ProductionFacility.work_ticks(&old) / 2));
    let half_built = half_built.id();
    let hauler = world.spawn_empty().id();
    world.entity_mut(hauler).insert(LogisticsReservation::new(
        hauler,
        promised,
        ResourceKind::Minerals,
        4,
    ));

    reconcile_economy_tuning(&mut world, &old, &new);

    let plan = |entity| *world.get::<PlannedStructure>(entity).unwrap();
    assert_eq!(plan(untouched).mineral_cost(), 15);
    assert_eq!(
        plan(part_paid).mineral_cost(),
        10,
        "a part-paid plan keeps its price"
    );
    assert_eq!(
        plan(promised).mineral_cost(),
        10,
        "a plan with minerals on the way keeps its price"
    );
    assert_eq!(plan(half_built).mineral_cost(), 10);
    assert!(
        plan(half_built).available_work() > 0,
        "construction under way goes on"
    );
}

#[test]
fn lowering_a_build_cost_below_a_load_on_the_way_does_not_strand_the_worker() {
    let mut app = common::sim_app_with_gather_planned();
    let cost = two_load_source_cost();
    lone_gatherer(&mut app, cost);
    let plan = plan_with_a_full_load_on_the_way(&mut app);

    let old = app.world().resource::<Tuning>().clone();
    let mut new = old.clone();
    new.construction.source_stockpile_cost = 2;
    app.world_mut().insert_resource(new.clone());
    reconcile_economy_tuning(app.world_mut(), &old, &new);
    reconcile_logistics_tuning(app.world_mut(), &old, &new);
    assert_eq!(
        app.world()
            .get::<PlannedStructure>(plan)
            .unwrap()
            .mineral_cost(),
        cost,
        "the plan keeps the price its incoming load was claimed at"
    );

    for _ in 0..Tuning::default().construction.work_ticks + 3000 {
        app.update();
        if has_stockpile(&mut app) {
            return;
        }
    }
    panic!("the lone Worker never built the Source Stockpile it paid for");
}

#[test]
fn a_worker_bound_for_a_cancelled_source_stockpile_plan_keeps_its_load_for_another() {
    let mut app = common::sim_app_with_gather_planned();
    let cost = two_load_source_cost();
    lone_gatherer(&mut app, cost);
    let plan = plan_with_a_full_load_on_the_way(&mut app);
    let held = swarm_minerals(&app);
    let world = app.world_mut();
    let site = (
        *world.get::<PlannedStructure>(plan).unwrap(),
        *world.get::<Transform>(plan).unwrap(),
        *world.get::<OwnerSwarm>(plan).unwrap(),
    );
    world.entity_mut(plan).despawn();
    for _ in 0..30 {
        app.update();
    }
    assert_eq!(swarm_minerals(&app), held, "the carried load was not lost");

    let replacement = app.world_mut().spawn(site).id();
    let load = Tuning::default().logistics.worker_carry_capacity;
    for _ in 0..3000 {
        app.update();
        let received = app.world().get::<PlannedStructure>(replacement).unwrap();
        if received.minerals() >= load {
            return;
        }
    }
    panic!("the Worker never brought its load to the new plan");
}
