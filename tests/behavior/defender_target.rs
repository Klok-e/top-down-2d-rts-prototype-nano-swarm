//! The Defender Target: Defender demand is the swarm's target, or its active
//! Threat count if that is greater, whatever ground the swarm holds.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        DefenderTargets, HeldGroundPlugin, NanobotType, PopulationDemand, SwarmId, SwarmMember,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(7);

fn defender_demand(app: &App, swarm: SwarmId) -> u32 {
    app.world()
        .resource::<PopulationDemand>()
        .desired_for(swarm, NanobotType::Defender)
}

fn target(app: &App, swarm: SwarmId) -> Option<u32> {
    app.world().resource::<DefenderTargets>().get(swarm)
}

#[test]
fn demand_is_the_target_whatever_ground_the_swarm_holds() {
    let mut app = common::sim_app_with_population_demand();
    app.add_plugins(HeldGroundPlugin);
    let start = app
        .world()
        .resource::<Tuning>()
        .combat
        .defender_target_start;
    assert_eq!(start, 16, "the shipped starting target");
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    assert_eq!(
        defender_demand(&app, SwarmId::PLAYER),
        start,
        "with no ground"
    );

    let cells = [IVec2::new(0, 1), IVec2::new(1, 1), IVec2::new(2, 1)];
    common::claim_cells(&mut app, SwarmId::PLAYER, cells);
    common::hold_cells(&mut app, player, &cells);
    common::claim_cells(&mut app, SwarmId::PLAYER, [IVec2::new(3, 1)]);
    app.update();
    app.update();
    assert_eq!(
        defender_demand(&app, SwarmId::PLAYER),
        start,
        "three held claims and a pending one ask for no more"
    );

    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(IVec2::new(1, 1), SwarmId::PLAYER);
    app.update();
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), start);
}

#[test]
fn demand_follows_the_target_the_controller_sets() {
    let mut app = common::sim_app_with_population_demand();
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 40);
    app.update();
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 40);
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    app.update();
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 0);
}

#[test]
fn the_active_threat_count_is_the_demand_when_it_exceeds_the_target() {
    let mut app = common::sim_app_with_population_demand();
    app.add_plugins(HeldGroundPlugin);
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.world_mut().spawn((
        top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm {},
        OPPONENT,
    ));
    common::hold_cells(&mut app, player, &[IVec2::ZERO]);
    common::claim_cells(&mut app, SwarmId::PLAYER, [IVec2::ZERO]);
    app.update();
    app.update();
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 2);
    for x in [64.0, 128.0, 192.0] {
        let hostile = common::spawn_worker_at(&mut app, Vec2::new(x, 64.0));
        app.world_mut()
            .entity_mut(hostile)
            .insert(SwarmMember::new(OPPONENT));
    }
    app.update();
    assert_eq!(
        defender_demand(&app, SwarmId::PLAYER),
        3,
        "three Threats in the Held Cell exceed a target of two"
    );
}

#[test]
fn a_swarm_gets_the_starting_target_when_it_appears_and_a_later_change_does_not_reach_it() {
    let mut app = common::sim_app_with_population_demand();
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .defender_target_start = 9;
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    assert_eq!(target(&app, SwarmId::PLAYER), Some(9));
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 9);

    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .defender_target_start = 30;
    app.update();
    assert_eq!(
        target(&app, SwarmId::PLAYER),
        Some(9),
        "a running swarm keeps its target"
    );
    app.world_mut().spawn((
        top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm {},
        OPPONENT,
    ));
    app.update();
    assert_eq!(
        target(&app, OPPONENT),
        Some(30),
        "a swarm that appears later starts at the new value"
    );
}
