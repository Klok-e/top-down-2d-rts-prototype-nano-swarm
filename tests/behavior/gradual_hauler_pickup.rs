//! Focused behavior coverage for gradual, ledger-neutral hauler pickup.

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Cargo, DirectMovementComponent, HaulerAssignment, LogisticsReservation, OwnerSwarm,
        PowerStation, ProductionFacility, SUPPORT_OPERATIONAL_HEALTH_THRESHOLD, Structure,
        StructureKind, SwarmId,
    },
    resources::{ResourceKind, ResourceLedger, Stockpile, StockpileRole},
};

#[path = "../common/mod.rs"]
mod common;

#[test]
fn hauler_reserves_partial_terminal_load_then_picks_it_up_gradually() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source_pos = Vec2::new(100.0, 0.0);
    let source_amount = 13;
    let source = common::spawn_sink_stockpile(&mut app, source_pos, source_amount, 100);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    let terminal = app
        .world_mut()
        .spawn((
            ProductionFacility::new(),
            OwnerSwarm(swarm),
            Transform::from_translation(Vec2::new(200.0, 0.0).extend(0.0)),
        ))
        .id();
    let hauler = common::spawn_hauler_at(&mut app, Vec2::ZERO);
    app.world_mut()
        .resource_mut::<ResourceLedger>()
        .add(ResourceKind::Minerals, source_amount);

    for _ in 0..120 {
        app.update();
        if app.world().get::<LogisticsReservation>(hauler).is_some() {
            break;
        }
    }

    let reservation = *app
        .world()
        .entity(hauler)
        .get::<LogisticsReservation>()
        .expect("the assigned hauler reserves its exact partial load");
    assert_eq!(reservation.source, source);
    assert_eq!(reservation.destination, terminal);
    assert_eq!(reservation.amount, source_amount);
    assert_eq!(reservation.kind, ResourceKind::Minerals);
    assert_eq!(
        app.world()
            .entity(source)
            .get::<Stockpile>()
            .unwrap()
            .amount,
        source_amount,
        "assignment and reservation do not move minerals",
    );
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        source_amount,
        "reservation does not change owning swarm minerals",
    );
    assert!(
        app.world().entity(hauler).get::<Cargo>().is_none(),
        "cargo appears only when physical pickup starts",
    );

    app.world_mut()
        .entity_mut(hauler)
        .insert(Transform::from_translation(Vec3::new(32.0, 0.0, 0.0)))
        .remove::<DirectMovementComponent>();
    for _ in 0..common::material_pulse_ticks(app.world(), 1) {
        app.update();
    }

    let stockpile_amount = app
        .world()
        .entity(source)
        .get::<Stockpile>()
        .unwrap()
        .amount;
    let cargo = app
        .world()
        .entity(hauler)
        .get::<Cargo>()
        .expect("loading creates explicit hauler cargo");
    assert_eq!(cargo.kind, ResourceKind::Minerals);
    assert_eq!(
        cargo.amount,
        Tuning::default().logistics.hauler_transfer_per_pulse
    );
    assert_eq!(
        stockpile_amount,
        source_amount - Tuning::default().logistics.hauler_transfer_per_pulse
    );
    let remaining_claim = app
        .world()
        .entity(hauler)
        .get::<LogisticsReservation>()
        .expect("reservation remains throughout gradual loading");
    assert_eq!(
        remaining_claim.source_remaining,
        source_amount - Tuning::default().logistics.hauler_transfer_per_pulse,
        "physical pickup releases only the transferred source claim",
    );
    assert_eq!(
        remaining_claim.destination_remaining, source_amount,
        "destination claim remains intact until unloading",
    );
    assert_eq!(
        stockpile_amount + cargo.amount,
        source_amount,
        "one loading tick moves equal amounts out of the stockpile and into cargo",
    );
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        source_amount,
        "pickup keeps cargo in owning swarm ledger total",
    );
}

#[test]
fn same_tick_haulers_reserve_only_available_source_and_destination() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_stockpile(&mut app, Vec2::new(100.0, 0.0), 25, 100);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(200.0, 0.0), 0, 25);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));
    let first = common::spawn_hauler_at(&mut app, Vec2::ZERO);
    let second = common::spawn_hauler_at(&mut app, Vec2::ZERO);

    for _ in 0..120 {
        app.update();
        if [first, second]
            .iter()
            .all(|entity| app.world().get::<LogisticsReservation>(*entity).is_some())
        {
            break;
        }
    }

    let reservations = [first, second]
        .into_iter()
        .filter_map(|hauler| {
            app.world()
                .entity(hauler)
                .get::<LogisticsReservation>()
                .copied()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reservations.len(),
        2,
        "both haulers can claim a partial trip"
    );
    assert_eq!(
        reservations.iter().map(|claim| claim.amount).sum::<u32>(),
        25,
        "same-tick claims cannot exceed source amount or destination capacity",
    );
}

#[test]
fn hauler_unloads_into_stockpile_gradually_and_ledger_neutrally() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_stockpile(&mut app, Vec2::ZERO, 0, 100);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 3, 100);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(68.0, 0.0));
    let mut reservation = LogisticsReservation::new(source, sink, ResourceKind::Minerals, 10);
    reservation.source_remaining = 0;
    app.world_mut().entity_mut(hauler).insert((
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 10,
        },
        HaulerAssignment {
            source,
            sink,
            pickup_role: StockpileRole::Source,
        },
        reservation,
    ));
    app.world_mut()
        .resource_mut::<ResourceLedger>()
        .add(ResourceKind::Minerals, 13);

    for _ in 0..500 {
        app.update();
        if app.world().entity(sink).get::<Stockpile>().unwrap().amount > 3 {
            break;
        }
    }

    assert_eq!(
        app.world().entity(sink).get::<Stockpile>().unwrap().amount,
        4
    );
    assert_eq!(app.world().entity(hauler).get::<Cargo>().unwrap().amount, 9);
    let reservation = app
        .world()
        .entity(hauler)
        .get::<LogisticsReservation>()
        .unwrap();
    assert_eq!(reservation.source_remaining, 0);
    assert_eq!(reservation.destination_remaining, 9);
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total(ResourceKind::Minerals),
        13,
        "unloading changes location, not swarm ownership",
    );
}

#[test]
fn simultaneous_hauler_unloads_into_stockpile_conserve_all_cargo() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_stockpile(&mut app, Vec2::ZERO, 0, 100);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 3, 100);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));

    let mut haulers = Vec::new();
    for x in [-68.0, 68.0] {
        let hauler = common::spawn_hauler_at(&mut app, Vec2::new(x, 0.0));
        let mut reservation = LogisticsReservation::new(source, sink, ResourceKind::Minerals, 10);
        reservation.source_remaining = 0;
        app.world_mut().entity_mut(hauler).insert((
            Cargo {
                kind: ResourceKind::Minerals,
                amount: 10,
            },
            HaulerAssignment {
                source,
                sink,
                pickup_role: StockpileRole::Source,
            },
            reservation,
        ));
        haulers.push(hauler);
    }

    for _ in 0..500 {
        app.update();
        if app.world().entity(sink).get::<Stockpile>().unwrap().amount > 3 {
            break;
        }
    }

    let delivered = Tuning::default().logistics.hauler_transfer_per_pulse * haulers.len() as u32;
    assert_eq!(
        app.world().entity(sink).get::<Stockpile>().unwrap().amount,
        3 + delivered,
        "same-tick destination updates accumulate instead of overwriting each other",
    );
    let carried = haulers
        .into_iter()
        .map(|hauler| app.world().entity(hauler).get::<Cargo>().unwrap().amount)
        .sum::<u32>();
    assert_eq!(
        app.world().entity(sink).get::<Stockpile>().unwrap().amount + carried,
        23,
        "unloading changes mineral location without changing the physical total",
    );
}

#[test]
fn simultaneous_haulers_unload_against_exact_independent_reservations() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_stockpile(&mut app, Vec2::ZERO, 0, 100);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 0, 20);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));

    let haulers = [
        common::spawn_hauler_at(&mut app, Vec2::new(-68.0, 0.0)),
        common::spawn_hauler_at(&mut app, Vec2::new(68.0, 0.0)),
    ];
    for hauler in haulers {
        let mut reservation = LogisticsReservation::new(source, sink, ResourceKind::Minerals, 10);
        reservation.source_remaining = 0;
        app.world_mut().entity_mut(hauler).insert((
            Cargo {
                kind: ResourceKind::Minerals,
                amount: 10,
            },
            HaulerAssignment {
                source,
                sink,
                pickup_role: StockpileRole::Source,
            },
            reservation,
        ));
    }

    for _ in 0..500 {
        app.update();
        if app.world().entity(sink).get::<Stockpile>().unwrap().amount > 0 {
            break;
        }
    }

    assert_eq!(
        app.world().entity(sink).get::<Stockpile>().unwrap().amount,
        Tuning::default().logistics.hauler_transfer_per_pulse * haulers.len() as u32,
        "completed same-tick deliveries release capacity for later reserved Haulers",
    );
    for hauler in haulers {
        assert_eq!(
            app.world().entity(hauler).get::<Cargo>().unwrap().amount,
            10 - Tuning::default().logistics.hauler_transfer_per_pulse,
        );
    }
}

#[test]
fn hauler_unloads_into_facility_gradually() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 0, 100);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    let sink = app
        .world_mut()
        .spawn((
            ProductionFacility::new(),
            OwnerSwarm(swarm),
            Transform::default(),
        ))
        .id();
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(68.0, 0.0));
    let mut reservation = LogisticsReservation::new(source, sink, ResourceKind::Minerals, 10);
    reservation.source_remaining = 0;
    app.world_mut().entity_mut(hauler).insert((
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 10,
        },
        HaulerAssignment {
            source,
            sink,
            pickup_role: StockpileRole::Sink,
        },
        reservation,
    ));

    for _ in 0..500 {
        app.update();
        if app
            .world()
            .entity(sink)
            .get::<ProductionFacility>()
            .unwrap()
            .input_amount
            > 0
        {
            break;
        }
    }

    assert_eq!(
        app.world()
            .entity(sink)
            .get::<ProductionFacility>()
            .unwrap()
            .input_amount,
        Tuning::default().logistics.hauler_transfer_per_pulse,
    );
    assert_eq!(app.world().entity(hauler).get::<Cargo>().unwrap().amount, 9);
}

#[test]
fn hauler_unloads_into_power_station_gradually() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 0, 100);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    let station = PowerStation::with_tuning(&Tuning::default());
    let sink = app
        .world_mut()
        .spawn((station, OwnerSwarm(swarm), Transform::default()))
        .id();
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(68.0, 0.0));
    let mut reservation = LogisticsReservation::new(source, sink, ResourceKind::Minerals, 10);
    reservation.source_remaining = 0;
    app.world_mut().entity_mut(hauler).insert((
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 10,
        },
        HaulerAssignment {
            source,
            sink,
            pickup_role: StockpileRole::Sink,
        },
        reservation,
    ));

    for _ in 0..500 {
        app.update();
        if app
            .world()
            .entity(sink)
            .get::<PowerStation>()
            .unwrap()
            .amount
            > 0
        {
            break;
        }
    }

    assert_eq!(
        app.world()
            .entity(sink)
            .get::<PowerStation>()
            .unwrap()
            .amount,
        Tuning::default().logistics.hauler_transfer_per_pulse,
    );
    assert_eq!(app.world().entity(hauler).get::<Cargo>().unwrap().amount, 9);
}

#[test]
fn hauler_delivers_minerals_to_a_power_station_with_free_space() {
    let mut app = common::sim_app_with_logistics_planned();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source_pos = Vec2::new(108.0, 36.0);
    let cell = IVec2::new(2, 0);
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(IVec2::ZERO, IntentKind::Build, SwarmId::PLAYER);
        grid.paint(cell, IntentKind::Build, SwarmId::PLAYER);
    }
    let source = common::spawn_sink_stockpile(&mut app, source_pos, 1000, 1000);
    let station = common::spawn_power_station(&mut app, swarm, common::cell_world_center(cell), 0);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    common::spawn_hauler_at(&mut app, source_pos + Vec2::X * 68.0);

    for _ in 0..4_000 {
        app.update();
    }

    let station = app.world().get::<PowerStation>(station).unwrap();
    assert!(
        station.amount > 0,
        "the Hauler delivered minerals to the station; amount = {}",
        station.amount
    );
    let source = app.world().entity(source).get::<Stockpile>().unwrap();
    assert!(
        source.amount < 1000,
        "the source stockpile lost material to the Hauler; amount = {}",
        source.amount
    );
}

#[test]
fn loaded_hauler_from_source_reroutes_only_to_same_swarm_sink() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_stockpile(&mut app, Vec2::new(-200.0, 0.0), 0, 100);
    let full_sink = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 100, 100);
    let replacement_pos = Vec2::new(250.0, 0.0);
    let replacement = common::spawn_sink_stockpile(&mut app, replacement_pos, 0, 100);
    for stockpile in [source, full_sink, replacement] {
        app.world_mut()
            .entity_mut(stockpile)
            .insert(OwnerSwarm(swarm));
    }
    let terminal = app
        .world_mut()
        .spawn((
            ProductionFacility::new(),
            OwnerSwarm(swarm),
            Transform::from_translation(Vec2::new(400.0, 0.0).extend(0.0)),
        ))
        .id();
    let enemy_swarm = app.world_mut().spawn(SwarmId(99)).id();
    app.world_mut().spawn((
        ProductionFacility::new(),
        OwnerSwarm(enemy_swarm),
        Transform::from_translation(Vec2::new(0.0, 200.0).extend(0.0)),
    ));
    app.update();
    let mut condition = Structure::new(StructureKind::Basic);
    condition.health = SUPPORT_OPERATIONAL_HEALTH_THRESHOLD - 1;
    app.world_mut().entity_mut(source).insert(condition);
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(100.0, 0.0));
    let mut reservation = LogisticsReservation::new(source, full_sink, ResourceKind::Minerals, 10);
    reservation.source_remaining = 0;
    app.world_mut().entity_mut(hauler).insert((
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 10,
        },
        HaulerAssignment {
            source,
            sink: full_sink,
            pickup_role: StockpileRole::Source,
        },
        reservation,
    ));

    for _ in 0..120 {
        app.update();
        if app
            .world()
            .get::<HaulerAssignment>(hauler)
            .is_some_and(|a| a.sink == replacement)
        {
            break;
        }
    }

    let assignment = app
        .world()
        .entity(hauler)
        .get::<HaulerAssignment>()
        .expect("loaded cargo keeps physical transport assignment");
    assert_eq!(assignment.sink, replacement);
    assert_eq!(
        app.world().entity(hauler).get::<Cargo>().unwrap().amount,
        10
    );
    assert_eq!(
        app.world()
            .entity(terminal)
            .get::<ProductionFacility>()
            .unwrap()
            .input_amount,
        0,
        "Source-tier cargo cannot bypass Sink stockpiles for a terminal",
    );
    let movement = app
        .world()
        .entity(hauler)
        .get::<DirectMovementComponent>()
        .expect("hauler physically travels to replacement Sink stockpile");
    assert!(movement.xy.distance(Vec2::new(182.0, 0.0)) < 0.001);
    let reservation = app
        .world()
        .entity(hauler)
        .get::<LogisticsReservation>()
        .unwrap();
    assert_eq!(reservation.destination, replacement);
    assert_eq!(reservation.destination_remaining, 10);
}

#[test]
fn loaded_hauler_returns_to_source_when_destination_is_missing_and_no_terminal_exists() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source_pos = Vec2::new(-100.0, 0.0);
    let source = common::spawn_sink_stockpile(&mut app, source_pos, 0, 100);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    let missing = app.world_mut().spawn_empty().id();
    app.world_mut().despawn(missing);
    let hauler = common::spawn_hauler_at(&mut app, Vec2::ZERO);
    let mut reservation = LogisticsReservation::new(source, missing, ResourceKind::Minerals, 10);
    reservation.source_remaining = 0;
    app.world_mut().entity_mut(hauler).insert((
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 10,
        },
        HaulerAssignment {
            source,
            sink: missing,
            pickup_role: StockpileRole::Sink,
        },
        reservation,
    ));

    for _ in 0..120 {
        app.update();
        if app
            .world()
            .get::<HaulerAssignment>(hauler)
            .is_some_and(|a| a.sink == source)
        {
            break;
        }
    }

    assert_eq!(
        app.world()
            .entity(hauler)
            .get::<HaulerAssignment>()
            .unwrap()
            .sink,
        source,
    );
    assert_eq!(
        app.world().entity(hauler).get::<Cargo>().unwrap().amount,
        10
    );
    let return_goal = app
        .world()
        .entity(hauler)
        .get::<DirectMovementComponent>()
        .unwrap()
        .xy;
    assert!(
        return_goal.distance(Vec2::new(-32.0, 0.0)) < 0.001,
        "fallback remains a physical return trip"
    );
}

#[test]
fn owned_hauler_waits_and_releases_claim_when_only_foreign_or_unowned_destinations_exist() {
    let mut app = common::sim_app_with_gather_haul();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let enemy = app.world_mut().spawn(SwarmId(9)).id();
    let source = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 0, 0);
    let foreign = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 0, 100);
    let unowned = common::spawn_sink_stockpile(&mut app, Vec2::new(50.0, 0.0), 0, 100);
    app.world_mut()
        .entity_mut(source)
        .insert(OwnerSwarm(player));
    app.world_mut()
        .entity_mut(foreign)
        .insert(OwnerSwarm(enemy));
    let hauler = common::spawn_hauler_at(&mut app, Vec2::ZERO);
    let mut reservation = LogisticsReservation::new(source, foreign, ResourceKind::Minerals, 10);
    reservation.source_remaining = 0;
    app.world_mut().entity_mut(hauler).insert((
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 10,
        },
        HaulerAssignment {
            source,
            sink: foreign,
            pickup_role: StockpileRole::Sink,
        },
        reservation,
    ));

    app.update();

    assert_eq!(
        app.world()
            .entity(foreign)
            .get::<Stockpile>()
            .unwrap()
            .amount,
        0
    );
    assert_eq!(
        app.world()
            .entity(unowned)
            .get::<Stockpile>()
            .unwrap()
            .amount,
        0
    );
    assert_eq!(
        app.world().entity(hauler).get::<Cargo>().unwrap().amount,
        10
    );
    assert!(
        app.world()
            .entity(hauler)
            .get::<DirectMovementComponent>()
            .is_none()
    );
    assert_eq!(
        app.world()
            .entity(hauler)
            .get::<LogisticsReservation>()
            .unwrap()
            .destination_remaining,
        0,
    );
}

#[test]
fn same_tick_reroutes_cannot_overbook_replacement_capacity() {
    let mut app = common::sim_app_with_gather_haul();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let source = common::spawn_sink_stockpile(&mut app, Vec2::new(-200.0, 0.0), 0, 0);
    let full = common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 100, 100);
    let replacement = common::spawn_sink_stockpile(&mut app, Vec2::new(200.0, 0.0), 0, 15);
    for stockpile in [source, full, replacement] {
        app.world_mut()
            .entity_mut(stockpile)
            .insert(OwnerSwarm(swarm));
    }
    let haulers = [
        common::spawn_hauler_at(&mut app, Vec2::new(100.0, -40.0)),
        common::spawn_hauler_at(&mut app, Vec2::new(100.0, 40.0)),
    ];
    for hauler in haulers {
        let mut reservation = LogisticsReservation::new(source, full, ResourceKind::Minerals, 10);
        reservation.source_remaining = 0;
        app.world_mut().entity_mut(hauler).insert((
            Cargo {
                kind: ResourceKind::Minerals,
                amount: 10,
            },
            HaulerAssignment {
                source,
                sink: full,
                pickup_role: StockpileRole::Source,
            },
            reservation,
        ));
    }

    for _ in 0..120 {
        app.update();
        if haulers.iter().any(|entity| {
            app.world()
                .get::<LogisticsReservation>(*entity)
                .is_some_and(|r| r.destination == replacement && r.destination_remaining > 0)
        }) && haulers.iter().all(|entity| {
            app.world()
                .get::<LogisticsReservation>(*entity)
                .is_some_and(|r| r.destination == replacement || r.destination_remaining == 0)
        }) {
            break;
        }
    }

    let claims = haulers
        .into_iter()
        .map(|hauler| {
            *app.world()
                .entity(hauler)
                .get::<LogisticsReservation>()
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert!(
        claims.iter().all(|claim| claim.destination == replacement),
        "each Hauler unloads what fits at the nearest room",
    );
    assert_eq!(
        claims
            .iter()
            .map(|claim| claim.destination_remaining)
            .sum::<u32>(),
        15,
        "the two loads share the replacement's room without overbooking it",
    );
}

#[test]
fn admitted_loader_finishes_a_material_pulse_during_friendly_transit_overlap() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{
            Commitment, HaulerLoading, MaterialWorkProgress, NanobotSimulationSet,
            hauler_load_system,
        },
        navigation::BODY_RADIUS,
    };

    let mut app = common::sim_app_with_movement();
    app.add_systems(
        FixedUpdate,
        hauler_load_system.after(NanobotSimulationSet::Movement),
    );
    let source = common::spawn_stockpile(&mut app, Vec2::new(432., 252.), 20, 30);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(700., 252.), 0, 30);
    let loading_position = Vec2::new(432., 324.);
    let loader = common::spawn_hauler_at(&mut app, loading_position);
    let interval = app
        .world()
        .resource::<Tuning>()
        .logistics
        .material_work_ticks;
    app.world_mut().get_mut::<Transform>(source).unwrap().scale = Vec3::new(4.5, 1.125, 1.);
    app.world_mut().entity_mut(loader).insert((
        Commitment::Working,
        HaulerAssignment {
            source,
            sink,
            pickup_role: StockpileRole::Source,
        },
        HaulerLoading,
        Cargo::empty(ResourceKind::Minerals),
        LogisticsReservation::new(source, sink, ResourceKind::Minerals, 4),
        MaterialWorkProgress {
            ticks_elapsed: interval - 1,
        },
    ));

    let passer = common::spawn_worker_at(&mut app, loading_position - Vec2::X * 20.);
    app.world_mut()
        .entity_mut(passer)
        .insert(DirectMovementComponent {
            xy: loading_position + Vec2::X * 100.,
            stop_radius: 0.,
            interaction: None,
            speed: None,
        });
    app.update();
    let position = |bot| {
        app.world()
            .get::<Transform>(bot)
            .unwrap()
            .translation
            .truncate()
    };
    assert!(position(passer).distance(loading_position) < 2. * BODY_RADIUS);
    assert_eq!(position(loader), loading_position);
    assert_eq!(app.world().get::<Cargo>(loader).unwrap().amount, 1);
    assert_eq!(app.world().get::<Stockpile>(source).unwrap().amount, 19);
    assert_eq!(
        app.world()
            .get::<LogisticsReservation>(loader)
            .unwrap()
            .source_remaining,
        3,
    );
}
