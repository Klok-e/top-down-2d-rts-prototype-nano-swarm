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
    brush_policy::{BrushModel, EDITS_PER_DECISION, SCHEMA_VERSION, gameplay_balance},
    build_app_with_presentation,
    intent::{IntentGrid, IntentKind},
    nanobot::{MatchOutcome, SwarmId},
    reachability::SwarmReachabilityMap,
    scenario_selection::{Scenario, ScenarioSelection},
    session::SimulationSeed,
    session_lifecycle::StartScenario,
    strategic_runtime::{
        ControllerKind, ControllerTelemetry, DefaultController, StrategicController,
    },
    tuning::{Tuning, TuningStore},
};

const OPPONENT: SwarmId = SwarmId(1);

/// A small untrained network, stamped as trained on the default balance.
fn model() -> Arc<BrushModel> {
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
        "schema": SCHEMA_VERSION,
        "balance": gameplay_balance(&Tuning::default()),
    });
    fs::write(path.with_extension("json"), manifest.to_string()).unwrap();
    let model = BrushModel::load(&path).unwrap();
    fs::remove_dir_all(directory).unwrap();
    Arc::new(model)
}

fn match_app(scenario: Scenario, seed: u64, model: Arc<BrushModel>) -> App {
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = scenario;
    app.insert_resource(selection)
        .insert_resource(Tuning::default())
        .insert_resource(SimulationSeed(seed))
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
        .insert_resource(DefaultController(ControllerKind::Policy(model)));
    // Cleanup without a runner: the test updates the app itself.
    app.finish();
    app.cleanup();
    app
}

type Paint = BTreeSet<(i32, i32, usize)>;

fn paint(app: &App, swarm: SwarmId) -> Paint {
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
fn a_policy_edits_only_its_own_intent_within_the_cap_and_on_reachable_ground() {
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
        assert!(changed.len() <= EDITS_PER_DECISION);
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
fn the_released_policy_plays_by_default_on_the_shipped_balance() {
    let model = BrushModel::released();
    let (_, tuning) = TuningStore::load(TuningStore::default_path()).unwrap();
    // The released policy was trained before radius charging (ADR 0055); it
    // keeps playing, and the game reports the balance mismatch.
    assert!(!model.matches_balance(&tuning));

    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::AiBattle;
    app.insert_resource(selection)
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
}
