//! The power network: membership through shared footprint edges, powering
//! Production Facilities from stocked Power Stations, payments from the
//! richest station, Filaments that never block movement, and the power
//! planner joining consumers to the Root's network. Pure helpers are
//! unit-tested in `src/nanobot/power.rs` and `src/nanobot/power_planning.rs`;
//! growth into claims is covered in `filament_planning.rs`.

use bevy::{ecs::system::RunSystemOnce, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    battle_statistics::BattleCounters,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Cargo, Filament, FundedProduction, HaulerAssignment, LogisticsReservation,
        MaintenancePlugin, Nanobot, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure,
        PopulationDemand, PopulationDemandPlugin, PowerNetworks, PowerPlugin, PowerStation,
        ProductionFacility, ProductionPlugin, Structure, StructureClearing, StructureKind,
        SwarmEliminationState, SwarmId, SwarmMember, configure_structure_paint, nav_cell_center,
    },
    physical_world::PhysicalWorld,
    resources::{ResourceKind, ResourceLedger, StockpileRole},
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

fn power_app() -> App {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins((PowerPlugin, MaintenancePlugin));
    configure_structure_paint(&mut app);
    app
}

fn production_app() -> App {
    let mut app = power_app();
    app.add_plugins((PopulationDemandPlugin, ProductionPlugin));
    app
}

fn paint_build(app: &mut App, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    for cell in cells {
        assert!(grid.paint(cell, IntentKind::Build, SwarmId::PLAYER));
    }
}

/// Build paint for structures and a claim for the Filaments between them.
fn paint_and_claim(app: &mut App, cells: impl IntoIterator<Item = IVec2> + Clone) {
    paint_build(app, cells.clone());
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    for cell in cells {
        assert!(grid.paint(cell, IntentKind::Defend, SwarmId::PLAYER));
    }
}

fn root(app: &mut App, owner: Entity, cell: IVec2) -> Entity {
    common::spawn_root(app, owner, nav_cell_center(cell))
}

fn station(app: &mut App, owner: Entity, cell: IVec2, amount: u32) -> Entity {
    common::spawn_power_station(app, owner, nav_cell_center(cell), amount)
}

fn line(app: &mut App, owner: Entity, cell: IVec2) -> Entity {
    common::spawn_filament(app, owner, nav_cell_center(cell))
}

/// A one-cell consumer for network topology checks.
fn consumer(app: &mut App, owner: Entity, cell: IVec2) -> Entity {
    app.world_mut()
        .spawn((
            ProductionFacility::new(),
            OwnerSwarm(owner),
            Structure::new(StructureKind::Basic),
            PlannedKind::SourceStockpile.footprint_transform(nav_cell_center(cell).extend(0.0)),
        ))
        .id()
}

/// A 3x3 Production Facility centred on navigation cell `center`.
fn facility(app: &mut App, owner: Entity, center: IVec2) -> Entity {
    let facility = ProductionFacility::with_tuning(app.world().resource::<Tuning>());
    app.world_mut()
        .spawn((
            facility,
            OwnerSwarm(owner),
            Structure::new(StructureKind::Basic),
            PlannedKind::ProductionFacility
                .footprint_transform(nav_cell_center(center).extend(0.0)),
        ))
        .id()
}

fn powered(app: &App, member: Entity) -> bool {
    app.world().resource::<PowerNetworks>().is_powered(member)
}

fn same_network(app: &App, a: Entity, b: Entity) -> bool {
    let networks = app.world().resource::<PowerNetworks>();
    networks
        .network_of(a)
        .is_some_and(|network| network.members.contains(&b))
}

fn plans(app: &mut App, kind: PlannedKind) -> Vec<(Entity, IVec2)> {
    let world = app.world_mut();
    let mut found = world
        .query::<(Entity, &PlannedStructure, &Transform)>()
        .iter(world)
        .filter(|(_, plan, _)| plan.kind == kind)
        .map(|(entity, _, transform)| {
            let cell = (transform.translation.truncate()
                / top_down_2d_rts_prototype_nano_swarm::navigation::CELL_WIDTH)
                .floor()
                .as_ivec2();
            (entity, cell)
        })
        .collect::<Vec<_>>();
    found.sort_unstable_by_key(|(_, cell)| (cell.y, cell.x));
    found
}

#[test]
fn members_connect_through_lines_and_any_cell_of_a_facility_border() {
    let mut app = power_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_and_claim(&mut app, [IVec2::ZERO]);
    // Facility cells 1..=3 x 1..=3, a line from its east border to a station,
    // and another consumer fed through a second line.
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    let east = line(&mut app, swarm, IVec2::new(4, 2));
    let station = station(&mut app, swarm, IVec2::new(5, 2), 10);
    let north = line(&mut app, swarm, IVec2::new(5, 3));
    let fed = consumer(&mut app, swarm, IVec2::new(5, 4));
    // Touching the facility only at a corner, and far from everything.
    let diagonal = consumer(&mut app, swarm, IVec2::new(0, 4));
    let lone = consumer(&mut app, swarm, IVec2::new(6, 6));

    app.update();

    for member in [facility, east, north, fed] {
        assert!(same_network(&app, station, member));
        assert!(powered(&app, member));
    }
    assert!(
        !same_network(&app, facility, diagonal),
        "corners do not connect"
    );
    assert!(!powered(&app, diagonal));
    assert!(!powered(&app, lone));
}

#[test]
fn members_are_powered_only_while_a_station_holds_minerals() {
    let mut app = power_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_build(&mut app, [IVec2::ZERO]);
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    let station = station(&mut app, swarm, IVec2::new(4, 2), 0);
    let consumer = consumer(&mut app, swarm, IVec2::new(5, 2));

    app.update();
    assert!(!powered(&app, facility) && !powered(&app, consumer));

    app.world_mut()
        .get_mut::<PowerStation>(station)
        .unwrap()
        .amount = 1;
    app.update();
    assert!(powered(&app, facility) && powered(&app, consumer));

    app.world_mut()
        .get_mut::<PowerStation>(station)
        .unwrap()
        .amount = 0;
    app.world_mut()
        .get_mut::<PowerStation>(station)
        .unwrap()
        .mineral_credit = 0.25;
    app.update();
    assert!(!powered(&app, consumer), "credit is not a power supply");
}

#[test]
fn destroying_a_line_unpowers_only_what_it_cut_off() {
    let mut app = power_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_and_claim(&mut app, [IVec2::ZERO]);
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    let cut = line(&mut app, swarm, IVec2::new(4, 2));
    station(&mut app, swarm, IVec2::new(5, 2), 10);
    line(&mut app, swarm, IVec2::new(5, 3));
    let consumer = consumer(&mut app, swarm, IVec2::new(5, 4));
    app.update();
    assert!(powered(&app, facility));

    app.world_mut().despawn(cut);
    app.update();

    assert!(!powered(&app, facility));
    assert!(powered(&app, consumer));
}

#[test]
fn erasing_the_claim_under_a_line_breaks_the_network() {
    let mut app = power_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    // A line runs from a facility in zone (0, 0) across zone (1, 0) to a
    // station in zone (2, 0).
    paint_and_claim(&mut app, [IVec2::ZERO, IVec2::X, IVec2::new(2, 0)]);
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    for x in 4..=15 {
        line(&mut app, swarm, IVec2::new(x, 2));
    }
    let station = station(&mut app, swarm, IVec2::new(16, 2), 10);
    app.update();
    assert!(same_network(&app, facility, station));
    assert!(powered(&app, facility));

    assert!(app.world_mut().resource_mut::<IntentGrid>().erase(
        IVec2::X,
        IntentKind::Defend,
        SwarmId::PLAYER
    ));
    app.update();
    app.update();

    assert!(!powered(&app, facility));
    assert!(powered(&app, station));
}

#[test]
fn production_pays_power_per_bot_from_the_richest_station_and_carries_credit() {
    let mut app = production_app();
    app.init_resource::<BattleCounters>();
    app.world_mut().resource_mut::<Tuning>().power.power_per_bot = 0.5;
    let ticks_per_bot = app.world().resource::<Tuning>().production.ticks_per_bot;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_build(&mut app, [IVec2::ZERO]);
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    let poor = station(&mut app, swarm, IVec2::new(4, 2), 3);
    let rich = station(&mut app, swarm, IVec2::new(2, 4), 7);
    let start_cycle = |app: &mut App| {
        let mut state = app
            .world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap();
        state.current_target = Some(NanobotType::Worker);
        state.progress = ticks_per_bot - 1;
        state.finished_at = None;
        app.update();
    };

    start_cycle(&mut app);
    let rich_state = *app.world().get::<PowerStation>(rich).unwrap();
    assert_eq!(rich_state.amount, 6, "half a mineral takes a whole one");
    assert!((rich_state.mineral_credit - 0.5).abs() < 1e-6);
    assert_eq!(app.world().get::<PowerStation>(poor).unwrap().amount, 3);

    start_cycle(&mut app);
    let rich_state = *app.world().get::<PowerStation>(rich).unwrap();
    assert_eq!(rich_state.amount, 6, "the carried half pays the next bot");
    assert!(rich_state.mineral_credit.abs() < 1e-6);
    assert_eq!(app.world().get::<PowerStation>(poor).unwrap().amount, 3);
    let totals = app
        .world()
        .resource::<BattleCounters>()
        .totals_for(SwarmId::PLAYER);
    assert_eq!(totals.power_minerals_spent_on_production, 1);
    assert_eq!(totals.minerals_consumed, 1);
}

#[test]
fn production_waits_while_its_network_cannot_pay_for_the_finished_bot() {
    let mut app = production_app();
    let ticks_per_bot = app.world().resource::<Tuning>().production.ticks_per_bot;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_build(&mut app, [IVec2::ZERO]);
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    // Credit does not power the facility without a stocked mineral.
    let station = station(&mut app, swarm, IVec2::new(4, 2), 0);
    app.world_mut()
        .get_mut::<PowerStation>(station)
        .unwrap()
        .mineral_credit = 0.5;
    {
        let mut state = app
            .world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap();
        state.current_target = Some(NanobotType::Worker);
        state.progress = ticks_per_bot - 1;
    }
    let workers = |app: &mut App| {
        let world = app.world_mut();
        world
            .query_filtered::<&NanobotType, With<Nanobot>>()
            .iter(world)
            .filter(|kind| **kind == NanobotType::Worker)
            .count()
    };

    for _ in 0..30 {
        app.update();
    }
    assert_eq!(workers(&mut app), 0, "the bot waits for power");
    let state = app.world().get::<ProductionFacility>(facility).unwrap();
    assert_eq!(state.current_target, Some(NanobotType::Worker));
    assert_eq!(state.progress, ticks_per_bot - 1);
    assert!(state.finished_at.is_none());
    assert!(!powered(&app, facility));

    app.world_mut()
        .get_mut::<PowerStation>(station)
        .unwrap()
        .amount = 1;
    for _ in 0..30 {
        app.update();
    }
    assert_eq!(workers(&mut app), 1);
    let state = app.world().get::<PowerStation>(station).unwrap();
    assert_eq!(state.amount, 0);
    assert!((state.mineral_credit - 0.5).abs() < 1e-6);
}

#[test]
fn the_older_finished_facility_gets_the_last_available_power() {
    let mut app = production_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_build(&mut app, [IVec2::ZERO, IVec2::X]);
    let newer = facility(&mut app, swarm, IVec2::new(2, 2));
    let older = facility(&mut app, swarm, IVec2::new(6, 2));
    let station = station(&mut app, swarm, IVec2::new(4, 2), 1);
    app.world_mut().resource_mut::<Tuning>().power.power_per_bot = 2.0;
    let finish = |app: &mut App, entity, kind| {
        let ticks = app.world().resource::<Tuning>().production.ticks_per_bot;
        let mut facility = app
            .world_mut()
            .get_mut::<ProductionFacility>(entity)
            .unwrap();
        facility.current_target = Some(kind);
        facility.progress = ticks - 1;
    };
    finish(&mut app, older, NanobotType::Worker);
    app.update();
    assert!(
        app.world()
            .get::<ProductionFacility>(older)
            .unwrap()
            .finished_at
            .is_none()
    );

    finish(&mut app, newer, NanobotType::Hauler);
    app.world_mut()
        .get_mut::<PowerStation>(station)
        .unwrap()
        .amount = 2;
    app.update();
    assert!(
        app.world()
            .get::<ProductionFacility>(older)
            .unwrap()
            .current_target
            .is_none()
    );
    assert_eq!(
        app.world()
            .get::<ProductionFacility>(newer)
            .unwrap()
            .current_target,
        Some(NanobotType::Hauler)
    );
}

#[test]
fn power_loss_and_failed_payment_break_the_funded_streak() {
    for remaining in [0, 1] {
        let mut app = production_app();
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        paint_build(&mut app, [IVec2::ZERO]);
        for x in 0..12 {
            app.world_mut().resource_mut::<IntentGrid>().paint(
                IVec2::new(x, 1),
                IntentKind::Defend,
                SwarmId::PLAYER,
            );
        }
        let facility = facility(&mut app, swarm, IVec2::new(2, 2));
        let station = station(&mut app, swarm, IVec2::new(4, 2), 30);
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.production.ticks_per_bot = 8;
        tuning.production.defender_ticks = 8;
        tuning.power.power_per_bot = 2.0;
        app.world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap()
            .input_amount = 1000;
        let starts = |app: &App| {
            app.world()
                .get::<FundedProduction>(facility)
                .unwrap()
                .starts()
        };
        for _ in 0..100 {
            app.update();
            if starts(&app) >= 4 {
                break;
            }
        }
        assert!(starts(&app) >= 4, "a run of funded starts");
        app.world_mut()
            .get_mut::<PowerStation>(station)
            .unwrap()
            .amount = remaining;
        app.world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap()
            .progress = 7;
        app.update();
        assert_eq!(starts(&app), 0, "power stock: {remaining}");
    }
}

#[test]
fn filaments_never_block_movement_but_stations_do() {
    let mut app = power_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let line_cell = IVec2::new(2, 2);
    let station_cell = IVec2::new(4, 2);
    line(&mut app, swarm, line_cell);
    station(&mut app, swarm, station_cell, 0);
    let mut planned_line = PlannedStructure::new(PlannedKind::Filament, IVec2::ZERO);
    planned_line = planned_line.with_work_budget(1);
    app.world_mut().spawn((
        planned_line,
        OwnerSwarm(swarm),
        PlannedKind::Filament.footprint_transform(nav_cell_center(IVec2::new(6, 2)).extend(0.0)),
    ));

    let (line_open, planned_open, station_open) = app
        .world_mut()
        .run_system_once(|physical: PhysicalWorld| {
            let geometry = physical.snapshot();
            (
                geometry.can_occupy(nav_cell_center(IVec2::new(2, 2))),
                geometry.can_occupy(nav_cell_center(IVec2::new(6, 2))),
                geometry.can_occupy(nav_cell_center(IVec2::new(4, 2))),
            )
        })
        .unwrap();
    assert!(line_open && planned_open);
    assert!(!station_open);
}

#[test]
fn an_unpowered_consumer_rejoins_the_roots_network_reusing_own_lines() {
    let mut app = power_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_and_claim(&mut app, [IVec2::ZERO]);
    common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(3, 5)));
    let fed = consumer(&mut app, swarm, IVec2::new(1, 1));
    root(&mut app, swarm, IVec2::new(6, 1));
    let existing = line(&mut app, swarm, IVec2::new(3, 1));

    // The first review sees HOME held.
    for _ in 0..7 {
        app.update();
    }

    let planned = plans(&mut app, PlannedKind::Filament)
        .into_iter()
        .map(|(_, cell)| cell)
        .collect::<Vec<_>>();
    assert_eq!(
        planned,
        [IVec2::new(2, 1), IVec2::new(4, 1), IVec2::new(5, 1)],
        "the cheapest path reuses the existing line"
    );
    assert!(app.world().get::<Filament>(existing).is_some());
    assert!(plans(&mut app, PlannedKind::PowerStation).is_empty());

    for _ in 0..10 {
        app.update();
    }
    assert_eq!(
        plans(&mut app, PlannedKind::Filament).len(),
        3,
        "planned lines count as connected, so nothing is planned twice"
    );
    assert!(!powered(&app, fed), "plans power nothing until built");
}

fn block(app: &mut App, cell: IVec2) -> Entity {
    app.world_mut()
        .spawn((
            Structure::new(StructureKind::Basic),
            PlannedKind::PowerStation.footprint_transform(nav_cell_center(cell).extend(0.0)),
        ))
        .id()
}

#[test]
fn a_line_at_the_far_end_of_a_component_seeds_both_kinds_of_power_plan() {
    for root_reachable in [false, true] {
        let mut app = power_app();
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        paint_and_claim(&mut app, [IVec2::ZERO]);
        common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(5, 4)));
        let mut consumers = [
            consumer(&mut app, swarm, IVec2::new(2, 2)),
            consumer(&mut app, swarm, IVec2::new(3, 2)),
        ];
        consumers.sort_by_key(|entity| entity.to_bits());
        for (entity, x) in consumers.into_iter().zip(2..=3) {
            app.world_mut()
                .get_mut::<Transform>(entity)
                .unwrap()
                .translation = nav_cell_center(IVec2::new(x, 2)).extend(0.0);
        }
        line(&mut app, swarm, IVec2::new(4, 2));
        for cell in [
            IVec2::new(1, 2),
            IVec2::new(2, 1),
            IVec2::new(2, 3),
            IVec2::new(3, 1),
            IVec2::new(3, 3),
        ] {
            block(&mut app, cell);
        }
        let kind = if root_reachable {
            root(&mut app, swarm, IVec2::new(6, 2));
            PlannedKind::Filament
        } else {
            // Walled in, the Root holds HOME but no path reaches it.
            root(&mut app, swarm, IVec2::new(5, 6));
            for cell in [
                IVec2::new(5, 5),
                IVec2::new(4, 6),
                IVec2::new(6, 6),
                IVec2::new(5, 7),
            ] {
                block(&mut app, cell);
            }
            PlannedKind::PowerStation
        };
        for _ in 0..35 {
            app.update();
        }
        assert!(
            plans(&mut app, kind)
                .iter()
                .any(|(_, cell)| (*cell - IVec2::new(4, 2)).abs().element_sum() == 1),
            "{kind:?} should be reachable beside the line"
        );
    }
}

#[test]
fn a_member_on_live_ground_no_path_can_join_gets_a_station_beside_it_one_plan_at_a_time() {
    let mut app = power_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    // Without claims no Filament can be laid, but the Root holds HOME.
    paint_build(&mut app, [IVec2::ZERO, IVec2::new(2, 0)]);
    root(&mut app, swarm, IVec2::new(6, 6));
    common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(3, 5)));
    common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(17, 5)));
    let home = [IVec2::new(1, 1), IVec2::new(1, 5)];
    for cell in home {
        consumer(&mut app, swarm, cell);
    }
    // Off live ground: no station.
    consumer(&mut app, swarm, IVec2::new(17, 2));

    for _ in 0..60 {
        app.update();
    }

    let stations = plans(&mut app, PlannedKind::PowerStation);
    assert_eq!(stations.len(), 1, "a swarm has one unfinished station plan");
    let beside = stations[0].1;
    assert!(
        home.iter()
            .any(|consumer| (beside - *consumer).abs().element_sum() == 1),
        "the station is planned beside a consumer on live ground: {beside}"
    );
    assert!(plans(&mut app, PlannedKind::Filament).is_empty());
}

#[test]
fn a_network_that_ran_out_powering_production_gets_another_station() {
    let mut app = power_app();
    app.add_plugins(ProductionPlugin);
    app.init_resource::<PopulationDemand>();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_build(&mut app, [IVec2::ZERO]);
    common::hold_cell(&mut app, swarm, IVec2::ZERO);
    common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(1, 5)));
    let stockpile = common::spawn_stockpile(&mut app, nav_cell_center(IVec2::new(5, 6)), 0, 20);
    app.world_mut()
        .entity_mut(stockpile)
        .insert(OwnerSwarm(swarm));
    let consumer = facility(&mut app, swarm, IVec2::new(3, 3));
    app.world_mut()
        .get_mut::<ProductionFacility>(consumer)
        .unwrap()
        .current_target = Some(NanobotType::Worker);
    let empty = station(&mut app, swarm, IVec2::new(5, 3), 0);

    for _ in 0..60 {
        app.update();
    }
    assert!(
        plans(&mut app, PlannedKind::PowerStation).is_empty(),
        "delivery limited the supply while the existing station stayed empty"
    );

    let mut existing = app.world_mut().get_mut::<PowerStation>(empty).unwrap();
    existing.amount = existing.capacity;
    app.update();
    assert!(plans(&mut app, PlannedKind::PowerStation).is_empty());
    app.world_mut()
        .get_mut::<PowerStation>(empty)
        .unwrap()
        .amount = 0;
    for _ in 0..60 {
        app.update();
    }

    let stations = plans(&mut app, PlannedKind::PowerStation);
    assert_eq!(
        stations.len(),
        1,
        "the network emptied after hitting capacity"
    );
    assert!(app.world().get::<PowerStation>(empty).is_some());
    let member_cells: Vec<IVec2> = (2..=4)
        .flat_map(|x| (2..=4).map(move |y| IVec2::new(x, y)))
        .chain([IVec2::new(5, 3)])
        .collect();
    assert!(
        member_cells
            .iter()
            .any(|cell| (stations[0].1 - *cell).abs().element_sum() == 1),
        "the station is planned beside the network on live ground: {:?}",
        stations[0].1
    );

    app.world_mut().despawn(stations[0].0);
    station(&mut app, swarm, stations[0].1, 0);
    for _ in 0..60 {
        app.update();
    }
    assert!(
        plans(&mut app, PlannedKind::PowerStation).is_empty(),
        "adding capacity consumes the evidence for the previous plan"
    );
}

#[test]
fn a_shortfall_asks_for_another_station_only_within_power_shortfall_ticks_of_being_full() {
    for (window, stations) in [(1, 0), (5400, 1)] {
        let mut app = power_app();
        app.add_plugins(ProductionPlugin);
        app.init_resource::<PopulationDemand>();
        {
            let mut tuning = app.world_mut().resource_mut::<Tuning>();
            tuning.power.power_shortfall_ticks = window;
        }
        let capacity = app
            .world()
            .resource::<Tuning>()
            .power
            .power_station_capacity;
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        paint_build(&mut app, [IVec2::ZERO]);
        common::hold_cell(&mut app, swarm, IVec2::ZERO);
        common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(1, 5)));
        let consumer = facility(&mut app, swarm, IVec2::new(3, 3));
        app.world_mut()
            .get_mut::<ProductionFacility>(consumer)
            .unwrap()
            .current_target = Some(NanobotType::Worker);
        let full = station(&mut app, swarm, IVec2::new(5, 3), capacity);
        for _ in 0..30 {
            app.update();
        }
        app.world_mut()
            .get_mut::<PowerStation>(full)
            .unwrap()
            .amount = 0;
        for _ in 0..60 {
            app.update();
        }
        assert_eq!(
            plans(&mut app, PlannedKind::PowerStation).len(),
            stations,
            "window of {window} ticks"
        );
    }
}

#[test]
fn a_starved_network_without_space_does_not_hide_another_starved_network() {
    let mut app = power_app();
    app.add_plugins(ProductionPlugin);
    app.init_resource::<PopulationDemand>();
    let capacity = app
        .world()
        .resource::<Tuning>()
        .power
        .power_station_capacity;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_build(&mut app, [IVec2::ZERO, IVec2::new(2, 0)]);
    for cell in [IVec2::ZERO, IVec2::new(2, 0)] {
        common::hold_cell(&mut app, swarm, cell);
    }
    let blocked_consumer = facility(&mut app, swarm, IVec2::new(3, 3));
    let blocked_station = station(&mut app, swarm, IVec2::new(5, 3), capacity);
    let open_consumer = facility(&mut app, swarm, IVec2::new(19, 3));
    let open_station = station(&mut app, swarm, IVec2::new(19, 5), capacity);
    for consumer in [blocked_consumer, open_consumer] {
        app.world_mut()
            .get_mut::<ProductionFacility>(consumer)
            .unwrap()
            .current_target = Some(NanobotType::Worker);
    }
    for cell in [
        IVec2::new(1, 2),
        IVec2::new(1, 3),
        IVec2::new(1, 4),
        IVec2::new(1, 5),
        IVec2::new(5, 1),
        IVec2::new(5, 2),
        IVec2::new(5, 4),
        IVec2::new(2, 1),
        IVec2::new(3, 1),
        IVec2::new(4, 1),
        IVec2::new(2, 5),
        IVec2::new(3, 5),
        IVec2::new(4, 5),
        IVec2::new(6, 2),
        IVec2::new(6, 3),
        IVec2::new(6, 4),
    ] {
        block(&mut app, cell);
    }
    let open = IVec2::new(2, 0);
    common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(19, 8)));
    app.update();
    for station in [blocked_station, open_station] {
        app.world_mut()
            .get_mut::<PowerStation>(station)
            .unwrap()
            .amount = 0;
        app.world_mut()
            .get_mut::<PowerStation>(station)
            .unwrap()
            .mineral_credit = 0.0;
    }
    for _ in 0..60 {
        app.update();
    }
    let stations = plans(&mut app, PlannedKind::PowerStation);
    assert_eq!(stations.len(), 1);
    let open_members: Vec<IVec2> = (18..=20)
        .flat_map(|x| (2..=4).map(move |y| IVec2::new(x, y)))
        .chain([IVec2::new(19, 5)])
        .collect();
    assert!(
        open_members
            .iter()
            .any(|cell| (stations[0].1 - *cell).abs().element_sum() == 1),
        "the open network gets the station: {:?} in {open:?}",
        stations[0].1
    );
}

#[test]
fn a_live_line_uses_its_own_health_limit_and_workers_repair_it_without_upkeep() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::reconcile_economy_tuning;

    let mut app = power_app();
    let mut tuning = app.world_mut().resource_mut::<Tuning>();
    tuning.power.filament_health = 24;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_and_claim(&mut app, [IVec2::ZERO]);
    root(&mut app, swarm, IVec2::new(2, 3));
    let kind = PlannedKind::Filament;
    let center = nav_cell_center(IVec2::new(2, 2));
    let line = app
        .world_mut()
        .spawn((
            OwnerSwarm(swarm),
            PlannedStructure::new(kind, IVec2::ZERO).with_work_remaining(0),
            StructureClearing::awaiting_validation(center + Vec2::X * 72.0),
            kind.footprint_transform(center.extend(0.0)),
        ))
        .id();
    app.update();
    assert_eq!(app.world().get::<Structure>(line).unwrap().health, 24);

    app.world_mut().get_mut::<Structure>(line).unwrap().health = 12;
    let old = app.world().resource::<Tuning>().clone();
    let new = old.with_value("power.filament_health", 16.0).unwrap();
    reconcile_economy_tuning(app.world_mut(), &old, &new);
    app.insert_resource(new);
    assert_eq!(app.world().get::<Structure>(line).unwrap().health, 8);
    common::spawn_worker_at(&mut app, center + Vec2::X * 72.0);
    for _ in 0..120 {
        app.update();
    }
    let state = app.world().get::<Structure>(line).unwrap();
    assert_eq!(
        state.health, 16,
        "Maintenance repairs the line, capped at its own health"
    );
    assert_eq!(state.ticks_since_maintained, 0);
}

#[test]
fn power_stations_keep_a_swarm_alive_and_filaments_do_not() {
    for (keeps, survives) in [(true, true), (false, false)] {
        let mut app = common::sim_app_with_elimination();
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        app.world_mut().spawn((
            top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm {},
            SwarmId(1),
        ));
        if keeps {
            station(&mut app, swarm, IVec2::ONE, 0);
        } else {
            line(&mut app, swarm, IVec2::ONE);
        }
        app.update();
        assert_eq!(
            !app.world()
                .resource::<SwarmEliminationState>()
                .is_eliminated(SwarmId::PLAYER),
            survives
        );
    }
}

#[test]
fn spending_capacity_counts_the_defender_an_unpowered_facility_needs() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::GatherQuotas;

    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16)).add_plugins((
        PowerPlugin,
        PopulationDemandPlugin,
        ProductionPlugin,
    ));
    let tuning = app.world().resource::<Tuning>().clone();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    // No Power Station, so the facility is unpowered.
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    app.update();
    app.update();

    assert!(!powered(&app, facility));
    let economy = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    assert!(
        (economy.spending_capacity - (10.0 + tuning.power.power_per_bot) / 3.0).abs() < 1e-4,
        "{economy:?}"
    );
}

#[test]
fn demanded_production_runs_with_a_station_below_half_full() {
    // Without Build paint rules, so the fixture's structures stay operational.
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16)).add_plugins((
        PowerPlugin,
        PopulationDemandPlugin,
        ProductionPlugin,
    ));
    let tuning = app.world().resource::<Tuning>().clone();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    {
        let mut state = app
            .world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap();
        state.input_amount = state.input_capacity;
    }
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    let target = |app: &App| {
        app.world()
            .get::<ProductionFacility>(facility)
            .unwrap()
            .current_target
    };

    // No Power Station yet, so the facility is unpowered.
    for _ in 0..5 {
        app.update();
    }
    assert!(!powered(&app, facility));
    assert_eq!(target(&app), None, "nothing to power it");

    // A station just short of half full still powers demanded production.
    let half = tuning.power.power_station_capacity / 2;
    station(&mut app, swarm, IVec2::new(4, 2), half - 1);
    app.update();
    app.update();
    assert!(powered(&app, facility));
    assert_eq!(target(&app), Some(NanobotType::Defender));
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .mineral_starved_facility_ticks_for(SwarmId::PLAYER),
        0,
        "waiting for the station is not mineral starvation"
    );
}

#[test]
fn a_hauler_waiting_on_an_unpowered_facility_restocks_its_power_station() {
    // Without Build paint rules, so unpainted structures stay operational.
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16)).add_plugins((
        PowerPlugin,
        PopulationDemandPlugin,
        ProductionPlugin,
    ));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    for x in 6..8 {
        assert!(app.world_mut().resource_mut::<IntentGrid>().paint(
            IVec2::new(x, 6),
            IntentKind::Defend,
            SwarmId::PLAYER,
        ));
    }
    // A funded facility whose only Power Station has run dry.
    let facility = facility(&mut app, swarm, IVec2::new(2, 2));
    {
        let mut state = app
            .world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap();
        state.input_amount = state.input_capacity;
    }
    let station = station(&mut app, swarm, IVec2::new(4, 2), 0);
    // A Hauler that brought a load for the facility's delivery window and
    // waits beside it for hopper room.
    let pickup =
        common::spawn_owned_source(&mut app, swarm, nav_cell_center(IVec2::new(2, 8)), 0, 40);
    let hauler = common::spawn_hauler_at(&mut app, nav_cell_center(IVec2::new(2, 4)));
    let mut claim = LogisticsReservation::new(pickup, facility, ResourceKind::Minerals, 10);
    claim.source_remaining = 0;
    app.world_mut().entity_mut(hauler).insert((
        HaulerAssignment {
            source: pickup,
            sink: facility,
            pickup_role: StockpileRole::Source,
        },
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 10,
        },
        claim,
    ));

    for _ in 0..600 {
        app.update();
    }

    assert!(
        app.world().get::<PowerStation>(station).unwrap().amount > 0,
        "the load restocked the station"
    );
    assert!(powered(&app, facility));
    let world = app.world_mut();
    assert!(
        world
            .query::<(&NanobotType, &SwarmMember)>()
            .iter(world)
            .any(|(kind, member)| *kind == NanobotType::Defender && member.0 == SwarmId::PLAYER),
        "production resumed"
    );
}

#[test]
fn a_shortfall_station_is_planned_only_where_its_whole_footprint_is_live_ground() {
    let mut app = power_app();
    app.add_plugins(ProductionPlugin);
    app.init_resource::<PopulationDemand>();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    // The swarm holds only the first cell. Navigation column 7 straddles its
    // east edge, and a Stockpile further east makes the sites on that column
    // the nearest ones to it.
    paint_build(&mut app, [IVec2::ZERO, IVec2::X]);
    common::hold_cell(&mut app, swarm, IVec2::ZERO);
    common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(1, 5)));
    let stockpile = common::spawn_stockpile(&mut app, nav_cell_center(IVec2::new(13, 2)), 0, 20);
    app.world_mut()
        .entity_mut(stockpile)
        .insert(OwnerSwarm(swarm));
    let consumer = app
        .world_mut()
        .spawn((
            ProductionFacility::new(),
            OwnerSwarm(swarm),
            Structure::new(StructureKind::Basic),
            PlannedKind::SourceStockpile
                .footprint_transform(nav_cell_center(IVec2::new(6, 3)).extend(0.0)),
        ))
        .id();
    app.world_mut()
        .get_mut::<ProductionFacility>(consumer)
        .unwrap()
        .current_target = Some(NanobotType::Worker);
    let supply = station(&mut app, swarm, IVec2::new(6, 2), 0);
    let capacity = app
        .world()
        .resource::<Tuning>()
        .power
        .power_station_capacity;
    for _ in 0..60 {
        app.update();
    }
    // The network fills, then runs dry while powering production.
    app.world_mut()
        .get_mut::<PowerStation>(supply)
        .unwrap()
        .amount = capacity;
    app.update();
    app.world_mut()
        .get_mut::<PowerStation>(supply)
        .unwrap()
        .amount = 0;
    for _ in 0..60 {
        app.update();
    }

    let stations = plans(&mut app, PlannedKind::PowerStation);
    assert_eq!(stations.len(), 1, "the dry network gets a station");
    assert_eq!(
        stations[0].1,
        IVec2::new(6, 1),
        "the nearest site on live ground, not the nearer ones that straddle its edge"
    );
}

#[test]
fn hauler_delivers_to_a_completed_planned_power_station() {
    // A Worker builds a planned Power Station on live ground, which completes
    // empty, and a Hauler then stocks it like any terminal consumer.
    let mut app = power_app();
    let cell = IVec2::new(2, 0);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    // The Sink Stockpile stands in the first cell, the station in the third.
    paint_build(&mut app, [IVec2::ZERO, cell]);
    common::hold_cell(&mut app, swarm, cell);
    app.update();
    let cell_center = common::cell_world_center(cell);
    let plan =
        common::spawn_planned_structure_of_kind_at_cell(&mut app, cell, PlannedKind::PowerStation);
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    // Terminal legs source only from same-swarm Sink stockpiles.
    let source_pos = Vec2::new(120.0, 144.0);
    let source = common::spawn_sink_stockpile(&mut app, source_pos, 1000, 1000);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    common::spawn_hauler_at(&mut app, source_pos + Vec2::X * 68.0);

    for _ in 0..4_000 {
        app.update();
    }

    assert!(
        app.world().get::<PlannedStructure>(plan).is_none(),
        "the Worker completed the plan"
    );
    let amount = app
        .world()
        .get::<PowerStation>(plan)
        .expect("the plan completes into a Power Station")
        .amount;
    assert!(
        amount > 0,
        "the Hauler delivered minerals to the initially empty Power Station; got {amount}"
    );
}
