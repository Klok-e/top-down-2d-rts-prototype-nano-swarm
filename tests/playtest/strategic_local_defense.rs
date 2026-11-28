#[path = "../common/mod.rs"]
mod common;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Charge, CombatPlugin, DefenderAttackCooldown, DefenderResponse, Health, InteractionRegion,
        OwnerSwarm, PlannedKind, SwarmId, SwarmMember, world_to_cell,
    },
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
        .autonomy
        .controller_review_period_ticks = 30;
    let charger_cell = IVec2::NEG_X;
    let charger = common::spawn_charger(
        &mut app,
        common::ChargerFixture {
            cell: charger_cell,
            amount: 100,
            ticks_since_maintained: 0,
        },
    );
    app.world_mut().entity_mut(charger).insert(OwnerSwarm(own));
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(charger_cell, IntentKind::Defend, owner);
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
fn a_credible_mine_attack_holds_the_frontline_and_its_charger_until_the_force_can_resume() {
    let mut app = common::sim_app_with_charge();
    app.insert_resource(IntentGrid::new(24, 24))
        .add_plugins((StrategicControllerPlugin, CombatPlugin));
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let own = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    let enemy_home = common::cell_world_center(IVec2::new(8, 0));
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, enemy_home, &[]);
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    let target =
        common::spawn_empty_completed_structure(&mut app, enemy, PlannedKind::ProductionFacility);
    app.world_mut()
        .entity_mut(target)
        .insert(Transform::from_translation(enemy_home.extend(0.0)));
    let mine = IVec2::new(-5, 3);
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
    let charger_cell = IVec2::NEG_X;
    let charger = common::spawn_operational_charger_at(&mut app, charger_cell, 100);
    app.world_mut().entity_mut(charger).insert(OwnerSwarm(own));
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(mine, IntentKind::Gather, owner);
        grid.paint(charger_cell, IntentKind::Defend, owner);
    }
    let reachability = SwarmReachabilityMap::new(
        app.world().resource::<IntentGrid>(),
        [],
        [(owner, home), (enemy_id, enemy_home)],
    )
    .unwrap();
    app.insert_resource(reachability);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.autonomy.controller_review_period_ticks = 30;
        tuning.autonomy.strategy_defender_baseline = 12;
        tuning.combat.attack_interval_ticks = 600;
    }
    let defenders = [-165.0, -110.0, -55.0, 0.0, 55.0, 110.0, 165.0]
        .into_iter()
        .flat_map(|offset| [Vec2::new(170.0, offset), Vec2::new(225.0, offset)])
        .map(|offset| common::spawn_defender_at(&mut app, home + offset))
        .collect::<Vec<_>>();
    let front = IVec2::X;
    let next = 2 * IVec2::X;
    let reinforcement = mine + IVec2::Y;
    let defend = |app: &App, cell| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, owner))
    };
    for _ in 0..60 {
        app.update();
        if defend(&app, front) {
            break;
        }
    }
    assert!(
        defend(&app, front),
        "the offensive Frontline must exist before the attack"
    );
    let explanation =
        &app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].last_explanation;
    assert!(explanation.contains("Frontline at [1, 0]"), "{explanation}");
    assert!(!defend(&app, next), "{explanation}");
    assert!(!defend(&app, reinforcement), "{explanation}");

    let victim = common::spawn_worker_at(&mut app, mine_position + Vec2::Y * 110.0);
    let attacker = common::spawn_stationary_defender_at(
        &mut app,
        mine_position + Vec2::new(88.0, 90.0),
        enemy_id,
    );
    app.world_mut()
        .entity_mut(attacker)
        .insert(DefenderAttackCooldown::new(0));
    let charger_transform = app.world().get::<Transform>(charger).unwrap();
    let service_position = InteractionRegion::structure(charger_transform)
        .approach(charger_transform.translation.truncate() + Vec2::Y * 150.0);
    let rotating = common::spawn_defender_at(&mut app, service_position);
    let initial_charge = app.world().resource::<Tuning>().charge.low_threshold;
    app.world_mut().get_mut::<Charge>(rotating).unwrap().current = initial_charge;
    let mut reinforced = false;
    let mut recharged = false;
    let mut arrived = false;
    for _ in 0..360 {
        app.update();
        assert!(
            defend(&app, front),
            "a mine response must keep the reached Frontline painted"
        );
        assert!(
            defend(&app, charger_cell),
            "the existing Charger footprint must stay covered"
        );
        assert!(
            !defend(&app, next),
            "the Frontline must hold during the mine attack"
        );
        assert!(
            app.world()
                .resource::<IntentGrid>()
                .swarm_tiles(owner)
                .len()
                <= 24
        );
        reinforced |= defend(&app, reinforcement);
        recharged |= app.world().get::<Charge>(rotating).unwrap().current > initial_charge;
        arrived |= defenders.iter().any(|&defender| {
            world_to_cell(
                app.world()
                    .get::<Transform>(defender)
                    .unwrap()
                    .translation
                    .truncate(),
            ) == front
        });
        if reinforced && arrived && recharged {
            break;
        }
    }
    assert!(app.world().get::<Health>(victim).unwrap().current < Health::default().max);
    assert!(
        reinforced,
        "resolved mine damage must add temporary local Defend"
    );
    assert!(
        arrived,
        "Defenders must physically reach the held Frontline"
    );
    assert!(
        recharged,
        "an ordinary rotation must deliver a recharge during the hold"
    );

    app.world_mut().despawn(attacker);
    for _ in 0..480 {
        app.update();
        if !defend(&app, reinforcement) && defend(&app, next) {
            break;
        }
    }
    assert!(
        !defend(&app, reinforcement),
        "the temporary Defend must disappear after pressure clears"
    );
    assert!(
        defend(&app, next),
        "the ready force must advance from the reached Frontline ({})",
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].last_explanation
    );
}
