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
    let surplus = IVec2::new(-5, 5);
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
                !paint_is_owned(&app, surplus),
                "a review must erase surplus Defend paint away from the Frontline"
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
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        ChargerServiceReservation, PlannedKind, PlannedStructure,
    };
    let mut app = common::sim_app_with_charge_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins(StrategicControllerPlugin);
    let home = IVec2::new(0, -3);
    let owner = common::spawn_swarm_at(&mut app, common::cell_world_center(home));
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
    common::spawn_charger_supply(&mut app, owner, Vec2::new(740.0, 400.0));
    common::spawn_low_charge_defender_in_cell(&mut app, boundary);
    assert!(
        (0..60).any(|_| {
            app.update();
            app.world().get::<ChargerServiceReservation>(plan).is_some()
        }),
        "the two-cell site must have a viable construction and supply path"
    );
    app.world_mut()
        .entity_mut(owner)
        .insert(StrategicController::new(SwarmId::PLAYER));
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
fn defender_rotates_to_the_charger_that_can_pulse_before_depletion() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Charge, Charger, InteractionRegion},
        navigation::{ConnectivityStatus, Navigation, RouteGoal},
        terrain::RockFormation,
    };

    let mut app = common::sim_app_with_charge();
    let owner = SwarmId::PLAYER;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let detour = common::spawn_defended_charger(&mut app, swarm, owner, IVec2::ZERO);
    let direct = common::spawn_defended_charger(&mut app, swarm, owner, IVec2::NEG_X);
    for (charger, x) in [(detour, 110.0), (direct, -380.0)] {
        app.world_mut()
            .get_mut::<Transform>(charger)
            .unwrap()
            .translation = Vec3::new(x, 256.0, 0.0);
    }
    app.world_mut().spawn((
        Transform::from_xyz(0.0, 256.0, 0.0),
        RockFormation::Rectangle {
            half: Vec2::new(12.0, 680.0),
        },
    ));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.logistics.bot_speed = 5.0;
        tuning.charge.drain_per_tick = 0.002;
        tuning.charge.pulse_interval_ticks = 12;
    }
    let start = Vec2::new(-80.0, 256.0);
    let [detour_endpoint, direct_endpoint] = [detour, direct].map(|charger| {
        let goal = RouteGoal::Interaction(InteractionRegion::structure(
            app.world().get::<Transform>(charger).unwrap(),
        ));
        (0..60)
            .find_map(|_| {
                app.update();
                let navigation = app.world().resource::<Navigation>();
                match navigation.query_connectivity(start, goal) {
                    ConnectivityStatus::Connected { endpoint } => Some(endpoint),
                    ConnectivityStatus::Pending => None,
                    ConnectivityStatus::Unreachable => panic!("both Chargers must be reachable"),
                }
            })
            .expect("connectivity settles before admitting the Defender")
    });
    assert!(start.distance(detour_endpoint) < start.distance(direct_endpoint));

    let defender = common::spawn_defender_at(&mut app, start);
    app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.22;
    let mut previous_charge = 0.22;
    assert!(
        (0..110).any(|_| {
            app.update();
            let charge = app.world().get::<Charge>(defender).unwrap().current;
            let pulsed = charge > previous_charge;
            previous_charge = charge;
            pulsed
        }),
        "the Defender must receive its first pulse before running out of Charge"
    );
    assert!(app.world().get::<Charger>(direct).unwrap().amount < 100);
    assert_eq!(app.world().get::<Charger>(detour).unwrap().amount, 100);

    // When the faster Charger runs dry, the reachable detour still offers rescue.
    app.world_mut().despawn(defender);
    app.world_mut().get_mut::<Charger>(direct).unwrap().amount = 0;
    let stranded = common::spawn_defender_at(&mut app, start);
    app.world_mut().get_mut::<Charge>(stranded).unwrap().current = 0.0;
    assert!(
        (0..600).any(|_| {
            app.update();
            app.world().get::<Charge>(stranded).unwrap().current > 0.0
        }),
        "the depleted Defender must still be rescued by a stocked, reachable Charger"
    );
    assert!(app.world().get::<Charger>(detour).unwrap().amount < 100);
}

#[test]
fn fresh_rotation_at_charger_starts_work_on_the_next_movement_tick() {
    use bevy::ecs::system::RunSystemOnce;
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Charge, Charger, ChargerAssignment, DirectMovementComponent, InteractionRegion,
        charger_service::ChargerService,
    };

    for initial_charge in [1.5, 2.5] {
        let mut app = common::sim_app_with_charge();
        let owner = SwarmId::PLAYER;
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        let charger = common::spawn_defended_charger(&mut app, swarm, owner, IVec2::ZERO);
        {
            let mut tuning = app.world_mut().resource_mut::<Tuning>();
            tuning.charge.low_threshold = 5.;
            tuning.charge.drain_per_tick = 1.;
            tuning.charge.pulse_interval_ticks = 1;
            tuning.charge.material_per_pulse = 1;
            tuning.charge.per_pulse = 10.;
        }
        app.update();
        let region = InteractionRegion::structure(app.world().get::<Transform>(charger).unwrap());
        let position = region.approach(common::cell_world_center(IVec2::ZERO) + Vec2::Y * 100.);
        let defender = common::spawn_defender_at(&mut app, position);
        app.world_mut().entity_mut(defender).insert(Charge {
            current: initial_charge,
            max: 10.,
        });
        let forecast = app
            .world_mut()
            .run_system_once(move |service: ChargerService, grid: Res<IntentGrid>| {
                service.timely_defenders(owner, &grid, &[defender], || true)
            })
            .unwrap();
        let stock = app.world().get::<Charger>(charger).unwrap().amount;

        app.update();
        assert_eq!(
            app.world()
                .get::<ChargerAssignment>(defender)
                .unwrap()
                .charger,
            charger
        );
        assert!(
            app.world()
                .get::<DirectMovementComponent>(defender)
                .is_some()
        );
        assert_eq!(app.world().get::<Charger>(charger).unwrap().amount, stock);

        app.update();
        assert_eq!(app.world().get::<Charge>(defender).unwrap().current, 10.);
        assert_eq!(
            app.world().get::<Charger>(charger).unwrap().amount,
            stock - 1
        );
        assert_eq!(forecast.contains(&defender), initial_charge > 2.);
    }
}

#[test]
fn defender_takes_the_known_route_while_charger_probes_keep_changing() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Charge, Charger, ChargerAssignment},
        navigation_runtime::NavigationBudget,
        terrain::RockFormation,
    };

    let mut app = common::sim_app_with_charge();
    let owner = SwarmId::PLAYER;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let direct = common::spawn_defended_charger(&mut app, swarm, owner, IVec2::NEG_X);
    let detours = [IVec2::ZERO, IVec2::NEG_Y]
        .map(|cell| common::spawn_defended_charger(&mut app, swarm, owner, cell));
    for (charger, x, y) in [
        (direct, -380.0, 25.0),
        (detours[0], 110.0, 150.0),
        (detours[1], 110.0, -100.0),
    ] {
        app.world_mut()
            .get_mut::<Transform>(charger)
            .unwrap()
            .translation = Vec3::new(x, y, 0.0);
    }
    app.world_mut().spawn((
        Transform::from_xyz(0.0, 25.0, 0.0),
        RockFormation::Rectangle {
            half: Vec2::new(12.0, 680.0),
        },
    ));
    app.world_mut().resource_mut::<NavigationBudget>().0 = 1;
    app.world_mut()
        .resource_mut::<Tuning>()
        .charge
        .drain_per_tick = 0.0;
    let defender = common::spawn_defender_at(&mut app, Vec2::new(-80.0, 25.0));
    app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.22;

    for tick in 0..30 {
        for (index, charger) in detours.into_iter().enumerate() {
            app.world_mut().get_mut::<Charger>(charger).unwrap().amount =
                u32::from(tick % 2 == index);
        }
        app.update();
        let assignment = app.world().get::<ChargerAssignment>(defender);
        if tick == 0 {
            assert!(
                assignment.is_none(),
                "the first unresolved contender must be considered"
            );
        }
        if let Some(assignment) = assignment {
            assert_eq!(assignment.charger, direct);
            return;
        }
    }
    panic!("changing unsettled contenders must not keep extending the wait");
}

#[test]
fn reachable_defender_recharges_while_priority_defender_is_sealed_off() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{Charge, Charger, ChargerAssignment};

    let mut app = common::sim_app_with_charge();
    let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let charger = common::spawn_defended_charger(&mut app, owner, SwarmId::PLAYER, IVec2::ZERO);
    let sealed = common::cell_world_center(IVec2::NEG_X);
    for (offset, half) in [
        (Vec2::new(-60., 0.), Vec2::new(10., 70.)),
        (Vec2::new(60., 0.), Vec2::new(10., 70.)),
        (Vec2::new(0., -60.), Vec2::new(70., 10.)),
        (Vec2::new(0., 60.), Vec2::new(70., 10.)),
    ] {
        common::spawn_rock_rectangle(&mut app, sealed + offset, half);
    }
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.drain_per_tick = 0.;
        tuning.charge.pulse_interval_ticks = 4;
        tuning.charge.per_pulse = 0.3;
    }
    let stranded = common::spawn_defender_at(&mut app, sealed);
    let reachable = common::spawn_defender_at(
        &mut app,
        common::cell_world_center(IVec2::ZERO) + 100. * Vec2::Y,
    );
    for (defender, charge) in [(stranded, 0.1), (reachable, 0.2)] {
        app.world_mut().get_mut::<Charge>(defender).unwrap().current = charge;
    }

    assert!(
        (0..240).any(|_| {
            app.update();
            assert!(app.world().get::<ChargerAssignment>(stranded).is_none());
            app.world().get::<Charge>(reachable).unwrap().current > 0.2
        }),
        "a living Defender with no route must not starve the reachable Defender of the only slot"
    );
    assert_eq!(app.world().get::<Charge>(stranded).unwrap().current, 0.1);
    assert!(app.world().get::<Charger>(charger).unwrap().amount < 100);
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

fn enemy_nanobots_remain(app: &mut App, enemy: SwarmId) -> bool {
    app.world_mut()
        .query::<&SwarmMember>()
        .iter(app.world())
        .any(|member| member.0 == enemy)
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
    common::spawn_defended_charger(&mut app, own, SwarmId::PLAYER, IVec2::NEG_X);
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
fn banking_minerals_creates_defender_demand_without_a_charger() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        PopulationDemand, PopulationDemandPlugin, ProductionPlugin,
    };

    let mut app = common::sim_app();
    app.insert_resource(IntentGrid::new(20, 20)).add_plugins((
        StrategicControllerPlugin,
        PopulationDemandPlugin,
        ProductionPlugin,
    ));
    install_empty_reachability(&mut app);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.production.cost_per_bot = 5;
        tuning.production.input_capacity = 20;
        tuning.strategy.review_period_ticks = 5;
        tuning.strategy.initial_territory = 0;
        tuning.strategy.bank_high = 20;
        tuning.strategy.bank_low = 5;
        tuning.strategy.territory_step = 4;
    }
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    let facility = common::spawn_facility_with_hopper(&mut app, swarm, home, 0);
    let defender_demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(owner, NanobotType::Defender)
    };
    app.update();
    let initial_demand = defender_demand(&app);
    assert!(initial_demand > 0);
    for _ in 0..initial_demand {
        common::spawn_stationary_defender_at(&mut app, home + Vec2::X * 60.0, owner);
    }
    for _ in 0..10 {
        app.update();
        assert_eq!(defender_demand(&app), initial_demand);
    }

    common::fill_facility_input(&mut app, facility);
    assert!((0..60).any(|_| {
        app.update();
        defender_demand(&app) > initial_demand
            && app
                .world()
                .get::<ProductionFacility>(facility)
                .is_some_and(|facility| facility.current_target == Some(NanobotType::Defender))
    }));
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
fn strategic_economy_replaces_an_exhausted_home_mine_when_stock_can_fund_expansion() {
    use top_down_2d_rts_prototype_nano_swarm::resources::{ResourceDeposit, Stockpile};

    let mut app = common::sim_app_with_gather_haul();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins(StrategicControllerPlugin);
    install_empty_reachability(&mut app);

    let claim_bank = 20;
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.strategy.early_expansion_ticks = 0;
        tuning.strategy.claim_bank = claim_bank;
        tuning.strategy.review_period_ticks = 5;
        tuning.logistics.material_work_ticks = 10;
    }
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Worker, 4)]);
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));

    let opening = IVec2::new(2, 0);
    let neutral = IVec2::new(0, 3);
    let [(mine, source), (replacement, replacement_source)] =
        [(opening, 4), (neutral, 100)].map(|(cell, amount)| {
            let position = common::cell_world_center(cell);
            let deposit = common::spawn_deposit(
                &mut app,
                common::DepositFixture {
                    world_pos: position,
                    amount,
                    capacity: amount,
                    radius: 64.0,
                },
            );
            let source =
                common::spawn_owned_source(&mut app, swarm, position - Vec2::X * 140.0, 0, 60);
            (deposit, source)
        });
    app.world_mut().entity_mut(mine).insert(OwnerSwarm(swarm));
    let bank = common::spawn_sink_stockpile(&mut app, home - Vec2::Y * 160.0, 0, 60);
    app.world_mut().entity_mut(bank).insert(OwnerSwarm(swarm));
    let gathers = |app: &App, cell| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|intent| intent.has_owned(IntentKind::Gather, owner))
    };
    app.update();
    assert!(gathers(&app, opening));
    assert!((0..900).any(|_| {
        app.update();
        !gathers(&app, opening)
    }));
    assert_eq!(app.world().get::<ResourceDeposit>(mine).unwrap().amount, 0);
    assert!(!gathers(&app, neutral));
    assert_eq!(
        app.world()
            .get::<Stockpile>(replacement_source)
            .unwrap()
            .amount,
        0
    );

    app.world_mut().get_mut::<Stockpile>(bank).unwrap().amount = claim_bank;
    assert!((0..900).any(|_| {
        app.update();
        app.world()
            .get::<Stockpile>(replacement_source)
            .unwrap()
            .amount
            > 0
    }));
    assert!(gathers(&app, neutral));
    assert!(!gathers(&app, opening));
    assert!(
        app.world()
            .get::<ResourceDeposit>(replacement)
            .unwrap()
            .amount
            < 100
    );
    assert!(app.world().get::<Stockpile>(source).unwrap().amount < claim_bank);
}
