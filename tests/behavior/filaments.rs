//! Filaments never block movement and keep their own health limit, and a
//! Production Facility needs nothing but the minerals of its cycle: there is
//! no power. Growth into claims is covered in `filament_planning.rs`, ground
//! in `held_ground.rs`.

use bevy::{ecs::system::RunSystemOnce, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        HaulerAssignment, HeldGroundPlugin, MaintenancePlugin, Nanobot, NanobotType, OwnerSwarm,
        PlannedKind, PlannedStructure, ProductionFacility, Structure, StructureClearing,
        StructureKind, SwarmId, configure_structure_paint, nav_cell_center,
    },
    physical_world::PhysicalWorld,
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

fn ground_app() -> App {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins((HeldGroundPlugin, MaintenancePlugin));
    configure_structure_paint(&mut app);
    app
}

fn paint_and_claim(app: &mut App, cells: impl IntoIterator<Item = IVec2> + Clone) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    for cell in cells {
        assert!(grid.paint(cell, IntentKind::Build, SwarmId::PLAYER));
        assert!(grid.paint(cell, IntentKind::Defend, SwarmId::PLAYER));
    }
}

#[test]
fn filaments_never_block_movement_but_other_structures_do() {
    let mut app = ground_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::spawn_filament(&mut app, swarm, nav_cell_center(IVec2::new(2, 2)));
    app.world_mut().spawn((
        Structure::new(StructureKind::Basic),
        PlannedKind::SinkStockpile
            .footprint_transform(nav_cell_center(IVec2::new(4, 2)).extend(0.0)),
    ));
    let planned_line =
        PlannedStructure::new(PlannedKind::Filament, IVec2::ZERO).with_work_budget(1);
    app.world_mut().spawn((
        planned_line,
        OwnerSwarm(swarm),
        PlannedKind::Filament.footprint_transform(nav_cell_center(IVec2::new(6, 2)).extend(0.0)),
    ));

    let (line_open, planned_open, structure_open) = app
        .world_mut()
        .run_system_once(|physical: PhysicalWorld| {
            let geometry = physical.snapshot();
            (
                geometry.can_occupy(nav_cell_center(IVec2::new(2, 2))),
                geometry.can_occupy(nav_cell_center(IVec2::new(6, 2))),
                geometry.can_occupy(nav_cell_center(IVec2::new(4, 2))),
            )
        })
        .unwrap();
    assert!(line_open && planned_open);
    assert!(!structure_open);
}

#[test]
fn a_live_line_uses_its_own_health_limit_and_workers_repair_it_without_upkeep() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::reconcile_economy_tuning;

    let mut app = ground_app();
    let mut tuning = app.world_mut().resource_mut::<Tuning>();
    tuning.filament.filament_health = 24;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_and_claim(&mut app, [IVec2::ZERO]);
    common::spawn_filament(&mut app, swarm, nav_cell_center(IVec2::new(2, 3)));
    let kind = PlannedKind::Filament;
    let center = nav_cell_center(IVec2::new(2, 2));
    let line = app
        .world_mut()
        .spawn((
            OwnerSwarm(swarm),
            PlannedStructure::new(kind, IVec2::ZERO).with_work_remaining(0),
            StructureClearing::awaiting_validation(center + Vec2::X * 72.0),
            kind.footprint_transform(center.extend(0.0)),
        ))
        .id();
    app.update();
    assert_eq!(app.world().get::<Structure>(line).unwrap().health, 24);

    app.world_mut().get_mut::<Structure>(line).unwrap().health = 12;
    let old = app.world().resource::<Tuning>().clone();
    let new = old.with_value("filament.filament_health", 16.0).unwrap();
    reconcile_economy_tuning(app.world_mut(), &old, &new);
    app.insert_resource(new);
    assert_eq!(app.world().get::<Structure>(line).unwrap().health, 8);
    common::spawn_worker_at(&mut app, center + Vec2::X * 72.0);
    for _ in 0..120 {
        app.update();
    }
    let state = app.world().get::<Structure>(line).unwrap();
    assert_eq!(
        state.health, 16,
        "Maintenance repairs the line, capped at its own health"
    );
    assert_eq!(state.ticks_since_maintained, 0);
}

#[test]
fn a_production_facility_produces_with_no_power_station_anywhere() {
    let mut app = common::sim_app_with_production();
    let ticks_per_bot = app.world().resource::<Tuning>().production.ticks_per_bot;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let mut state = ProductionFacility::new();
    state.current_target = Some(NanobotType::Worker);
    state.progress = ticks_per_bot - 1;
    app.world_mut().spawn((
        state,
        OwnerSwarm(swarm),
        Transform::from_xyz(36., 36., 0.).with_scale(Vec3::new(1.125, 1.125, 1.)),
    ));
    let workers = |app: &mut App| {
        let world = app.world_mut();
        world
            .query_filtered::<&NanobotType, With<Nanobot>>()
            .iter(world)
            .filter(|kind| **kind == NanobotType::Worker)
            .count()
    };
    for _ in 0..30 {
        app.update();
    }
    assert_eq!(workers(&mut app), 1, "the finished cycle needs no power");
}

#[test]
fn a_hauler_delivery_targets_a_facility_that_needs_minerals() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_sink_stockpile(&mut app, Vec2::new(-200.0, 0.0), 100, 100);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    let mut production = ProductionFacility::new();
    production.input_amount = 20;
    production.next_target = Some(NanobotType::Worker);
    let facility = app
        .world_mut()
        .spawn((
            production,
            OwnerSwarm(swarm),
            Transform::from_xyz(700.0, 0.0, 0.0),
        ))
        .id();
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(-600.0, -200.0));
    for _ in 0..120 {
        app.update();
        if app.world().get::<HaulerAssignment>(hauler).is_some() {
            break;
        }
    }
    assert_eq!(
        app.world().get::<HaulerAssignment>(hauler).unwrap().sink,
        facility
    );
}
