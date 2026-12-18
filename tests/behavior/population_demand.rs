use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        GatherAssignment, GatherQuotas, HAUL_WINDOW_TICKS, HaulEconomy, HaulQuotas, NanobotType,
        OwnerSwarm, PopulationDemand, ProductionFacility, Swarm, SwarmId, SwarmMember,
        gather_quota, spending_capacity,
    },
    resources::{ResourceDeposit, ResourceKind, Stockpile},
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

#[test]
fn active_threat_count_replaces_the_defender_target_when_larger() {
    let mut app = common::sim_app_with_population_demand();
    app.add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGroundPlugin);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .defender_target_start = 1;
    let opponent = SwarmId(7);
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.world_mut().spawn((Swarm {}, opponent));
    common::hold_cells(&mut app, player, &[IVec2::ZERO]);
    common::claim_cells(&mut app, SwarmId::PLAYER, [IVec2::ZERO]);
    app.update();
    app.update();
    assert_eq!(
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender),
        1,
        "the Defender Target"
    );
    for x in [64.0, 128.0, 192.0] {
        let hostile = common::spawn_worker_at(&mut app, Vec2::new(x, 64.0));
        app.world_mut()
            .entity_mut(hostile)
            .insert(SwarmMember::new(opponent));
    }

    app.update();

    assert_eq!(
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender),
        3,
        "three Threats in the Held Cell exceed the Defender Target",
    );
}

#[test]
fn gather_work_creates_worker_demand_not_generic_population() {
    let mut app = common::sim_app_with_population_demand();
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    app.world_mut().spawn((Swarm {}, SwarmId(7)));
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(IVec2::ZERO, SwarmId::PLAYER);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(IVec2::ZERO, SwarmId(7));
    app.world_mut().spawn((
        ResourceDeposit {
            kind: ResourceKind::Minerals,
            amount: 1_000,
            capacity: 1_000,
            radius: 32.0,
        },
        Transform::from_xyz(32.0, 32.0, 0.0),
    ));

    app.update();

    let demand = app.world().resource::<PopulationDemand>();
    // Neither swarm spends minerals, so each keeps one gatherer on the deposit.
    assert_eq!(demand.desired_for(SwarmId::PLAYER, NanobotType::Worker), 1);
    assert_eq!(demand.desired_for(SwarmId(7), NanobotType::Worker), 1);
    assert_eq!(demand.desired_for(SwarmId::PLAYER, NanobotType::Hauler), 0);
}

fn gather_quota_app() -> (App, Entity, Entity) {
    let mut app = common::sim_app_with_population_demand();
    let swarm = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(IVec2::ZERO, SwarmId::PLAYER);
    app.world_mut().spawn((
        ResourceDeposit {
            kind: ResourceKind::Minerals,
            amount: 1_000,
            capacity: 1_000,
            radius: 32.0,
        },
        Transform::from_xyz(32.0, 32.0, 0.0),
    ));
    let mut facility = ProductionFacility::new();
    facility.current_target = Some(NanobotType::Worker);
    app.world_mut().spawn((
        facility,
        OwnerSwarm(swarm),
        Transform::from_xyz(2_000.0, 2_000.0, 0.0),
    ));
    let source = common::spawn_stockpile(&mut app, Vec2::new(0.0, 300.0), 0, 1_000);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    (app, swarm, source)
}

#[test]
fn target_flow_is_limited_by_the_window_mean_of_spending_capacity() {
    let (mut app, swarm, source) = gather_quota_app();
    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 1_000;
    let half_window = HAUL_WINDOW_TICKS / 2;
    let haul = |app: &App| {
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
    };
    for _ in 0..half_window {
        app.update();
    }
    // This facility has a funded Worker cycle for half the window.
    let facilities = app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .iter(app.world())
        .collect::<Vec<_>>();
    for facility in facilities {
        app.world_mut().despawn(facility);
    }
    // An idle facility keeps the stock reachable for a consumer.
    common::spawn_facility_with_hopper(&mut app, swarm, Vec2::new(2_000.0, 2_200.0), 0);
    for _ in 0..=half_window + 10 {
        app.update();
    }

    let economy = haul(&app).expect("the first window ended");
    let producing = spending_capacity([NanobotType::Worker], &Tuning::default());
    assert!(
        (economy.target_flow - producing / 2.0).abs() < 0.1,
        "target flow {} with {producing}/s for half the window and nothing after",
        economy.target_flow
    );
}

#[test]
fn spending_capacity_raises_the_gather_quota() {
    let (mut app, _, _) = gather_quota_app();
    app.update();

    let tuning = Tuning::default();
    let spending = spending_capacity([NanobotType::Worker], &tuning);
    let expected = gather_quota(
        spending,
        0,
        tuning.production.reserve_seconds,
        tuning.production.backlog_horizon_seconds,
        tuning.production.gather_rate_fallback,
        1,
        tuning.logistics.deposit_work_positions,
    );
    assert_eq!(expected, 6, "the deposit's six Work Positions bound quota");
    let economy = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .expect("live swarm has an economy");
    assert_eq!(economy.gather_quota, expected);
    assert_eq!(
        economy.reserve_target,
        (spending * tuning.production.reserve_seconds).round() as u32
    );
    assert_eq!(
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Worker),
        expected
    );
}

/// Spawn a mineral stockpile holding `amount` at `position` for `swarm`.
fn spawn_owned_stock(app: &mut App, swarm: Entity, amount: u32, position: Vec2) {
    app.world_mut().spawn((
        Stockpile {
            kind: ResourceKind::Minerals,
            amount,
            capacity: amount,
            radius: 32.0,
        },
        OwnerSwarm(swarm),
        Transform::from_translation(position.extend(0.0)),
    ));
}

#[test]
fn a_full_reserve_drops_gathering_to_one_per_deposit() {
    let (mut app, swarm, _) = gather_quota_app();
    spawn_owned_stock(&mut app, swarm, 10_000, Vec2::splat(2_000.0));
    app.update();

    let economy = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    assert!(
        economy.reserve_stock > economy.reserve_target,
        "{economy:?}"
    );
    assert_eq!(economy.gather_quota, 1);
    assert_eq!(
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Worker),
        1
    );
}

#[test]
fn idle_quota_stops_and_recovers_when_facility_demand_returns() {
    let (mut app, _, source) = gather_quota_app();
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 1_000;
    let facility = app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .current_target = None;
    app.update();
    let quota = |app: &App| {
        app.world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .unwrap()
            .gather_quota
    };
    assert_eq!(quota(&app), 0);
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .next_target = Some(NanobotType::Defender);
    app.update();
    assert!(quota(&app) > 0);
}

#[test]
fn an_idle_swarm_gathers_until_its_source_is_full_and_then_stops() {
    let (mut app, _, source) = gather_quota_app();
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    let facility = app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .current_target = None;
    let quota = |app: &App| {
        app.world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .unwrap()
            .gather_quota
    };
    // Stock in a Source with room left: the swarm goes on gathering.
    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 999;
    app.update();
    assert_eq!(quota(&app), 1, "one more load fits");

    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 1_000;
    app.update();
    assert_eq!(quota(&app), 0, "storage full");

    // Spending a little of the bank reopens room, and gathering refills it.
    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 990;
    app.update();
    assert_eq!(quota(&app), 1);
}

#[test]
fn with_no_source_beside_a_gathered_deposit_the_floor_remains() {
    let (mut app, _, source) = gather_quota_app();
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    // The swarm's stock stands far from its only deposit, and nothing is spent.
    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 100;
    app.world_mut()
        .get_mut::<Transform>(source)
        .unwrap()
        .translation = Vec3::new(5_000.0, 5_000.0, 0.0);
    let facility = app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .current_target = None;
    app.update();

    let economy = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    assert!(economy.reserve_stock > 0, "{economy:?}");
    assert_eq!(economy.gather_quota, 1, "the swarm builds its first Source");
    assert_eq!(economy.gather_stop, None);
}

#[test]
fn planning_a_facility_restarts_gathering_after_idle() {
    let (mut app, _, source) = gather_quota_app();
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 1_000;
    let facility = app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .current_target = None;
    app.update();
    let quota = |app: &App| {
        app.world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .unwrap()
            .gather_quota
    };
    assert_eq!(quota(&app), 0);
    common::spawn_planned_production_facility_at_cell(&mut app, IVec2::ZERO);
    app.update();
    assert!(quota(&app) > 0);
}

#[test]
fn gatherers_are_capped_by_full_loads_of_source_room() {
    let (mut app, _, source) = gather_quota_app();
    let carry = Tuning::default().logistics.worker_carry_capacity;
    {
        let mut stockpile = app.world_mut().get_mut::<Stockpile>(source).unwrap();
        stockpile.capacity = carry;
    }
    app.update();

    let economy = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    assert_eq!(
        economy.gather_quota, 2,
        "one gatherer per deposit plus one full load of Source room"
    );
}

#[test]
fn income_headroom_counts_free_work_positions_up_to_full_loads_of_source_room() {
    let (mut app, _, source) = gather_quota_app();
    let deposit = app
        .world_mut()
        .query_filtered::<Entity, With<ResourceDeposit>>()
        .single(app.world())
        .unwrap();
    let tuning = app.world().resource::<Tuning>().clone();
    let rate = tuning.production.gather_rate_fallback;
    let headroom = |app: &App| {
        let quotas = app.world().resource::<GatherQuotas>();
        let swarm = quotas.economy(SwarmId::PLAYER).unwrap().income_headroom;
        let at_source = quotas.income_headroom_at(source);
        assert!((swarm - at_source).abs() < 1e-4, "{swarm} {at_source}");
        swarm
    };
    app.update();
    let slots = tuning.logistics.deposit_work_positions;
    assert!((headroom(&app) - slots as f32 * rate).abs() < 1e-4);

    let worker = common::spawn_worker_at(&mut app, Vec2::ZERO);
    app.world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(IVec2::ZERO, deposit));
    app.update();
    assert!(
        (headroom(&app) - (slots - 1) as f32 * rate).abs() < 1e-4,
        "a Worker holds one Work Position"
    );

    app.world_mut()
        .get_mut::<Stockpile>(source)
        .unwrap()
        .capacity = tuning.logistics.worker_carry_capacity;
    app.update();
    assert!(
        (headroom(&app) - rate).abs() < 1e-4,
        "the Source takes one more full load"
    );
}

#[test]
fn a_deposit_that_turned_a_worker_away_adds_no_income_headroom_for_the_rate_window() {
    /// The Gather Quota's rate window at 60 ticks per second.
    const RATE_WINDOW_TICKS: usize = 20 * 60;
    let (mut app, _, source) = gather_quota_app();
    let deposit = app
        .world_mut()
        .query_filtered::<Entity, With<ResourceDeposit>>()
        .single(app.world())
        .unwrap();
    let headroom = |app: &App| {
        let quotas = app.world().resource::<GatherQuotas>();
        (
            quotas.economy(SwarmId::PLAYER).unwrap().income_headroom,
            quotas.income_headroom_at(source),
        )
    };
    app.update();
    let open = headroom(&app);
    assert!(open.0 > 0.0, "{open:?}");

    app.world_mut()
        .resource_mut::<GatherQuotas>()
        .record_turned_away(SwarmId::PLAYER, deposit);
    for _ in 1..RATE_WINDOW_TICKS {
        app.update();
        assert_eq!(headroom(&app), (0.0, 0.0));
    }
    app.update();
    assert_eq!(
        headroom(&app),
        open,
        "the deposit's free Work Positions count again after the window"
    );
}

#[test]
fn a_worker_turned_away_from_a_full_ring_takes_its_deposit_out_of_income_headroom() {
    use std::f32::consts::TAU;
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Commitment, InteractionRegion, RejectedWorkGoal, STOP_THRESHOLD},
        navigation::BODY_RADIUS,
    };
    let (mut app, _, source) = gather_quota_app();
    let (deposit, transform) = {
        let world = app.world_mut();
        world
            .query_filtered::<(Entity, &Transform), With<ResourceDeposit>>()
            .single(world)
            .map(|(entity, transform)| (entity, *transform))
            .unwrap()
    };
    let center = transform.translation.truncate();
    // Standing bodies on every Work Position of the ring.
    let work_position_distance = 32.0 + BODY_RADIUS + STOP_THRESHOLD;
    for step in 0..6 {
        let blocker = common::spawn_hauler_at(
            &mut app,
            center + Vec2::from_angle(step as f32 * TAU / 6.0) * work_position_distance,
        );
        app.world_mut()
            .entity_mut(blocker)
            .insert(Commitment::Working);
    }
    let start = center + Vec2::splat(300.0);
    let worker = common::spawn_worker_at(&mut app, start);
    let region = InteractionRegion::deposit(&transform, 32.0).within_cell(IVec2::ZERO);
    app.world_mut().entity_mut(worker).insert((
        Commitment::Working,
        GatherAssignment::new(IVec2::ZERO, deposit),
        region.movement_from(start),
    ));
    let mut turned_away = false;
    for _ in 0..600 {
        app.update();
        if app.world().get::<RejectedWorkGoal>(worker).is_some() {
            turned_away = true;
            break;
        }
    }
    assert!(turned_away, "the Worker must find no open Work Position");
    app.update();

    let quotas = app.world().resource::<GatherQuotas>();
    assert_eq!(
        quotas.economy(SwarmId::PLAYER).unwrap().income_headroom,
        0.0
    );
    assert_eq!(quotas.income_headroom_at(source), 0.0);
}

#[test]
fn income_headroom_fills_each_source_stockpile_up_to_its_own_room() {
    let (mut app, swarm, source) = gather_quota_app();
    app.world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .deposit_work_positions = 3;
    let tuning = app.world().resource::<Tuning>().clone();
    let carry = tuning.logistics.worker_carry_capacity;
    let rate = tuning.production.gather_rate_fallback;
    app.world_mut()
        .get_mut::<Stockpile>(source)
        .unwrap()
        .capacity = carry;
    let roomy = common::spawn_stockpile(&mut app, Vec2::new(300.0, 32.0), 0, 2 * carry);
    let full = common::spawn_stockpile(&mut app, Vec2::new(-250.0, 32.0), 100, 100);
    for stockpile in [roomy, full] {
        app.world_mut()
            .entity_mut(stockpile)
            .insert(OwnerSwarm(swarm));
    }
    app.update();

    let quotas = app.world().resource::<GatherQuotas>();
    assert!((quotas.income_headroom_at(source) - rate).abs() < 1e-4);
    assert!((quotas.income_headroom_at(roomy) - 2.0 * rate).abs() < 1e-4);
    assert_eq!(
        quotas.income_headroom_at(full),
        0.0,
        "a full Source takes none"
    );
    let economy = quotas.economy(SwarmId::PLAYER).unwrap();
    assert!((economy.income_headroom - 3.0 * rate).abs() < 1e-4);
}

#[test]
fn a_source_stockpile_beside_two_deposits_shares_its_room_between_them() {
    let (mut app, _, source) = gather_quota_app();
    let tuning = app.world().resource::<Tuning>().clone();
    let rate = tuning.production.gather_rate_fallback;
    app.world_mut()
        .get_mut::<Stockpile>(source)
        .unwrap()
        .capacity = 2 * tuning.logistics.worker_carry_capacity;
    assert!(
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(IVec2::new(0, 1), SwarmId::PLAYER,)
    );
    app.world_mut().spawn((
        ResourceDeposit {
            kind: ResourceKind::Minerals,
            amount: 1_000,
            capacity: 1_000,
            radius: 32.0,
        },
        Transform::from_xyz(32.0, 560.0, 0.0),
    ));
    app.update();

    let quotas = app.world().resource::<GatherQuotas>();
    assert!(
        (quotas.income_headroom_at(source) - 2.0 * rate).abs() < 1e-4,
        "two loads of room, whichever deposit fills them"
    );
    let economy = quotas.economy(SwarmId::PLAYER).unwrap();
    assert!((economy.income_headroom - 2.0 * rate).abs() < 1e-4);
}

#[test]
fn shared_source_room_goes_to_the_deposit_with_no_other_source() {
    let (mut app, swarm, own) = gather_quota_app();
    let tuning = app.world().resource::<Tuning>().clone();
    let carry = tuning.logistics.worker_carry_capacity;
    let rate = tuning.production.gather_rate_fallback;
    // A second deposit with room for two Workers, one of them taken.
    assert!(
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(IVec2::new(0, 1), SwarmId::PLAYER,)
    );
    let scarce = app
        .world_mut()
        .spawn((
            ResourceDeposit {
                kind: ResourceKind::Minerals,
                amount: 1_000,
                capacity: 1_000,
                radius: 1.0,
            },
            Transform::from_xyz(32.0, 700.0, 0.0),
        ))
        .id();
    let worker = common::spawn_worker_at(&mut app, Vec2::new(32.0, 700.0));
    app.world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(IVec2::new(0, 1), scarce));
    // The first Source is beside the scarce deposit only; the second, beside
    // both deposits. Each takes one load.
    {
        let mut source = app.world_mut().entity_mut(own);
        source.get_mut::<Transform>().unwrap().translation = Vec3::new(32.0, 1_000.0, 0.0);
        source.get_mut::<Stockpile>().unwrap().capacity = carry;
    }
    let shared = common::spawn_stockpile(&mut app, Vec2::new(32.0, 366.0), 0, carry);
    app.world_mut().entity_mut(shared).insert(OwnerSwarm(swarm));
    app.update();

    let quotas = app.world().resource::<GatherQuotas>();
    let economy = quotas.economy(SwarmId::PLAYER).unwrap();
    assert!(
        (economy.income_headroom - 2.0 * rate).abs() < 1e-4,
        "both Sources fill a load: {economy:?}"
    );
    assert!((quotas.income_headroom_at(own) - rate).abs() < 1e-4);
    assert!((quotas.income_headroom_at(shared) - rate).abs() < 1e-4);
}

#[test]
fn a_deposit_allocates_as_many_workers_as_it_has_work_positions_with_room_for_more() {
    let mut app = common::sim_app_with_gather();
    let center = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_at(&mut app, center);
    common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: center,
            amount: 100_000,
            capacity: 100_000,
            radius: 24.0,
        },
    );
    let stockpile = common::spawn_stockpile(&mut app, center + Vec2::new(0.0, 300.0), 0, 1_000);
    app.world_mut()
        .entity_mut(stockpile)
        .insert(OwnerSwarm(swarm));
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(IVec2::ZERO, SwarmId::PLAYER);
    let workers: Vec<_> = (0..8)
        .map(|i| common::spawn_worker_at(&mut app, center + Vec2::new(-200.0, 30.0 * i as f32)))
        .collect();
    for _ in 0..30 {
        app.update();
    }

    let gathering = workers
        .iter()
        .filter(|worker| app.world().get::<GatherAssignment>(**worker).is_some())
        .count();
    assert_eq!(gathering, 6);
    assert!(gathering < workers.len());
}

#[test]
fn construction_is_staffed_before_spare_gathering() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        OpportunityCategory, PopulationDemandPlugin, RegionalLease,
    };
    let mut app = common::sim_app_with_gather_planned();
    app.add_plugins(PopulationDemandPlugin);
    let center = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_at(&mut app, center);
    common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: center,
            amount: 100_000,
            capacity: 100_000,
            radius: 64.0,
        },
    );
    let stockpile = common::spawn_stockpile(&mut app, center + Vec2::new(0.0, 300.0), 0, 1_000);
    app.world_mut()
        .entity_mut(stockpile)
        .insert(OwnerSwarm(swarm));
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(IVec2::ZERO, SwarmId::PLAYER);
    let build_cell = IVec2::new(1, 0);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(build_cell, SwarmId::PLAYER);
    common::spawn_planned_structure_at_cell(&mut app, build_cell);
    let workers: Vec<_> = (0..3)
        .map(|i| common::spawn_worker_at(&mut app, center + Vec2::new(-200.0, 40.0 * i as f32)))
        .collect();
    let leases = |app: &App| {
        workers
            .iter()
            .filter_map(|worker| app.world().get::<RegionalLease>(*worker))
            .map(|lease| lease.category)
            .collect::<Vec<_>>()
    };
    for _ in 0..300 {
        app.update();
        if leases(&app).len() == 2 {
            break;
        }
    }
    for _ in 0..30 {
        app.update();
    }

    let categories = leases(&app);
    let count = |category| categories.iter().filter(|c| **c == category).count();
    assert_eq!(count(OpportunityCategory::Gather), 2, "{categories:?}");
    assert_eq!(
        count(OpportunityCategory::PlannedBuild),
        1,
        "{categories:?}"
    );
    assert_eq!(
        app.world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .unwrap()
            .gather_quota,
        1
    );
    assert_eq!(
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Worker),
        2
    );
}

/// A swarm with a twelve-line Filament route, each line costing `cost`
/// minerals and two seconds of building.
fn filament_route_app(cost: u32) -> (App, Entity) {
    filament_lines_app(12, cost)
}

/// A swarm with `lines` Filament plans in a row, each costing `cost` minerals
/// and two seconds of building.
fn filament_lines_app(lines: i32, cost: u32) -> (App, Entity) {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        PlannedKind, PlannedStructure, PopulationDemandPlugin,
    };
    let mut app = common::sim_app_with_gather_planned();
    app.add_plugins(PopulationDemandPlugin);
    let swarm = common::spawn_swarm_at(&mut app, common::cell_world_center(IVec2::ZERO));
    for x in 0..lines {
        let cell = IVec2::new(x, 2);
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(cell, SwarmId::PLAYER);
        let plan =
            common::spawn_planned_structure_of_kind_at_cell(&mut app, cell, PlannedKind::Filament);
        let mut entity = app.world_mut().entity_mut(plan);
        entity.insert(OwnerSwarm(swarm));
        let mut state = entity.get_mut::<PlannedStructure>().unwrap();
        *state = state.with_mineral_cost(cost).with_work_budget(120);
    }
    (app, swarm)
}

fn desired(app: &App, kind: NanobotType) -> u32 {
    app.world()
        .resource::<PopulationDemand>()
        .desired_for(SwarmId::PLAYER, kind)
}

#[test]
fn a_paid_route_asks_for_the_workers_that_build_it_within_the_backlog_horizon() {
    let (mut app, _) = filament_route_app(0);
    for _ in 0..5 {
        app.update();
    }

    let gather_quota = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .map_or(0, |economy| economy.gather_quota);
    // Twelve 2 s lines plus a 2 s walk to each take 48 s: one Worker clears
    // them within the 60 s horizon.
    assert_eq!(desired(&app, NanobotType::Worker), gather_quota + 1);
}

#[test]
fn fifty_filament_plans_ask_for_four_workers_beyond_the_gather_quota() {
    let (mut app, _) = filament_lines_app(50, 0);
    for _ in 0..5 {
        app.update();
    }

    let gather_quota = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .map_or(0, |economy| economy.gather_quota);
    // Fifty 2 s lines plus a 2 s walk to each take 200 s, which four Workers
    // clear within the 60 s horizon.
    assert_eq!(desired(&app, NanobotType::Worker), gather_quota + 4);
}

#[test]
fn unpaid_build_costs_ask_for_haulers_by_the_minerals_owed() {
    let (mut app, swarm) = filament_route_app(1);
    common::spawn_owned_source(
        &mut app,
        swarm,
        common::cell_world_center(IVec2::new(6, 4)),
        100,
        150,
    );
    for _ in 0..5 {
        app.update();
    }

    assert!(
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
            .is_none(),
        "no Haul Quota before delivery is measured"
    );
    // Twelve owed minerals fit in one full load, so one Hauler covers the
    // route instead of one per plan.
    assert_eq!(desired(&app, NanobotType::Hauler), 1);
}

/// A swarm whose one facility spends 3.6 minerals a second, with a Source
/// Stockpile that holds plenty and sits `cells` cells of 512 units from the
/// facility, from one interaction position to the other.
fn flow_app(cells: f32, slack: f32) -> App {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::InteractionRegion;

    let mut app = common::sim_app_with_population_demand();
    // A map the 20-cell route fits on.
    app.insert_resource(ClaimGrid::new(48, 48));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.production.cost_per_bot = 6;
        tuning.production.ticks_per_bot = 100;
        tuning.production.input_capacity = 10;
        tuning.logistics.hauler_carry_capacity = 10;
        tuning.logistics.hauler_transfer_per_pulse = 2;
        tuning.logistics.material_work_ticks = 24;
        tuning.logistics.bot_speed = 5.0;
        tuning.logistics.haul_slack = slack;
    }
    let swarm = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
    let source_at = Vec2::new(0.0, 0.0);
    let source = common::spawn_owned_source(&mut app, swarm, source_at, 100_000, 100_000);
    let route = |facility_x: f32| {
        let source = app.world().get::<Transform>(source).unwrap();
        let terminal = Transform::from_xyz(facility_x, 0.0, 0.0);
        let dropoff = InteractionRegion::structure(&terminal).approach(source_at);
        let pickup = InteractionRegion::structure(source).approach(dropoff);
        pickup.distance(dropoff)
    };
    let facility_x = 1_000.0 + cells * 512.0 - route(1_000.0);
    assert!((route(facility_x) - cells * 512.0).abs() < 0.5);
    let mut facility = ProductionFacility::with_tuning(app.world().resource::<Tuning>());
    facility.current_target = Some(NanobotType::Worker);
    app.world_mut().spawn((
        facility,
        OwnerSwarm(swarm),
        Transform::from_xyz(facility_x, 0.0, 0.0),
    ));
    app
}

fn hauler_demand_after_a_window(app: &mut App) -> (HaulEconomy, u32) {
    for _ in 0..=HAUL_WINDOW_TICKS + 12 {
        app.update();
    }
    let economy = app
        .world()
        .resource::<HaulQuotas>()
        .economy(SwarmId::PLAYER)
        .expect("a window has finished");
    let demand = app
        .world()
        .resource::<PopulationDemand>()
        .desired_for(SwarmId::PLAYER, NanobotType::Hauler);
    (economy, demand)
}

#[test]
fn a_flow_of_three_point_six_minerals_a_second_asks_for_haulers_by_its_route() {
    for (cells, haulers) in [(2.0, 4), (10.0, 14), (20.0, 27)] {
        let mut app = flow_app(cells, 1.0);
        let (economy, demand) = hauler_demand_after_a_window(&mut app);
        assert!(
            (economy.target_flow - 3.6).abs() < 0.01,
            "{cells} cells: {economy:?}"
        );
        assert_eq!(economy.haul_quota, haulers, "{cells} cells: {economy:?}");
        assert_eq!(demand, haulers, "{cells} cells: Hauler demand");
    }
}

#[test]
fn a_terminal_no_route_reaches_takes_no_share_of_the_flow() {
    let mut app = flow_app(10.0, 1.0);
    let swarm = app
        .world_mut()
        .query_filtered::<Entity, With<Swarm>>()
        .single(app.world())
        .unwrap();
    // A second facility outside the map: no route joins it to the Source.
    let mut facility = ProductionFacility::with_tuning(app.world().resource::<Tuning>());
    facility.current_target = Some(NanobotType::Worker);
    app.world_mut().spawn((
        facility,
        OwnerSwarm(swarm),
        Transform::from_xyz(1_000_000.0, 0.0, 0.0),
    ));
    let (economy, demand) = hauler_demand_after_a_window(&mut app);
    // Both facilities count toward Spending Capacity, and the reachable one
    // carries the whole target flow: 7.2 over ten cells, twice 3.6.
    assert!((economy.target_flow - 7.2).abs() < 0.01, "{economy:?}");
    assert_eq!(economy.haul_quota, 28, "{economy:?}");
    assert_eq!(demand, 28);
}

#[test]
fn slack_adds_to_the_haulers_a_flow_needs() {
    let mut app = flow_app(10.0, 1.2);
    let (economy, demand) = hauler_demand_after_a_window(&mut app);
    // 13.7 Haulers with 20% more.
    assert_eq!(economy.haul_quota, 17, "{economy:?}");
    assert_eq!(demand, 17);
}

#[test]
fn hauler_demand_does_not_grow_while_flows_and_routes_stay_the_same() {
    let mut app = flow_app(10.0, 1.2);
    let (_, first) = hauler_demand_after_a_window(&mut app);
    assert_eq!(first, 17);
    // Nothing delivers anything here: deliveries as slow as can be change no
    // flow and no route, so they change no demand.
    for window in 0..6 {
        for _ in 0..HAUL_WINDOW_TICKS {
            app.update();
        }
        let demand = app
            .world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Hauler);
        assert_eq!(demand, first, "after window {window}");
    }
}

#[test]
fn far_stock_counts_by_how_soon_it_can_reach_a_consumer() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::reserve_weight;

    let reserve = |offset: f32| {
        let (mut app, swarm, _) = gather_quota_app();
        let mut tuning = app.world().resource::<Tuning>().clone();
        // Loading a full load fits well inside the reserve horizon, so only
        // distance decides.
        tuning.logistics.material_work_ticks = 6;
        app.insert_resource(tuning);
        spawn_owned_stock(&mut app, swarm, 200, Vec2::new(2_000.0 + offset, 2_000.0));
        app.update();
        app.world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .unwrap()
    };
    let near = reserve(100.0);
    let far = reserve(9_000.0);
    assert_eq!(near.reserve_stock, 200, "a short delivery counts in full");
    let tuning = {
        let mut tuning = Tuning::default();
        tuning.logistics.material_work_ticks = 6;
        tuning
    };
    let weight = reserve_weight(&tuning, Some(9_000.0));
    assert!(weight < 0.5, "{weight}");
    assert_eq!(far.reserve_stock, (200.0 * weight).round() as u32);
    assert!(
        far.gather_quota > near.gather_quota,
        "stock far from consumers leaves more gathering to do: {far:?} vs {near:?}"
    );
}

#[test]
fn stock_with_no_consumer_does_not_count() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::reserve_weight;

    assert_eq!(reserve_weight(&Tuning::default(), None), 0.0);
}

#[test]
fn room_in_a_source_far_from_gathered_deposits_does_not_raise_the_quota() {
    let (mut app, swarm, source) = gather_quota_app();
    let carry = Tuning::default().logistics.worker_carry_capacity;
    app.world_mut()
        .get_mut::<Stockpile>(source)
        .unwrap()
        .capacity = carry;
    // Plenty of room, but thousands of units from the gathered deposit.
    let far = common::spawn_stockpile(&mut app, Vec2::new(-3_000.0, 0.0), 0, 1_000);
    app.world_mut().entity_mut(far).insert(OwnerSwarm(swarm));
    app.update();

    let economy = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    assert_eq!(
        economy.gather_quota, 2,
        "gatherers cannot drop off at the far Source, so its room does not count"
    );
}

#[test]
fn owed_minerals_count_every_pickup_that_can_fill_a_terminal() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::PopulationDemandPlugin;
    let mut app = common::sim_app_with_gather_planned();
    app.add_plugins(PopulationDemandPlugin);
    let swarm = common::spawn_swarm_at(&mut app, common::cell_world_center(IVec2::ZERO));
    // An empty facility serving demand awaits more minerals than either
    // pickup holds.
    let facility = common::spawn_facility_with_hopper(
        &mut app,
        swarm,
        common::cell_world_center(IVec2::new(2, 0)),
        0,
    );
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .next_target = Some(NanobotType::Worker);
    for x in [5, 7] {
        common::spawn_owned_source(
            &mut app,
            swarm,
            common::cell_world_center(IVec2::new(x, 0)),
            20,
            40,
        );
    }
    for _ in 0..5 {
        app.update();
    }

    // Before delivery is measured, each Hauler is credited one 20-mineral load.
    assert_eq!(desired(&app, NanobotType::Hauler), 2);
}
