#[path = "../common/mod.rs"]
mod common;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{CombatPlugin, DefenderResponse, OwnerSwarm, PlannedKind, SwarmId, SwarmMember},
    reachability::SwarmReachabilityMap,
    strategic_runtime::{ControllerTelemetry, StrategicController, StrategicControllerPlugin},
    tuning::Tuning,
};

#[test]
fn crossing_a_mine_draws_a_local_response_without_moving_the_offensive_front() {
    let mut app = common::sim_app();
    app.insert_resource(IntentGrid::new(24, 24))
        .add_plugins((StrategicControllerPlugin, CombatPlugin));
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let own = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    let front = IVec2::new(2, 0);
    let enemy_home = common::cell_world_center(front);
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, enemy_home, &[]);
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    let target =
        common::spawn_empty_completed_structure(&mut app, enemy, PlannedKind::ProductionFacility);
    app.world_mut()
        .entity_mut(target)
        .insert(Transform::from_translation(enemy_home.extend(0.0)));
    let mine = IVec2::Y;
    let mine_position = common::cell_world_center(mine);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: mine_position,
            amount: 72_000,
            capacity: 72_000,
            radius: 64.0,
        },
    );
    app.world_mut().entity_mut(deposit).insert(OwnerSwarm(own));
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(mine, IntentKind::Gather, owner);
    let reachability = SwarmReachabilityMap::new(
        app.world().resource::<IntentGrid>(),
        [],
        [(owner, home), (enemy_id, enemy_home)],
    )
    .unwrap();
    app.insert_resource(reachability);
    app.world_mut()
        .resource_mut::<Tuning>()
        .strategy
        .review_period_ticks = 5;
    let charger_cell = IVec2::NEG_X;
    common::spawn_defended_charger(&mut app, own, owner, charger_cell);
    let defenders = [-150.0, -90.0, -30.0, 30.0, 90.0, 150.0]
        .map(|offset| common::spawn_defender_at(&mut app, home + Vec2::Y * offset));
    let at_front = |app: &App| {
        app.world()
            .resource::<IntentGrid>()
            .cell(front)
            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, owner))
    };
    for _ in 0..1_000 {
        app.update();
        if at_front(&app) {
            break;
        }
    }
    assert!(
        at_front(&app),
        "the offensive front must already be active ({})",
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].last_explanation
    );

    let worker = common::spawn_worker_at(&mut app, mine_position + Vec2::Y * 180.0);
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember(enemy_id));
    let guard = common::spawn_defender_at(&mut app, mine_position);
    let mut saw_local_response = false;
    for _ in 0..30 {
        app.update();
        saw_local_response |= defenders.into_iter().chain([guard]).any(|defender| {
            app.world()
                .get::<DefenderResponse>(defender)
                .is_some_and(|response| response.target == worker)
        });
        assert!(
            at_front(&app),
            "the passing Worker moved the offensive front"
        );
    }
    assert!(
        saw_local_response,
        "shared allocation must respond to the intruder"
    );
}

#[test]
fn winnable_defender_incursion_moves_the_frontline_to_the_mine_and_back() {
    let mut app = common::sim_app();
    app.insert_resource(IntentGrid::new(20, 20))
        .add_plugins(StrategicControllerPlugin);
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let own = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    let enemy_home = common::cell_world_center(4 * IVec2::X);
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, enemy_home, &[]);
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    common::spawn_facility_at(&mut app, enemy, enemy_home);
    let reachability = SwarmReachabilityMap::new(
        app.world().resource::<IntentGrid>(),
        [],
        [(owner, home), (enemy_id, enemy_home)],
    )
    .unwrap();
    app.insert_resource(reachability);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.strategy.review_period_ticks = 1;
        tuning.strategy.charger_reach_cells = 1;
        tuning.strategy.defense_min_strength = 2.0;
        tuning.strategy.hunt_ratio = 0.0;
    }
    let mine = IVec2::new(-4, 0);
    let mine_position = common::cell_world_center(mine);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: mine_position,
            amount: 72_000,
            capacity: 72_000,
            radius: 64.0,
        },
    );
    app.world_mut().entity_mut(deposit).insert(OwnerSwarm(own));
    common::spawn_defended_charger(&mut app, own, owner, IVec2::ZERO);
    for offset in [-90.0, -30.0, 30.0, 90.0] {
        common::spawn_stationary_defender_at(&mut app, home + Vec2::Y * offset, owner);
    }
    let defend = |app: &App, cell| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, owner))
    };
    let front_edge = 3 * IVec2::X;
    app.update();
    assert!(defend(&app, front_edge));
    assert!(!defend(&app, mine));

    let intruders = [-40.0, 40.0].map(|offset| {
        common::spawn_stationary_defender_at(&mut app, mine_position + Vec2::Y * offset, enemy_id)
    });
    app.update();
    assert!(defend(&app, mine));
    assert!(
        defend(&app, IVec2::ZERO),
        "the rear Charger still needs Defend"
    );
    assert!(!defend(&app, front_edge));

    for intruder in intruders {
        app.world_mut().despawn(intruder);
    }
    assert!((0..10).any(|_| {
        app.update();
        defend(&app, front_edge)
    }));
    assert!(!defend(&app, mine));
}
