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
        nanobot::{
            Charge, ChargePlugin, ChargerAssignment, DefenderResponse, DefenderStagingAssignments,
            world_to_cell,
        },
        strategic_runtime::ControllerTelemetry,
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
    common::spawn_defended_charger(&mut app, own, SwarmId::PLAYER, IVec2::NEG_Y);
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
    for tick in 1..=2_400 {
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
                first_response.is_some_and(|response_tick| response_tick < tick),
                "the Frontline must put the remnant in range of a shared-autonomy response"
            );
            assert!(
                tick > 60,
                "travel and combat must not become an instant remote kill"
            );
            break;
        }
    }
    if enemy_nanobots_remain(&mut app, enemy_id) {
        let world = app.world_mut();
        let mut bots = world.query::<(
            Entity,
            &SwarmMember,
            &Transform,
            Option<&Charge>,
            Option<&ChargerAssignment>,
            Option<&DefenderResponse>,
        )>();
        let staging = world.resource::<DefenderStagingAssignments>();
        let defenders = bots
            .iter(world)
            .filter(|(_, owner, ..)| owner.0 == SwarmId::PLAYER)
            .map(|(entity, _, transform, charge, rotation, response)| {
                (
                    world_to_cell(transform.translation.truncate()),
                    charge.map(|charge| charge.current),
                    staging.destination(entity),
                    rotation.map(|rotation| rotation.charger),
                    response.map(|response| response.target),
                )
            })
            .collect::<Vec<_>>();
        panic!(
            "remnant survived. Defender cells, Charge, destinations, rotations and responses: {defenders:?}. Defend: {:?}, review: {}",
            owned_defend(&app, SwarmId::PLAYER),
            app.world().resource::<ControllerTelemetry>().profiles()[&SwarmId::PLAYER.0]
                .last_explanation
        );
    }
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
    common::spawn_defended_charger(&mut app, player, SwarmId::PLAYER, IVec2::new(-1, 7));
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

    let mut painted_rim = false;
    for _ in 0..900 {
        app.update();
        painted_rim |= owned_defend(&app, SwarmId::PLAYER).contains(&hauler_cell);
        if !enemy_nanobots_remain(&mut app, enemy_id) {
            break;
        }
    }
    assert!(
        painted_rim,
        "the Frontline must reach the reachable part of the rim"
    );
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
fn strategic_front_and_economy_hold_when_a_required_mine_review_cannot_finish() {
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE, strategic_controller::PLANNING_WORK_BUDGET,
        strategic_runtime::ControllerTelemetry, terrain::RockFormation,
    };

    let owner = SwarmId::PLAYER;
    let home = IVec2::ZERO;
    let mine_cell = IVec2::new(7, 0);
    let target_cell = IVec2::X;
    let mut app = common::sim_app();
    app.insert_resource(IntentGrid::new(64, 64))
        .add_plugins(StrategicControllerPlugin);
    install_empty_reachability(&mut app);
    let home_position = common::cell_world_center(home);
    let swarm = common::spawn_swarm_with_nanobots(&mut app, home_position, &[]);
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    common::spawn_defended_charger(&mut app, swarm, owner, IVec2::NEG_X);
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
    let profile =
        |app: &App| app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].clone();

    app.update();
    let before = profile(&app);
    assert!(owns(&app, mine_cell, IntentKind::Gather));
    assert!(
        owns(&app, target_cell, IntentKind::Defend),
        "{}",
        before.last_explanation
    );

    let home_and_mine = [
        (home, IntentKind::Build),
        (home, IntentKind::Defend),
        (home, IntentKind::Corridor),
        (mine_cell, IntentKind::Gather),
        (mine_cell, IntentKind::Corridor),
    ];
    let economy_paint = home_and_mine.map(|(cell, kind)| owns(&app, cell, kind));

    app.world_mut().despawn(target);
    app.world_mut().spawn((
        RockFormation::Rectangle {
            half: Vec2::new(24.0, ZONE_BLOCK_SIZE * 12.0),
        },
        Transform::from_translation(common::cell_world_center(IVec2::new(4, 0)).extend(0.0)),
    ));
    app.update();

    let after = profile(&app);
    let review = &after.last_explanation;
    assert_eq!(after.reviews, before.reviews + 1, "{review}");
    assert_eq!(after.intent_edits, before.intent_edits, "{review}");
    assert!(
        after.work_units >= PLANNING_WORK_BUDGET as u64 * 9 / 10,
        "the incomplete review must use most of the planning allowance: {after:?}"
    );
    assert!(owns(&app, target_cell, IntentKind::Defend), "{review}");
    assert_eq!(
        home_and_mine.map(|(cell, kind)| owns(&app, cell, kind)),
        economy_paint,
        "an incomplete review must preserve home and mine paint"
    );
}

#[test]
fn strategic_intent_destroys_an_exposed_production_facility_that_spawns_reinforcements() {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Charge, ChargePlugin, Charger, Health, Structure, StructureKind, world_to_cell},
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

    let owner = SwarmId::PLAYER;
    let support_cell = IVec2::NEG_X;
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
    app.world_mut()
        .resource_mut::<ResourceLedger>()
        .add_for(owner, ResourceKind::Minerals, 2_000);
    let support = common::spawn_defended_charger(&mut app, own, owner, support_cell);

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
        .insert(StrategicController::new(owner));
    install_empty_reachability(&mut app);

    let mut first_birth_tick = None;
    let mut front_at_birth = None;
    let mut facility_health_at_birth = None;
    let mut facility_progressed_after_birth = false;
    let mut victory_tick = None;
    let mut previous = owned_defend(&app, owner);
    let mut leading_x = 0;
    let mut reached_after_birth = None;
    let mut defenders = app.world_mut().query_filtered::<
        (&SwarmMember, &NanobotType, &Transform, &Health, &Charge),
        With<Nanobot>,
    >();
    let rotation_threshold = app.world().resource::<Tuning>().charge.low_threshold;
    for tick in 1..=3_600 {
        app.update();
        if tick == 1 {
            assert!(
                !app.world()
                    .resource::<IntentGrid>()
                    .cell(neutral)
                    .is_some_and(|intent| intent.has_owned(IntentKind::Gather, owner)),
                "the tiny neutral deposit should remain unclaimed"
            );
            let controller = app.world().resource::<ControllerTelemetry>();
            let review = &controller.profiles()[&owner.0];
            assert!(
                review
                    .last_explanation
                    .contains("raid enemy Resource Deposit"),
                "the ignored neutral deposit must leave the raid available: {review:?}"
            );
        }

        let paint = owned_defend(&app, owner);
        let next_leading_x = paint.iter().map(|cell| cell.x).max().unwrap_or(0);
        if next_leading_x > leading_x {
            assert_eq!(
                next_leading_x,
                leading_x + 1,
                "advance must follow neighboring tiles",
            );
            assert!(
                paint
                    .iter()
                    .any(|cell| cell.x == next_leading_x && previous.contains(&(*cell - IVec2::X))),
                "the new leading edge must connect to the previous Frontline",
            );
            assert!(
                paint.contains(&support_cell)
                    && app
                        .world()
                        .get::<Structure>(support)
                        .is_some_and(Structure::is_operational)
                    && app
                        .world()
                        .get::<Charger>(support)
                        .is_some_and(Charger::has_supply),
                "the advance must keep its supplied Charger in owner Defend paint",
            );
        }
        if let Some(front_at_birth) = front_at_birth
            && reached_after_birth.is_none()
        {
            reached_after_birth = defenders
                .iter(app.world())
                .filter(|(member, kind, _, health, charge)| {
                    member.0 == owner
                        && **kind == NanobotType::Defender
                        && health.current > 0
                        && charge.current > rotation_threshold
                })
                .map(|(_, _, transform, _, _)| world_to_cell(transform.translation.truncate()))
                .find(|cell| cell.x > front_at_birth && paint.contains(cell))
                .map(|cell| (tick, cell));
        }
        leading_x = next_leading_x;
        previous = paint;

        let enemy_population = app
            .world_mut()
            .query_filtered::<&SwarmMember, With<Nanobot>>()
            .iter(app.world())
            .filter(|member| member.0 == enemy_id)
            .count();
        if first_birth_tick.is_none() && enemy_population > 0 {
            front_at_birth = Some(leading_x);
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
        reached_after_birth.is_some(),
        "a charged Defender must physically reach new owned Defend paint beyond the Frontline at reinforcement",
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
    let (advance_tick, advanced_cell) = reached_after_birth.unwrap();
    println!(
        "reinforcement at tick {}, Defender reached {advanced_cell} at tick {advance_tick}, victory at tick {}",
        first_birth_tick.unwrap(),
        victory_tick.unwrap(),
    );
}

#[test]
fn strategic_front_waits_for_defenders_and_advances_around_rock_during_rotations() {
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE,
        nanobot::{Charge, Charger, ChargerAssignment, VelocityComponent, world_to_cell},
        strategic_runtime::ControllerTelemetry,
        terrain::RockFormation,
    };

    let owner = SwarmId::PLAYER;
    let home_cell = IVec2::ZERO;
    let charger_cell = IVec2::NEG_X;
    let target_cell = IVec2::new(5, 0);
    let rock_cell = IVec2::new(2, -1);
    let home = common::cell_world_center(home_cell);
    let target = common::cell_world_center(target_cell);
    let rock = RockFormation::Rectangle {
        half: Vec2::new(ZONE_BLOCK_SIZE * 0.52, ZONE_BLOCK_SIZE * 1.52),
    };
    let rock_transform =
        Transform::from_translation(common::cell_world_center(rock_cell).extend(0.0));
    let mut app = common::sim_app();
    let mut grid = IntentGrid::new(24, 24);
    grid.paint(home_cell, IntentKind::Defend, owner);
    grid.paint(charger_cell, IntentKind::Defend, owner);
    let reachability =
        SwarmReachabilityMap::new(&grid, [rock.obstacle(&rock_transform)], [(owner, home)])
            .unwrap();
    assert!(
        reachability
            .reachable_point(owner, rock_cell, &grid)
            .is_none()
    );
    app.insert_resource(grid)
        .insert_resource(reachability)
        .add_plugins(StrategicControllerPlugin);
    app.world_mut().spawn((rock, rock_transform));
    app.world_mut()
        .resource_mut::<Tuning>()
        .autonomy
        .controller_review_period_ticks = 30;

    let own = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    let defenders = [-150.0, -90.0, -30.0, 30.0, 90.0, 150.0].map(|offset| {
        common::spawn_stationary_defender_at(&mut app, home + Vec2::Y * offset, owner)
    });
    let support = common::spawn_defended_charger(&mut app, own, owner, charger_cell);
    let rotation_cell = IVec2::NEG_ONE;
    let rotation_charger = common::spawn_defended_charger(&mut app, own, owner, rotation_cell);
    let rotating = [-90.0, 90.0].map(|offset| {
        let position = common::cell_world_center(rotation_cell) + Vec2::new(160.0, offset);
        let entity = common::spawn_stationary_defender_at(&mut app, position, owner);
        app.world_mut().entity_mut(entity).insert((
            ChargerAssignment {
                charger: rotation_charger,
            },
            Charge {
                current: 0.4,
                max: 1.0,
            },
        ));
        entity
    });

    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, target, &[]);
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    common::spawn_facility_at(&mut app, enemy, target);
    common::spawn_stationary_defender_at(&mut app, target + Vec2::Y * 150.0, enemy_id);
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(charger_cell, IntentKind::Defend, enemy_id);

    let mut previous = owned_defend(&app, owner);
    let check_advance = |app: &App, previous: &[IVec2], current: &[IVec2]| {
        let world = app.world();
        let grid = world.resource::<IntentGrid>();
        let reachability = world.resource::<SwarmReachabilityMap>();
        for cell in current.iter().filter(|cell| !previous.contains(cell)) {
            assert!(
                reachability.reachable_point(owner, *cell, grid).is_some(),
                "{cell}"
            );
            assert!(
                previous
                    .iter()
                    .any(|old| (old - cell).abs().element_sum() == 1),
                "new Defend paint at {cell} has no previously painted neighbor: {previous:?}"
            );
        }
        assert!(
            grid.cell(charger_cell)
                .unwrap()
                .has_owned(IntentKind::Defend, enemy_id)
        );
    };

    app.update();
    let opening_front = owned_defend(&app, owner);
    check_advance(&app, &previous, &opening_front);
    assert!(
        opening_front.iter().any(|cell| !previous.contains(cell)),
        "charged Defenders at home should establish the adjacent Frontline"
    );
    for _ in 0..90 {
        app.update();
        assert_eq!(
            owned_defend(&app, owner),
            opening_front,
            "the controller advanced before the Defenders reached its first tile"
        );
    }
    previous.clone_from(&opening_front);
    for defender in defenders {
        app.world_mut()
            .entity_mut(defender)
            .insert(VelocityComponent::default());
    }

    let mut saw_physical_progress = false;
    let mut recovered = false;
    for _ in 0..2_400 {
        app.update();
        let current = owned_defend(&app, owner);
        check_advance(&app, &previous, &current);
        saw_physical_progress |= defenders.iter().any(|&defender| {
            let position = app.world().get::<Transform>(defender).unwrap().translation;
            let cell = world_to_cell(position.truncate());
            cell != home_cell && opening_front.contains(&cell)
        });
        if current.iter().any(|cell| cell.x >= 2) {
            assert!(
                saw_physical_progress,
                "the Frontline skipped physical progress"
            );
            assert!(
                rotating
                    .iter()
                    .all(|&defender| app.world().get::<ChargerAssignment>(defender).is_some())
            );
            if !recovered {
                assert!(current.iter().all(|cell| cell.x <= rock_cell.x));
                let supplies = [support, rotation_charger].map(|charger| {
                    let mut service = app.world_mut().get_mut::<Charger>(charger).unwrap();
                    let amount = std::mem::take(&mut service.amount);
                    (charger, amount)
                });
                for _ in 0..30 {
                    app.update();
                    let held = owned_defend(&app, owner);
                    assert!(current.iter().all(|cell| held.contains(cell)));
                    assert!(held.iter().all(|cell| current.contains(cell)));
                }
                for (charger, amount) in supplies {
                    app.world_mut().get_mut::<Charger>(charger).unwrap().amount = amount;
                }
                recovered = true;
            }
            if current.iter().any(|cell| cell.x > rock_cell.x) {
                assert!(recovered);
                return;
            }
        }
        previous = current;
    }
    panic!(
        "the supplied force did not pass the rock after support recovered: {previous:?} ({})",
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].last_explanation
    );
}

#[test]
fn terminal_delivery_widens_the_frontline_without_activating_excess_threats() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Charger, PopulationDemand, PopulationDemandPlugin, Structure, StructureKind,
        TerritorySnapshot, VelocityComponent,
    };

    let mut app = common::sim_app_with_charge();
    app.insert_resource(IntentGrid::new(24, 24))
        .add_plugins((StrategicControllerPlugin, PopulationDemandPlugin));
    install_empty_reachability(&mut app);
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let own = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    let support_cell = IVec2::NEG_X;
    let charger = common::spawn_defended_charger(&mut app, own, owner, support_cell);
    let initial_stock = app.world().get::<Charger>(charger).unwrap().amount;
    let edge = IVec2::X;
    let edge_center = common::cell_world_center(edge);
    let enemy_home = common::cell_world_center(6 * IVec2::X);
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, enemy_home, &[]);
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    let target = common::spawn_facility_at(&mut app, enemy, edge_center + 150.0 * Vec2::X);
    app.world_mut()
        .entity_mut(target)
        .insert(Structure::new(StructureKind::Basic));
    let defenders = [-165., -120., -75., -30., 30., 75., 120., 165.]
        .map(|y| common::spawn_stationary_defender_at(&mut app, home + y * Vec2::Y, owner));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.drain_per_tick = 0.00005;
        tuning.charge.max_defenders_per_charger = 4;
        tuning.charge.per_pulse = 1.;
    }
    assert!((0..240).any(|_| {
        app.update();
        owned_defend(&app, owner).contains(&edge)
    }));
    for defender in defenders {
        app.world_mut()
            .get_mut::<Transform>(defender)
            .unwrap()
            .translation
            .x += edge_center.x - home.x;
    }
    let hostile_flank = IVec2::ONE;
    let safe_flank = edge - IVec2::Y;
    for (cell, count) in [(IVec2::ZERO, 6), (hostile_flank, 2)] {
        let position = common::cell_world_center(cell);
        for _ in 0..count {
            let worker = common::spawn_worker_at(&mut app, position);
            app.world_mut()
                .entity_mut(worker)
                .insert(SwarmMember(enemy_id))
                .remove::<VelocityComponent>();
        }
    }
    app.world_mut().resource_mut::<IntentGrid>().paint(
        hostile_flank,
        IntentKind::Corridor,
        enemy_id,
    );
    app.update();
    assert_eq!(
        app.world()
            .resource::<TerritorySnapshot>()
            .threat_count(owner),
        7
    );
    assert!(!owned_defend(&app, owner).contains(&safe_flank));
    common::spawn_charger_supply(
        &mut app,
        own,
        common::cell_world_center(support_cell) + 160.0 * Vec2::Y,
    );
    assert!((0..1800).any(|_| {
        app.update();
        owned_defend(&app, owner).contains(&safe_flank)
    }));
    assert!(app.world().get::<Charger>(charger).unwrap().amount > initial_stock);
    assert!(!owned_defend(&app, owner).contains(&hostile_flank));
    assert_eq!(
        app.world()
            .resource::<TerritorySnapshot>()
            .threat_count(owner),
        7
    );
    assert_eq!(
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(owner, NanobotType::Defender),
        7
    );
}

#[test]
fn idle_full_facility_gets_new_defender_demand_without_a_charger() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        PopulationDemand, PopulationDemandPlugin, ProductionPlugin,
    };

    let mut app = common::sim_app_with_charge();
    app.insert_resource(IntentGrid::new(24, 24)).add_plugins((
        StrategicControllerPlugin,
        PopulationDemandPlugin,
        ProductionPlugin,
    ));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.production.cost_per_bot = 5;
        tuning.production.input_capacity = 10;
        tuning.autonomy.controller_review_period_ticks = 7;
    }
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_at(&mut app, home);
    install_empty_reachability(&mut app);
    let facility = common::spawn_facility_with_hopper(&mut app, swarm, home, 0);
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    for _ in 0..120 {
        app.update();
    }

    let defender_demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(owner, NanobotType::Defender)
    };
    let initial_demand = defender_demand(&app);
    let owned_paint = |app: &App, kind| {
        app.world()
            .resource::<IntentGrid>()
            .iter_active_cells()
            .filter_map(|(cell, intent)| intent.has_owned(kind, owner).then_some(cell))
            .collect::<std::collections::HashSet<_>>()
    };
    let opening_build = owned_paint(&app, IntentKind::Build);
    let opening_defend = owned_paint(&app, IntentKind::Defend);
    assert!(initial_demand > 0);
    for _ in 0..initial_demand {
        common::spawn_stationary_defender_at(&mut app, home + Vec2::X * 60.0, owner);
    }
    common::fill_facility_input(&mut app, facility);
    for _ in 0..150 {
        app.update();
        assert_eq!(defender_demand(&app), initial_demand);
        assert_eq!(
            app.world()
                .get::<ProductionFacility>(facility)
                .unwrap()
                .current_target,
            None
        );
    }
    app.world_mut()
        .resource_mut::<Tuning>()
        .autonomy
        .strategy_readiness_supply_target = 10.0;
    for _ in 0..(top_down_2d_rts_prototype_nano_swarm::SIMULATION_HZ as u64 / 2) {
        app.update();
        assert_eq!(owned_paint(&app, IntentKind::Defend), opening_defend);
    }
    assert!((0..180).any(|_| {
        app.update();
        defender_demand(&app) > initial_demand
            && app
                .world()
                .get::<ProductionFacility>(facility)
                .is_some_and(|facility| facility.current_target == Some(NanobotType::Defender))
    }));
    let growth: Vec<_> = owned_paint(&app, IntentKind::Defend)
        .difference(&opening_defend)
        .copied()
        .collect();
    assert!(!growth.is_empty());
    for _ in 0..70 {
        app.update();
        let defend = owned_paint(&app, IntentKind::Defend);
        assert!(growth.iter().all(|cell| defend.contains(cell)));
        assert_eq!(owned_paint(&app, IntentKind::Build), opening_build);
        assert!(defender_demand(&app) > initial_demand);
    }
    app.world_mut()
        .resource_mut::<Tuning>()
        .autonomy
        .strategy_readiness_supply_target = 80.0;
    assert!(
        (0..(21 * top_down_2d_rts_prototype_nano_swarm::SIMULATION_HZ as u64)).any(|_| {
            app.update();
            let defend = owned_paint(&app, IntentKind::Defend);
            growth.iter().any(|cell| !defend.contains(cell))
        })
    );
    app.update();
    assert_eq!(defender_demand(&app), initial_demand);
}

#[test]
fn sustained_frontline_stall_adds_one_neutral_mine_with_spare_crew() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{PopulationDemandPlugin, ProductionPlugin, Structure, StructureKind},
        strategic_runtime::ControllerTelemetry,
    };

    let mut app = common::sim_app_with_charge();
    app.insert_resource(IntentGrid::new(24, 24)).add_plugins((
        StrategicControllerPlugin,
        PopulationDemandPlugin,
        ProductionPlugin,
    ));
    install_empty_reachability(&mut app);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.drain_per_tick = 0.0;
        tuning.production.cost_per_bot = 5;
        tuning.production.ticks_per_bot = 120;
        tuning.production.input_capacity = 10;
    }
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let swarm = common::spawn_swarm_with_nanobots(
        &mut app,
        home,
        &[(NanobotType::Worker, 4), (NanobotType::Hauler, 6)],
    );
    app.world_mut()
        .entity_mut(swarm)
        .insert(StrategicController::new(owner));
    for y in [-90., -30., 30., 90.] {
        common::spawn_stationary_defender_at(&mut app, home + y * Vec2::Y, owner);
    }
    let facility = common::spawn_facility_with_hopper(&mut app, swarm, home + Vec2::Y * 160.0, 0);
    common::fill_facility_input(&mut app, facility);

    let opening = IVec2::NEG_X;
    let prospects = [IVec2::new(0, 4), IVec2::new(0, -6)];
    for cell in std::iter::once(opening).chain(prospects) {
        let world_pos = common::cell_world_center(cell);
        let deposit = common::spawn_deposit(
            &mut app,
            common::DepositFixture {
                world_pos,
                amount: 72_000,
                capacity: 72_000,
                radius: 64.0,
            },
        );
        if cell == opening {
            app.world_mut()
                .entity_mut(deposit)
                .insert(OwnerSwarm(swarm));
            common::spawn_owned_source(&mut app, swarm, world_pos + Vec2::Y * 144.0, 60, 60);
        }
    }
    let enemy_home = common::cell_world_center(6 * IVec2::X);
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, enemy_home, &[]);
    let target = common::spawn_facility_at(
        &mut app,
        enemy,
        common::cell_world_center(IVec2::X) + 150.0 * Vec2::X,
    );
    app.world_mut()
        .entity_mut(target)
        .insert(Structure::new(StructureKind::Basic));

    let gathers_at = |app: &App, cell| {
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .is_some_and(|entry| entry.has_owned(IntentKind::Gather, owner))
    };
    for _ in 0..1_150 {
        app.update();
    }
    assert!(gathers_at(&app, opening));
    assert!(prospects.iter().all(|&cell| !gathers_at(&app, cell)));
    assert!(
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0]
            .last_explanation
            .contains("Frontline at")
    );
    assert!(
        (0..450).any(|_| {
            app.update();
            gathers_at(&app, prospects[0])
        }),
        "the stalled Frontline did not claim the reachable neutral mine: {:?}",
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0]
    );
    assert!(
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0]
            .last_explanation
            .contains("after the Frontline stalled")
    );
    for _ in 0..1_300 {
        app.update();
    }
    assert!(gathers_at(&app, opening));
    assert!(gathers_at(&app, prospects[0]));
    assert!(!gathers_at(&app, prospects[1]));
}

#[test]
fn depleted_frontline_withdraws_toward_a_stocked_rear_charger() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Charge, Charger, ChargerAssignment, ChargerProgress},
        strategic_runtime::ControllerTelemetry,
    };

    let mut app = common::sim_app_with_charge();
    app.insert_resource(IntentGrid::new(24, 24))
        .add_plugins(StrategicControllerPlugin);
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    install_empty_reachability(&mut app);
    let own = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    let opening_cell = IVec2::NEG_X;
    let opening = common::spawn_defended_charger(&mut app, own, owner, opening_cell);
    let enemy_home = common::cell_world_center(IVec2::new(6, 0));
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, enemy_home, &[]);
    common::spawn_facility_at(&mut app, enemy, enemy_home);
    let defenders = [-120., -60., 0., 60., 120., 180.]
        .map(|y| common::spawn_defender_at(&mut app, home + y * Vec2::Y));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.drain_per_tick = 0.00005;
        tuning.charge.max_defenders_per_charger = 10;
        tuning.charge.per_pulse = 1.;
        tuning.charge.empty_damage_interval_ticks = u8::MAX;
    }
    let edge = IVec2::new(3, 0);
    assert!((0..1800).any(|_| {
        app.update();
        owned_defend(&app, owner).contains(&edge)
    }));
    app.world_mut().get_mut::<Charger>(opening).unwrap().amount = 0;
    for defender in defenders {
        let mut entity = app.world_mut().entity_mut(defender);
        entity.get_mut::<Charge>().unwrap().current = 0.;
    }
    let rear = IVec2::new(2, 4);
    let replacement = common::spawn_defended_charger(&mut app, own, owner, rear);
    app.world_mut()
        .resource_mut::<Tuning>()
        .charge
        .pulse_interval_ticks = 1200;

    let mut first_step = false;
    let mut rear_reviews = 0;
    let mut stock_committed = false;
    let mut last_review = 0;
    let lateral_step = edge + IVec2::Y;
    assert!(!owned_defend(&app, owner).contains(&lateral_step));
    for _ in 0..1500 {
        app.update();
        let telemetry = &app.world().resource::<ControllerTelemetry>().profiles()[&owner.0];
        if telemetry.reviews == last_review {
            continue;
        }
        last_review = telemetry.reviews;
        let paint = owned_defend(&app, owner);
        first_step |= paint.contains(&lateral_step);
        let withdrew_to_rear = paint.contains(&rear)
            && paint
                .iter()
                .all(|&cell| cell == rear || cell == opening_cell);
        if withdrew_to_rear {
            assert!(first_step, "withdrawal skipped the lateral step: {paint:?}");
            if !stock_committed {
                let world = app.world();
                let rotations = defenders
                    .iter()
                    .filter(|&&defender| {
                        world
                            .get::<ChargerAssignment>(defender)
                            .is_some_and(|trip| trip.charger == replacement)
                            || world
                                .get::<ChargerProgress>(defender)
                                .is_some_and(|progress| progress.charger == replacement)
                    })
                    .count() as u32;
                assert!(rotations > 0);
                let cost = world.resource::<Tuning>().charge.material_per_pulse;
                app.world_mut()
                    .get_mut::<Charger>(replacement)
                    .unwrap()
                    .amount = rotations * cost;
                stock_committed = true;
            }
            rear_reviews += 1;
        } else if rear_reviews > 0 {
            panic!("withdrew past the viable Charger, paint {paint:?}");
        }
        if rear_reviews == 3 {
            assert!(stock_committed);
            let world = app.world();
            assert!(defenders.iter().any(|&defender| {
                world.get::<Charge>(defender).is_some_and(Charge::is_empty)
                    && (world
                        .get::<ChargerAssignment>(defender)
                        .is_some_and(|assignment| assignment.charger == replacement)
                        || world
                            .get::<ChargerProgress>(defender)
                            .is_some_and(|progress| progress.charger == replacement))
            }));
            return;
        }
    }
    panic!(
        "the depleted Frontline did not reach and hold at the stocked Charger: {:?}",
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0]
    );
}

#[test]
fn sustained_support_loss_withdraws_to_safe_ground_and_hands_off_rear_charger() {
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE,
        nanobot::{Charge, Charger, ChargerAssignment, ChargerProgress, DefenderRout, PlannedKind},
        strategic_runtime::ControllerTelemetry,
    };

    let mut app = common::sim_app_with_charge();
    app.insert_resource(IntentGrid::new(24, 24))
        .add_plugins(StrategicControllerPlugin);
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    install_empty_reachability(&mut app);
    let own = common::spawn_swarm_at(&mut app, home);
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    let old_cell = IVec2::NEG_X;
    let old_cells = [old_cell - IVec2::X, old_cell];
    let old_position = Vec2::new(-ZONE_BLOCK_SIZE + 4., home.y);
    let old = common::spawn_defended_charger(&mut app, own, owner, old_cell);
    app.world_mut()
        .entity_mut(old)
        .insert(PlannedKind::Charger.footprint_transform(old_position.extend(0.)));
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(old_cells[0], IntentKind::Defend, owner);
    let target = common::cell_world_center(IVec2::new(6, 0));
    let enemy = common::spawn_opponent_swarm_with_nanobots(&mut app, target, &[]);
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    common::spawn_facility_at(&mut app, enemy, target);
    let defenders = [-120., -60., 0., 60., 120., 180.]
        .map(|offset| common::spawn_defender_at(&mut app, home + offset * Vec2::Y));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.drain_per_tick = 0.00005;
        tuning.charge.max_defenders_per_charger = 10;
        tuning.charge.per_pulse = 1.;
        tuning.combat.rout_confirm_ticks = 1;
        tuning.combat.rout_ratio = 1.;
    }
    let advanced = (0..1800)
        .find_map(|_| {
            app.update();
            owned_defend(&app, owner)
                .into_iter()
                .find(|cell| cell.x >= 3)
        })
        .expect("supplied Defenders should reach the third tile");
    assert!(
        old_cells
            .iter()
            .all(|cell| owned_defend(&app, owner).contains(cell))
    );

    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(advanced, IntentKind::Defend, enemy_id);
    let mut previous = owned_defend(&app, owner);
    let initial_erasures =
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].defend_erased;
    let mut erased = 0;
    let rotating = common::spawn_defender_at(&mut app, old_position + Vec2::Y * 150.);
    app.world_mut().get_mut::<Charge>(rotating).unwrap().current = 0.45;
    app.world_mut().get_mut::<Charger>(old).unwrap().amount = 2;
    // A delayed final pulse ties up all remaining minerals. No Hauler can refill this site.
    app.world_mut()
        .resource_mut::<Tuning>()
        .charge
        .pulse_interval_ticks = 1200;
    let mut accepted = false;
    let mut withdrew = false;
    let old_in_use = |app: &App| {
        app.world()
            .get::<ChargerAssignment>(rotating)
            .is_some_and(|a| a.charger == old)
            || app
                .world()
                .get::<ChargerProgress>(rotating)
                .is_some_and(|a| a.charger == old)
    };
    for _ in 0..1150 {
        app.update();
        accepted |= old_in_use(&app);
        let paint = owned_defend(&app, owner);
        erased += previous.iter().filter(|cell| !paint.contains(cell)).count() as u64;
        assert!(old_cells.iter().all(|cell| paint.contains(cell)));
        if !paint.contains(&advanced) {
            assert!(
                paint.iter().any(|c| c.x == advanced.x - 1),
                "withdrawal skipped the adjacent tile: {paint:?}"
            );
            withdrew = true;
            break;
        }
        previous = paint;
    }
    assert!(
        accepted,
        "the old Charger never admitted the waiting Defender"
    );
    assert!(
        withdrew,
        "persistent loss of service did not withdraw the Frontline: {:?}",
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0]
    );
    assert!(old_in_use(&app));
    assert!(erased > 0);
    assert_eq!(
        app.world().resource::<ControllerTelemetry>().profiles()[&owner.0].defend_erased,
        initial_erasures + erased,
        "record each successful owner erasure once during the withdrawal",
    );
    assert!(owned_defend(&app, enemy_id).contains(&advanced));

    let exposed = owned_defend(&app, owner)
        .into_iter()
        .max_by_key(|cell| cell.x)
        .unwrap();
    let position = common::cell_world_center(exposed);
    let defender = common::spawn_defender_at(&mut app, position);
    let hostiles: Vec<_> = (0..9)
        .map(|index| {
            common::spawn_stationary_defender_at(
                &mut app,
                position + Vec2::new(120., (index as f32 - 4.) * 22.),
                enemy_id,
            )
        })
        .collect();
    let rout = (0..60)
        .find_map(|_| {
            app.update();
            app.world().get::<DefenderRout>(defender).map(|r| r.cell)
        })
        .expect("an outnumbered Defender must find safe rear Defend paint");
    assert!(rout.x < exposed.x && owned_defend(&app, owner).contains(&rout));
    for hostile in hostiles {
        app.world_mut().despawn(hostile);
    }

    assert!(
        (0..1400).any(|_| {
            app.update();
            !old_in_use(&app) && app.world().get::<Charge>(rotating).unwrap().current > 0.8
        }),
        "the last minerals should recharge the accepted Defender"
    );
    for _ in 0..90 {
        app.update();
        let paint = owned_defend(&app, owner);
        assert!(
            old_cells.iter().all(|cell| paint.contains(cell)),
            "a finished rotation alone cannot retire the only service footprint"
        );
    }
    // More former users than the global admission limit depend on this footprint.
    // They complete ordinary rotations in successive waves before the handoff.
    app.world_mut().get_mut::<Charger>(old).unwrap().amount = 18;
    app.world_mut()
        .resource_mut::<Tuning>()
        .charge
        .pulse_interval_ticks = 20;
    for defender in defenders {
        app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.45;
    }
    let mut used_old = std::collections::HashSet::new();
    assert!(
        (0..1600).any(|_| {
            app.update();
            for defender in defenders {
                if app
                    .world()
                    .get::<ChargerAssignment>(defender)
                    .is_some_and(|trip| trip.charger == old)
                {
                    used_old.insert(defender);
                }
            }
            used_old.len() == defenders.len()
                && defenders
                    .iter()
                    .all(|&d| app.world().get::<Charge>(d).unwrap().current > 0.8)
        }),
        "the former service cohort must finish both waves at the old Charger"
    );
    app.world_mut()
        .resource_mut::<Tuning>()
        .charge
        .pulse_interval_ticks = 1200;
    app.world_mut().get_mut::<Charger>(old).unwrap().amount = 2;
    app.world_mut().get_mut::<Charge>(rotating).unwrap().current = 0.45;
    assert!(
        (0..120).any(|_| {
            app.update();
            old_in_use(&app)
        }),
        "the retained old site must still accept a rotation"
    );
    let replacement_cell = IVec2::Y;
    let replacement = common::spawn_defended_charger(&mut app, own, owner, replacement_cell);
    let mut completed = false;
    for _ in 0..2400 {
        app.update();
        let paint = owned_defend(&app, owner);
        if old_in_use(&app) {
            assert!(
                old_cells.iter().all(|cell| paint.contains(cell)),
                "handoff interrupted active Charger work"
            );
        } else if app.world().get::<Charge>(rotating).unwrap().current > 0.8 {
            completed = true;
            if old_cells.iter().all(|cell| !paint.contains(cell)) {
                assert!(paint.contains(&replacement_cell));
                app.world_mut().get_mut::<Charge>(rotating).unwrap().current = 0.45;
                assert!(
                    (0..120).any(|_| {
                        app.update();
                        app.world()
                            .get::<ChargerAssignment>(rotating)
                            .is_some_and(|trip| trip.charger == replacement)
                            || app
                                .world()
                                .get::<ChargerProgress>(rotating)
                                .is_some_and(|pulse| pulse.charger == replacement)
                    }),
                    "the Defender's next rotation must use the replacement"
                );
                return;
            }
        }
    }
    panic!(
        "old Charger retirement after a finished rotation: {completed}, paint {:?}",
        owned_defend(&app, owner)
    );
}

#[test]
fn rear_cleanup_preserves_the_only_safe_defend_tile_for_a_new_rout() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderRout;

    let mut app = common::sim_app();
    app.insert_resource(IntentGrid::new(20, 20))
        .add_plugins(StrategicControllerPlugin);
    install_empty_reachability(&mut app);
    let owner = SwarmId::PLAYER;
    let home = common::cell_world_center(IVec2::ZERO);
    let own = common::spawn_swarm_at(&mut app, home);
    let target = common::cell_world_center(IVec2::new(5, 0));
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, target, &[]);
    let enemy = *app.world().get::<SwarmId>(opponent).unwrap();
    common::spawn_facility_at(&mut app, opponent, target);
    for offset in [-100., -40., 20., 80.] {
        common::spawn_stationary_defender_at(&mut app, home + Vec2::Y * offset, owner);
    }
    let edge = IVec2::X;
    let front = common::cell_world_center(edge);
    let contact = home.midpoint(front);
    common::spawn_stationary_defender_at(&mut app, contact, enemy);
    let rear = IVec2::new(-2, 1);
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(rear, IntentKind::Defend, owner);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.drain_per_tick = 0.;
        tuning.combat.rout_radius = 400.;
        tuning.combat.rout_ratio = 1.;
        tuning.combat.rout_confirm_ticks = 1;
    }
    app.world_mut()
        .entity_mut(own)
        .insert(StrategicController::new(owner));
    for _ in 0..90 {
        app.update();
    }
    let paint = owned_defend(&app, owner);
    assert!(
        paint.contains(&edge),
        "the force should establish its leading tile: {paint:?}"
    );
    assert!(
        paint.contains(&rear),
        "cleanup erased the only safe rear Defend tile: {paint:?}"
    );
    assert!(
        paint
            .iter()
            .filter(|&&cell| cell != rear)
            .all(|&cell| common::cell_world_center(cell).distance(contact) <= 400.)
    );

    let defender = common::spawn_defender_at(&mut app, front);
    for i in 0..7 {
        common::spawn_stationary_defender_at(
            &mut app,
            front + Vec2::new(80., i as f32 * 24. - 72.),
            enemy,
        );
    }
    let routed = (0..30).find_map(|_| {
        app.update();
        app.world()
            .get::<DefenderRout>(defender)
            .map(|rout| rout.cell)
    });
    assert_eq!(routed, Some(rear));
}

fn owned_defend(app: &App, owner: SwarmId) -> Vec<IVec2> {
    app.world()
        .resource::<IntentGrid>()
        .iter_active_cells()
        .filter_map(|(cell, intent)| intent.has_owned(IntentKind::Defend, owner).then_some(cell))
        .collect()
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
