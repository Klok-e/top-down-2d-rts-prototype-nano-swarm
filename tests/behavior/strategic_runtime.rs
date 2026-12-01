#[path = "../common/mod.rs"]
mod common;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{MatchOutcome, Swarm, SwarmId},
    reachability::SwarmReachabilityMap,
    resources::{ResourceKind, ResourceLedger},
    strategic_runtime::{ControllerTelemetry, StrategicController, StrategicControllerPlugin},
    tuning::Tuning,
};

#[test]
fn strategic_adapter_applies_only_its_owners_intent_without_mutating_resources() {
    let mut app = common::minimal_app();
    app.insert_resource(IntentGrid::new(24, 24))
        .add_plugins(StrategicControllerPlugin);
    app.world_mut()
        .resource_mut::<Tuning>()
        .strategy
        .review_period_ticks = 1;
    let owner = SwarmId(7);
    let old = IVec2::new(10, 0);
    let home = IVec2::ZERO;
    let position = common::cell_world_center(home);
    app.world_mut().spawn((
        Swarm {},
        owner,
        Transform::from_translation(position.extend(0.0)),
        StrategicController::new(owner),
    ));
    let reachability = SwarmReachabilityMap::new(
        app.world().resource::<IntentGrid>(),
        [],
        [(owner, position)],
    )
    .unwrap();
    app.insert_resource(reachability);
    for swarm in [SwarmId::PLAYER, owner] {
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(old, IntentKind::Gather, swarm);
        app.world_mut()
            .resource_mut::<ResourceLedger>()
            .add_for(swarm, ResourceKind::Minerals, 37);
    }

    app.update();
    let grid = app.world().resource::<IntentGrid>();
    assert!(
        grid.cell(home)
            .unwrap()
            .has_owned(IntentKind::Defend, owner)
    );
    assert!(!grid.cell(old).unwrap().has_owned(IntentKind::Gather, owner));
    assert!(
        grid.cell(old)
            .unwrap()
            .has_owned(IntentKind::Gather, SwarmId::PLAYER)
    );
    assert!(
        !grid
            .cell(home)
            .unwrap()
            .has_owned(IntentKind::Defend, SwarmId::PLAYER)
    );
    for swarm in [SwarmId::PLAYER, owner] {
        assert_eq!(
            app.world()
                .resource::<ResourceLedger>()
                .total_for(swarm, ResourceKind::Minerals),
            37
        );
    }
    let revision = grid.revision();
    let reviews = app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].reviews;
    app.insert_resource(MatchOutcome::Winner(owner));
    app.update();
    assert_eq!(app.world().resource::<IntentGrid>().revision(), revision);
    assert_eq!(
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].reviews,
        reviews
    );
}
