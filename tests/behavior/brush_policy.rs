//! The learned brush policy in real matches, with a small untrained model.

use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use bevy::{prelude::*, time::TimeUpdateStrategy};
use top_down_2d_rts_prototype_nano_swarm::{
    Presentation,
    brush_policy::{
        Board, BrushAction, BrushModel, CELLS, InputNames, ModelError, PLANES, RETIRED_PLANES,
        RETIRED_SCALARS, SCALARS, gameplay_balance,
    },
    build_app_with_presentation,
    intent::{IntentGrid, IntentKind},
    nanobot::{MatchOutcome, SwarmId},
    reachability::SwarmReachabilityMap,
    scenario::{
        OPPONENT_BUILD_FLANK_CELL, OPPONENT_CELL, OPPONENT_DEPOSIT_CELL, PLAYER_BUILD_FLANK_CELL,
        PLAYER_CELL, PLAYER_DEPOSIT_CELL, cell_origin,
    },
    scenario_selection::{Scenario, ScenarioSelection},
    session::SimulationSeed,
    session_lifecycle::StartScenario,
    strategic_runtime::{
        BrushDecision, BrushDriver, ControllerKind, ControllerTelemetry, DefaultController,
        DriveBrush, StrategicController,
    },
    tuning::{Tuning, TuningStore},
};

#[path = "../common/mod.rs"]
mod common;

use common::{OPPONENT_LINK_CELL, PLAYER_LINK_CELL};

const OPPONENT: SwarmId = SwarmId(1);

/// The names of the fixture network's inputs, in its order.
fn fixture_inputs() -> (Vec<String>, Vec<String>) {
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/brush_policy.json"))
            .unwrap(),
    )
    .unwrap();
    let names = |kind: &str| serde_json::from_value(manifest["observation"][kind].clone()).unwrap();
    (names("planes"), names("scalars"))
}

/// The small untrained fixture network, stamped as trained on the default
/// balance and reading the inputs `planes` and `scalars` of an observation
/// that encodes `names`.
fn load_model(
    planes: &[String],
    scalars: &[String],
    names: InputNames<'_>,
) -> Result<BrushModel, ModelError> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory = root.join(format!(
        ".tmp/brush-policy-model-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("policy.onnx");
    fs::copy(root.join("tests/fixtures/brush_policy.onnx"), &path).unwrap();
    let manifest = serde_json::json!({
        "balance": gameplay_balance(&Tuning::default()),
        "observation": {"planes": planes, "scalars": scalars},
    });
    fs::write(path.with_extension("json"), manifest.to_string()).unwrap();
    let model = BrushModel::load_for(&path, names);
    fs::remove_dir_all(directory).unwrap();
    model
}

/// The fixture network for the game's observation.
pub(crate) fn model() -> Arc<BrushModel> {
    let (planes, scalars) = fixture_inputs();
    Arc::new(load_model(&planes, &scalars, InputNames::ENCODED).unwrap())
}

/// An encoded observation of `names` in which every byte of a plane holds the
/// plane's position plus one, and every scalar its position plus 101.
fn numbered_input(names: InputNames<'_>) -> Vec<u8> {
    let mut input = Vec::new();
    for plane in 0..names.planes.len() {
        input.extend([plane as u8 + 1; CELLS]);
    }
    input.extend((0..names.scalars.len()).map(|scalar| scalar as u8 + 101));
    input
}

/// What a network reads as `[plane value per plane, scalar values]`, checking
/// that each plane holds one value.
fn read_values(model: &BrushModel, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (planes, scalars) = fixture_inputs();
    let read = model.read(input);
    assert_eq!(read.len(), planes.len() * CELLS + scalars.len());
    let (board, scalars) = read.split_at(planes.len() * CELLS);
    let planes = board
        .chunks(CELLS)
        .map(|plane| {
            assert!(plane.iter().all(|&value| value == plane[0]));
            plane[0]
        })
        .collect();
    (planes, scalars.to_vec())
}

pub(crate) fn match_app(scenario: Scenario, seed: u64, model: Arc<BrushModel>) -> App {
    let mut app = unfinished_match_app(scenario, seed, model);
    // Cleanup without a runner: the test updates the app itself.
    app.finish();
    app.cleanup();
    app
}

/// A match app that still takes plugins.
pub(crate) fn unfinished_match_app(scenario: Scenario, seed: u64, model: Arc<BrushModel>) -> App {
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = scenario;
    app.insert_resource(selection)
        .insert_resource(Tuning::default())
        .insert_resource(SimulationSeed(seed))
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
        .insert_resource(DefaultController(ControllerKind::Policy(model)));
    app
}

pub(crate) type Paint = BTreeSet<(i32, i32, usize)>;

pub(crate) fn paint(app: &App, swarm: SwarmId) -> Paint {
    app.world()
        .resource::<IntentGrid>()
        .iter_active_cells()
        .flat_map(|(cell, intent)| {
            IntentKind::ALL
                .into_iter()
                .filter(move |&kind| intent.has_owned(kind, swarm))
                .map(move |kind| (cell.x, cell.y, kind.index()))
        })
        .collect()
}

#[test]
fn a_policy_edits_only_its_own_intent_and_on_reachable_ground() {
    let mut app = match_app(Scenario::Standard, 3, model());
    app.update();
    let player = paint(&app, SwarmId::PLAYER);
    let mut previous = paint(&app, OPPONENT);
    let mut decisions = 0;
    let mut edited = 0;
    for _ in 0..600 {
        app.update();
        let current = paint(&app, OPPONENT);
        let changed: Vec<_> = current.symmetric_difference(&previous).copied().collect();
        edited += changed.len();
        for &(x, y, _) in current.difference(&previous) {
            let world = app.world();
            assert!(world.resource::<SwarmReachabilityMap>().contains(
                OPPONENT,
                IVec2::new(x, y),
                world.resource::<IntentGrid>()
            ));
        }
        let profile = &app.world().resource::<ControllerTelemetry>().profiles()[&OPPONENT.0];
        // Edits arrive only with a decision.
        assert!(changed.is_empty() || profile.reviews > decisions);
        decisions = profile.reviews;
        previous = current;
    }
    assert!((20..=21).contains(&decisions), "{decisions}");
    assert!(edited > 0);
    assert_eq!(paint(&app, SwarmId::PLAYER), player);
    assert!(
        !app.world()
            .resource::<ControllerTelemetry>()
            .profiles()
            .contains_key(&SwarmId::PLAYER.0)
    );

    app.insert_resource(MatchOutcome::Winner(OPPONENT));
    for _ in 0..60 {
        app.update();
    }
    assert_eq!(paint(&app, OPPONENT), previous);
}

#[test]
fn sampling_follows_the_match_seed() {
    let opening = |seed| {
        let mut app = match_app(Scenario::AiBattle, seed, model());
        for _ in 0..8 {
            app.update();
        }
        (paint(&app, SwarmId::PLAYER), paint(&app, OPPONENT))
    };
    let first = opening(1);
    assert_eq!(first, opening(1));
    assert_ne!(first, opening(2));
}

#[test]
fn a_match_keeps_the_weights_it_started_with() {
    let (first, second) = (model(), model());
    let mut app = match_app(Scenario::AiBattle, 1, first.clone());
    app.update();
    app.insert_resource(DefaultController(ControllerKind::Policy(second.clone())));
    for _ in 0..40 {
        app.update();
    }
    let plays = |app: &mut App, model: &Arc<BrushModel>| {
        let world = app.world_mut();
        let mut controllers = world.query::<&StrategicController>();
        controllers
            .iter(world)
            .map(|controller| controller.policy().is_some_and(|it| Arc::ptr_eq(it, model)))
            .collect::<Vec<_>>()
    };
    assert_eq!(plays(&mut app, &first), [true, true]);
    app.world_mut()
        .write_message(StartScenario(Scenario::AiBattle));
    app.update();
    assert_eq!(plays(&mut app, &second), [true, true]);
}

#[test]
fn a_different_gameplay_balance_is_flagged_and_play_continues() {
    let stale = |app: &App| {
        app.world()
            .resource::<ControllerTelemetry>()
            .profiles()
            .values()
            .map(|profile| profile.stale_policy)
            .collect::<Vec<_>>()
    };
    let mut app = match_app(Scenario::AiBattle, 1, model());
    app.update();
    assert_eq!(stale(&app), [false, false]);

    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!(".tmp/brush-policy-balance-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    app.insert_resource(TuningStore::new(directory.join("balance.ron")));
    let set = |app: &mut App, key: &str, value: f64| {
        top_down_2d_rts_prototype_nano_swarm::tuning::set_value(app.world_mut(), key, value)
            .unwrap();
    };
    set(&mut app, "presentation.bloom_intensity", 0.1);
    assert_eq!(stale(&app), [false, false]);
    set(&mut app, "combat.base_attack", 27.0);
    assert_eq!(stale(&app), [true, true]);
    for _ in 0..70 {
        app.update();
    }
    let profiles = app.world().resource::<ControllerTelemetry>().profiles();
    assert!(profiles.values().all(|profile| profile.reviews >= 3));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
#[ignore = "the released policy predates the held-ground rules of #166; run with --ignored once it is retrained"]
fn the_released_policy_was_trained_on_the_shipped_balance() {
    let model = BrushModel::released();
    let (_, tuning) = TuningStore::load(TuningStore::default_path()).unwrap();
    assert!(model.matches_balance(&tuning));
}

/// Keeps each swarm's latest observation and makes no edits.
struct Recorder(Arc<std::sync::Mutex<std::collections::BTreeMap<u32, Vec<u8>>>>);

impl DriveBrush for Recorder {
    fn decide(&mut self, _: u64, decisions: Vec<BrushDecision>) -> Vec<Vec<BrushAction>> {
        let mut latest = self.0.lock().unwrap();
        for decision in &decisions {
            latest.insert(decision.owner.0, decision.input.clone());
        }
        vec![Vec::new(); decisions.len()]
    }
}

#[test]
fn each_swarm_observes_its_starting_ground_and_objective_and_no_root_at_the_start_of_a_match() {
    let latest = Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));
    let mut app = unfinished_match_app(Scenario::AiBattle, 1, model());
    app.insert_resource(DefaultController(ControllerKind::Driven))
        .insert_resource(BrushDriver::new(Recorder(latest.clone())));
    app.finish();
    app.cleanup();
    for _ in 0..90 {
        app.update();
    }
    let latest = latest.lock().unwrap();
    let starts = [
        (
            [PLAYER_CELL, PLAYER_LINK_CELL, PLAYER_DEPOSIT_CELL],
            PLAYER_BUILD_FLANK_CELL,
        ),
        (
            [OPPONENT_CELL, OPPONENT_LINK_CELL, OPPONENT_DEPOSIT_CELL],
            OPPONENT_BUILD_FLANK_CELL,
        ),
    ];
    for (swarm, (own, flank)) in starts.iter().enumerate() {
        let (hostile, _) = starts[1 - swarm];
        let input = &latest[&(swarm as u32)];
        let board = Board::for_home(cell_origin(own[0]));
        let shown = |name: &str| {
            let plane = PLANES.iter().position(|&it| it == name).unwrap();
            (0..CELLS)
                .filter(|&index| input[plane * CELLS + index] > 0)
                .map(|index| board.cell(index))
                .map(|cell| (cell.x, cell.y))
                .collect::<BTreeSet<_>>()
        };
        let cells = |cells: &[IVec2]| {
            cells
                .iter()
                .map(|cell| (cell.x, cell.y))
                .collect::<BTreeSet<_>>()
        };
        let scalar = |name: &str| {
            input[PLANES.len() * CELLS + SCALARS.iter().position(|&it| it == name).unwrap()]
        };
        assert_eq!(shown("OwnHeld"), cells(own), "swarm {swarm}");
        assert_eq!(shown("HostileHeld"), cells(&hostile), "swarm {swarm}");
        assert!(shown("OwnCutOff").is_empty(), "swarm {swarm}");
        assert!(
            shown("OwnObjective").is_empty(),
            "swarm {swarm} grows into its clear home flank {flank} with no Objective"
        );
        assert_eq!(
            (scalar("OwnRoot"), scalar("HostileRoot")),
            (0, 0),
            "the Root inputs are fed with zeros"
        );
        assert_eq!(scalar("OwnHeld"), scalar("HostileHeld"));
        assert!(scalar("OwnHeld") > 0);
    }
}

/// `count` on the scale of the observation's count scalars.
fn count_scale(count: u64) -> u8 {
    ((count as f32).ln_1p() / 200f32.ln_1p() * 255.0)
        .clamp(0.0, 255.0)
        .round() as u8
}

#[test]
fn each_swarm_observes_its_own_muster_cell_reserve_and_wave_as_agent_control_reports_them() {
    use top_down_2d_rts_prototype_nano_swarm::{
        agent_control::{AgentControlCorePlugin, parse_request_line},
        nanobot::{GrowingCells, Nanobot, NanobotType, Objectives, SwarmMember},
    };

    let latest = Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));
    let mut app = unfinished_match_app(Scenario::AiBattle, 1, model());
    app.insert_resource(DefaultController(ControllerKind::Driven))
        .insert_resource(BrushDriver::new(Recorder(latest.clone())));
    // Without Garrisons every Defender is in the Reserve and gathers in its
    // swarm's Muster Cell, and three gathered Defenders are a Wave.
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.combat.garrison_size = 0;
        tuning.combat.wave_min = 2;
    }
    let (control, plugin) = AgentControlCorePlugin::channel(8);
    app.add_plugins(plugin);
    app.finish();
    app.cleanup();
    app.update();
    let intruder = {
        let world = app.world_mut();
        let mut bots = world.query::<(Entity, &SwarmMember, &NanobotType, &Nanobot)>();
        bots.iter(world)
            .find(|(_, member, kind, _)| {
                member.0 == SwarmId::PLAYER && **kind == NanobotType::Defender
            })
            .map(|(entity, ..)| entity)
            .unwrap()
    };
    // Two hostile Defenders hold out in the player's growing flank: its
    // Objective, which its smaller Reserve gathers for and cannot yet attack.
    while app
        .world()
        .resource::<GrowingCells>()
        .get(SwarmId::PLAYER)
        .is_empty()
    {
        app.update();
    }
    let flank = app.world().resource::<GrowingCells>().get(SwarmId::PLAYER)[0];
    for offset in [Vec2::new(200.0, 200.0), Vec2::new(300.0, 300.0)] {
        common::spawn_stationary_defender_at(&mut app, cell_origin(flank) + offset, OPPONENT);
    }
    let homes = [PLAYER_CELL, OPPONENT_CELL];
    let mut compared = 0;
    let mut contested = 0;
    let mut gathered = 0;
    let mut out = 0;
    let state = |app: &mut App| {
        let response = control
            .submit(
                parse_request_line(br#"{"id":1,"method":"state.get","params":{"cell_limit":1}}"#)
                    .unwrap(),
            )
            .unwrap();
        // Served before the update's tick runs, from the state the last tick left.
        app.update();
        let state = response.recv().unwrap().result.unwrap();
        [0, 1].map(|swarm| {
            let ground = &state["swarms"][swarm]["ground"];
            serde_json::json!({
                "muster_cell": ground["muster_cell"],
                "objective": ground["objective"],
                "defenders": ground["defenders"],
            })
        })
    };
    for _ in 0..900 {
        // A player Defender standing in the opponent's Objective, or in a cell
        // it grows into while it has none, contests it.
        let objective = app
            .world()
            .resource::<Objectives>()
            .get(OPPONENT)
            .map(|objective| objective.cell)
            .or_else(|| {
                app.world()
                    .resource::<GrowingCells>()
                    .get(OPPONENT)
                    .first()
                    .copied()
            });
        if let Some(mut transform) = objective.and_then(|_| {
            app.world_mut()
                .get_entity_mut(intruder)
                .ok()
                .and_then(|entity| entity.into_mut::<Transform>())
        }) {
            transform.translation = cell_origin(objective.unwrap()).extend(0.0);
        }
        latest.lock().unwrap().clear();
        let before = state(&mut app);
        let decided = std::mem::take(&mut *latest.lock().unwrap());
        if decided.len() < 2 {
            continue;
        }
        // A decision sees the state part-way through its tick; compare it where
        // the tick left what agent control reports unchanged.
        let after = state(&mut app);
        if before != after {
            continue;
        }
        for (swarm, home) in homes.iter().enumerate() {
            let input = &decided[&(swarm as u32)];
            let reported = &after[swarm];
            let board = Board::for_home(cell_origin(*home));
            let plane = PLANES.iter().position(|&it| it == "OwnMuster").unwrap();
            let muster = (0..CELLS)
                .filter(|&index| input[plane * CELLS + index] > 0)
                .map(|index| board.cell(index))
                .map(|cell| serde_json::json!([cell.x, cell.y]))
                .collect::<Vec<_>>();
            let expected_muster = match &reported["muster_cell"] {
                serde_json::Value::Null => vec![],
                cell => vec![cell.clone()],
            };
            assert_eq!(muster, expected_muster, "swarm {swarm}");
            let scalar = |name: &str| {
                input[PLANES.len() * CELLS + SCALARS.iter().position(|&it| it == name).unwrap()]
            };
            let defenders = &reported["defenders"];
            for (name, field) in [
                ("OwnReserve", "reserve"),
                ("OwnGathered", "gathered"),
                ("OwnWaveReady", "wave_ready"),
                ("OwnWave", "wave"),
            ] {
                assert_eq!(
                    scalar(name),
                    count_scale(defenders[field].as_u64().unwrap()),
                    "swarm {swarm} {name}: {defenders}"
                );
            }
            let is_contested = reported["objective"]["contested"] == true;
            assert_eq!(scalar("OwnContested"), if is_contested { 255 } else { 0 });
            contested += usize::from(
                is_contested && swarm == 1 && defenders["wave_ready"].as_u64() > Some(0),
            );
            gathered += usize::from(defenders["gathered"].as_u64() > Some(0));
            out += usize::from(defenders["wave"].as_u64() > Some(0));
        }
        compared += 1;
    }
    assert!(compared >= 5, "{compared}");
    assert!(
        contested >= 1,
        "the opponent's Objective was contested and a Wave readied"
    );
    assert!(gathered >= 1, "a Reserve gathered in its Muster Cell");
    assert!(out >= 1, "a Wave set out");
}

#[test]
fn the_released_policy_decides_as_before_whatever_the_wave_inputs_show() {
    use rand::{SeedableRng, rngs::StdRng};

    let released = BrushModel::released();
    let inputs = &released.manifest().observation;
    let planes = ["OwnMuster"];
    let scalars = [
        "OwnContested",
        "OwnReserve",
        "OwnGathered",
        "OwnWaveReady",
        "OwnWave",
    ];
    for name in planes {
        assert!(!inputs.planes.iter().any(|it| it == name), "{name}");
    }
    for name in scalars {
        assert!(!inputs.scalars.iter().any(|it| it == name), "{name}");
    }
    let quiet = numbered_input(InputNames::ENCODED);
    let mut busy = quiet.clone();
    for name in planes {
        let plane = PLANES.iter().position(|&it| it == name).unwrap();
        busy[plane * CELLS..(plane + 1) * CELLS].fill(255);
    }
    for name in scalars {
        busy[PLANES.len() * CELLS + SCALARS.iter().position(|&it| it == name).unwrap()] = 255;
    }
    assert_ne!(quiet, busy);
    assert_eq!(released.read(&quiet), released.read(&busy));
    let mut edits = 0;
    for seed in 0..20 {
        let chosen = released.choose(&quiet, &mut StdRng::seed_from_u64(seed));
        edits += chosen.len();
        assert_eq!(
            chosen,
            released.choose(&busy, &mut StdRng::seed_from_u64(seed))
        );
    }
    assert!(edits > 0, "the decisions compared make edits");
}

#[test]
fn a_model_is_fed_its_inputs_in_its_manifests_order() {
    let (mut planes, mut scalars) = fixture_inputs();
    planes.reverse();
    scalars.rotate_left(1);
    let model = load_model(&planes, &scalars, InputNames::ENCODED).unwrap();
    let (read_planes, read_scalars) = read_values(&model, &numbered_input(InputNames::ENCODED));
    assert_eq!(read_planes, expected(&planes, PLANES, 1));
    assert_eq!(read_scalars, expected(&scalars, SCALARS, 101));
}

/// What a network reading `names` reads from [`numbered_input`]: each encoded
/// input's position plus `offset`, and zero for a retired one.
fn expected(names: &[String], encoded: &[&str], offset: u8) -> Vec<u8> {
    names
        .iter()
        .map(|name| match encoded.iter().position(|it| it == name) {
            Some(index) => index as u8 + offset,
            None => 0,
        })
        .collect()
}

#[test]
fn a_model_naming_a_retired_input_loads_and_reads_zeros_there() {
    // The fixture and the released policy name the Charger and Charge
    // inputs, which the game does not encode.
    let retired = |names: &[String], retired: &[&str]| {
        names
            .iter()
            .filter(|name| retired.contains(&name.as_str()))
            .count()
    };
    let (planes, scalars) = fixture_inputs();
    assert_eq!(retired(&planes, RETIRED_PLANES), 4);
    assert_eq!(retired(&scalars, RETIRED_SCALARS), 4);
    for name in RETIRED_PLANES {
        assert!(!PLANES.contains(name), "{name} is still encoded");
    }
    for name in RETIRED_SCALARS {
        assert!(!SCALARS.contains(name), "{name} is still encoded");
    }
    let input = numbered_input(InputNames::ENCODED);
    let model = load_model(&planes, &scalars, InputNames::ENCODED).unwrap();
    let (read_planes, read_scalars) = read_values(&model, &input);
    assert_eq!(read_planes, expected(&planes, PLANES, 1));
    assert_eq!(read_scalars, expected(&scalars, SCALARS, 101));

    let released = BrushModel::released();
    let inputs = &released.manifest().observation;
    assert_eq!(retired(&inputs.planes, RETIRED_PLANES), 4);
    let read = released.read(&input);
    let (board, scalar_values) = read.split_at(inputs.planes.len() * CELLS);
    let plane_values: Vec<u8> = board.chunks(CELLS).map(|plane| plane[0]).collect();
    assert_eq!(plane_values, expected(&inputs.planes, PLANES, 1));
    assert_eq!(scalar_values, expected(&inputs.scalars, SCALARS, 101));
}

#[test]
fn a_model_naming_an_input_the_game_neither_encodes_nor_retires_refuses_to_load() {
    let (planes, scalars) = fixture_inputs();
    let mut unknown_plane = planes.clone();
    unknown_plane[7] = "Moonlight".into();
    let mut unknown_scalar = scalars.clone();
    unknown_scalar[3] = "Tides".into();
    for (planes, scalars, name) in [
        (&unknown_plane, &scalars, "Moonlight"),
        (&planes, &unknown_scalar, "Tides"),
    ] {
        let error = load_model(planes, scalars, InputNames::ENCODED).unwrap_err();
        assert!(matches!(error, ModelError::UnknownInput { .. }), "{error}");
        assert!(error.to_string().contains(name), "{error}");
    }
}

#[test]
fn the_released_policy_plays_by_default() {
    let model = BrushModel::released();
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::AiBattle;
    app.insert_resource(selection)
        .insert_resource(SimulationSeed(1))
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1));
    app.finish();
    app.cleanup();
    app.update();
    let world = app.world_mut();
    let mut controllers = world.query::<&StrategicController>();
    let released = controllers
        .iter(world)
        .map(|controller| {
            controller
                .policy()
                .is_some_and(|it| Arc::ptr_eq(it, &model))
        })
        .collect::<Vec<_>>();
    assert_eq!(released, [true, true]);
    // Untrained on the held-ground rules, the released policy mostly waits.
    for _ in 0..600 {
        app.update();
    }
    let profiles = app.world().resource::<ControllerTelemetry>().profiles();
    assert!(
        profiles
            .values()
            .map(|profile| profile.intent_edits)
            .sum::<u64>()
            > 0,
        "{profiles:?}"
    );
}
