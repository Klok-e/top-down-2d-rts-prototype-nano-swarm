//! Physical logistics work at scaled exterior interaction positions.
use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    nanobot::{Cargo, HaulerAssignment, LogisticsReservation, OwnerSwarm, SwarmId, SwarmMember},
    resources::{ResourceKind, ResourceLedger, Stockpile, StockpileRole},
};

#[path = "../common/mod.rs"]
mod common;

fn transfer_per_pulse() -> u32 {
    top_down_2d_rts_prototype_nano_swarm::tuning::Tuning::default()
        .logistics
        .hauler_transfer_per_pulse
}

#[test]
fn scaled_pickup_pauses_when_displaced_and_keeps_material_custody() {
    for swarm in [SwarmId::PLAYER, SwarmId(1)] {
        let mut app = common::sim_app_with_gather_haul();
        let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        app.world_mut().entity_mut(owner).insert(swarm);
        let source = common::spawn_stockpile(&mut app, Vec2::ZERO, 20, 100);
        app.world_mut().entity_mut(source).insert((
            OwnerSwarm(owner),
            Transform::from_scale(Vec3::new(2.0, 1.0, 1.0)),
        ));
        let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(400.0, 0.0), 0, 100);
        app.world_mut().entity_mut(sink).insert(OwnerSwarm(owner));
        let bot = common::spawn_hauler_at(&mut app, Vec2::new(100.0, 0.0));
        app.world_mut().entity_mut(bot).insert((
            SwarmMember::new(swarm),
            HaulerAssignment {
                source,
                sink,
                pickup_role: StockpileRole::Source,
            },
            LogisticsReservation::new(source, sink, ResourceKind::Minerals, 20),
        ));
        app.world_mut()
            .resource_mut::<ResourceLedger>()
            .add_for(swarm, ResourceKind::Minerals, 20);
        for _ in 0..2_000 {
            app.update();
            if app
                .world()
                .get::<Cargo>(bot)
                .is_some_and(|cargo| cargo.amount > 0)
            {
                break;
            }
        }
        assert_eq!(
            app.world().get::<Cargo>(bot).map(|cargo| cargo.amount),
            Some(transfer_per_pulse())
        );
        assert!(app.world().get::<Transform>(bot).unwrap().translation.x >= 98.0);
        app.world_mut()
            .get_mut::<Transform>(bot)
            .unwrap()
            .translation
            .x = 200.0;
        app.update();
        assert_eq!(
            app.world().get::<Cargo>(bot).unwrap().amount,
            transfer_per_pulse(),
            "displacement suspends pickup"
        );
        assert_eq!(
            app.world().get::<Stockpile>(source).unwrap().amount,
            20 - transfer_per_pulse()
        );
        let reservation = app.world().get::<LogisticsReservation>(bot).unwrap();
        assert_eq!(reservation.source_remaining, 20 - transfer_per_pulse());
        assert_eq!(reservation.destination_remaining, 20);
        let mut resumed = false;
        for _ in 0..2_000 {
            app.update();
            if app
                .world()
                .get::<Cargo>(bot)
                .is_some_and(|cargo| cargo.amount > transfer_per_pulse())
            {
                let pos = app.world().get::<Transform>(bot).unwrap().translation;
                assert!(
                    pos.x >= 98.0 && pos.x <= 102.01,
                    "pickup body clearance: {pos:?}"
                );
                resumed = true;
                break;
            }
        }
        assert!(resumed, "displaced hauler returns and resumes pickup");
        assert_eq!(
            app.world()
                .resource::<ResourceLedger>()
                .total_for(swarm, ResourceKind::Minerals),
            20
        );
    }
}

#[test]
fn both_swarms_deliver_to_scaled_exteriors_and_resume_after_displacement() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        PowerStation, ProductionFacility, SwarmId, SwarmMember,
    };
    #[derive(Clone, Copy, Debug)]
    enum DestinationKind {
        Stockpile,
        Facility,
        PowerStation,
    }
    for swarm in [SwarmId::PLAYER, SwarmId(1)] {
        for destination_kind in [
            DestinationKind::Stockpile,
            DestinationKind::Facility,
            DestinationKind::PowerStation,
        ] {
            let mut app = common::sim_app_with_gather_haul();
            let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
            app.world_mut().entity_mut(owner).insert(swarm);
            let (source, pickup_role) = match destination_kind {
                DestinationKind::Stockpile => (
                    common::spawn_stockpile(&mut app, Vec2::ZERO, 0, 100),
                    StockpileRole::Source,
                ),
                DestinationKind::Facility | DestinationKind::PowerStation => (
                    common::spawn_sink_stockpile(&mut app, Vec2::ZERO, 0, 100),
                    StockpileRole::Sink,
                ),
            };
            app.world_mut().entity_mut(source).insert(OwnerSwarm(owner));
            let target_transform =
                Transform::from_xyz(400.0, 0.0, 0.0).with_scale(Vec3::new(2.0, 1.0, 1.0));
            let sink = match destination_kind {
                DestinationKind::Stockpile => {
                    let sink =
                        common::spawn_sink_stockpile(&mut app, Vec2::new(400.0, 0.0), 0, 100);
                    app.world_mut()
                        .entity_mut(sink)
                        .insert((OwnerSwarm(owner), target_transform));
                    sink
                }
                DestinationKind::Facility => app
                    .world_mut()
                    .spawn((
                        ProductionFacility::new(),
                        OwnerSwarm(owner),
                        target_transform,
                    ))
                    .id(),
                DestinationKind::PowerStation => app
                    .world_mut()
                    .spawn((
                        PowerStation::with_tuning(
                            &top_down_2d_rts_prototype_nano_swarm::tuning::Tuning::default(),
                        ),
                        OwnerSwarm(owner),
                        target_transform,
                    ))
                    .id(),
            };
            let bot = common::spawn_hauler_at(&mut app, Vec2::new(300.0, 0.0));
            app.world_mut().entity_mut(bot).insert((
                SwarmMember::new(swarm),
                Cargo {
                    kind: ResourceKind::Minerals,
                    amount: 12,
                },
                HaulerAssignment {
                    source,
                    sink,
                    pickup_role,
                },
                LogisticsReservation::new(source, sink, ResourceKind::Minerals, 12),
            ));
            let delivered = |app: &App| match destination_kind {
                DestinationKind::Stockpile => app.world().get::<Stockpile>(sink).unwrap().amount,
                DestinationKind::Facility => {
                    app.world()
                        .get::<ProductionFacility>(sink)
                        .unwrap()
                        .input_amount
                }
                DestinationKind::PowerStation => {
                    app.world().get::<PowerStation>(sink).unwrap().amount
                }
            };
            for _ in 0..2_000 {
                app.update();
                if delivered(&app) > 0 {
                    break;
                }
            }
            assert_eq!(
                delivered(&app),
                transfer_per_pulse(),
                "{swarm:?} {destination_kind:?} exterior unload"
            );
            app.world_mut()
                .get_mut::<Transform>(bot)
                .unwrap()
                .translation
                .x = 200.0;
            app.update();
            assert_eq!(
                delivered(&app),
                transfer_per_pulse(),
                "displaced delivery pauses"
            );
            assert_eq!(
                app.world().get::<Cargo>(bot).unwrap().amount,
                12 - transfer_per_pulse()
            );
            let mut previous = transfer_per_pulse();
            for _ in 0..2_000 {
                app.update();
                let current = delivered(&app);
                if current > previous {
                    let x = app.world().get::<Transform>(bot).unwrap().translation.x;
                    assert!(
                        (297.99..=304.001).contains(&x),
                        "body outside scaled footprint during unload: {x}"
                    );
                    previous = current;
                }
                if current == 12 {
                    break;
                }
            }
            assert_eq!(
                delivered(&app),
                12,
                "{swarm:?} {destination_kind:?} resumes delivery"
            );
            assert!(app.world().get::<Cargo>(bot).is_none());
            assert!(app.world().get::<LogisticsReservation>(bot).is_none());
        }
    }
}
