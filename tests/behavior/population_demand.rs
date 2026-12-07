use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Charge, GatherAssignment, GatherQuotas, HAUL_WINDOW_TICKS, HaulQuotas, NanobotType,
        OwnerSwarm, PopulationDemand, PowerNetworks, PowerStation, ProductionFacility, Structure,
        Swarm, SwarmId, SwarmMember, charge_upkeep, charger_pulse_system,
        defender_charge_drain_system, gather_quota, gather_quota_system, gather_worker_slots,
        power_network_system, spending_capacity,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile},
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

#[test]
fn swarm_tiles_create_rounded_reserve() {
    let mut app = common::sim_app_with_population_demand();
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(IVec2::ZERO, IntentKind::Gather, SwarmId::PLAYER);
        grid.paint(IVec2::new(1, 0), IntentKind::Build, SwarmId::PLAYER);
        grid.paint(IVec2::new(2, 0), IntentKind::Defend, SwarmId::PLAYER);
    }
    app.update();

    let demand = app.world().resource::<PopulationDemand>();
    assert_eq!(demand.desired_for(SwarmId::PLAYER, NanobotType::Worker), 0);
    assert_eq!(demand.desired_for(SwarmId::PLAYER, NanobotType::Hauler), 0);
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        2,
        "three unique Swarm Tiles require a peaceful reserve of two Defenders",
    );
}

#[test]
fn single_owner_paint_creates_no_defender_demand_for_other_swarms() {
    let mut app = common::sim_app_with_population_demand();
    let opponent = SwarmId(7);
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    app.world_mut().spawn((Swarm {}, opponent));
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );

    app.update();

    let demand = app.world().resource::<PopulationDemand>();
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        1
    );
    assert_eq!(demand.desired_for(opponent, NanobotType::Defender), 0);
}

#[test]
fn overlapping_defend_creates_one_swarm_tile_for_each_owner() {
    let mut app = common::sim_app_with_population_demand();
    let opponent = SwarmId(7);
    let cell = IVec2::ZERO;
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    app.world_mut().spawn((Swarm {}, opponent));
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(cell, IntentKind::Defend, SwarmId::PLAYER);
        grid.paint(cell, IntentKind::Defend, opponent);
    }
    app.update();

    let demand = app.world().resource::<PopulationDemand>();
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        1,
    );
    assert_eq!(demand.desired_for(opponent, NanobotType::Defender), 1);
}

#[test]
fn erasing_one_owners_overlap_preserves_the_other_owners_demand() {
    let mut app = common::sim_app_with_population_demand();
    let opponent = SwarmId(7);
    let cell = IVec2::ZERO;
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    app.world_mut().spawn((Swarm {}, opponent));
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(cell, IntentKind::Defend, SwarmId::PLAYER);
        grid.paint(cell, IntentKind::Defend, opponent);
    }
    app.update();

    app.world_mut()
        .resource_mut::<IntentGrid>()
        .erase(cell, IntentKind::Defend, SwarmId::PLAYER);
    app.update();

    let demand = app.world().resource::<PopulationDemand>();
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        0,
    );
    assert_eq!(demand.desired_for(opponent, NanobotType::Defender), 1);
}

#[test]
fn active_threat_count_replaces_peaceful_reserve_when_larger() {
    let mut app = common::sim_app_with_population_demand();
    let opponent = SwarmId(7);
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    app.world_mut().spawn((Swarm {}, opponent));
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        for x in 0..4 {
            grid.paint(IVec2::new(x, 0), IntentKind::Corridor, SwarmId::PLAYER);
        }
    }
    for x in [64.0, 128.0, 192.0] {
        let hostile = common::spawn_worker_at(&mut app, Vec2::new(x, 64.0));
        app.world_mut()
            .entity_mut(hostile)
            .insert(SwarmMember::new(opponent));
    }

    app.update();

    let demand = app.world().resource::<PopulationDemand>();
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        3,
        "three physical Threats exceed the four-tile peaceful reserve of two",
    );
}

#[test]
fn gather_work_creates_worker_demand_not_generic_population() {
    let mut app = common::sim_app_with_population_demand();
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    app.world_mut().spawn((Swarm {}, SwarmId(7)));
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Gather,
        SwarmId::PLAYER,
    );
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(IVec2::ZERO, IntentKind::Gather, SwarmId(7));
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
    assert_eq!(demand.desired_for(SwarmId(7), NanobotType::Defender), 1);
    assert_eq!(demand.desired_for(SwarmId::PLAYER, NanobotType::Hauler), 0);
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        1,
        "owned Gather intent is also one Swarm Tile",
    );
}

fn gather_quota_app() -> (App, Entity, Entity) {
    let mut app = common::sim_app_with_population_demand();
    let swarm = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Gather,
        SwarmId::PLAYER,
    );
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
fn charge_demand_follows_pulses_unless_supply_was_limited() {
    const CYCLE_TICKS: usize = 60;
    let (mut app, swarm, _) = gather_quota_app();
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.max_charge = CYCLE_TICKS as f32;
        tuning.charge.drain_per_tick = 1.0;
        // A pulse restores the ten ticks drained since the last one: one mineral.
        tuning.charge.minerals_per_full_charge = 6.0;
        tuning.charge.pulse_interval_ticks = 10;
    }
    app.init_resource::<PowerNetworks>()
        .add_systems(
            FixedUpdate,
            power_network_system.before(gather_quota_system),
        )
        .add_systems(
            Update,
            (defender_charge_drain_system, charger_pulse_system).chain(),
        );
    // Each Charger has its own Power Station touching it from below.
    let powered_charger = |app: &mut App, cell: IVec2, minerals| {
        let charger = common::spawn_supplied_charger(app, swarm, SwarmId::PLAYER, cell);
        let below = common::cell_world_center(cell) - Vec2::Y * 72.0;
        (
            charger,
            common::spawn_power_station(app, swarm, below, minerals),
        )
    };
    let cell = IVec2::new(1, 0);
    let (charger, _) = powered_charger(&mut app, cell, 1_000);
    let (new_charger, new_station) = powered_charger(&mut app, IVec2::new(2, 0), 0);
    let defender =
        common::spawn_defender_at(&mut app, common::cell_world_center(cell) + Vec2::X * 68.0);
    app.world_mut().entity_mut(defender).insert(Charge {
        current: CYCLE_TICKS as f32,
        max: CYCLE_TICKS as f32,
    });
    // Idle Defenders raise upkeep far above what one Defender pulses.
    for _ in 0..10 {
        common::spawn_defender_at(&mut app, Vec2::ZERO);
    }
    let upkeep = charge_upkeep(11, app.world().resource::<Tuning>());
    let demand = |app: &App| {
        app.world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .unwrap()
            .charge_demand
    };
    let set_stock = |app: &mut App, amount| {
        app.world_mut()
            .get_mut::<PowerStation>(new_station)
            .unwrap()
            .amount = amount;
        app.update();
    };

    app.update();
    assert_eq!(demand(&app), upkeep, "no pulses measured yet");
    for _ in 0..3 * CYCLE_TICKS {
        app.update();
    }
    let measured = demand(&app);
    assert!(
        measured > 0.0 && measured < upkeep / 2.0,
        "a Charger awaiting its first power is not dry: {measured} against {upkeep}"
    );

    set_stock(&mut app, 5);
    assert!(demand(&app) < upkeep / 2.0);
    set_stock(&mut app, 0);
    assert_eq!(demand(&app), upkeep, "a powered Charger lost its power");

    set_stock(&mut app, 5);
    for _ in 0..CYCLE_TICKS {
        app.update();
    }
    assert!(demand(&app) < upkeep / 2.0, "powered for a whole cycle");

    let set_paint_suspended = |app: &mut App, suspended| {
        for charger in [charger, new_charger] {
            app.world_mut()
                .get_mut::<Structure>(charger)
                .unwrap()
                .paint_suspended = suspended;
        }
    };
    set_paint_suspended(&mut app, true);
    app.update();
    assert_eq!(demand(&app), upkeep, "no Charger in owned Build paint");
    set_paint_suspended(&mut app, false);
    app.update();
    assert_eq!(demand(&app), upkeep, "unserved within the cycle");
    for _ in 0..CYCLE_TICKS {
        app.update();
    }
    assert!(
        demand(&app) < upkeep / 2.0,
        "upkeep expires a cycle after repainting"
    );

    app.world_mut().despawn(charger);
    app.world_mut().despawn(new_charger);
    app.update();
    assert_eq!(demand(&app), upkeep, "no powered Charger");
}

#[test]
fn target_flow_is_limited_by_the_window_mean_of_spending_capacity() {
    let (mut app, swarm, source) = gather_quota_app();
    app.world_mut().get_mut::<Stockpile>(source).unwrap().amount = 1_000;
    // A Power Station keeps the stock reachable for a consumer once the
    // facility is gone.
    common::spawn_power_station(&mut app, swarm, Vec2::new(2_000.0, 2_200.0), 0);
    let half_window = HAUL_WINDOW_TICKS / 2;
    let haul = |app: &App| {
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
    };
    for _ in 0..half_window {
        app.update();
    }
    // Every operational facility spends at its full rate, so spending stops
    // only when the facility does.
    let facilities = app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .iter(app.world())
        .collect::<Vec<_>>();
    for facility in facilities {
        app.world_mut().despawn(facility);
    }
    for _ in 0..=half_window + 10 {
        app.update();
    }

    let economy = haul(&app).expect("the first window ended");
    let producing = spending_capacity(1, 0.0, &Tuning::default());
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
    let spending = spending_capacity(1, 0.0, &tuning);
    let expected = gather_quota(
        spending,
        0,
        tuning.production.reserve_seconds,
        tuning.production.backlog_horizon_seconds,
        tuning.production.gather_rate_fallback,
        1,
        gather_worker_slots(32.0),
    );
    // 4/s spending plus a 40-mineral reserve gap closed over the 30 s backlog
    // horizon needs about 5.3/s; at the 0.3/s fallback that is 18 gatherers,
    // held to the deposit's ring.
    assert_eq!(expected, 6);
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
    let slots = gather_worker_slots(32.0);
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
    assert!(app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::new(0, 1),
        IntentKind::Gather,
        SwarmId::PLAYER,
    ));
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
    // A second deposit with room for three Workers, two of them taken.
    assert!(app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::new(0, 1),
        IntentKind::Gather,
        SwarmId::PLAYER,
    ));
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
    assert_eq!(gather_worker_slots(1.0), 3);
    for _ in 0..2 {
        let worker = common::spawn_worker_at(&mut app, Vec2::new(32.0, 700.0));
        app.world_mut()
            .entity_mut(worker)
            .insert(GatherAssignment::new(IVec2::new(0, 1), scarce));
    }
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
fn a_deposit_takes_no_more_gatherers_than_fit_on_its_ring() {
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
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Gather,
        SwarmId::PLAYER,
    );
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
    assert_eq!(gathering as u32, gather_worker_slots(24.0));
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
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Gather,
        SwarmId::PLAYER,
    );
    let build_cell = IVec2::new(1, 0);
    app.world_mut().resource_mut::<IntentGrid>().paint(
        build_cell,
        IntentKind::Build,
        SwarmId::PLAYER,
    );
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

/// A swarm with a twelve-line Power Line route planned on Build paint, each
/// line costing `cost` minerals and two seconds of building.
fn power_line_route_app(cost: u32) -> (App, Entity) {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        PlannedKind, PlannedStructure, PopulationDemandPlugin,
    };
    let mut app = common::sim_app_with_gather_planned();
    app.add_plugins(PopulationDemandPlugin);
    let swarm = common::spawn_swarm_at(&mut app, common::cell_world_center(IVec2::ZERO));
    for x in 0..12 {
        let cell = IVec2::new(x, 2);
        app.world_mut().resource_mut::<IntentGrid>().paint(
            cell,
            IntentKind::Build,
            SwarmId::PLAYER,
        );
        let plan =
            common::spawn_planned_structure_of_kind_at_cell(&mut app, cell, PlannedKind::PowerLine);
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
    let (mut app, _) = power_line_route_app(0);
    for _ in 0..5 {
        app.update();
    }

    let gather_quota = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .map_or(0, |economy| economy.gather_quota);
    // Twelve 2 s lines plus a 2 s walk to each take 48 s: two Workers clear
    // them within the 30 s horizon.
    assert_eq!(desired(&app, NanobotType::Worker), gather_quota + 2);
}

#[test]
fn unpaid_build_costs_ask_for_haulers_by_the_minerals_owed() {
    let (mut app, swarm) = power_line_route_app(1);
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

/// Paint Defend on rows 1 to 3 of the default grid: 24 Swarm Tiles keep
/// Defender demand above what one facility produces during these tests, so it
/// never runs out of demand.
fn paint_defend_rows(app: &mut App) {
    for x in -4..4 {
        for y in 1..4 {
            assert!(app.world_mut().resource_mut::<IntentGrid>().paint(
                IVec2::new(x, y),
                IntentKind::Defend,
                SwarmId::PLAYER,
            ));
        }
    }
}

#[test]
fn haul_quota_sizes_hauler_demand_once_a_window_is_measured() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Cargo, HAUL_WINDOW_TICKS, HaulQuotas, throughput_quota,
    };

    let mut app = common::sim_app_with_production();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_defend_rows(&mut app);
    let facility = common::spawn_facility_at(&mut app, swarm, Vec2::new(0.0, -600.0));
    // Stock far above the Reserve Target, so there is flow to deliver.
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(600.0, 0.0), 1_000, 1_000);
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));
    // Eight busy Haulers share one facility's consumption, so each delivers
    // little and the quota outgrows the few pickup trips one facility offers.
    for i in 0..8 {
        let hauler = common::spawn_hauler_at(&mut app, Vec2::new(600.0 + 20.0 * i as f32, -600.0));
        app.world_mut()
            .entity_mut(hauler)
            .insert(Cargo::empty(ResourceKind::Minerals));
    }
    let economy = |app: &App| {
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
    };
    let hauler_demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Hauler)
    };

    for _ in 0..HAUL_WINDOW_TICKS / 2 {
        common::fill_facility_input(&mut app, facility);
        app.update();
    }
    assert_eq!(economy(&app), None, "no quota before a full window");

    for _ in 0..HAUL_WINDOW_TICKS {
        common::fill_facility_input(&mut app, facility);
        app.update();
    }
    let economy = economy(&app).expect("a window has finished");
    assert!(economy.delivered_rate > 0.0, "{economy:?}");
    assert!(economy.haul_rate > 0.0, "{economy:?}");
    assert!(economy.target_flow > 0.0, "{economy:?}");
    let growth = app.world().resource::<Tuning>().logistics.haul_growth_step;
    let step = ((economy.haulers as f32 * growth).floor() as u32).max(1);
    let expected =
        throughput_quota(economy.target_flow, economy.haul_rate).min(economy.haulers + step);
    assert!(expected >= 4, "{economy:?}");
    assert_eq!(economy.haul_quota, expected);
    assert_eq!(
        hauler_demand(&app),
        expected,
        "the Haul Quota, not pickup trips, sizes Hauler demand"
    );
}

#[test]
fn a_facility_starved_beside_banked_stock_makes_the_haul_window_delivery_short() {
    let delivery_short = |stock: u32| {
        let mut app = common::sim_app_with_production();
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        paint_defend_rows(&mut app);
        // Defenders are wanted, and no Hauler fills the empty hopper.
        common::spawn_facility_with_hopper(&mut app, swarm, Vec2::new(0.0, -600.0), 0);
        let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(600.0, 0.0), stock, 1_000);
        app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));
        for _ in 0..HAUL_WINDOW_TICKS * 3 / 2 {
            app.update();
        }
        assert!(
            app.world()
                .resource::<ResourceLedger>()
                .mineral_starved_facility_ticks_for(SwarmId::PLAYER)
                > 0
        );
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
            .expect("a window has finished")
            .delivery_short
    };

    assert!(delivery_short(1_000), "stock above the Reserve Target");
    assert!(!delivery_short(0), "nothing banked to deliver");
}

#[test]
fn a_window_in_which_the_facility_is_fed_again_is_not_delivery_short() {
    let mut app = common::sim_app_with_production();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_defend_rows(&mut app);
    let facility = common::spawn_facility_with_hopper(&mut app, swarm, Vec2::new(0.0, -600.0), 0);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(600.0, 0.0), 1_000, 1_000);
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));
    let economy = |app: &App| {
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
    };
    while economy(&app).is_none() {
        app.update();
    }
    let starved = economy(&app);
    assert!(starved.unwrap().delivery_short, "the empty hopper's window");

    while economy(&app) == starved {
        common::fill_facility_input(&mut app, facility);
        app.update();
    }
    assert!(
        !economy(&app).unwrap().delivery_short,
        "the earlier window's stalls do not carry over"
    );
}

#[test]
fn the_first_failed_trial_in_a_delivery_short_window_allows_another_step() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::Cargo;

    let mut app = common::sim_app_with_production();
    app.world_mut()
        .resource_mut::<Tuning>()
        .production
        .ticks_per_bot = 120;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_defend_rows(&mut app);
    let facility = common::spawn_facility_at(&mut app, swarm, Vec2::new(0.0, -600.0));
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(600.0, 0.0), 1_000, 1_000);
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));
    let spawn_busy_haulers = |app: &mut App, count: usize| {
        for i in 0..count {
            let hauler = common::spawn_hauler_at(app, Vec2::new(600.0 + 20.0 * i as f32, -600.0));
            app.world_mut()
                .entity_mut(hauler)
                .insert(Cargo::empty(ResourceKind::Minerals));
        }
    };
    let economy = |app: &App| {
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
    };
    spawn_busy_haulers(&mut app, 8);
    // The reference window: the facility consumes at its full rate.
    while economy(&app).is_none() {
        common::fill_facility_input(&mut app, facility);
        app.update();
    }
    // The trial window: four more Haulers while the hopper is refilled only
    // every six cycles' time, so delivery falls, the added Haulers fail their
    // trial, and the facility loses cycles waiting.
    spawn_busy_haulers(&mut app, 4);
    let reference = economy(&app).unwrap();
    for tick in 0.. {
        if tick % 720 == 0 {
            common::fill_facility_input(&mut app, facility);
        }
        app.update();
        if economy(&app) != Some(reference) {
            break;
        }
    }

    let trial = economy(&app).unwrap();
    assert!(
        0.0 < trial.delivered_rate && trial.delivered_rate < reference.delivered_rate,
        "{trial:?}"
    );
    assert!(trial.delivery_short, "{trial:?}");
    assert!(
        trial.haul_quota > trial.haulers,
        "judgement restarts from every Hauler present, so demand may add more: {trial:?}"
    );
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
    // An empty Power Station awaits 40 minerals, more than either pickup holds.
    common::spawn_power_station(
        &mut app,
        swarm,
        common::cell_world_center(IVec2::new(2, 0)),
        0,
    );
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
