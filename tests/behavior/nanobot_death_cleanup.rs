//! A dying Nanobot's cargo leaves the ledger, its logistics reservation is
//! released and its death is counted once.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    ai::AiPlugin,
    battle_statistics::BattleCounters,
    nanobot::{
        Cargo, Health, LogisticsReservation, NanobotBundle, NanobotPlugin, NanobotType, SwarmId,
        nanobot_death_cleanup_system,
    },
    resources::{ResourceKind, ResourceLedger},
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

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
    let totals = app
        .world()
        .resource::<BattleCounters>()
        .totals_for(SwarmId::PLAYER);
    assert_eq!(totals.deaths, 1);
    assert_eq!(
        totals.minerals_consumed, 0,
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
