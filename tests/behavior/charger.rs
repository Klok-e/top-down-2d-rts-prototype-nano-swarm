//! Integration tests for Charge and radius charging: Defenders drain Charge,
//! and every pulse an operational Charger restores full Charge to friendly
//! Defenders within its radius, paying minerals in proportion to the Charge
//! restored. Pure Charge and Charger helpers are unit-tested in
//! `src/nanobot/charge.rs`.

use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;

use approx::assert_abs_diff_eq;
use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    ai::AiPlugin,
    battle_statistics::BattleCounters,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Cargo, Charge, Charger, Health, LogisticsReservation, NanobotBundle, NanobotPlugin,
        NanobotType, OwnerSwarm, PowerNetworks, PowerShortfalls, PowerStation, Structure,
        StructureKind, Swarm, SwarmId, SwarmMember, WithinChargerRadius, charger_coverage_system,
        charger_pulse_system, nanobot_death_cleanup_system, power_network_system,
    },
    resources::{ResourceKind, ResourceLedger},
};

#[path = "../common/mod.rs"]
mod common;

const RIVAL: SwarmId = SwarmId(1);

fn build_app() -> App {
    common::sim_app_with_charge_planned()
}

fn read_charge(app: &App, defender: Entity) -> Option<f32> {
    app.world()
        .entity(defender)
        .get::<Charge>()
        .map(|c| c.current)
}

/// Power networks, pulse and coverage systems alone, pulsing every update.
fn pulse_app() -> App {
    let mut app = App::new();
    let mut tuning = Tuning::default();
    tuning.charge.pulse_interval_ticks = 1;
    app.insert_resource(tuning)
        .init_resource::<ResourceLedger>()
        .init_resource::<BattleCounters>()
        .init_resource::<PowerNetworks>()
        .init_resource::<PowerShortfalls>()
        .add_systems(
            Update,
            (
                power_network_system,
                charger_pulse_system,
                charger_coverage_system,
            )
                .chain(),
        );
    app
}

fn spawn_swarm(app: &mut App, id: SwarmId) -> Entity {
    app.world_mut().spawn((Swarm {}, id)).id()
}

/// An operational Charger owned by `swarm`, powered by a Power Station
/// touching it from below that holds `amount` minerals, with the same minerals
/// on the swarm's ledger. Returns the Charger and the station.
fn spawn_stocked_charger(
    app: &mut App,
    swarm: Entity,
    position: Vec2,
    amount: u32,
) -> (Entity, Entity) {
    let id = *app.world().get::<SwarmId>(swarm).unwrap();
    app.world_mut()
        .resource_mut::<ResourceLedger>()
        .add_for(id, ResourceKind::Minerals, amount);
    let charger = app
        .world_mut()
        .spawn((
            Charger::new(IVec2::ZERO),
            OwnerSwarm(swarm),
            Structure::new(StructureKind::Basic),
            Transform::from_translation(position.extend(0.0)),
        ))
        .id();
    let station = app
        .world_mut()
        .spawn((
            PowerStation {
                amount,
                ..PowerStation::with_tuning(&Tuning::default())
            },
            OwnerSwarm(swarm),
            Structure::new(StructureKind::Basic),
            Transform::from_translation((position - Vec2::Y * 64.0).extend(0.0)),
        ))
        .id();
    (charger, station)
}

fn spawn_defender(app: &mut App, swarm: SwarmId, position: Vec2, charge: f32) -> Entity {
    app.world_mut()
        .spawn((
            NanobotBundle {
                nanobot_type: NanobotType::Defender,
                swarm_member: SwarmMember(swarm),
                ..default()
            },
            Transform::from_translation(position.extend(0.0)),
            Charge {
                current: charge,
                max: 1.0,
            },
        ))
        .id()
}

fn station_amount(app: &App, station: Entity) -> u32 {
    app.world().get::<PowerStation>(station).unwrap().amount
}

fn pulses_and_spending(app: &App, swarm: SwarmId) -> (u64, u64) {
    let totals = app.world().resource::<BattleCounters>().totals_for(swarm);
    (totals.charger_pulses, totals.minerals_consumed)
}

#[test]
fn one_pulse_restores_every_friendly_defender_within_the_radius() {
    let mut app = pulse_app();
    let radius = Tuning::default().charge.charging_radius;
    let swarm = spawn_swarm(&mut app, SwarmId::PLAYER);
    spawn_swarm(&mut app, RIVAL);
    let (_, station) = spawn_stocked_charger(&mut app, swarm, Vec2::ZERO, 10);
    let center = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::ZERO, 0.5);
    let edge = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::X * (radius - 1.0), 0.5);
    let outside = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::Y * (radius + 1.0), 0.5);
    let hostile = spawn_defender(&mut app, RIVAL, Vec2::NEG_X * 10.0, 0.5);

    app.update();

    assert_eq!(read_charge(&app, center), Some(1.0));
    assert_eq!(read_charge(&app, edge), Some(1.0));
    assert_eq!(read_charge(&app, outside), Some(0.5));
    assert_eq!(read_charge(&app, hostile), Some(0.5));
    assert_eq!(
        station_amount(&app, station),
        8,
        "two half Charges cost two minerals"
    );
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        8
    );
    assert_eq!(pulses_and_spending(&app, SwarmId::PLAYER), (1, 2));
}

#[test]
fn overlapping_radii_charge_a_defender_once_per_pulse() {
    let mut app = pulse_app();
    let swarm = spawn_swarm(&mut app, SwarmId::PLAYER);
    let (_, first) = spawn_stocked_charger(&mut app, swarm, Vec2::NEG_X * 300.0, 10);
    let (_, second) = spawn_stocked_charger(&mut app, swarm, Vec2::X * 300.0, 10);
    let defender = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::ZERO, 0.0);

    app.update();

    assert_eq!(read_charge(&app, defender), Some(1.0));
    assert_eq!(
        station_amount(&app, first) + station_amount(&app, second),
        18,
        "one full Charge costs two minerals however many radii cover the Defender"
    );
    assert_eq!(pulses_and_spending(&app, SwarmId::PLAYER), (1, 2));
}

#[test]
fn charge_costs_minerals_in_proportion_and_carries_fractions_on_the_station() {
    let mut app = pulse_app();
    let swarm = spawn_swarm(&mut app, SwarmId::PLAYER);
    let (_, station) = spawn_stocked_charger(&mut app, swarm, Vec2::ZERO, 10);
    let defender = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::ZERO, 0.75);

    app.update();
    assert_eq!(
        station_amount(&app, station),
        9,
        "half a mineral takes a whole one"
    );
    assert_abs_diff_eq!(
        app.world()
            .get::<PowerStation>(station)
            .unwrap()
            .mineral_credit,
        0.5
    );

    app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.75;
    app.update();
    assert_eq!(read_charge(&app, defender), Some(1.0));
    assert_eq!(station_amount(&app, station), 9, "the carried half pays");
    assert_abs_diff_eq!(
        app.world()
            .get::<PowerStation>(station)
            .unwrap()
            .mineral_credit,
        0.0
    );
    assert_eq!(pulses_and_spending(&app, SwarmId::PLAYER), (2, 1));
}

#[test]
fn a_charger_whose_network_cannot_pay_charges_nobody() {
    let mut app = pulse_app();
    let swarm = spawn_swarm(&mut app, SwarmId::PLAYER);
    let (_, empty) = spawn_stocked_charger(&mut app, swarm, Vec2::ZERO, 0);
    let (_, short) = spawn_stocked_charger(&mut app, swarm, Vec2::X * 2000.0, 1);
    let beside_empty = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::ZERO, 0.0);
    let beside_short = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::X * 2000.0, 0.0);

    app.update();

    assert_eq!(read_charge(&app, beside_empty), Some(0.0));
    assert_eq!(read_charge(&app, beside_short), Some(0.0));
    assert_eq!(station_amount(&app, empty), 0);
    assert_eq!(
        station_amount(&app, short),
        1,
        "a full Charge needs two minerals"
    );
    assert_eq!(pulses_and_spending(&app, SwarmId::PLAYER), (0, 0));
}

#[test]
fn defenders_within_an_operational_friendly_radius_get_the_charger_bonus() {
    let mut app = pulse_app();
    let radius = Tuning::default().charge.charging_radius;
    let swarm = spawn_swarm(&mut app, SwarmId::PLAYER);
    spawn_swarm(&mut app, RIVAL);
    let (stocked, _) = spawn_stocked_charger(&mut app, swarm, Vec2::ZERO, 10);
    let (empty, _) = spawn_stocked_charger(&mut app, swarm, Vec2::X * 2000.0, 0);
    let inside = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::Y * (radius - 1.0), 1.0);
    let outside = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::Y * (radius + 1.0), 1.0);
    let hostile = spawn_defender(&mut app, RIVAL, Vec2::ZERO, 1.0);
    let beside_empty = spawn_defender(&mut app, SwarmId::PLAYER, Vec2::X * 2000.0, 1.0);

    app.update();

    let marked = |entity: Entity| app.world().entity(entity).contains::<WithinChargerRadius>();
    assert!(marked(inside));
    assert!(!marked(outside));
    assert!(!marked(hostile), "an enemy Charger lends no bonus");
    assert!(!marked(beside_empty), "an unpowered Charger lends no bonus");
    let in_radius = |charger: Entity| {
        app.world()
            .get::<Charger>(charger)
            .unwrap()
            .defender_in_radius
    };
    assert!(in_radius(stocked));
    assert!(in_radius(empty));

    app.world_mut()
        .entity_mut(inside)
        .get_mut::<Transform>()
        .unwrap()
        .translation = Vec3::new(0.0, radius + 1.0, 0.0);
    app.update();
    assert!(!app.world().entity(inside).contains::<WithinChargerRadius>());
}

#[test]
fn empty_charge_never_damages_a_defender() {
    let mut app = build_app();
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let defender = common::spawn_defender_at(&mut app, Vec2::ZERO);
    app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.0;

    for _ in 0..600 {
        app.update();
    }

    assert_eq!(read_charge(&app, defender), Some(0.0));
    assert_eq!(
        app.world().get::<Health>(defender).unwrap().current,
        Tuning::default().combat.nanobot_max_health
    );
}

#[test]
fn charge_plugin_charges_defenders_within_a_supplied_chargers_radius() {
    let mut app = common::sim_app_with_charge();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    common::spawn_supplied_charger(&mut app, swarm, SwarmId::PLAYER, cell);
    let defender = common::spawn_defender_at(
        &mut app,
        common::cell_world_center(cell) + Vec2::X * Tuning::default().charge.charging_radius * 0.5,
    );
    app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.1;

    for _ in 0..Tuning::default().charge.pulse_interval_ticks {
        app.update();
    }

    assert_eq!(
        read_charge(&app, defender),
        Some(Tuning::default().charge.max_charge)
    );
    assert!(
        app.world()
            .entity(defender)
            .contains::<WithinChargerRadius>()
    );
}

#[test]
fn only_defenders_have_charge_component() {
    // Acceptance: "Only Defenders use Charge." The Charge
    // component is only inserted on Defenders, and the charge
    // systems filter on NanobotType::Defender. The test
    // spawns a Worker, a Hauler, and a Defender, asserts the
    // Charge component is only present on the Defender, and
    // runs a few ticks to verify the drain does not touch
    // the other types.
    let mut app = build_app();
    let _swarm = common::spawn_swarm_at(&mut app, Vec2::new(0.0, 0.0));

    let worker = common::spawn_worker_at(&mut app, Vec2::new(0.0, 0.0));
    let hauler = common::spawn_hauler_at(&mut app, Vec2::new(0.0, 0.0));
    let defender = common::spawn_defender_at(&mut app, Vec2::new(0.0, 0.0));

    // Pre-condition: only the defender has Charge.
    assert!(app.world().entity(worker).get::<Charge>().is_none());
    assert!(app.world().entity(hauler).get::<Charge>().is_none());
    assert!(app.world().entity(defender).get::<Charge>().is_some());

    for _ in 0..5 {
        app.update();
    }

    // Drain only affected the defender. Worker and Hauler
    // still have no Charge component.
    assert!(app.world().entity(worker).get::<Charge>().is_none());
    assert!(app.world().entity(hauler).get::<Charge>().is_none());
    let defender_charge = read_charge(&app, defender).expect("defender has Charge");
    // Defender drained 5 ticks with no Charger to restore it.
    assert!(defender_charge < Tuning::default().charge.max_charge);
    assert!(defender_charge > 0.0);
}

#[test]
fn defender_charge_drains_passively_when_idle() {
    // Acceptance: "Defenders use Charge." A defender with
    // a Charge component must see the charge decrease over
    // time even when no charger is reachable. The drain
    // rate is Tuning::default().charge.drain_per_tick per tick.
    let mut app = build_app();
    let _swarm = common::spawn_swarm_at(&mut app, Vec2::new(0.0, 0.0));
    let defender = common::spawn_defender_at(&mut app, Vec2::new(0.0, 0.0));
    let start = read_charge(&app, defender).expect("defender has Charge");
    assert_eq!(start, Tuning::default().charge.max_charge);

    // Run 10 ticks without any Charger. The drain system must fire each tick.
    for _ in 0..10 {
        app.update();
    }
    let end = read_charge(&app, defender).expect("defender has Charge");
    // Pin the per-tick rate exactly: 10 ticks at
    // Tuning::default().charge.drain_per_tick.
    let expected =
        Tuning::default().charge.max_charge - Tuning::default().charge.drain_per_tick * 10.0;
    assert!(
        (end - expected).abs() < 1e-5,
        "charge must drain by Tuning::default().charge.drain_per_tick per tick; expected {expected}, got {end}"
    );
    // The drain must be strictly positive (the constant
    // matters, not just the sign).
    assert!(end < start, "charge must decrease over time");
}

#[test]
fn hauler_delivers_minerals_to_a_power_station_with_free_space() {
    let mut app = build_app();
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
    let _hauler = common::spawn_hauler_at(&mut app, source_pos + Vec2::X * 68.0);
    for _ in 0..4_000 {
        app.update();
    }

    let station = app.world().get::<PowerStation>(station).unwrap();
    assert!(
        station.amount > 0,
        "hauler must have delivered minerals to the station; amount = {}",
        station.amount
    );
    let s = app
        .world()
        .entity(source)
        .get::<top_down_2d_rts_prototype_nano_swarm::resources::Stockpile>()
        .unwrap();
    assert!(
        s.amount < 1000,
        "source stockpile must have lost material to the hauler; amount = {}",
        s.amount
    );
}

#[test]
fn loaded_nanobot_death_loses_exact_cargo_and_releases_reservation() {
    let mut app = App::new();
    app.init_resource::<Tuning>();
    app.init_resource::<BattleCounters>();
    app.init_resource::<ResourceLedger>()
        .add_systems(Update, nanobot_death_cleanup_system);
    let source = app.world_mut().spawn_empty().id();
    let sink = app.world_mut().spawn_empty().id();
    let cargo_amount = 7;
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        cargo_amount + 5,
    );
    let nanobot = app
        .world_mut()
        .spawn((
            NanobotBundle {
                nanobot_type: NanobotType::Hauler,
                health: Health {
                    current: 0,
                    max: 100,
                },
                ..default()
            },
            Cargo {
                kind: ResourceKind::Minerals,
                amount: cargo_amount,
            },
            LogisticsReservation::new(source, sink, ResourceKind::Minerals, cargo_amount),
        ))
        .id();

    app.update();

    assert!(app.world().get_entity(nanobot).is_err());
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        5,
        "death removes exact remaining cargo, not original reservation amount",
    );
    let mut reservations = app.world_mut().query::<&LogisticsReservation>();
    assert_eq!(
        reservations.iter(app.world()).count(),
        0,
        "death releases reservation before entity removal",
    );
    assert_eq!(
        app.world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .deaths,
        1
    );
    assert_eq!(
        app.world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .minerals_consumed,
        0,
        "lost cargo is not material consumption"
    );
    app.update();
    assert_eq!(
        app.world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .deaths,
        1
    );
}

#[test]
fn nanobot_plugin_cleans_dead_bot_after_ai_deferred_commands() {
    let mut app = common::minimal_app();
    app.add_plugins((NanobotPlugin::default(), AiPlugin));
    let cargo_amount = 7;
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        cargo_amount,
    );
    let mut bundle = NanobotBundle::default();
    bundle.health.current = 0;
    let nanobot = app
        .world_mut()
        .spawn((
            bundle,
            Cargo {
                kind: ResourceKind::Minerals,
                amount: cargo_amount,
            },
            Transform::default(),
        ))
        .id();

    app.update();

    assert!(app.world().get_entity(nanobot).is_err());
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        0,
    );
}
