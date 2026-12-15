use top_down_2d_rts_prototype_nano_swarm::{
    agent_control::{
        AgentCommand, AgentControlCorePlugin, AgentControlHandle, AgentRequest, RequestId,
        parse_request_line,
    },
    nanobot::{
        BuildAssignment, BuildProgress, BuildSite, Cargo, Commitment, DefenderAttackCooldown,
        DefenderResponse, DirectMovementComponent, ExtractProgress, GatherAssignment,
        HaulerAssignment, HaulerLoading, Health, LogisticsReservation, MaintenanceAssignment,
        MaintenanceProgress, MatchOutcome, Nanobot, NanobotType, OwnerSwarm, PlannedKind,
        PlannedStructure, PlannedStructureClaim, PlannedStructureProgress, PowerStation,
        ProductionFacility, ReturningToStockpile, Structure, StructureKind, Swarm,
        SwarmEliminationState, SwarmId, SwarmMember, VelocityComponent, WorkBlocked,
    },
    resources::{ResourceDeposit, ResourceKind, Stockpile, StockpileRole},
};

#[path = "../common/mod.rs"]
mod common;

fn state_get(
    app: &mut bevy::prelude::App,
    control: &AgentControlHandle,
    id: u64,
    cell_offset: u32,
    map_revision: Option<u64>,
    details: bool,
) -> serde_json::Value {
    let response = control
        .submit(AgentRequest {
            id: RequestId::Number(id),
            command: AgentCommand::StateGet {
                cell_offset,
                cell_limit: 1,
                map_revision,
                details,
            },
        })
        .unwrap();
    app.update();
    response.recv().unwrap().result.unwrap()
}

#[test]
fn detailed_state_get_reports_a_nanobots_observable_execution_facts() {
    use bevy::prelude::*;

    let mut app = App::new();
    let bot = app
        .world_mut()
        .spawn((
            Nanobot::default(),
            NanobotType::Defender,
            SwarmMember::new(SwarmId(7)),
            Transform::from_xyz(12.5, -8.0, 0.0),
            Health {
                current: 73,
                max: 120,
            },
            Commitment::Working,
        ))
        .id();
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);

    let response = control
        .submit(
            parse_request_line(br#"{"id":221,"method":"state.get","params":{"details":true}}"#)
                .expect("details is a valid optional state.get parameter"),
        )
        .unwrap();
    app.update();
    let state = response.recv().unwrap().result.unwrap();

    assert_eq!(state["execution"]["nanobots"]["total"], 1);
    assert_eq!(state["execution"]["nanobots"]["truncated"], false);
    let bot_state = &state["execution"]["nanobots"]["items"][0];
    assert_eq!(bot_state["id"], bot.to_bits());
    assert_eq!(bot_state["owner"], 7);
    assert_eq!(bot_state["type"], "defender");
    assert_eq!(
        bot_state["position"],
        serde_json::json!({"x": 12.5, "y": -8.0})
    );
    assert_eq!(
        bot_state["health"],
        serde_json::json!({"current": 73, "max": 120})
    );
    assert_eq!(bot_state["commitment"], "working");
    assert!(bot_state["movement"].is_null());
}

#[test]
fn detailed_state_get_reports_defender_attack_cooldown() {
    use bevy::prelude::*;

    let mut app = App::new();
    let defender = app
        .world_mut()
        .spawn((
            Nanobot::default(),
            NanobotType::Defender,
            SwarmMember::new(SwarmId(4)),
            DefenderAttackCooldown::new(9),
        ))
        .id();
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);

    let state = state_get(&mut app, &control, 228, 0, None, true);
    let defender_state = state["execution"]["nanobots"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == defender.to_bits())
        .unwrap();

    assert_eq!(defender_state["type"], "defender");
    assert_eq!(
        defender_state["defender_attack_cooldown"],
        serde_json::json!({"ticks_remaining": 9})
    );
}

#[test]
fn detailed_state_get_reports_distinct_owners_and_overlapping_component_facts() {
    use bevy::prelude::*;
    use top_down_2d_rts_prototype_nano_swarm::{nanobot::Filament, tuning::Tuning};

    let mut app = App::new();
    let tuning = Tuning::default()
        .with_value("power.filament_health", 23.0)
        .unwrap();
    app.insert_resource(tuning.clone());
    let dead_target = app.world_mut().spawn_empty().id();
    assert!(app.world_mut().despawn(dead_target));
    let deposit = app
        .world_mut()
        .spawn((
            ResourceDeposit {
                kind: ResourceKind::Minerals,
                amount: 41,
                capacity: 90,
                radius: 32.0,
            },
            Transform::from_xyz(400.0, -200.0, 0.0),
        ))
        .id();
    let player_swarm = app
        .world_mut()
        .spawn((Swarm::default(), SwarmId::PLAYER))
        .id();
    let opponent_swarm = app.world_mut().spawn((Swarm::default(), SwarmId(9))).id();
    let station = app
        .world_mut()
        .spawn((
            PowerStation::with_tuning(&tuning),
            Structure {
                kind: StructureKind::Basic,
                health: 64,
                ticks_since_maintained: 123,
                paint_suspended: false,
                withering: false,
            },
            OwnerSwarm(player_swarm),
            Transform::from_xyz(30.0, 40.0, 0.0),
        ))
        .id();
    let stockpile = app
        .world_mut()
        .spawn((
            Stockpile {
                kind: ResourceKind::Minerals,
                amount: 23,
                capacity: 70,
                radius: 50.0,
            },
            StockpileRole::Sink,
            Structure::new(StructureKind::Basic),
            OwnerSwarm(player_swarm),
            Transform::from_xyz(50.0, 60.0, 0.0),
        ))
        .id();
    let mut facility = ProductionFacility::new();
    facility.input_amount = 31;
    facility.input_capacity = 75;
    facility.progress = 44;
    facility.finished_at = Some(555);
    facility.current_target = Some(NanobotType::Hauler);
    let facility = app
        .world_mut()
        .spawn((
            facility,
            Structure::new(StructureKind::Basic),
            OwnerSwarm(opponent_swarm),
            Transform::from_xyz(-70.0, 80.0, 0.0),
        ))
        .id();
    let build_site = app
        .world_mut()
        .spawn((
            BuildSite {
                cell: IVec2::new(-2, 5),
                kind: StructureKind::Basic,
                required_materials: 20,
                consumed_materials: 7,
            },
            OwnerSwarm(player_swarm),
            Transform::from_xyz(-20.0, 50.0, 0.0),
        ))
        .id();
    let mut facility_plan =
        PlannedStructure::new(PlannedKind::ProductionFacility, IVec2::new(6, -3))
            .with_work_budget(40)
            .with_work_remaining(11)
            .with_mineral_cost(10);
    facility_plan.receive_minerals(10);
    let planned = app
        .world_mut()
        .spawn((
            facility_plan,
            OwnerSwarm(opponent_swarm),
            Transform::from_xyz(60.0, -30.0, 0.0),
        ))
        .id();
    let line = app
        .world_mut()
        .spawn((
            Filament,
            Structure::with_tuning(StructureKind::Filament, &tuning),
            OwnerSwarm(player_swarm),
            Transform::default(),
        ))
        .id();
    let worker = app
        .world_mut()
        .spawn((
            Nanobot::default(),
            NanobotType::Worker,
            SwarmMember::new(SwarmId::PLAYER),
            Transform::from_xyz(1.0, 2.0, 0.0),
            VelocityComponent {
                value: Vec2::new(3.0, -4.0),
            },
            DirectMovementComponent {
                xy: Vec2::new(90.0, 100.0),
                stop_radius: 2.5,
                speed: Some(1.25),
                interaction: None,
            },
            WorkBlocked,
            Commitment::Carrying,
            DefenderResponse {
                target: dead_target,
            },
            Cargo {
                kind: ResourceKind::Minerals,
                amount: 6,
            },
        ))
        .insert((
            GatherAssignment::new(IVec2::new(1, 2), deposit),
            ExtractProgress { collected: 4 },
            ReturningToStockpile { stockpile },
            BuildAssignment {
                cell: IVec2::new(2, 3),
                target: build_site,
            },
            BuildProgress {
                cell: IVec2::new(2, 3),
                target: build_site,
            },
            PlannedStructureClaim {
                cell: IVec2::new(6, -3),
                target: planned,
            },
            PlannedStructureProgress {
                cell: IVec2::new(6, -3),
                target: planned,
            },
            MaintenanceAssignment {
                cell: IVec2::new(3, 4),
                target: station,
            },
            MaintenanceProgress {
                cell: IVec2::new(3, 4),
                target: station,
                ticks_worked: 8,
            },
            HaulerAssignment {
                source: stockpile,
                sink: facility,
                pickup_role: StockpileRole::Sink,
            },
            HaulerLoading,
            LogisticsReservation {
                source: stockpile,
                destination: facility,
                kind: ResourceKind::Minerals,
                amount: 12,
                source_remaining: 5,
                destination_remaining: 9,
            },
        ))
        .id();
    let opponent = app
        .world_mut()
        .spawn((
            Nanobot::default(),
            NanobotType::Hauler,
            SwarmMember::new(SwarmId(9)),
        ))
        .id();
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);

    let state = state_get(&mut app, &control, 222, 0, None, true);
    let execution = &state["execution"];
    let bots = execution["nanobots"]["items"].as_array().unwrap();
    let worker_state = bots
        .iter()
        .find(|item| item["id"] == worker.to_bits())
        .unwrap();
    let opponent_state = bots
        .iter()
        .find(|item| item["id"] == opponent.to_bits())
        .unwrap();
    assert_eq!(worker_state["owner"], 0);
    assert_eq!(opponent_state["owner"], 9);
    assert_eq!(
        worker_state["velocity"],
        serde_json::json!({"x": 3.0, "y": -4.0})
    );
    assert_eq!(
        worker_state["movement"]["target"],
        serde_json::json!({"x": 90.0, "y": 100.0})
    );
    assert_eq!(worker_state["work_blocked"], true);
    assert_eq!(
        worker_state["defender_response"]["target_id"],
        dead_target.to_bits()
    );
    assert_eq!(
        worker_state["gather_assignment"]["deposit_id"],
        deposit.to_bits()
    );
    assert_eq!(worker_state["extract_progress"]["collected"], 4);
    assert_eq!(
        worker_state["returning_to_stockpile"]["stockpile_id"],
        stockpile.to_bits()
    );
    assert_eq!(
        worker_state["build_progress"]["target_id"],
        build_site.to_bits()
    );
    assert_eq!(
        worker_state["planned_structure_progress"]["target_id"],
        planned.to_bits()
    );
    assert_eq!(worker_state["maintenance_progress"]["ticks_worked"], 8);
    assert_eq!(worker_state["hauler_loading"], true);
    assert_eq!(worker_state["logistics_reservation"]["source_remaining"], 5);
    assert_eq!(
        worker_state["logistics_reservation"]["destination_remaining"],
        9
    );

    let structures = execution["structures"]["items"].as_array().unwrap();
    let by_id = |id: Entity| {
        structures
            .iter()
            .find(|item| item["id"] == id.to_bits())
            .unwrap()
    };
    assert_eq!(by_id(station)["owner"], 0);
    assert_eq!(by_id(station)["owner_entity_id"], player_swarm.to_bits());
    assert_eq!(
        by_id(station)["health"],
        serde_json::json!({"current": 64, "max": 100})
    );
    assert_eq!(by_id(station)["maintenance_age_ticks"], 123);
    assert_eq!(by_id(station)["kind"], "power_station");
    assert_eq!(
        by_id(station)["powered"],
        true,
        "without power simulation every member is powered"
    );
    assert_eq!(by_id(stockpile)["stockpile"]["role"], "sink");
    assert_eq!(by_id(stockpile)["stockpile"]["amount"], 23);
    assert_eq!(by_id(facility)["owner"], 9);
    assert_eq!(by_id(facility)["production_facility"]["input_amount"], 31);
    assert_eq!(by_id(facility)["production_facility"]["progress"], 44);
    assert_eq!(by_id(facility)["production_facility"]["finished_at"], 555);
    assert_eq!(
        by_id(facility)["production_facility"]["current_target"],
        "hauler"
    );
    assert_eq!(by_id(build_site)["build_site"]["consumed_materials"], 7);
    assert_eq!(by_id(build_site)["build_site"]["required_materials"], 20);
    assert_eq!(by_id(planned)["planned_structure"]["completed_work"], 29);
    assert_eq!(by_id(planned)["planned_structure"]["total_work"], 40);
    assert_eq!(by_id(planned)["planned_structure"]["minerals"], 10);
    assert_eq!(by_id(planned)["planned_structure"]["mineral_cost"], 10);
    assert!(by_id(planned)["powered"].is_null());
    assert_eq!(
        by_id(line)["health"],
        serde_json::json!({"current": 23, "max": 23})
    );

    assert_eq!(execution["deposits"]["items"][0]["id"], deposit.to_bits());
    assert_eq!(
        execution["deposits"]["items"][0]["position"],
        serde_json::json!({"x": 400.0, "y": -200.0})
    );
    assert_eq!(execution["deposits"]["items"][0]["amount"], 41);

    let retained = app.world().get::<LogisticsReservation>(worker).unwrap();
    assert_eq!(
        retained.source_remaining, 5,
        "observation must not consume a reservation"
    );
    assert_eq!(app.world().get::<Cargo>(worker).unwrap().amount, 6);
    assert!(app.world().get::<WorkBlocked>(worker).is_some());
}

#[test]
fn execution_details_are_opt_in_and_only_appear_on_page_zero() {
    use bevy::prelude::*;
    use top_down_2d_rts_prototype_nano_swarm::intent::{IntentGrid, IntentKind};

    let mut grid = IntentGrid::new(5, 5);
    grid.paint(IVec2::new(0, 0), IntentKind::Gather, SwarmId::PLAYER);
    grid.paint(IVec2::new(1, 0), IntentKind::Gather, SwarmId::PLAYER);
    let mut app = App::new();
    app.insert_resource(grid).world_mut().spawn((
        Nanobot::default(),
        NanobotType::Worker,
        SwarmMember::new(SwarmId::PLAYER),
    ));
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);

    let default_state = control
        .submit(parse_request_line(br#"{"id":223,"method":"state.get"}"#).unwrap())
        .unwrap();
    app.update();
    let default_state = default_state.recv().unwrap().result.unwrap();
    assert!(default_state.get("execution").is_none());

    let first = state_get(&mut app, &control, 224, 0, None, true);
    assert!(first.get("execution").is_some());
    let revision = first["map"]["map_revision"].as_u64().unwrap();
    let continuation = state_get(&mut app, &control, 225, 1, Some(revision), true);
    assert_eq!(continuation.as_object().unwrap().len(), 1);
    assert!(continuation.get("map").is_some());
    assert!(continuation.get("execution").is_none());
}

#[test]
fn state_get_rejects_non_boolean_details() {
    assert!(
        parse_request_line(br#"{"id":226,"method":"state.get","params":{"details":"yes"}}"#,)
            .is_err()
    );
}

#[test]
fn execution_collections_are_capped_and_sorted_by_stable_entity_id() {
    use bevy::prelude::*;

    let mut app = App::new();
    let mut all_ids = Vec::new();
    let mut all_structure_ids = Vec::new();
    let mut all_deposit_ids = Vec::new();
    for index in 0..260 {
        if index % 11 == 0 {
            app.world_mut().spawn_empty();
        }
        all_ids.push(
            app.world_mut()
                .spawn((
                    Nanobot::default(),
                    NanobotType::Worker,
                    SwarmMember::new(SwarmId::PLAYER),
                ))
                .id()
                .to_bits(),
        );
        all_structure_ids.push(
            app.world_mut()
                .spawn(Structure::new(StructureKind::Basic))
                .id()
                .to_bits(),
        );
        all_deposit_ids.push(
            app.world_mut()
                .spawn(ResourceDeposit {
                    kind: ResourceKind::Minerals,
                    amount: index,
                    capacity: 260,
                    radius: 32.0,
                })
                .id()
                .to_bits(),
        );
    }
    all_ids.sort_unstable();
    all_structure_ids.sort_unstable();
    all_deposit_ids.sort_unstable();
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);

    let state = state_get(&mut app, &control, 227, 0, None, true);
    let nanobots = &state["execution"]["nanobots"];
    let actual_ids = nanobots["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_u64().unwrap())
        .collect::<Vec<_>>();
    let structures = &state["execution"]["structures"];
    let actual_structure_ids = structures["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_u64().unwrap())
        .collect::<Vec<_>>();
    let deposits = &state["execution"]["deposits"];
    let actual_deposit_ids = deposits["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_u64().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(nanobots["total"], 260);
    assert_eq!(nanobots["truncated"], true);
    assert_eq!(actual_ids.len(), 256);
    assert_eq!(actual_ids, all_ids[..256]);
    assert_eq!(structures["total"], 260);
    assert_eq!(structures["truncated"], true);
    assert_eq!(actual_structure_ids, all_structure_ids[..256]);
    assert_eq!(deposits["total"], 260);
    assert_eq!(deposits["truncated"], true);
    assert_eq!(actual_deposit_ids, all_deposit_ids[..256]);
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<Nanobot>>()
            .iter(app.world())
            .count(),
        260,
        "read-only observation must not despawn overflow entities"
    );
}

#[test]
fn state_get_reports_draw_and_both_eliminated_swarms() {
    use bevy::prelude::*;

    let mut app = App::new();
    app.insert_resource(MatchOutcome::Draw)
        .insert_resource(SwarmEliminationState {
            eliminated: [SwarmId::PLAYER, SwarmId(1)].into_iter().collect(),
        });
    app.world_mut().spawn((Swarm::default(), SwarmId::PLAYER));
    app.world_mut().spawn((Swarm::default(), SwarmId(1)));
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);
    let response = control
        .submit(AgentRequest {
            id: RequestId::Number(220),
            command: AgentCommand::StateGet {
                cell_offset: 0,
                cell_limit: 1000,
                map_revision: None,
                details: false,
            },
        })
        .unwrap();
    app.update();
    let response = response.recv().unwrap();
    assert!(response.ok, "terminal matches must remain inspectable");
    let state = response.result.unwrap();
    assert_eq!(
        state["match"],
        serde_json::json!({
            "outcome": "draw",
            "player_eliminated": true,
            "opponent_eliminated": true,
        })
    );
    let swarms = state["swarms"].as_array().unwrap();
    assert_eq!(swarms.len(), 2);
    for swarm in swarms {
        assert_eq!(swarm["eliminated"], true);
        assert!(swarm.get("collapsed").is_none());
    }
}

#[test]
fn state_get_reports_each_swarms_economy() {
    use bevy::prelude::*;
    use serde_json::json;
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        GatherQuotas, HAUL_WINDOW_TICKS, HaulQuotas, NanobotType, ProductionFacility,
    };

    let mut app = common::sim_app_with_population_demand();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let facility = common::spawn_facility_with_hopper(&mut app, swarm, Vec2::ZERO, 0);
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .current_target = Some(NanobotType::Worker);
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);
    app.update();

    let state = state_get(&mut app, &control, 1, 0, None, false);
    let economy = &state["swarms"][0]["economy"];
    let gather = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    assert!(gather.spending_capacity > 0.0, "the facility spends");
    assert_eq!(
        economy["spending_capacity"],
        json!(gather.spending_capacity)
    );
    assert_eq!(economy["reserve_target"], json!(gather.reserve_target));
    assert_eq!(economy["reserve_stock"], json!(gather.reserve_stock));
    assert_eq!(economy["gather_rate"], json!(gather.gather_rate));
    assert_eq!(
        economy["gathering_workers"],
        json!(gather.gathering_workers)
    );
    assert_eq!(economy["gather_quota"], json!(gather.gather_quota));
    assert_eq!(economy["income_headroom"], json!(gather.income_headroom));
    for field in ["income", "haul_quota", "haul_rate", "delivered_rate"] {
        assert!(economy[field].is_null(), "no Haul Quota window has ended");
    }

    let window_ended = |app: &App| {
        app.world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
            .is_some()
    };
    for _ in 0..2 * HAUL_WINDOW_TICKS {
        if window_ended(&app) {
            break;
        }
        app.update();
    }
    let state = state_get(&mut app, &control, 2, 0, None, false);
    let economy = &state["swarms"][0]["economy"];
    let haul = app
        .world()
        .resource::<HaulQuotas>()
        .economy(SwarmId::PLAYER)
        .expect("a Haul Quota window has ended");
    assert_eq!(economy["income"], json!(haul.income));
    assert_eq!(economy["haul_quota"], json!(haul.haul_quota));
    assert_eq!(economy["haul_rate"], json!(haul.haul_rate));
    assert_eq!(economy["delivered_rate"], json!(haul.delivered_rate));
}

#[test]
fn state_get_reports_each_swarms_ground_claims_and_objective() {
    use bevy::prelude::*;
    use serde_json::json;
    use top_down_2d_rts_prototype_nano_swarm::{
        intent::{IntentGrid, IntentKind},
        nanobot::{MaintenancePlugin, PowerPlugin, configure_structure_paint, nav_cell_center},
    };

    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins((PowerPlugin, MaintenancePlugin));
    configure_structure_paint(&mut app);
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::tuning::Tuning>()
        .combat
        .garrison_review_ticks = 1;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let claim = |app: &mut App, cell| {
        app.world_mut().resource_mut::<IntentGrid>().paint(
            cell,
            IntentKind::Defend,
            SwarmId::PLAYER,
        );
    };
    for cell in [IVec2::ZERO, IVec2::X] {
        claim(&mut app, cell);
    }
    // The Root in intent cell (0, 0) and Filaments reaching into (1, 0).
    common::spawn_filament(&mut app, swarm, nav_cell_center(IVec2::new(5, 1)));
    common::spawn_filament(&mut app, swarm, nav_cell_center(IVec2::new(6, 1)));
    common::spawn_filament(&mut app, swarm, nav_cell_center(IVec2::new(7, 1)));
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);
    app.update();

    let state = state_get(&mut app, &control, 1, 0, None, false);
    assert_eq!(
        state["swarms"][0]["ground"],
        json!({
            "held_cells": [[0, 0], [1, 0]],
            "cut_off_cells": [],
            "claimed_cells": [[0, 0], [1, 0]],
            "pending_cells": [],
            "growing_cells": [],
            "objective": null,
            "muster_cell": null,
            "defenders": { "garrison": 0, "reserve": 0, "gathered": 0, "wave": 0, "wave_ready": 0 },
            "waves": { "set_out": 0, "broken": 0, "completed": 0 },
        })
    );

    claim(&mut app, IVec2::new(2, 0));
    for _ in 0..3 {
        common::spawn_defender_at(&mut app, common::cell_world_center(IVec2::ZERO));
    }
    for _ in 0..12 {
        app.update();
    }
    let state = state_get(&mut app, &control, 2, 0, None, false);
    assert_eq!(
        state["swarms"][0]["ground"]["pending_cells"],
        json!([[2, 0]])
    );
    assert_eq!(
        state["swarms"][0]["ground"]["growing_cells"],
        json!([[2, 0]])
    );
    assert_eq!(
        state["swarms"][0]["ground"]["objective"],
        json!(null),
        "growth into a clear claim has no Objective"
    );
    assert_eq!(state["swarms"][0]["ground"]["muster_cell"], json!(null));
    assert_eq!(
        state["swarms"][0]["ground"]["defenders"],
        json!({ "garrison": 3, "reserve": 0, "gathered": 0, "wave": 0, "wave_ready": 0 }),
        "three Defenders spread over two Garrisons of four"
    );

    app.world_mut().resource_mut::<IntentGrid>().erase(
        IVec2::X,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    app.update();
    let state = state_get(&mut app, &control, 3, 0, None, false);
    assert_eq!(
        state["swarms"][0]["ground"]["held_cells"],
        json!([[0, 0], [1, 0]])
    );
    assert_eq!(
        state["swarms"][0]["ground"]["cut_off_cells"],
        json!([[1, 0]])
    );
}

#[test]
fn state_get_reports_each_swarms_waves_and_wave_members() {
    use bevy::prelude::*;
    use serde_json::json;
    use top_down_2d_rts_prototype_nano_swarm::intent::IntentGrid;

    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(IntentGrid::new(32, 32));
    {
        let mut tuning = app
            .world_mut()
            .resource_mut::<top_down_2d_rts_prototype_nano_swarm::tuning::Tuning>();
        tuning.combat.garrison_review_ticks = u32::MAX;
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    let (muster, objective) = (IVec2::new(1, 1), IVec2::new(2, 1));
    common::hold_cells(&mut app, player, &[IVec2::new(0, 1), muster]);
    common::hold_cells(&mut app, opponent, &[objective]);
    common::claim_cells(
        &mut app,
        SwarmId::PLAYER,
        [IVec2::new(0, 1), muster, objective],
    );
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    app.add_plugins(plugin);
    for _ in 0..12 {
        app.update();
    }
    for index in 0..5 {
        common::spawn_stationary_defender_at(
            &mut app,
            common::cell_world_center(muster) + Vec2::X * (index as f32 * 20.0 - 40.0),
            SwarmId::PLAYER,
        );
    }
    app.update();

    let state = state_get(&mut app, &control, 1, 0, None, false);
    let ground = &state["swarms"][0]["ground"];
    assert_eq!(
        ground["objective"],
        json!({ "cell": [2, 1], "contested": true })
    );
    assert_eq!(
        ground["defenders"],
        json!({ "garrison": 0, "reserve": 0, "gathered": 0, "wave": 5, "wave_ready": 4 }),
        "all five gathered set out together, and the next group would set out at four"
    );
    assert_eq!(
        ground["waves"],
        json!({ "set_out": 1, "broken": 0, "completed": 0 })
    );
}
