//! Runtime regression for typed workload production.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{NanobotType, PopulationDemand, ProductionFacility, SwarmId, SwarmMember},
};

#[path = "../common/mod.rs"]
mod common;

#[test]
fn claims_eventually_produce_defenders_despite_excess_haulers() {
    let mut app = common::sim_app_with_production();
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_size = 1;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    for _ in 0..4 {
        common::spawn_worker_at(&mut app, Vec2::ZERO);
    }
    for _ in 0..10 {
        common::spawn_hauler_at(&mut app, Vec2::ZERO);
    }
    common::spawn_defender_at(&mut app, Vec2::ZERO);
    for x in 0..2 {
        app.world_mut().resource_mut::<IntentGrid>().paint(
            IVec2::new(x, 0),
            IntentKind::Defend,
            SwarmId::PLAYER,
        );
    }
    let facility = common::spawn_facility_at(&mut app, swarm, Vec2::ZERO);
    common::fill_facility_input(&mut app, facility);

    app.update();
    assert_eq!(
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender),
        2,
        "two claims ask for a Garrison of one each",
    );
    assert_eq!(
        app.world()
            .entity(facility)
            .get::<ProductionFacility>()
            .unwrap()
            .current_target,
        Some(NanobotType::Defender),
    );

    for _ in 0..Tuning::default().production.ticks_per_bot {
        app.update();
    }

    let world = app.world_mut();
    let defenders = world
        .query::<(&NanobotType, &SwarmMember)>()
        .iter(world)
        .filter(|(kind, member)| **kind == NanobotType::Defender && member.0 == SwarmId::PLAYER)
        .count();
    assert_eq!(defenders, 2);
}
