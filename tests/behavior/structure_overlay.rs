//! Integration tests for zoom-aware fill bars above structures and loaded haulers.

use approx::assert_abs_diff_eq;
use top_down_2d_rts_prototype_nano_swarm::tuning::{PresentationTuning, Tuning};

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z, MAP_HEIGHT, MAP_WIDTH, ZONE_BLOCK_SIZE,
    fly_camera::CameraZoom2d,
    nanobot::{
        Cargo, Charger, ExtractProgress, HaulerLoad, LogisticsReservation, MaintenanceAssignment,
        MaintenanceProgress, PlannedKind, PlannedStructure, PowerLine, PowerStation,
        ProductionFacility, SUPPORT_OPERATIONAL_HEALTH_THRESHOLD, Structure, StructureKind,
    },
    resources::{ResourceDeposit, ResourceKind, Stockpile, StockpileRole},
    structure_overlay::{
        ConditionOverlay, ConditionOverlayKind, STRUCTURE_OVERLAY_Z, StructureOverlay,
        StructureOverlayFill, StructureOverlayKind, StructureOverlaySegment,
        StructureOverlaySegmentKind, fill_fraction, overlay_bar_size, overlay_fill_color,
        overlay_label_offset_y, reservation_segment_color,
    },
};

#[path = "../common/mod.rs"]
mod common;

fn build_app() -> App {
    common::sim_app_with_overlay()
}

#[test]
fn deposit_overlay_bar_uses_amount_over_capacity() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 500,
            capacity: 1000,
            radius: 32.0,
        },
    );

    app.update();

    let overlay = find_overlay_for(&mut app, deposit);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Deposit);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Deposit, 0.5);
}

#[test]
fn stockpile_overlay_bar_uses_amount_over_capacity() {
    let mut app = build_app();
    let stockpile = common::spawn_stockpile(&mut app, Vec2::ZERO, 120, 1000);

    app.update();

    let overlay = find_overlay_for(&mut app, stockpile);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Stockpile);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Stockpile, 0.12);
}

#[test]
fn empty_structure_still_shows_empty_bar() {
    let mut app = build_app();
    let stockpile = common::spawn_stockpile(&mut app, Vec2::ZERO, 0, 1000);

    app.update();

    let overlay = find_overlay_for(&mut app, stockpile);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Stockpile, 0.0);
}

#[test]
fn facility_overlay_uses_input_hopper_not_production_progress() {
    let mut app = build_app();
    let mut facility = ProductionFacility::new();
    facility.input_amount = 50;
    facility.input_capacity = 200;
    facility.current_target =
        Some(top_down_2d_rts_prototype_nano_swarm::nanobot::NanobotType::Worker);
    facility.progress = 4;
    let entity = app
        .world_mut()
        .spawn((facility, Transform::from_translation(Vec3::ZERO)))
        .id();

    app.update();

    let overlay = find_overlay_for(&mut app, entity);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Facility);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Facility, 0.25);
}

#[test]
fn planned_overlay_bar_uses_build_progress() {
    let mut app = build_app();
    let planned = common::spawn_planned_structure_of_kind_at_cell(
        &mut app,
        IVec2::ZERO,
        PlannedKind::SinkStockpile,
    );
    {
        let mut state = app
            .world_mut()
            .get_mut::<PlannedStructure>(planned)
            .unwrap();
        *state = state.with_work_remaining(900);
    }

    app.update();

    let overlay = find_overlay_for(&mut app, planned);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Planned);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Planned, 0.4);
}

#[test]
fn an_unpaid_plan_shows_its_build_cost_until_paid_then_its_progress() {
    let mut app = build_app();
    let planned = common::spawn_planned_structure_of_kind_at_cell(
        &mut app,
        IVec2::ZERO,
        PlannedKind::Charger,
    );
    {
        let mut state = app
            .world_mut()
            .get_mut::<PlannedStructure>(planned)
            .unwrap();
        *state = state.with_mineral_cost(10);
        state.receive_minerals(4);
    }

    app.update();

    let overlay = find_overlay_for(&mut app, planned);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::BuildCost);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::BuildCost, 0.4);

    app.world_mut()
        .get_mut::<PlannedStructure>(planned)
        .unwrap()
        .receive_minerals(6);
    app.update();

    let overlay = find_overlay_for(&mut app, planned);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Planned);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Planned, 0.0);
}

#[test]
fn power_station_overlay_bar_uses_amount_over_capacity() {
    let mut app = build_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let station = common::spawn_power_station(&mut app, swarm, Vec2::ZERO, 10);
    app.world_mut()
        .get_mut::<PowerStation>(station)
        .unwrap()
        .capacity = 40;

    app.update();

    let overlay = find_overlay_for(&mut app, station);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::PowerStation);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::PowerStation, 0.25);
}

#[test]
fn a_charger_keeps_its_condition_bars_without_an_amount_bar() {
    let mut app = build_app();
    let charger = app
        .world_mut()
        .spawn((
            Charger::new(IVec2::ZERO),
            Structure::new(StructureKind::Basic),
            Transform::default(),
        ))
        .id();
    app.update();
    assert_no_overlay_for(&mut app, charger);
    find_condition_overlay_for(&mut app, charger, ConditionOverlayKind::Maintenance);
    find_condition_overlay_for(&mut app, charger, ConditionOverlayKind::Health);
}

#[test]
fn a_power_line_shows_only_damaged_health_and_no_construction_bar() {
    let mut app = build_app();
    let line = app
        .world_mut()
        .spawn((
            PlannedStructure::new(PlannedKind::PowerLine, IVec2::ZERO),
            Transform::default(),
        ))
        .id();
    app.update();
    assert_no_overlay_for(&mut app, line);
    app.world_mut()
        .entity_mut(line)
        .remove::<PlannedStructure>()
        .insert((PowerLine, Structure::new(StructureKind::PowerLine)));
    app.update();
    assert_no_condition_overlay_for(&mut app, line);
    app.world_mut().get_mut::<Structure>(line).unwrap().health -= 1;
    app.update();
    find_condition_overlay_for(&mut app, line, ConditionOverlayKind::Health);
    let world = app.world_mut();
    assert_eq!(
        world
            .query::<&ConditionOverlay>()
            .iter(world)
            .filter(|bar| bar.target == line)
            .count(),
        1
    );
    world.get_mut::<Structure>(line).unwrap().health += 1;
    app.update();
    assert_no_condition_overlay_for(&mut app, line);
}

#[test]
fn completed_support_structure_gets_stacked_condition_bars() {
    let mut app = build_app();
    let stockpile = common::spawn_stockpile(&mut app, Vec2::ZERO, 50, 100);
    let transform = top_down_2d_rts_prototype_nano_swarm::navigation::align_structure(
        Transform::from_xyz(0.0, 0.0, GAMEPLAY_SPRITE_Z),
    );
    app.world_mut()
        .entity_mut(stockpile)
        .insert((Structure::new(StructureKind::Basic), transform));

    app.update();

    let resource = find_overlay_for(&mut app, stockpile);
    let maintenance =
        find_condition_overlay_for(&mut app, stockpile, ConditionOverlayKind::Maintenance);
    let health = find_condition_overlay_for(&mut app, stockpile, ConditionOverlayKind::Health);
    let mut previous_top = transform.translation.y + 36.0;
    for bar in [resource, maintenance, health] {
        let bar = app.world().entity(bar);
        let center = bar.get::<Transform>().unwrap().translation.y;
        let half_height = bar.get::<Sprite>().unwrap().custom_size.unwrap().y / 2.0;
        assert!(
            center - half_height >= previous_top + 1.0,
            "each bar needs a gap above the preceding footprint or row"
        );
        previous_top = center + half_height;
    }
}

#[test]
fn maintenance_and_health_bars_track_live_condition() {
    let mut app = build_app();
    let facility = common::spawn_idle_facility_at(&mut app, Vec2::ZERO);
    let mut condition = Structure::new(StructureKind::Basic);
    condition.ticks_since_maintained = Tuning::default().maintenance.needs_threshold;
    condition.health = SUPPORT_OPERATIONAL_HEALTH_THRESHOLD;
    app.world_mut().entity_mut(facility).insert(condition);

    app.update();

    let maintenance =
        find_condition_overlay_for(&mut app, facility, ConditionOverlayKind::Maintenance);
    let health = find_condition_overlay_for(&mut app, facility, ConditionOverlayKind::Health);
    assert_condition_fill(&app, maintenance, 24.0, Color::srgb(1.0, 0.65, 0.21));
    assert_condition_fill(&app, health, 0.48, Color::srgb(0.43, 0.93, 0.54));
}

#[test]
fn condition_bars_exclude_deposits_and_planned_structures() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let planned = common::spawn_planned_structure_of_kind_at_cell(
        &mut app,
        IVec2::ZERO,
        PlannedKind::SinkStockpile,
    );
    app.world_mut()
        .entity_mut(deposit)
        .insert(Structure::new(StructureKind::Basic));
    app.world_mut()
        .entity_mut(planned)
        .insert(Structure::new(StructureKind::Basic));

    app.update();

    assert_no_condition_overlay_for(&mut app, deposit);
    assert_no_condition_overlay_for(&mut app, planned);
}

#[test]
fn maintenance_progress_bar_tracks_worker_shift_and_despawns() {
    let mut app = build_app();
    let target = common::spawn_stockpile(&mut app, Vec2::new(64.0, 0.0), 0, 100);
    let worker = common::spawn_worker_at(&mut app, Vec2::ZERO);
    app.world_mut()
        .entity_mut(worker)
        .insert(MaintenanceProgress {
            cell: IVec2::ZERO,
            target,
            ticks_worked: Tuning::default().maintenance.work_ticks / 2,
        });

    app.update();

    let progress =
        find_condition_overlay_for(&mut app, worker, ConditionOverlayKind::WorkerProgress);
    assert_condition_fill(&app, progress, 16.0, Color::WHITE);

    app.world_mut()
        .entity_mut(worker)
        .remove::<MaintenanceProgress>();
    app.update();

    assert!(app.world().get_entity(progress).is_err());
    assert_no_condition_overlay_for(&mut app, worker);
}

#[test]
fn maintenance_assignment_does_not_show_progress_before_arrival() {
    let mut app = build_app();
    let target = common::spawn_stockpile(&mut app, Vec2::new(64.0, 0.0), 0, 100);
    let worker = common::spawn_worker_at(&mut app, Vec2::ZERO);
    app.world_mut()
        .entity_mut(worker)
        .insert(MaintenanceAssignment {
            cell: IVec2::ZERO,
            target,
        });

    app.update();

    assert_no_condition_overlay_for(&mut app, worker);
}

#[test]
fn worker_transfer_overlay_exists_while_empty_then_tracks_live_cargo() {
    let mut app = build_app();
    let worker = common::spawn_worker_at(&mut app, Vec2::ZERO);
    app.world_mut().entity_mut(worker).insert((
        Cargo::empty(ResourceKind::Minerals),
        ExtractProgress::default(),
    ));

    app.update();

    let overlay = find_overlay_for(&mut app, worker);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Worker);
    assert_segment(
        &app,
        overlay,
        StructureOverlaySegmentKind::Physical,
        0.0,
        overlay_fill_color(StructureOverlayKind::Worker),
    );

    app.world_mut()
        .entity_mut(worker)
        .get_mut::<Cargo>()
        .unwrap()
        .amount = Tuning::default().logistics.worker_carry_capacity / 2;
    app.update();

    assert_segment(
        &app,
        overlay,
        StructureOverlaySegmentKind::Physical,
        0.5,
        overlay_fill_color(StructureOverlayKind::Worker),
    );
}

#[test]
fn structure_reservation_segments_track_gradual_transfer_state() {
    let mut app = build_app();
    let source = common::spawn_stockpile(&mut app, Vec2::ZERO, 12, 20);
    let mut facility = ProductionFacility::new();
    facility.input_amount = 4;
    facility.input_capacity = 20;
    let sink = app
        .world_mut()
        .spawn((facility, Transform::from_xyz(64.0, 0.0, 0.0)))
        .id();
    let hauler = common::spawn_hauler_at(&mut app, Vec2::ZERO);
    app.world_mut().entity_mut(hauler).insert((
        Cargo::empty(ResourceKind::Minerals),
        LogisticsReservation::new(source, sink, ResourceKind::Minerals, 12),
        top_down_2d_rts_prototype_nano_swarm::nanobot::HaulerLoading,
    ));

    app.update();

    let source_overlay = find_overlay_for(&mut app, source);
    let sink_overlay = find_overlay_for(&mut app, sink);
    assert_segment(
        &app,
        source_overlay,
        StructureOverlaySegmentKind::Physical,
        0.6,
        overlay_fill_color(StructureOverlayKind::Stockpile),
    );
    assert_segment(
        &app,
        source_overlay,
        StructureOverlaySegmentKind::OutgoingReserved,
        0.6,
        reservation_segment_color(StructureOverlaySegmentKind::OutgoingReserved),
    );
    assert_segment(
        &app,
        sink_overlay,
        StructureOverlaySegmentKind::IncomingReserved,
        0.6,
        reservation_segment_color(StructureOverlaySegmentKind::IncomingReserved),
    );

    app.world_mut()
        .entity_mut(source)
        .get_mut::<Stockpile>()
        .unwrap()
        .amount = 8;
    app.world_mut()
        .entity_mut(hauler)
        .get_mut::<Cargo>()
        .unwrap()
        .amount = 4;
    app.world_mut()
        .entity_mut(hauler)
        .get_mut::<LogisticsReservation>()
        .unwrap()
        .source_remaining = 8;
    app.update();

    assert_segment(
        &app,
        source_overlay,
        StructureOverlaySegmentKind::Physical,
        0.4,
        overlay_fill_color(StructureOverlayKind::Stockpile),
    );
    assert_segment(
        &app,
        source_overlay,
        StructureOverlaySegmentKind::OutgoingReserved,
        0.4,
        reservation_segment_color(StructureOverlaySegmentKind::OutgoingReserved),
    );
    let hauler_overlay = find_overlay_for(&mut app, hauler);
    assert_segment(
        &app,
        hauler_overlay,
        StructureOverlaySegmentKind::Physical,
        0.2,
        overlay_fill_color(StructureOverlayKind::Hauler),
    );

    app.world_mut()
        .entity_mut(sink)
        .get_mut::<ProductionFacility>()
        .unwrap()
        .input_amount = 8;
    app.world_mut()
        .entity_mut(hauler)
        .get_mut::<Cargo>()
        .unwrap()
        .amount = 8;
    app.world_mut()
        .entity_mut(hauler)
        .get_mut::<LogisticsReservation>()
        .unwrap()
        .destination_remaining = 8;
    app.update();

    assert_segment(
        &app,
        sink_overlay,
        StructureOverlaySegmentKind::Physical,
        0.4,
        overlay_fill_color(StructureOverlayKind::Facility),
    );
    assert_segment(
        &app,
        sink_overlay,
        StructureOverlaySegmentKind::IncomingReserved,
        0.4,
        reservation_segment_color(StructureOverlaySegmentKind::IncomingReserved),
    );
}

#[test]
fn hauler_overlay_spawns_only_when_loaded_and_uses_load_capacity() {
    let mut app = build_app();
    let hauler = common::spawn_hauler_at(&mut app, Vec2::ZERO);

    app.update();
    assert_no_overlay_for(&mut app, hauler);

    app.world_mut().entity_mut(hauler).insert(HaulerLoad {
        kind: ResourceKind::Minerals,
        amount: Tuning::default().logistics.hauler_carry_capacity / 2,
    });
    app.update();

    let overlay = find_overlay_for(&mut app, hauler);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Hauler);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Hauler, 0.5);
}

#[test]
fn hauler_overlay_despawns_when_load_is_removed() {
    let mut app = build_app();
    let hauler = common::spawn_hauler_at(&mut app, Vec2::ZERO);
    app.world_mut().entity_mut(hauler).insert(HaulerLoad {
        kind: ResourceKind::Minerals,
        amount: Tuning::default().logistics.hauler_carry_capacity,
    });

    app.update();
    let overlay = find_overlay_for(&mut app, hauler);
    assert!(app.world().get_entity(overlay).is_ok());

    app.world_mut().entity_mut(hauler).remove::<HaulerLoad>();
    app.update();

    assert!(app.world().get_entity(overlay).is_err());
    assert_no_overlay_for(&mut app, hauler);
}

#[test]
fn no_text_overlay_entities_are_spawned() {
    let mut app = build_app();
    let _deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 500,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(64.0, 0.0));
    app.world_mut().entity_mut(hauler).insert(HaulerLoad {
        kind: ResourceKind::Minerals,
        amount: 10,
    });

    app.update();

    let mut q = app
        .world_mut()
        .query::<(&StructureOverlay, Option<&Text2d>)>();
    for (overlay, text) in q.iter(app.world()) {
        assert!(
            text.is_none(),
            "overlay {:?} for {:?} must be bar-only, not Text2d",
            overlay.kind,
            overlay.target
        );
    }
}

#[test]
fn overlay_fill_reflects_live_state_changes() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 1000,
            capacity: 1000,
            radius: 32.0,
        },
    );

    app.update();
    let overlay = find_overlay_for(&mut app, deposit);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Deposit, 1.0);

    app.world_mut()
        .entity_mut(deposit)
        .get_mut::<ResourceDeposit>()
        .unwrap()
        .amount = 250;
    app.update();

    assert_fill_fraction(&app, overlay, StructureOverlayKind::Deposit, 0.25);
}

#[test]
fn overlay_position_tracks_target_world_transform() {
    let mut app = build_app();
    let far_pos = Vec2::new(
        -(MAP_WIDTH as f32 * ZONE_BLOCK_SIZE) * 0.5 + 16.0,
        -(MAP_HEIGHT as f32 * ZONE_BLOCK_SIZE) * 0.5 + 16.0,
    );
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: far_pos,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let deposit_radius = app
        .world()
        .entity(deposit)
        .get::<ResourceDeposit>()
        .unwrap()
        .radius;
    let expected_offset = overlay_label_offset_y(
        StructureOverlayKind::Deposit,
        Some(deposit_radius),
        &PresentationTuning::default(),
    );

    app.update();

    let overlay = find_overlay_for(&mut app, deposit);
    let translation = app
        .world()
        .entity(overlay)
        .get::<Transform>()
        .unwrap()
        .translation;
    assert!((translation.x - far_pos.x).abs() < 1.0);
    assert!((translation.y - (far_pos.y + expected_offset)).abs() < 1.0);
    assert_abs_diff_eq!(translation.z, STRUCTURE_OVERLAY_Z, epsilon = 1e-5);
}

#[test]
fn deposit_overlay_sits_above_deposit_circle() {
    let mut app = build_app();
    let pos = Vec2::new(2048.0, 1024.0);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: pos,
            amount: 250,
            capacity: 1000,
            radius: 96.0,
        },
    );

    app.update();

    let overlay = find_overlay_for(&mut app, deposit);
    let translation = app.world().entity(overlay).get::<Transform>().unwrap();
    let expected_y = pos.y + 96.0 + 12.0;
    assert!((translation.translation.y - expected_y).abs() < 1.0);
    assert!(translation.translation.y > pos.y);
}

#[test]
fn overlay_renders_above_gameplay_sprites() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );

    app.update();

    let overlay = find_overlay_for(&mut app, deposit);
    let z = app
        .world()
        .entity(overlay)
        .get::<Transform>()
        .unwrap()
        .translation
        .z;
    assert!(z > GAMEPLAY_SPRITE_Z);
    assert_abs_diff_eq!(z, STRUCTURE_OVERLAY_Z, epsilon = 1e-5);
}

#[test]
fn default_threshold_hides_overlay_at_boundary_and_shows_below() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let camera = app
        .world_mut()
        .spawn(CameraZoom2d {
            zoom: 7.99,
            ..default()
        })
        .id();

    app.update();
    let overlay = find_overlay_for(&mut app, deposit);
    assert_eq!(visibility_of(&app, overlay), Visibility::Inherited);

    app.world_mut()
        .entity_mut(camera)
        .get_mut::<CameraZoom2d>()
        .unwrap()
        .zoom = 8.0;
    app.update();
    assert_eq!(visibility_of(&app, overlay), Visibility::Hidden);
}

#[test]
fn configured_threshold_gates_visibility() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    app.world_mut()
        .resource_mut::<Tuning>()
        .presentation
        .overlay_zoom_threshold = 0.5;
    app.world_mut().spawn(CameraZoom2d {
        zoom: 1.0,
        ..default()
    });

    app.update();

    let overlay = find_overlay_for(&mut app, deposit);
    assert_eq!(visibility_of(&app, overlay), Visibility::Hidden);
}

#[test]
fn overlay_visibility_does_not_touch_unrelated_entities() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let unrelated = app
        .world_mut()
        .spawn((Transform::default(), Visibility::Inherited))
        .id();
    app.world_mut().spawn(CameraZoom2d {
        zoom: 10.0,
        ..default()
    });

    app.update();

    let overlay = find_overlay_for(&mut app, deposit);
    assert_eq!(visibility_of(&app, overlay), Visibility::Hidden);
    assert_eq!(visibility_of(&app, unrelated), Visibility::Inherited);
}

#[test]
fn overlay_is_removed_when_target_despawns() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );

    app.update();
    let overlay = find_overlay_for(&mut app, deposit);
    let fill = app
        .world()
        .entity(overlay)
        .get::<StructureOverlay>()
        .unwrap()
        .fill;

    app.world_mut().despawn(deposit);
    app.update();

    assert!(app.world().get_entity(overlay).is_err());
    assert!(app.world().get_entity(fill).is_err());
}

#[test]
fn overlay_spawns_once_and_persists_across_state_changes() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 1000,
            capacity: 1000,
            radius: 32.0,
        },
    );

    app.update();
    let overlay = find_overlay_for(&mut app, deposit);

    for new_amount in [900, 500, 100, 0] {
        app.world_mut()
            .entity_mut(deposit)
            .get_mut::<ResourceDeposit>()
            .unwrap()
            .amount = new_amount;
        app.update();
        assert_fill_fraction(
            &app,
            overlay,
            StructureOverlayKind::Deposit,
            fill_fraction(new_amount, 1000),
        );
        assert!(app.world().get_entity(overlay).is_ok());
    }

    for _ in 0..5 {
        app.update();
    }
    let mut q = app.world_mut().query::<&StructureOverlay>();
    let count = q.iter(app.world()).filter(|o| o.target == deposit).count();
    assert_eq!(count, 1);
}

#[test]
fn overlay_spawns_for_every_kind_at_once() {
    let mut app = build_app();
    let cell = IVec2::ZERO;
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 100,
            capacity: 1000,
            radius: 32.0,
        },
    );
    let stockpile = common::spawn_stockpile(&mut app, Vec2::new(64.0, 0.0), 50, 200);
    let facility = app
        .world_mut()
        .spawn((
            ProductionFacility::new(),
            Transform::from_translation(Vec3::new(128.0, 0.0, 0.0)),
        ))
        .id();
    let planned =
        common::spawn_planned_structure_of_kind_at_cell(&mut app, cell, PlannedKind::SinkStockpile);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let station = common::spawn_power_station(&mut app, swarm, common::cell_world_center(cell), 0);
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(256.0, 0.0));
    app.world_mut().entity_mut(hauler).insert(HaulerLoad {
        kind: ResourceKind::Minerals,
        amount: 20,
    });

    app.update();

    let targets = [deposit, stockpile, facility, planned, station, hauler];
    let mut kinds = Vec::with_capacity(targets.len());
    for target in targets {
        let overlay = find_overlay_for(&mut app, target);
        kinds.push(kind_of(&app, overlay));
    }
    assert_eq!(
        kinds,
        vec![
            StructureOverlayKind::Deposit,
            StructureOverlayKind::Stockpile,
            StructureOverlayKind::Facility,
            StructureOverlayKind::Planned,
            StructureOverlayKind::PowerStation,
            StructureOverlayKind::Hauler,
        ]
    );
}

// Regression: when a PlannedStructure is promoted in place to
// a Stockpile (the production code path), the stale Planned
// overlay must be replaced by a Stockpile overlay whose fill
// tracks the stockpile's amount/capacity. Before the fix the
// Planned overlay was left attached, kept reading the removed
// PlannedStructure component, and rendered a permanently empty
// bar even as the stockpile filled.
#[test]
fn overlay_kind_refreshes_when_planned_structure_is_promoted() {
    let mut app = build_app();
    let planned = common::spawn_planned_structure_of_kind_at_cell(
        &mut app,
        IVec2::ZERO,
        PlannedKind::SinkStockpile,
    );

    app.update();
    let planned_overlay = find_overlay_for(&mut app, planned);
    assert_eq!(
        kind_of(&app, planned_overlay),
        StructureOverlayKind::Planned
    );

    // Promote in place: drop PlannedStructure, stamp the
    // completed Stockpile payload. Mirrors
    // promote_planned_to_completion in src/nanobot/planned.rs.
    app.world_mut()
        .entity_mut(planned)
        .remove::<PlannedStructure>()
        .insert((
            Stockpile {
                kind: ResourceKind::Minerals,
                amount: 30,
                capacity: 100,
                radius: 32.0,
            },
            StockpileRole::Sink,
        ));

    app.update();

    // The stale Planned overlay must be gone; a fresh Stockpile
    // overlay must point at the same target and render the
    // stockpile's fill fraction.
    assert!(app.world().get_entity(planned_overlay).is_err());
    let overlay = find_overlay_for(&mut app, planned);
    assert_eq!(kind_of(&app, overlay), StructureOverlayKind::Stockpile);
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Stockpile, 0.3);

    // And it must keep tracking as the stockpile fills further.
    app.world_mut()
        .entity_mut(planned)
        .get_mut::<Stockpile>()
        .unwrap()
        .amount = 80;
    app.update();
    assert_fill_fraction(&app, overlay, StructureOverlayKind::Stockpile, 0.8);
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn find_overlay_for(app: &mut App, target: Entity) -> Entity {
    let world = app.world_mut();
    let mut q = world.query::<(Entity, &StructureOverlay)>();
    q.iter(world)
        .find(|(_, o)| o.target == target)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no StructureOverlay points at target {target:?}"))
}

fn find_condition_overlay_for(app: &mut App, target: Entity, kind: ConditionOverlayKind) -> Entity {
    let world = app.world_mut();
    let mut query = world.query::<(Entity, &ConditionOverlay)>();
    query
        .iter(world)
        .find(|(_, overlay)| overlay.target == target && overlay.kind == kind)
        .map(|(entity, _)| entity)
        .unwrap_or_else(|| panic!("no {kind:?} ConditionOverlay points at target {target:?}"))
}

fn assert_no_condition_overlay_for(app: &mut App, target: Entity) {
    let world = app.world_mut();
    let mut query = world.query::<&ConditionOverlay>();
    assert!(query.iter(world).all(|overlay| overlay.target != target));
}

fn assert_condition_fill(app: &App, overlay: Entity, expected_width: f32, expected_color: Color) {
    let overlay = app
        .world()
        .entity(overlay)
        .get::<ConditionOverlay>()
        .unwrap();
    let sprite = app.world().entity(overlay.fill).get::<Sprite>().unwrap();
    let size = sprite.custom_size.unwrap();
    assert_abs_diff_eq!(size.x, expected_width, epsilon = 0.01);
    let actual = sprite.color.to_srgba();
    let expected = expected_color.to_srgba();
    assert_abs_diff_eq!(actual.red, expected.red, epsilon = 1e-5);
    assert_abs_diff_eq!(actual.green, expected.green, epsilon = 1e-5);
    assert_abs_diff_eq!(actual.blue, expected.blue, epsilon = 1e-5);
    assert_abs_diff_eq!(actual.alpha, expected.alpha, epsilon = 1e-5);
}

fn assert_no_overlay_for(app: &mut App, target: Entity) {
    let world = app.world_mut();
    let mut q = world.query::<&StructureOverlay>();
    assert!(q.iter(world).all(|o| o.target != target));
}

fn kind_of(app: &App, overlay: Entity) -> StructureOverlayKind {
    app.world()
        .entity(overlay)
        .get::<StructureOverlay>()
        .unwrap()
        .kind
}

fn visibility_of(app: &App, entity: Entity) -> Visibility {
    app.world()
        .entity(entity)
        .get::<Visibility>()
        .copied()
        .unwrap()
}

fn assert_fill_fraction(app: &App, overlay: Entity, kind: StructureOverlayKind, expected: f32) {
    let overlay_component = app
        .world()
        .entity(overlay)
        .get::<StructureOverlay>()
        .unwrap();
    let fill = overlay_component.fill;
    let expected_width = overlay_bar_size(kind, &PresentationTuning::default()).x * expected;
    let (actual_size, actual_x, marker_present) = {
        let fill_ref = app.world().entity(fill);
        let sprite = fill_ref.get::<Sprite>().unwrap();
        let transform = fill_ref.get::<Transform>().unwrap();
        (
            sprite.custom_size.unwrap(),
            transform.translation.x,
            fill_ref.contains::<StructureOverlayFill>(),
        )
    };
    assert!(marker_present, "fill child must carry StructureOverlayFill");
    assert!(
        (actual_size.x - expected_width).abs() < 0.01,
        "fill width {} must match expected {} for {expected}",
        actual_size.x,
        expected_width
    );
    assert_abs_diff_eq!(
        actual_size.y,
        overlay_bar_size(kind, &PresentationTuning::default()).y,
        epsilon = 0.01
    );
    let expected_x =
        -(overlay_bar_size(kind, &PresentationTuning::default()).x - expected_width) / 2.0;
    assert!((actual_x - expected_x).abs() < 0.01);
}

fn assert_segment(
    app: &App,
    overlay: Entity,
    segment_kind: StructureOverlaySegmentKind,
    expected_fraction: f32,
    expected_color: Color,
) {
    let overlay = app
        .world()
        .entity(overlay)
        .get::<StructureOverlay>()
        .unwrap();
    let segment = match segment_kind {
        StructureOverlaySegmentKind::Physical => overlay.fill,
        StructureOverlaySegmentKind::OutgoingReserved => overlay.outgoing_reserved,
        StructureOverlaySegmentKind::IncomingReserved => overlay.incoming_reserved,
    };
    assert_eq!(
        app.world()
            .entity(segment)
            .get::<StructureOverlaySegment>()
            .unwrap()
            .kind,
        segment_kind
    );
    let sprite = app.world().entity(segment).get::<Sprite>().unwrap();
    let expected_size = overlay_bar_size(overlay.kind, &PresentationTuning::default());
    let actual_color = sprite.color.to_srgba();
    let expected_color = expected_color.to_srgba();
    assert_abs_diff_eq!(actual_color.red, expected_color.red, epsilon = 1e-5);
    assert_abs_diff_eq!(actual_color.green, expected_color.green, epsilon = 1e-5);
    assert_abs_diff_eq!(actual_color.blue, expected_color.blue, epsilon = 1e-5);
    assert_abs_diff_eq!(actual_color.alpha, expected_color.alpha, epsilon = 1e-5);
    assert!((sprite.custom_size.unwrap().x - expected_size.x * expected_fraction).abs() < 0.01);
    assert_abs_diff_eq!(
        sprite.custom_size.unwrap().y,
        expected_size.y,
        epsilon = 0.01
    );
}

#[test]
fn reservation_segments_cover_each_logistics_endpoint_direction() {
    let mut app = build_app();
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 20,
            capacity: 20,
            radius: 32.0,
        },
    );
    let source = common::spawn_stockpile(&mut app, Vec2::new(64.0, 0.0), 10, 20);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(128.0, 0.0), 10, 20);
    let mut facility = ProductionFacility::new();
    facility.input_capacity = 20;
    let terminal = app
        .world_mut()
        .spawn((facility, Transform::from_xyz(192.0, 0.0, 0.0)))
        .id();
    app.world_mut().spawn(LogisticsReservation::new(
        deposit,
        source,
        ResourceKind::Minerals,
        4,
    ));
    app.world_mut().spawn(LogisticsReservation::new(
        source,
        sink,
        ResourceKind::Minerals,
        6,
    ));
    app.world_mut().spawn(LogisticsReservation::new(
        sink,
        terminal,
        ResourceKind::Minerals,
        8,
    ));

    app.update();

    let deposit_overlay = find_overlay_for(&mut app, deposit);
    let source_overlay = find_overlay_for(&mut app, source);
    let sink_overlay = find_overlay_for(&mut app, sink);
    let terminal_overlay = find_overlay_for(&mut app, terminal);
    assert_segment(
        &app,
        deposit_overlay,
        StructureOverlaySegmentKind::OutgoingReserved,
        0.2,
        reservation_segment_color(StructureOverlaySegmentKind::OutgoingReserved),
    );
    assert_segment(
        &app,
        source_overlay,
        StructureOverlaySegmentKind::IncomingReserved,
        0.2,
        reservation_segment_color(StructureOverlaySegmentKind::IncomingReserved),
    );
    assert_segment(
        &app,
        source_overlay,
        StructureOverlaySegmentKind::OutgoingReserved,
        0.3,
        reservation_segment_color(StructureOverlaySegmentKind::OutgoingReserved),
    );
    assert_segment(
        &app,
        sink_overlay,
        StructureOverlaySegmentKind::IncomingReserved,
        0.3,
        reservation_segment_color(StructureOverlaySegmentKind::IncomingReserved),
    );
    assert_segment(
        &app,
        sink_overlay,
        StructureOverlaySegmentKind::OutgoingReserved,
        0.4,
        reservation_segment_color(StructureOverlaySegmentKind::OutgoingReserved),
    );
    assert_segment(
        &app,
        terminal_overlay,
        StructureOverlaySegmentKind::IncomingReserved,
        0.4,
        reservation_segment_color(StructureOverlaySegmentKind::IncomingReserved),
    );
    assert_segment(
        &app,
        terminal_overlay,
        StructureOverlaySegmentKind::OutgoingReserved,
        0.0,
        reservation_segment_color(StructureOverlaySegmentKind::OutgoingReserved),
    );
}
