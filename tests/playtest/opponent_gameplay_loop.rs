#[path = "../common/mod.rs"]
mod common;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        CombatPlugin, MatchOutcome, Nanobot, NanobotType, OwnerSwarm, ProductionFacility,
        StrategicController, StrategicControllerPlugin, SwarmEliminationPlugin, SwarmId,
        SwarmMember, nanobot_death_cleanup_system,
    },
    reachability::SwarmReachabilityMap,
    tuning::Tuning,
    ui::{
        FontsResource, FpsText, NanoswarmUiSetupPlugin,
        match_banner::{
            MatchBannerDismiss, MatchBannerRoot, MatchBannerText, setup_match_banner,
            update_match_banner_system,
        },
    },
};

fn install_empty_reachability(app: &mut App) {
    let reachability = {
        let grid = app.world().resource::<IntentGrid>();
        SwarmReachabilityMap::new(grid, [], [(SwarmId::PLAYER, Vec2::ZERO)])
            .expect("the empty strategic playtest map has a reachable player home")
    };
    app.insert_resource(reachability);
}

#[test]
fn supported_opening_recharges_before_depletion_through_controller_reviews() {
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE,
        nanobot::{
            Charge, Charger, ChargerAssignment, HaulerAssignment, MaintenancePlugin, PlannedKind,
            PlannedStructure, PlannedStructureClaim,
        },
        navigation::Obstacle,
        resources::Stockpile,
    };

    let mut app = common::sim_app_with_charge_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins((MaintenancePlugin, StrategicControllerPlugin));
    let owner = SwarmId::PLAYER;
    let home_cell = IVec2::new(0, -3);
    let home = common::cell_world_center(home_cell);
    let swarm = common::spawn_swarm_at(&mut app, home);
    install_empty_reachability(&mut app);
    let charger_cell = IVec2::X;
    let surplus = IVec2::new(-3, 2);
    let opening_position = Vec2::new(ZONE_BLOCK_SIZE + 28.0, ZONE_BLOCK_SIZE / 2.0);
    let worker = common::spawn_worker_at(&mut app, opening_position - 90.0 * Vec2::Y);
    let defender = common::spawn_defender_at(&mut app, opening_position);
    let source_position = opening_position + 148.0 * Vec2::X;
    let stockpile = common::spawn_owned_source(&mut app, swarm, source_position, 60, 60);
    let hauler = common::spawn_hauler_at(&mut app, source_position + 90.0 * Vec2::X);

    let (low_threshold, charge) = {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.construction.work_ticks = 300;
        tuning.logistics.material_work_ticks = 24;
        tuning.logistics.bot_speed = 5.0;
        tuning.charge.drain_per_tick = 0.1;
        tuning.charge.pulse_interval_ticks = 120;
        tuning.charge.per_pulse = 360.0;
        tuning.charge.max_charge = 360.0;
        tuning.charge.low_threshold = 60.0;
        (tuning.charge.low_threshold, Charge::with_tuning(&tuning))
    };
    *app.world_mut().get_mut::<Charge>(defender).unwrap() = Charge {
        current: low_threshold + 100.0,
        ..charge
    };
    for cell in [IVec2::ZERO, charger_cell, surplus] {
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(cell, IntentKind::Defend, owner);
    }
    let find_plan = |app: &mut App, except: Option<Entity>| {
        let world = app.world_mut();
        world
            .query::<(Entity, &PlannedStructure)>()
            .iter(world)
            .find_map(|(entity, plan)| {
                (Some(entity) != except && plan.kind == PlannedKind::Charger).then_some(entity)
            })
    };
    let plan = (0..120)
        .find_map(|_| {
            app.update();
            find_plan(&mut app, None)
        })
        .expect("forecast must plan a reachable Charger before the Defender reaches low Charge");
    let Obstacle::Rectangle { center, half } =
        Obstacle::structure(app.world().get::<Transform>(plan).unwrap())
    else {
        panic!("Charger footprint must be rectangular");
    };
    let min = ((center - half) / ZONE_BLOCK_SIZE).floor().as_ivec2();
    let max = ((center + half) / ZONE_BLOCK_SIZE).ceil().as_ivec2();
    let paint_is_owned = |app: &App, cell| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|paint| paint.has_owned(IntentKind::Defend, owner))
    };
    assert!(app.world().get::<Charge>(defender).unwrap().current > low_threshold);

    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    let mut was_empty_charger = false;
    let mut saw_worker_claim = false;
    let mut delivered = false;
    let mut previous_charge = app.world().get::<Charge>(defender).unwrap().current;
    for tick in 0..1800 {
        app.update();
        let world = app.world();
        for x in min.x..max.x {
            for y in min.y..max.y {
                let cell = IVec2::new(x, y);
                assert!(
                    paint_is_owned(&app, cell),
                    "review erased Charger footprint at {cell}"
                );
            }
        }
        let charge = world.get::<Charge>(defender).unwrap();
        assert!(
            !charge.is_empty(),
            "the Defender ran out of Charge at tick {tick}, Charger {:?}, plan {:?}, first delivery: {delivered}, rotation: {:?}, haul: {:?}",
            world.get::<Charger>(plan),
            world
                .get::<PlannedStructure>(plan)
                .map(PlannedStructure::available_work),
            world.get::<ChargerAssignment>(defender),
            world.get::<HaulerAssignment>(hauler),
        );
        let assignment = world.get::<ChargerAssignment>(defender);
        if charge.current > low_threshold && charge.current <= previous_charge {
            assert!(
                assignment.is_none(),
                "forecast sent a charged Defender to rotate"
            );
        }
        if let Some(charger) = world.get::<Charger>(plan) {
            was_empty_charger |= charger.amount == 0;
            delivered |=
                charger.amount > 0 && world.get::<Stockpile>(stockpile).unwrap().amount < 60;
        } else {
            assert!(
                world.get::<PlannedStructure>(plan).is_some(),
                "the original plan was lost"
            );
        }
        saw_worker_claim |= world
            .get::<PlannedStructureClaim>(worker)
            .is_some_and(|claim| claim.target == plan);
        let current = charge.current;
        let mineral_buffer = world.get::<Charger>(plan).map(|charger| charger.amount);
        assert!(
            find_plan(&mut app, Some(plan)).is_none(),
            "duplicate Charger plan at tick {tick}, buffer {mineral_buffer:?}, Charge {previous_charge} -> {current}, delivered: {delivered}"
        );
        if current > previous_charge {
            assert!(
                paint_is_owned(&app, home_cell) && !paint_is_owned(&app, surplus),
                "a review must replace surplus Defend paint with home coverage"
            );
            assert!(saw_worker_claim && was_empty_charger && delivered);
            return;
        }
        previous_charge = current;
    }
    panic!(
        "no recharge pulse, completed empty Charger: {was_empty_charger}, delivered: {delivered}"
    );
}

#[test]
fn controller_retains_both_cells_under_a_charger_plan() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{PlannedKind, PlannedStructure};
    let mut app = common::sim_app_with_charge_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins(StrategicControllerPlugin);
    let home = IVec2::new(0, -3);
    let owner = common::spawn_swarm_at(&mut app, common::cell_world_center(home));
    app.world_mut()
        .entity_mut(owner)
        .insert(StrategicController::new(SwarmId::PLAYER));
    install_empty_reachability(&mut app);
    let boundary = IVec2::X;
    let surplus = IVec2::new(2, 3);
    let paint = [IVec2::ZERO, boundary, surplus];
    for cell in paint {
        app.world_mut().resource_mut::<IntentGrid>().paint(
            cell,
            IntentKind::Defend,
            SwarmId::PLAYER,
        );
    }
    let plan = app
        .world_mut()
        .spawn((
            PlannedStructure::new(PlannedKind::Charger, boundary),
            PlannedKind::Charger.footprint_transform(Vec3::new(540.0, 252.0, 0.0)),
            OwnerSwarm(owner),
        ))
        .id();
    common::spawn_worker_at(&mut app, Vec2::new(540.0, 340.0));
    common::spawn_defender_in_cell(&mut app, home);
    for _ in 0..90 {
        app.update();
        let grid = app.world().resource::<IntentGrid>();
        for cell in [IVec2::ZERO, boundary] {
            assert!(
                grid.cell(cell)
                    .is_some_and(|paint| paint.has_owned(IntentKind::Defend, SwarmId::PLAYER))
            );
        }
        assert!(app.world().get::<PlannedStructure>(plan).is_some());
    }
    assert!(
        !app.world()
            .resource::<IntentGrid>()
            .cell(surplus)
            .is_some_and(|paint| paint.has_owned(IntentKind::Defend, SwarmId::PLAYER))
    );
}

#[test]
fn charger_site_serves_more_defenders_and_receives_an_ordinary_delivery() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{
            Charge, Charger, ChargerAssignment, MaintenancePlugin, PlannedKind, PlannedStructure,
        },
        resources::Stockpile,
    };

    let mut app = common::sim_app_with_charge_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins(MaintenancePlugin);
    let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let sparse = IVec2::new(-2, 0);
    let crowded = IVec2::new(2, 0);
    let mut sources = Vec::new();
    for cell in [sparse, crowded] {
        app.world_mut().resource_mut::<IntentGrid>().paint(
            cell,
            IntentKind::Defend,
            SwarmId::PLAYER,
        );
        let center = common::cell_world_center(cell);
        common::spawn_worker_at(&mut app, center + 150.0 * Vec2::Y);
        sources.push(common::spawn_owned_source(
            &mut app,
            owner,
            center + 200.0 * Vec2::X,
            40,
            40,
        ));
        common::spawn_hauler_at(&mut app, center + 200.0 * Vec2::X + 100.0 * Vec2::Y);
    }
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.construction.work_ticks = 45;
        tuning.logistics.material_work_ticks = 4;
        tuning.charge.max_charge = 360.0;
        tuning.charge.per_pulse = 360.0;
        tuning.charge.drain_per_tick = 0.1;
        tuning.charge.low_threshold = 26.0;
        tuning.charge.pulse_interval_ticks = 30;
        tuning.charge.charger_capacity = 6;
    }
    let defenders = [
        (sparse, 0.0, 52.0),
        (crowded, -50.0, 54.0),
        (crowded, 50.0, 54.0),
        (crowded, -140.0, 360.0),
        (crowded, -180.0, 360.0),
        (sparse, 140.0, 360.0),
    ]
    .map(|(cell, offset, current)| {
        let defender =
            common::spawn_defender_at(&mut app, common::cell_world_center(cell) + offset * Vec2::Y);
        *app.world_mut().get_mut::<Charge>(defender).unwrap() = Charge {
            current,
            max: 360.0,
        };
        defender
    });

    let plan = (0..150)
        .find_map(|_| {
            app.update();
            let world = app.world_mut();
            world
                .query::<(Entity, &PlannedStructure)>()
                .iter(world)
                .find_map(|(entity, plan)| {
                    (plan.kind == PlannedKind::Charger).then_some((entity, plan.cell))
                })
        })
        .expect("both Defend cells have construction and mineral supply");
    assert_eq!(
        plan.1, crowded,
        "the first Charger should serve the two nearby Defenders"
    );

    let mut previous = defenders[1..=2]
        .iter()
        .map(|&entity| app.world().get::<Charge>(entity).unwrap().current)
        .collect::<Vec<_>>();
    let mut recharged = [false; 2];
    let mut used_chosen_site = [false; 2];
    for _ in 0..600 {
        app.update();
        for (index, &entity) in defenders[1..=2].iter().enumerate() {
            let current = app.world().get::<Charge>(entity).unwrap().current;
            assert!(
                current > 0.0,
                "nearby Defender depleted before its first pulse"
            );
            used_chosen_site[index] |= app
                .world()
                .get::<ChargerAssignment>(entity)
                .is_some_and(|assignment| assignment.charger == plan.0);
            recharged[index] |= current > previous[index];
            previous[index] = current;
        }
        if recharged.into_iter().all(|value| value) {
            assert!(used_chosen_site.into_iter().all(|value| value));
            assert!(app.world().get::<Charger>(plan.0).is_some());
            assert!(app.world().get::<Stockpile>(sources[1]).unwrap().amount < 40);
            return;
        }
    }
    panic!("the chosen plan never supplied both Defenders");
}

#[test]
fn charger_refill_in_transit_reserves_service_past_the_opening_grace() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Charge, Charger, HaulerAssignment, MaintenancePlugin, PlannedKind, PlannedStructure,
    };

    let mut app = common::sim_app_with_charge_planned();
    app.insert_resource(IntentGrid::new(32, 32))
        .add_plugins(MaintenancePlugin);
    let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    let site = common::cell_world_center(cell);
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(cell, IntentKind::Defend, SwarmId::PLAYER);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.construction.work_ticks = 45;
        tuning.logistics.material_work_ticks = 4;
        tuning.charge.charger_capacity = 8;
    }
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert((
        PlannedStructure::new(PlannedKind::Charger, cell).with_work_budget(45),
        OwnerSwarm(owner),
    ));
    common::spawn_worker_at(&mut app, site + 100.0 * Vec2::Y);
    let source = site + 5_000.0 * Vec2::X;
    common::spawn_owned_source(&mut app, owner, source, 8, 8);
    let hauler = common::spawn_hauler_at(&mut app, source + 90.0 * Vec2::Y);
    let defender = common::spawn_defender_at(&mut app, site - 100.0 * Vec2::Y);
    app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.60;

    let mut completion_tick = None;
    let mut offered_alternative = false;
    for tick in 0..1_500 {
        app.update();
        if let Some(charger) = app.world().get::<Charger>(plan) {
            let completed = *completion_tick.get_or_insert(tick);
            if charger.amount > 0 {
                assert!(
                    offered_alternative && tick > completed + 780,
                    "the delivery must outlast the initial grace"
                );
                return;
            }
            if !offered_alternative
                && app
                    .world()
                    .get::<HaulerAssignment>(hauler)
                    .is_some_and(|trip| trip.sink == plan)
                && tick > completed + 120
            {
                common::spawn_charger_supply(&mut app, owner, site + 220.0 * Vec2::X);
                offered_alternative = true;
            }
            let world = app.world_mut();
            let duplicate = world
                .query::<&PlannedStructure>()
                .iter(world)
                .any(|plan| plan.kind == PlannedKind::Charger);
            assert!(
                !duplicate,
                "a progressing refill still reserves the work at tick {tick}"
            );
        }
    }
    panic!("the original Charger never received its shipment");
}

#[test]
fn strategic_economy_replaces_a_depleted_mine_when_a_hauler_arrives_later() {
    use top_down_2d_rts_prototype_nano_swarm::resources::{ResourceDeposit, Stockpile};

    let mut app = common::sim_app_with_gather_haul();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins(StrategicControllerPlugin);
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Worker, 9)]);
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    install_empty_reachability(&mut app);
    let old = IVec2::X;
    let retained = IVec2::NEG_X;
    let next = IVec2::Y;
    let [(old_mine, _), _, (next_mine, next_source)] = [old, retained, next].map(|cell| {
        let position = common::cell_world_center(cell);
        let amount = if cell == old { 4 } else { 72_000 };
        let deposit = common::spawn_deposit(
            &mut app,
            common::DepositFixture {
                world_pos: position,
                amount,
                capacity: amount,
                radius: 64.0,
            },
        );
        if cell != next {
            app.world_mut()
                .entity_mut(deposit)
                .insert(OwnerSwarm(swarm));
        }
        let source = common::spawn_stockpile(&mut app, position + 144.0 * Vec2::X, 0, 4);
        (deposit, source)
    });
    let sink = common::spawn_sink_stockpile(&mut app, home - 180.0 * Vec2::Y, 0, 2_000);
    app.world_mut().entity_mut(sink).insert(OwnerSwarm(swarm));
    let gather = |app: &App, cell| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|paint| paint.has_owned(IntentKind::Gather, owner))
    };
    app.update();
    assert!(gather(&app, old));
    for _ in 0..960 {
        app.update();
        assert!(gather(&app, retained));
        assert!(!gather(&app, next));
    }
    assert_eq!(
        app.world().get::<ResourceDeposit>(old_mine).unwrap().amount,
        0
    );
    assert!(!gather(&app, old));

    common::spawn_hauler_at(&mut app, home);
    for _ in 0..960 {
        app.update();
        assert!(gather(&app, retained));
        if app.world().get::<Stockpile>(next_source).unwrap().amount > 0 {
            assert!(gather(&app, next));
            return;
        }
    }
    let next_resource = app.world().get::<ResourceDeposit>(next_mine).unwrap();
    let telemetry = app
        .world()
        .resource::<top_down_2d_rts_prototype_nano_swarm::strategic_runtime::ControllerTelemetry>(
    );
    panic!(
        "Workers did not deliver from the replacement mine. Gather: {}, amount: {}, controller: {:?}",
        gather(&app, next),
        next_resource.amount,
        telemetry.profiles(),
    );
}

#[test]
fn strategic_intent_finishes_a_remnant_away_from_its_former_home() {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{ChargePlugin, DefenderResponse},
        tuning::Tuning,
    };
    let mut app = common::sim_app();
    let cadence = Duration::from_secs_f64(1.0 / 60.0);
    app.insert_resource(Time::<Fixed>::from_duration(cadence))
        .insert_resource(TimeUpdateStrategy::ManualDuration(cadence))
        .add_plugins((CombatPlugin, ChargePlugin, StrategicControllerPlugin))
        .add_systems(FixedLast, nanobot_death_cleanup_system);
    app.update();
    app.insert_resource(Tuning::default());
    let home = common::cell_world_center(IVec2::ZERO);
    let remnant_cell = IVec2::new(0, 3);
    let remnant_position = common::cell_world_center(remnant_cell);
    let own = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Defender, 2)]);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(SwarmId::PLAYER));
    install_empty_reachability(&mut app);
    let enemy = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        remnant_position,
        &[(NanobotType::Worker, 1)],
    );
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    app.world_mut()
        .entity_mut(enemy)
        .insert(Transform::from_translation(
            common::cell_world_center(IVec2::new(3, 0)).extend(0.0),
        ));
    let mut first_response = None;
    for tick in 1..=1200 {
        app.update();
        assert_eq!(
            *app.world().resource::<Tuning>(),
            Tuning::default(),
            "the playtest must exercise shipped pacing"
        );
        assert!(
            (app.world()
                .resource::<Time<Fixed>>()
                .timestep()
                .as_secs_f64()
                - 1.0 / 60.0)
                .abs()
                < 1e-8,
            "the playtest's tick-to-second conversion requires the real 60 Hz cadence"
        );
        if first_response.is_none()
            && app
                .world_mut()
                .query::<&DefenderResponse>()
                .iter(app.world())
                .next()
                .is_some()
        {
            first_response = Some(tick);
        }
        if !enemy_nanobots_remain(&mut app, enemy_id) {
            println!(
                "first response at tick {}, elimination after {:.3} simulated seconds",
                first_response.unwrap_or_default(),
                f64::from(tick) / 60.0
            );
            assert!(
                first_response.is_some_and(|tick| tick <= 2),
                "useful owned intent must promptly produce a shared-autonomy response: {first_response:?}"
            );
            assert!(
                tick > 60,
                "travel and combat must not become an instant remote kill"
            );
            break;
        }
    }
    assert!(
        !enemy_nanobots_remain(&mut app, enemy_id),
        "controller must find the real remnant rather than only its former home"
    );
}

fn enemy_nanobots_remain(app: &mut App, enemy: SwarmId) -> bool {
    app.world_mut()
        .query::<&SwarmMember>()
        .iter(app.world())
        .any(|member| member.0 == enemy)
}

#[test]
fn strategic_intent_finishes_a_hauler_on_the_reachable_flanks_rim() {
    use top_down_2d_rts_prototype_nano_swarm::{
        navigation::Navigation, scenario::default_rock_geometry,
    };

    let mut app = common::sim_app();
    app.insert_resource(IntentGrid::new(64, 64))
        .add_plugins((CombatPlugin, StrategicControllerPlugin))
        .add_systems(FixedLast, nanobot_death_cleanup_system);
    let home = Vec2::new(-200.0, 3269.0374);
    let hauler_position = Vec2::new(-520.12854, 3269.0374);
    let hauler_cell = IVec2::new(-2, 6);
    let player = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Defender, 2)]);
    app.world_mut()
        .entity_mut(player)
        .insert(StrategicController::new(SwarmId::PLAYER));
    let enemy = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        hauler_position,
        &[(NanobotType::Hauler, 1)],
    );
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    let geometry = default_rock_geometry();
    let terrain = geometry
        .iter()
        .map(|(rock, transform)| rock.obstacle(transform))
        .collect::<Vec<_>>();
    let grid = app.world().resource::<IntentGrid>();
    let navigation = Navigation::new(grid, terrain.clone());
    assert!(!navigation.point_clear(common::cell_world_center(hauler_cell)));
    assert!(navigation.point_clear(hauler_position));
    let reachability = SwarmReachabilityMap::new(grid, terrain, [(SwarmId::PLAYER, home)]).unwrap();
    app.insert_resource(reachability);
    for rock in geometry {
        app.world_mut().spawn(rock);
    }

    app.update();
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(hauler_cell)
            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, SwarmId::PLAYER))
    );
    for _ in 0..600 {
        if !enemy_nanobots_remain(&mut app, enemy_id) {
            break;
        }
        app.update();
    }
    assert!(!enemy_nanobots_remain(&mut app, enemy_id));
}

#[test]
fn destroying_the_last_inactive_facility_wins_while_a_distant_worker_survives() {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{ChargePlugin, Structure, StructureKind},
        resources::{ResourceKind, ResourceLedger},
    };

    let mut app = common::sim_app();
    let cadence = Duration::from_secs_f64(1.0 / 60.0);
    app.insert_resource(IntentGrid::new(64, 64))
        .insert_resource(Time::<Fixed>::from_duration(cadence))
        .insert_resource(TimeUpdateStrategy::ManualDuration(cadence))
        .add_plugins((
            CombatPlugin,
            ChargePlugin,
            StrategicControllerPlugin,
            SwarmEliminationPlugin,
        ))
        .add_systems(FixedLast, nanobot_death_cleanup_system);
    app.update();

    let home = common::cell_world_center(IVec2::ZERO);
    let own = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Defender, 8)]);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(SwarmId::PLAYER));
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        2_000,
    );
    let support = common::spawn_charger(
        &mut app,
        common::ChargerFixture {
            cell: IVec2::new(-1, 0),
            amount: 100,
            ticks_since_maintained: 0,
        },
    );
    app.world_mut().entity_mut(support).insert(OwnerSwarm(own));
    install_empty_reachability(&mut app);

    let worker_start = common::cell_world_center(IVec2::new(0, 12));
    let enemy = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        worker_start,
        &[(NanobotType::Worker, 1)],
    );
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    let target_cell = IVec2::new(6, 0);
    let target = common::cell_world_center(target_cell);
    let facility = app
        .world_mut()
        .spawn((
            ProductionFacility::new(),
            Structure {
                paint_suspended: true,
                ..Structure::new(StructureKind::Basic)
            },
            OwnerSwarm(enemy),
            Transform::from_translation(target.extend(0.0)),
        ))
        .id();

    app.update();
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .iter_active_cells()
            .any(|(cell, intent)| {
                (2..target_cell.x).contains(&cell.x)
                    && intent.has_owned(IntentKind::Defend, SwarmId::PLAYER)
            }),
        "charged Defenders must stage toward the inactive facility"
    );

    for _ in 0..2_400 {
        app.update();
        if *app.world().resource::<MatchOutcome>() != MatchOutcome::InProgress {
            break;
        }
    }
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::Winner(SwarmId::PLAYER),
        "the controller must finish through shared movement and combat within forty simulated seconds; facility health: {:?}",
        app.world()
            .get::<Structure>(facility)
            .map(|structure| structure.health)
    );
    assert!(app.world().get_entity(facility).is_err());
    assert!(
        enemy_nanobots_remain(&mut app, enemy_id),
        "destroying the last completed facility must resolve the match while the Worker survives"
    );
}

#[test]
fn strategic_front_withdraws_when_required_mine_review_cannot_finish() {
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE, strategic_runtime::ControllerTelemetry, terrain::RockFormation,
    };

    let owner = SwarmId::PLAYER;
    let home = IVec2::ZERO;
    let mine_cell = IVec2::new(7, 0);
    let target_cell = IVec2::new(8, 0);
    let mut app = common::sim_app();
    app.insert_resource(IntentGrid::new(64, 64))
        .add_plugins(StrategicControllerPlugin);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.autonomy.strategy_staging_spacing_cells = 64;
    }
    install_empty_reachability(&mut app);
    let home_position = common::cell_world_center(home);
    let swarm = common::spawn_swarm_with_nanobots(&mut app, home_position, &[]);
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    for _ in 0..4 {
        common::spawn_stationary_defender_at(&mut app, home_position, owner);
    }
    let mine = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(mine_cell),
            radius: 80.0,
            amount: 72_000,
            capacity: 72_000,
        },
    );
    app.world_mut().entity_mut(mine).insert(OwnerSwarm(swarm));
    let target_position = common::cell_world_center(target_cell);
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, target_position, &[]);
    let target = common::spawn_facility_at(&mut app, enemy, target_position);
    let owns = |app: &App, cell, kind| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|paint| paint.has_owned(kind, owner))
    };
    let explanation = |app: &App| {
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0]
            .last_explanation
            .clone()
    };

    app.update();
    assert!(owns(&app, mine_cell, IntentKind::Gather));
    assert!(
        owns(&app, target_cell, IntentKind::Defend),
        "{}",
        explanation(&app)
    );
    assert!(owns(&app, target_cell, IntentKind::Corridor));

    app.world_mut().despawn(target);
    app.world_mut().spawn((
        RockFormation::Rectangle {
            half: Vec2::new(24.0, ZONE_BLOCK_SIZE * 12.0),
        },
        Transform::from_translation(common::cell_world_center(IVec2::new(4, 0)).extend(0.0)),
    ));
    app.update();

    let withdrawal = explanation(&app);
    assert!(
        withdrawal.contains("planning allowance exhausted while reviewing owned Resource Deposits"),
        "{withdrawal}"
    );
    assert!(!owns(&app, target_cell, IntentKind::Defend), "{withdrawal}");
    assert!(!owns(&app, target_cell, IntentKind::Corridor));
    for kind in [IntentKind::Build, IntentKind::Defend, IntentKind::Corridor] {
        assert!(owns(&app, home, kind));
    }
    assert!(owns(&app, mine_cell, IntentKind::Gather));
    assert!(owns(&app, mine_cell, IntentKind::Corridor));
}

#[test]
fn strategic_intent_destroys_an_exposed_production_facility_that_spawns_reinforcements() {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{ChargePlugin, Structure, StructureKind},
        resources::{ResourceKind, ResourceLedger},
        strategic_runtime::ControllerTelemetry,
        tuning::Tuning,
    };

    let mut app = common::sim_app_with_production();
    let cadence = Duration::from_secs_f64(1.0 / 60.0);
    app.insert_resource(IntentGrid::new(64, 64))
        .insert_resource(Time::<Fixed>::from_duration(cadence))
        .insert_resource(TimeUpdateStrategy::ManualDuration(cadence))
        .add_plugins((
            CombatPlugin,
            ChargePlugin,
            StrategicControllerPlugin,
            SwarmEliminationPlugin,
        ))
        .add_systems(FixedLast, nanobot_death_cleanup_system);
    app.update();
    app.insert_resource(Tuning::default());

    let home = common::cell_world_center(IVec2::ZERO);
    let target_cell = IVec2::new(6, 0);
    let target = common::cell_world_center(target_cell);
    let neutral = IVec2::new(-8, 0);
    common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(neutral),
            amount: 1,
            capacity: 1,
            radius: 80.0,
        },
    );
    let own = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Defender, 8)]);
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        2_000,
    );
    let support = common::spawn_charger(
        &mut app,
        common::ChargerFixture {
            cell: IVec2::new(-1, 0),
            amount: 100,
            ticks_since_maintained: 0,
        },
    );
    app.world_mut().entity_mut(support).insert(OwnerSwarm(own));

    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, target, &[]);
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    app.world_mut()
        .entity_mut(enemy)
        .insert(Transform::from_translation(
            common::cell_world_center(target_cell + IVec2::X * 3).extend(0.0),
        ));
    let mine = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(target_cell + IVec2::Y),
            amount: 500,
            capacity: 500,
            radius: 80.0,
        },
    );
    app.world_mut().entity_mut(mine).insert(OwnerSwarm(enemy));
    let facility = common::spawn_facility_at(&mut app, enemy, target);
    app.world_mut()
        .entity_mut(facility)
        .insert(Structure::new(StructureKind::Basic));
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        for offset in [IVec2::ZERO, IVec2::X, IVec2::Y, IVec2::ONE] {
            grid.paint(target_cell + offset, IntentKind::Defend, enemy_id);
        }
    }

    let mut production_underway = false;
    for _ in 0..90 {
        app.update();
        let enemy_population = app
            .world_mut()
            .query_filtered::<&SwarmMember, With<Nanobot>>()
            .iter(app.world())
            .filter(|member| member.0 == enemy_id)
            .count();
        assert_eq!(
            enemy_population, 0,
            "warm-up must stop before the first reinforcement is born"
        );
        let state = app.world().get::<ProductionFacility>(facility).unwrap();
        if state.current_target == Some(NanobotType::Defender) && state.progress >= 60 {
            production_underway = true;
            break;
        }
    }
    assert!(
        production_underway,
        "real enemy Defend demand must start a Defender production cycle"
    );
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(SwarmId::PLAYER));
    install_empty_reachability(&mut app);

    let mut first_birth_tick = None;
    let mut facility_health_at_birth = None;
    let mut facility_progressed_after_birth = false;
    let mut victory_tick = None;
    for tick in 1..=3_600 {
        app.update();
        if tick == 1 {
            assert!(
                !app.world()
                    .resource::<IntentGrid>()
                    .cell(neutral)
                    .is_some_and(|intent| intent.has_owned(IntentKind::Gather, SwarmId::PLAYER)),
                "the tiny neutral deposit should remain unclaimed"
            );
            let controller = app.world().resource::<ControllerTelemetry>();
            let review = &controller.profiles()[&SwarmId::PLAYER.0];
            assert!(
                review
                    .last_explanation
                    .contains("raid enemy Resource Deposit"),
                "the ignored neutral deposit must leave the raid available: {review:?}"
            );
            assert!(
                app.world()
                    .resource::<IntentGrid>()
                    .iter_active_cells()
                    .any(|(cell, intent)| {
                        (2..target_cell.x).contains(&cell.x)
                            && intent.has_owned(IntentKind::Defend, SwarmId::PLAYER)
                    }),
                "the ignored neutral deposit must not block staging the raid on the producer"
            );
        }

        let enemy_population = app
            .world_mut()
            .query_filtered::<&SwarmMember, With<Nanobot>>()
            .iter(app.world())
            .filter(|member| member.0 == enemy_id)
            .count();
        if first_birth_tick.is_none() && enemy_population > 0 {
            first_birth_tick = Some(tick);
            facility_health_at_birth = app
                .world()
                .get::<Structure>(facility)
                .map(|structure| structure.health);
        }
        if let Some(health_at_birth) = facility_health_at_birth {
            facility_progressed_after_birth |= app
                .world()
                .get::<Structure>(facility)
                .is_none_or(|structure| structure.health < health_at_birth);
        }
        if *app.world().resource::<MatchOutcome>() == MatchOutcome::Winner(SwarmId::PLAYER) {
            victory_tick = Some(tick);
            break;
        }
    }

    assert!(
        first_birth_tick.is_some(),
        "the underway real production cycle must release a reinforcement after attack intent starts"
    );
    assert!(
        facility_progressed_after_birth,
        "the attack must continue damaging the exposed producer after a new target appears"
    );
    assert!(
        app.world().get_entity(facility).is_err(),
        "the exact exposed producer must be destroyed"
    );
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::Winner(SwarmId::PLAYER),
        "producer and natural reinforcements must be eliminated within sixty simulated seconds"
    );
    println!(
        "reinforcement at tick {}, natural victory at tick {}",
        first_birth_tick.unwrap(),
        victory_tick.unwrap()
    );
}

#[test]
fn strategic_front_advances_when_shared_movement_reaches_the_staging_block() {
    use std::{collections::HashSet, time::Duration};

    use bevy::time::TimeUpdateStrategy;
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE,
        nanobot::{
            Charge, ChargerAssignment, DefenderStagingAssignments, PlannedKind, PlannedStructure,
            Structure, StructureKind, world_to_cell,
        },
        resources::{ResourceKind, ResourceLedger},
        strategic_runtime::ControllerTelemetry,
    };

    // Movement and allocation execute normally; omitting combat keeps the objective alive.
    let mut app = common::sim_app();
    let cadence = Duration::from_secs_f64(1.0 / 60.0);
    app.insert_resource(IntentGrid::new(64, 64))
        .insert_resource(Time::<Fixed>::from_duration(cadence))
        .insert_resource(TimeUpdateStrategy::ManualDuration(cadence))
        .add_plugins(StrategicControllerPlugin);
    app.update();

    let home_cell = IVec2::ZERO;
    let home = common::cell_world_center(home_cell);
    let own = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Defender, 8)]);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(SwarmId::PLAYER));
    install_empty_reachability(&mut app);
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        2_000,
    );
    {
        let world = app.world_mut();
        let offsets = [
            (-144.0, -144.0),
            (0.0, -144.0),
            (144.0, -144.0),
            (-144.0, 0.0),
            (144.0, 0.0),
            (-144.0, 144.0),
            (0.0, 144.0),
            (144.0, 144.0),
        ];
        for (mut transform, (x, y)) in world
            .query_filtered::<&mut Transform, With<Nanobot>>()
            .iter_mut(world)
            .zip(offsets)
        {
            transform.translation = (home + Vec2::new(x, y)).extend(0.0);
        }
    }
    let support = common::spawn_charger(
        &mut app,
        common::ChargerFixture {
            cell: IVec2::new(-1, 0),
            amount: 100,
            ticks_since_maintained: 0,
        },
    );
    app.world_mut().entity_mut(support).insert(OwnerSwarm(own));
    for index in 0..7 {
        let charging = common::spawn_stationary_defender_at(
            &mut app,
            common::cell_world_center(IVec2::new(-1, 0)) + index as f32 * 40.0 * Vec2::Y,
            SwarmId::PLAYER,
        );
        app.world_mut()
            .entity_mut(charging)
            .insert(ChargerAssignment { charger: support });
    }
    let gather_cell = IVec2::new(-1, -1);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(gather_cell),
            amount: 72_000,
            capacity: 72_000,
            radius: 64.0,
        },
    );
    app.world_mut().entity_mut(deposit).insert(OwnerSwarm(own));
    let target_cell = IVec2::new(11, 0);
    let target_position = common::cell_world_center(target_cell);
    let enemy_home = common::cell_world_center(target_cell + 4 * IVec2::X);
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, enemy_home, &[]);
    common::spawn_facility_at(&mut app, enemy, enemy_home);
    let target_mine = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: target_position,
            amount: 72_000,
            capacity: 72_000,
            radius: 64.0,
        },
    );
    app.world_mut()
        .entity_mut(target_mine)
        .insert(OwnerSwarm(enemy));
    let sink = common::spawn_empty_completed_structure(&mut app, enemy, PlannedKind::SinkStockpile);
    app.world_mut().entity_mut(sink).insert((
        Structure::new(StructureKind::Basic),
        Transform::from_translation(target_position.extend(0.0)),
    ));

    {
        let world = app.world_mut();
        for mut charge in world.query::<&mut Charge>().iter_mut(world) {
            charge.current = 0.1;
        }
    }
    app.update();
    let opening = app.world().resource::<ControllerTelemetry>().profiles();
    assert!(
        !app.world()
            .resource::<IntentGrid>()
            .iter_active_cells()
            .any(|(cell, intent)| {
                cell.x >= 2 && intent.has_owned(IntentKind::Defend, SwarmId::PLAYER)
            }),
        "an exhausted force must stay at home ({})",
        opening[&SwarmId::PLAYER.0].last_explanation
    );

    {
        let world = app.world_mut();
        for mut charge in world.query::<&mut Charge>().iter_mut(world) {
            charge.current = charge.max;
        }
    }
    let review_ticks = app
        .world()
        .resource::<Tuning>()
        .autonomy
        .controller_review_period_ticks;
    for _ in 0..review_ticks {
        app.update();
    }
    let first_block = app
        .world()
        .resource::<IntentGrid>()
        .iter_active_cells()
        .filter_map(|(cell, intent)| {
            (cell.x >= 2 && intent.has_owned(IntentKind::Defend, SwarmId::PLAYER)).then_some(cell)
        })
        .collect::<HashSet<_>>();
    let first_stage = *first_block
        .iter()
        .min_by_key(|cell| (cell.y, cell.x))
        .expect("a staging block must lead the army");
    assert!(first_stage.x < target_cell.x && !first_block.contains(&target_cell));
    let front_force = {
        let world = app.world_mut();
        let mut defenders = world.query_filtered::<Entity, With<Nanobot>>();
        let assignments = world.resource::<DefenderStagingAssignments>();
        defenders
            .iter(world)
            .filter(|&entity| {
                assignments
                    .destination(entity)
                    .is_some_and(|cell| first_block.contains(&cell))
            })
            .collect::<Vec<_>>()
    };
    assert!(
        (1..8).contains(&front_force.len()),
        "the front should have a force and leave some available Defenders on rear defense"
    );
    let first_arrivals = |world: &World| {
        front_force
            .iter()
            .filter(|&&entity| {
                let position = world.get::<Transform>(entity).unwrap().translation;
                first_block.contains(&world_to_cell(position.truncate()))
            })
            .count()
    };
    assert_eq!(first_arrivals(app.world()), 0);

    let build_cells = |app: &App| {
        app.world()
            .resource::<IntentGrid>()
            .iter_active_cells()
            .filter_map(|(cell, intent)| {
                intent
                    .has_owned(IntentKind::Build, SwarmId::PLAYER)
                    .then_some(cell)
            })
            .collect::<std::collections::HashSet<_>>()
    };
    let mut expected_build = build_cells(&app);
    let planned_cells = [first_stage, first_stage + IVec2::Y];
    let former_front = common::cell_world_center(first_stage) + Vec2::Y * ZONE_BLOCK_SIZE / 2.0;
    app.world_mut().spawn((
        OwnerSwarm(own),
        PlannedStructure::new(PlannedKind::ProductionFacility, first_stage),
        PlannedKind::ProductionFacility.footprint_transform(former_front.extend(0.0)),
    ));
    for cell in planned_cells {
        expected_build.insert(cell);
        app.world_mut().resource_mut::<IntentGrid>().paint(
            cell,
            IntentKind::Build,
            SwarmId::PLAYER,
        );
    }

    let mut left_first_stage = false;
    let mut advanced_defenders = 0;
    for _ in 0..5_400 {
        app.update();
        let world = app.world_mut();
        let grid = world.resource::<IntentGrid>();
        if !left_first_stage
            && !grid
                .cell(first_stage)
                .unwrap()
                .has_owned(IntentKind::Defend, SwarmId::PLAYER)
        {
            assert!(
                first_arrivals(world) as f32 >= 0.6 * front_force.len() as f32,
                "the first block must stay painted until its assigned force arrives"
            );
            let mut columns = grid.iter_active_cells().filter_map(|(cell, intent)| {
                (cell.x >= 2 && intent.has_owned(IntentKind::Defend, SwarmId::PLAYER))
                    .then_some(cell.x)
            });
            let first_column = columns.next().expect("the next fixed point is painted");
            let (left, right) = columns.fold((first_column, first_column), |(left, right), x| {
                (left.min(x), right.max(x))
            });
            assert_eq!(
                (left + right + 1) / 2,
                5,
                "the second staging point stays where the original approach placed it"
            );
            left_first_stage = true;
        }
        let target_support = grid
            .cell(target_cell)
            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, SwarmId::PLAYER));
        if !target_support {
            continue;
        }
        advanced_defenders = world
            .query::<(&SwarmMember, &NanobotType, &Transform)>()
            .iter(world)
            .filter(|(member, kind, transform)| {
                member.0 == SwarmId::PLAYER
                    && **kind == NanobotType::Defender
                    && transform.translation.truncate().distance(target_position)
                        <= 2.0 * top_down_2d_rts_prototype_nano_swarm::ZONE_BLOCK_SIZE
            })
            .count();
        if advanced_defenders >= 4 {
            break;
        }
    }
    assert!(left_first_stage, "the assigned force must advance");
    assert_eq!(
        build_cells(&app),
        expected_build,
        "the advance preserves the former front's footprint and stable Build room at economic sites"
    );
    let world = app.world();
    let profiles = world.resource::<ControllerTelemetry>().profiles();
    assert!(
        advanced_defenders >= 4,
        "shared movement must advance the main force, got {advanced_defenders} ({})",
        profiles[&SwarmId::PLAYER.0].last_explanation
    );
    let grid = world.resource::<IntentGrid>();
    assert!(
        !grid
            .cell(first_stage)
            .unwrap()
            .has_owned(IntentKind::Defend, SwarmId::PLAYER),
        "the early staging point must be erased"
    );
    assert!(
        grid.cell(home_cell)
            .unwrap()
            .has_owned(IntentKind::Build, SwarmId::PLAYER)
    );
    assert!(
        grid.cell(gather_cell)
            .unwrap()
            .has_owned(IntentKind::Gather, SwarmId::PLAYER)
    );
    assert!(
        grid.cell(target_cell)
            .unwrap()
            .has_owned(IntentKind::Defend, SwarmId::PLAYER)
    );

    let (front, rear) = {
        let world = app.world_mut();
        let mut defenders = world.query::<(Entity, &SwarmMember, &NanobotType)>();
        let assignments = world.resource::<DefenderStagingAssignments>();
        defenders
            .iter(world)
            .filter(|(_, member, kind)| {
                member.0 == SwarmId::PLAYER && **kind == NanobotType::Defender
            })
            .filter_map(|(entity, _, _)| assignments.destination(entity).map(|cell| (entity, cell)))
            .partition::<Vec<_>, _>(|(_, cell)| cell.x >= 2)
    };
    assert!(front.len() >= 2 && !rear.is_empty());
    let ready = std::iter::once(front[0].0)
        .chain(rear.iter().map(|(entity, _)| *entity))
        .collect::<HashSet<_>>();
    {
        let world = app.world_mut();
        let mut defenders = world.query::<(Entity, &SwarmMember, &mut Charge)>();
        for (entity, member, mut charge) in defenders.iter_mut(world) {
            if member.0 == SwarmId::PLAYER {
                charge.current = if ready.contains(&entity) {
                    charge.max
                } else {
                    0.1
                };
            }
        }
    }
    let target_is_painted = |app: &App| {
        app.world()
            .resource::<IntentGrid>()
            .cell(target_cell)
            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, SwarmId::PLAYER))
    };
    let mut withdrew = false;
    for _ in 0..6 * top_down_2d_rts_prototype_nano_swarm::SIMULATION_HZ as u64 + review_ticks {
        app.update();
        if !target_is_painted(&app) {
            withdrew = true;
            break;
        }
    }
    assert!(
        withdrew,
        "rear garrisons cannot sustain the weakened raid ({})",
        app.world().resource::<ControllerTelemetry>().profiles()[&SwarmId::PLAYER.0]
            .last_explanation
    );
}

#[test]
fn mutual_final_combat_deaths_show_a_dismissible_draw_in_the_same_tick() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::Health;
    let mut app = common::sim_app();
    app.add_plugins((CombatPlugin, SwarmEliminationPlugin))
        .add_systems(FixedLast, nanobot_death_cleanup_system)
        .insert_resource(FontsResource { font: default() })
        .add_systems(Startup, setup_match_banner)
        .add_systems(Update, update_match_banner_system);
    // Keep both first shots on the same tick so the test exercises mutual elimination.
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .attack_interval_ticks = 1;
    let center = common::cell_world_center(IVec2::ZERO);
    common::spawn_swarm_with_nanobots(
        &mut app,
        center - Vec2::X * 36.0,
        &[(NanobotType::Defender, 1)],
    );
    let opponent = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        center + Vec2::X * 36.0,
        &[(NanobotType::Defender, 1)],
    );
    let opponent_id = *app.world().get::<SwarmId>(opponent).unwrap();
    for mut health in app
        .world_mut()
        .query::<&mut Health>()
        .iter_mut(app.world_mut())
    {
        health.current = 1;
    }
    for owner in [SwarmId::PLAYER, opponent_id] {
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(IVec2::ZERO, IntentKind::Defend, owner);
    }
    app.update();
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<Nanobot>>()
            .iter(app.world())
            .count(),
        0,
        "both final Defenders must die through the real combat and cleanup systems"
    );
    assert_eq!(*app.world().resource::<MatchOutcome>(), MatchOutcome::Draw);
    assert_eq!(
        app.world_mut()
            .query_filtered::<&Text, With<MatchBannerText>>()
            .single(app.world())
            .unwrap()
            .0,
        "DRAW\nBoth Swarms Eliminated"
    );
    assert!(
        app.world_mut()
            .query::<&Text>()
            .iter(app.world())
            .any(|text| text.0 == "Esc for menu")
    );
    let dismiss_button = app
        .world_mut()
        .query_filtered::<Entity, (With<Button>, With<MatchBannerDismiss>)>()
        .single(app.world())
        .expect("match outcome can be dismissed");
    common::press_button(&mut app, dismiss_button);
    assert_eq!(*app.world().resource::<MatchOutcome>(), MatchOutcome::Draw);
    assert_eq!(
        app.world_mut()
            .query_filtered::<&Visibility, With<MatchBannerRoot>>()
            .single(app.world())
            .unwrap(),
        &Visibility::Hidden
    );
}

fn app_with_hud() -> App {
    use bevy::diagnostic::FrameCountPlugin;
    use top_down_2d_rts_prototype_nano_swarm::intent::BrushSelection;

    let mut app = common::minimal_app();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        FrameCountPlugin,
    ))
    .init_asset::<Font>()
    .init_asset_loader::<bevy::text::FontLoader>()
    .init_resource::<ButtonInput<KeyCode>>()
    .init_resource::<BrushSelection>()
    .add_plugins(NanoswarmUiSetupPlugin);
    app
}

fn hud_shows(app: &mut App, message: &str) -> bool {
    app.world_mut()
        .query::<(&Text, &Node)>()
        .iter(app.world())
        .any(|(text, node)| node.display != Display::None && text.0.contains(message))
}

fn visible_combat_alert(app: &mut App) -> Option<BackgroundColor> {
    app.world_mut()
        .query::<(&Name, &Node, &BackgroundColor, Option<&Interaction>)>()
        .iter(app.world())
        .find_map(|(name, node, background, interaction)| {
            (name.as_str() == "Combat alert" && node.display != Display::None).then(|| {
                assert!(interaction.is_none(), "the combat alert is passive");
                *background
            })
        })
}

#[test]
fn swarm_hud_shows_distinct_graphical_combat_alerts_and_delivery_status() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        ActionableProjection, Health, PopulationDemandPlugin, TerritorySnapshot,
        population_demand_system, project_territory_snapshot_system,
    };

    let mut app = app_with_hud();
    app.init_resource::<ActionableProjection>()
        .init_resource::<TerritorySnapshot>()
        .add_plugins((CombatPlugin, SwarmEliminationPlugin, PopulationDemandPlugin))
        .add_systems(
            FixedUpdate,
            project_territory_snapshot_system.before(population_demand_system),
        )
        .add_systems(FixedLast, nanobot_death_cleanup_system);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .attack_interval_ticks = 1;
    let home = common::cell_world_center(IVec2::ZERO);
    let player = common::spawn_swarm_with_nanobots(&mut app, home, &[]);
    let worker = common::spawn_worker_at(&mut app, home);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, home, &[]);
    common::spawn_home_facility(&mut app, opponent);
    let opponent_id = *app.world().get::<SwarmId>(opponent).unwrap();
    let intruder = common::spawn_defender_at(&mut app, home + Vec2::X * 160.0);
    app.world_mut()
        .entity_mut(intruder)
        .insert(SwarmMember::new(opponent_id));
    let mut producing = ProductionFacility::new();
    producing.current_target = Some(NanobotType::Hauler);
    let facility = app
        .world_mut()
        .spawn((
            producing,
            OwnerSwarm(player),
            Transform::from_translation((home + Vec2::Y * 256.0).extend(0.0)),
        ))
        .id();
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Build,
        SwarmId::PLAYER,
    );

    app.update();
    let intrusion = visible_combat_alert(&mut app).expect("a hostile is inside player territory");
    assert!(!hud_shows(&mut app, "Hostiles in your territory"));
    assert!(hud_shows(&mut app, "Workers: 1 / 0"));
    assert!(hud_shows(&mut app, "Production: 1 Hauler"));
    let starting_health = app.world().get::<Health>(worker).unwrap().current;

    app.world_mut()
        .get_mut::<Transform>(intruder)
        .unwrap()
        .translation = (home + Vec2::X * 72.0).extend(0.0);
    app.update();
    assert!(app.world().get::<Health>(worker).unwrap().current < starting_health);
    let under_attack = visible_combat_alert(&mut app).expect("the player swarm took damage");
    assert_ne!(under_attack, intrusion);
    assert!(!hud_shows(&mut app, "Swarm under attack"));

    app.world_mut().get_mut::<Health>(worker).unwrap().current = 1;
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .current_target = None;
    app.update();
    assert!(app.world().get_entity(worker).is_err());
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    assert!(hud_shows(&mut app, "No nanobots remaining"));
    assert!(hud_shows(&mut app, "Production: no Haulers to deliver"));
    assert!(visible_combat_alert(&mut app).is_none());
}

#[test]
fn f3_shows_and_hides_the_fps_counter() {
    let mut app = app_with_hud();
    app.update();
    let counter = app
        .world_mut()
        .query_filtered::<Entity, With<FpsText>>()
        .single(app.world())
        .unwrap();
    assert_eq!(
        app.world().get::<Visibility>(counter),
        Some(&Visibility::Hidden)
    );

    for expected in [Visibility::Visible, Visibility::Hidden] {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F3);
        app.update();
        assert_eq!(app.world().get::<Visibility>(counter), Some(&expected));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset(KeyCode::F3);
    }
}

#[test]
fn strategic_opening_keeps_neutral_gather_pending_through_the_first_extraction_pulse() {
    use top_down_2d_rts_prototype_nano_swarm::resources::{ResourceDeposit, Stockpile};

    let mut app = common::sim_app_with_gather_haul();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins(StrategicControllerPlugin);
    install_empty_reachability(&mut app);

    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_with_nanobots(
        &mut app,
        home,
        &[(NanobotType::Worker, 4), (NanobotType::Hauler, 2)],
    );
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));

    let opening = IVec2::new(2, 0);
    let neutral = IVec2::new(5, 0);
    let [mine, _] = [opening, neutral].map(|cell| {
        common::spawn_deposit(
            &mut app,
            common::DepositFixture {
                world_pos: common::cell_world_center(cell),
                amount: 72_000,
                capacity: 72_000,
                radius: 64.0,
            },
        )
    });
    app.world_mut().entity_mut(mine).insert(OwnerSwarm(swarm));
    let source = common::spawn_stockpile(
        &mut app,
        common::cell_world_center(opening) - Vec2::X * 140.0,
        0,
        60,
    );
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));

    let load = app
        .world()
        .resource::<Tuning>()
        .logistics
        .worker_carry_capacity;
    let mut observed_extraction = false;
    for _ in 0..900 {
        app.update();
        let world = app.world();
        let grid = world.resource::<IntentGrid>();
        assert!(
            grid.cell(opening)
                .unwrap()
                .has_owned(IntentKind::Gather, owner),
            "the opening mine must keep its Gather intent"
        );
        assert!(
            !grid
                .cell(neutral)
                .is_some_and(|cell| cell.has_owned(IntentKind::Gather, owner)),
            "a neutral claim appeared before a Worker finished bringing minerals to its Source"
        );
        let deposit = world.get::<ResourceDeposit>(mine).unwrap();
        let stockpile = world.get::<Stockpile>(source).unwrap();
        observed_extraction |= deposit.amount < deposit.capacity && stockpile.amount == 0;
        if stockpile.amount >= load {
            assert!(
                observed_extraction,
                "extraction must precede the first delivery"
            );
            return;
        }
    }
    panic!("the opening never produced a real Worker delivery");
}

#[test]
fn strategic_retarget_erases_superseded_corridor_in_the_same_tick() {
    for exhausted in [true, false] {
        retarget_after_losing_mine(exhausted);
    }
}

fn retarget_after_losing_mine(exhausted: bool) {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Structure, StructureKind},
        resources::ResourceDeposit,
        terrain::RockFormation,
    };

    let mut app = common::minimal_app();
    let mut grid = IntentGrid::new(64, 64);
    let owner = SwarmId::PLAYER;
    let foreign = SwarmId(9);
    let first_cell = IVec2::new(8, 0);
    let next_cell = IVec2::new(0, 6);
    let retained_cell = IVec2::new(8, 1);
    let old_corridor = IVec2::new(6, 0);
    for y in -32..-16 {
        for x in -32..32 {
            grid.paint(IVec2::new(x, y), IntentKind::Corridor, foreign);
        }
    }
    grid.paint(old_corridor, IntentKind::Corridor, foreign);
    app.insert_resource(grid)
        .add_plugins(StrategicControllerPlugin);
    install_empty_reachability(&mut app);
    let swarm = common::spawn_swarm_with_nanobots(
        &mut app,
        common::cell_world_center(IVec2::ZERO),
        &[(NanobotType::Worker, 2), (NanobotType::Hauler, 1)],
    );
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    let first = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(first_cell),
            amount: 72_000,
            capacity: 72_000,
            radius: 80.0,
        },
    );
    let retained = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(retained_cell),
            amount: 72_000,
            capacity: 72_000,
            radius: 80.0,
        },
    );
    for mine in [first, retained] {
        app.world_mut().entity_mut(mine).insert(OwnerSwarm(swarm));
    }
    let shared_source = common::spawn_stockpile(
        &mut app,
        common::cell_world_center(first_cell) + 180.0 * Vec2::Y,
        0,
        4,
    );
    app.world_mut()
        .entity_mut(shared_source)
        .insert((OwnerSwarm(swarm), Structure::new(StructureKind::Basic)));
    let owns = |app: &App, cell, kind| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|paint| paint.has_owned(kind, owner))
    };
    app.update();
    assert!(owns(&app, first_cell, IntentKind::Gather));
    assert!(owns(&app, retained_cell, IntentKind::Gather));
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(old_corridor)
            .unwrap()
            .has_owned(IntentKind::Corridor, owner)
    );

    if exhausted {
        app.world_mut()
            .get_mut::<ResourceDeposit>(first)
            .unwrap()
            .amount = 0;
    } else {
        app.world_mut().despawn(first);
    }
    common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(next_cell),
            amount: 72_000,
            capacity: 72_000,
            radius: 80.0,
        },
    );

    common::spawn_stockpile(
        &mut app,
        common::cell_world_center(next_cell) + 150.0 * Vec2::Y,
        0,
        4,
    );

    for _ in 0..90 {
        app.update();
        let grid = app.world().resource::<IntentGrid>();
        if grid
            .cell(next_cell)
            .unwrap()
            .has_owned(IntentKind::Gather, owner)
        {
            assert!(
                !grid
                    .cell(old_corridor)
                    .unwrap()
                    .has_owned(IntentKind::Corridor, owner),
                "the old corridor must disappear in the tick that shows the new Gather intent"
            );
            assert!(
                grid.cell(old_corridor)
                    .unwrap()
                    .has_owned(IntentKind::Corridor, foreign)
            );
            assert!(
                owns(&app, first_cell, IntentKind::Gather),
                "retiring the depleted mine must keep Gather under the retained mine's Source"
            );
            for _ in 0..240 {
                app.update();
                assert!(owns(&app, first_cell, IntentKind::Gather));
                assert!(owns(&app, retained_cell, IntentKind::Gather));
            }
            let interruption = app
                .world_mut()
                .spawn((
                    RockFormation::Rectangle {
                        half: Vec2::splat(120.0),
                    },
                    Transform::from_translation(
                        common::cell_world_center(retained_cell).extend(0.0),
                    ),
                ))
                .id();
            for _ in 0..90 {
                app.update();
                assert!(
                    owns(&app, first_cell, IntentKind::Gather),
                    "a temporary route failure must keep Gather under the shared Source"
                );
                assert!(owns(&app, retained_cell, IntentKind::Gather));
            }
            app.world_mut().despawn(interruption);
            app.world_mut().despawn(shared_source);
            for _ in 0..240 {
                app.update();
            }
            assert!(!owns(&app, first_cell, IntentKind::Gather));
            assert!(owns(&app, retained_cell, IntentKind::Gather));
            return;
        }
    }
    panic!("the controller did not select the replacement deposit within one review interval");
}
