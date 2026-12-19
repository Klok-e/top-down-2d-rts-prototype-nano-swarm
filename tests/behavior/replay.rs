//! A match recorded as it is played and played again from its file alone.

#[path = "../common/same_match.rs"]
mod harness;

use bevy::prelude::*;
use harness::{
    Churn, MatchSpec, Mode, Order, Pacing, Render, Run, contact_match, two_armies_in_contact,
};
use std::path::PathBuf;
use top_down_2d_rts_prototype_nano_swarm::{
    agent_control::{AgentCommand, AgentControlCorePlugin, AgentRequest, RequestId},
    claim::{ClaimAction, ClaimClass, ClaimGrid},
    nanobot::{DefenderTargets, MatchOutcome, SwarmId},
    replay::{self, MatchRecorder, OrderSource, ReplayFile, ReplayPlayback, ReplaySettings},
    session::SessionRules,
    tuning::{Tuning, TuningStore},
};

const TICKS: u64 = 1500;

struct Directory(PathBuf);

impl Directory {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!(".tmp/replay-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The contact match with an order of every kind.
fn recorded_match() -> MatchSpec {
    let mut spec = contact_match();
    let home = IVec2::ZERO;
    spec.orders.extend([
        (
            90,
            Order::Stronghold {
                cell: home,
                share: 50,
            },
        ),
        (
            150,
            Order::Tuning {
                key: "combat.base_attack".into(),
                value: 31.0,
            },
        ),
        (200, Order::Release(IVec2::new(0, 1))),
        (700, Order::ClearStronghold(home)),
    ]);
    spec
}

/// Records `spec` in a simulation whose tuning edits go to `directory`.
fn record(directory: &Directory, spec: &MatchSpec) -> Run {
    Run::start(Mode::reference(), spec, |app| {
        app.insert_resource(TuningStore::new(directory.0.join("balance.ron")))
            .world_mut()
            .resource_mut::<ReplaySettings>()
            .mark_every = 60;
    })
}

/// Saves the match `run` recorded and reads the file back.
fn saved(directory: &Directory, run: &mut Run) -> ReplayFile {
    let path = directory.0.join("match.nsreplay.json");
    let before = run.checksum();
    let saved = replay::save(run.app().world_mut(), Some(path.clone())).unwrap();
    assert_eq!(saved.path, path);
    assert_eq!(
        run.checksum(),
        before,
        "saving changes nothing in the match"
    );
    ReplayFile::load(&path).unwrap()
}

/// Plays `file` to its end in frames of other lengths than it was recorded in.
fn play(directory: &Directory, file: &ReplayFile, setup: Option<fn(&mut World)>) -> Run {
    let mode = Mode::new(
        "playback",
        Pacing::Irregular(17),
        Churn::Entities(3),
        Render::Off,
    );
    let spec = MatchSpec {
        seed: 0,
        setup,
        orders: Vec::new(),
    };
    let balance = directory.0.join("balance-of-the-viewer.ron");
    let mut run = Run::start(mode, &spec, |app| {
        app.insert_resource(TuningStore::new(balance.clone()));
        replay::install(app.world_mut(), file.clone());
    });
    run.advance_to(file.end_tick);
    assert!(!balance.exists(), "a replay's tuning is not the viewer's");
    run
}

fn playback(run: &mut Run) -> &ReplayPlayback {
    run.app().world().resource::<ReplayPlayback>()
}

fn assert_every_checksum_matched(run: &mut Run, file: &ReplayFile) {
    let playback = playback(run);
    assert_eq!(playback.first_mismatch(), None);
    assert_eq!(playback.checksums_compared(), file.checksums.len());
    assert_eq!(playback.refused_orders(), 0);
    assert!(playback.ended());
}

#[test]
fn a_match_played_from_its_file_agrees_at_every_checksum_and_stops_at_its_end() {
    let directory = Directory::new("agrees");
    let spec = recorded_match();
    let mut recording = record(&directory, &spec);
    recording.advance_to(TICKS);
    let file = saved(&directory, &mut recording);
    assert_eq!(file.end_tick, TICKS);
    assert_eq!(file.checksums.len() as u64, TICKS / 60);
    assert_eq!(
        file.orders.len(),
        spec.orders.len(),
        "every order was accepted and logged"
    );
    assert_eq!(
        file.tuning.combat.base_attack,
        Tuning::default().combat.base_attack
    );

    let mut played = play(&directory, &file, spec.setup);
    assert_every_checksum_matched(&mut played, &file);
    for _ in 0..5 {
        played.app().update();
    }
    assert_eq!(played.ticks(), TICKS, "the match stands still at its end");
}

#[test]
fn an_altered_order_diverges_at_the_first_checksum_after_it() {
    let directory = Directory::new("altered");
    let spec = recorded_match();
    let mut recording = record(&directory, &spec);
    recording.advance_to(600);
    let mut file = saved(&directory, &mut recording);
    let claim = file
        .orders
        .iter_mut()
        .find(|order| matches!(order.order, Order::Claim(_)))
        .unwrap();
    let tick = claim.tick;
    claim.order = Order::Claim(IVec2::new(3, 0));
    let expected = file
        .checksums
        .iter()
        .find(|mark| mark.tick > tick)
        .unwrap()
        .tick;

    let mut played = play(&directory, &file, spec.setup);

    assert_eq!(playback(&mut played).first_mismatch(), Some(expected));
    assert!(playback(&mut played).line().contains("DIVERGED"));
}

/// The play kit restarts the match from the menu before its first turn and
/// saves to one path after every turn.
#[test]
fn a_match_recorded_after_another_in_the_same_process_and_saved_again_and_again_plays_the_same() {
    for first_session in [5, 900] {
        let directory = Directory::new("second-session");
        let mut recording = record(&directory, &recorded_match());
        recording.advance_to(first_session);
        recording.restart(vec![
            (0, Order::Claim(IVec2::new(1, 0))),
            (300, Order::DefenderTarget(24)),
        ]);
        let mut file = saved(&directory, &mut recording);
        for turn in [290, 310, 905, TICKS] {
            recording.advance_to(turn);
            file = saved(&directory, &mut recording);
            assert_eq!(file.end_tick, turn);
            assert_eq!(
                file.checksums.last().unwrap().tick,
                turn,
                "a save adds a checksum at its own tick"
            );
        }
        assert_eq!(
            file.orders.len(),
            2,
            "the log starts again with the session"
        );

        let mut played = play(&directory, &file, None);

        assert_every_checksum_matched(&mut played, &file);
    }
}

#[test]
fn a_replay_refuses_every_order_of_agent_control_and_answers_the_rest() {
    let directory = Directory::new("refused");
    let mut recording = record(&directory, &recorded_match());
    recording.advance_to(60);
    let file = saved(&directory, &mut recording);
    let (control, plugin) = AgentControlCorePlugin::channel(4);
    let spec = MatchSpec {
        seed: 0,
        setup: Some(two_armies_in_contact),
        orders: Vec::new(),
    };
    let mut run = Run::start(Mode::reference(), &spec, |app| {
        app.add_plugins(plugin);
        replay::install(app.world_mut(), file.clone());
    });
    let mut ask = |command: AgentCommand| {
        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(1),
                command,
            })
            .unwrap();
        run.app().update();
        response.try_recv().unwrap()
    };
    let (swarm, cell, target) = (0, IVec2::ZERO, IVec2::ONE);
    let claim = |action| AgentCommand::ClaimEdit {
        action,
        x: 1,
        y: 0,
        swarm,
    };
    for order in [
        claim(ClaimAction::Claim),
        claim(ClaimAction::Release),
        AgentCommand::ArmyTarget { swarm, count: 5 },
        AgentCommand::StrongholdSet {
            swarm,
            cell,
            share: 20,
        },
        AgentCommand::StrongholdClear { swarm, cell },
        AgentCommand::AttackOrder {
            swarm,
            from: cell,
            target,
        },
        AgentCommand::AttackCancel { swarm, target },
        AgentCommand::TuningSet {
            key: "combat.base_attack".into(),
            value: 1.0,
        },
        AgentCommand::ReplaySave { path: None },
    ] {
        let response = ask(order.clone());
        assert_eq!(
            response.error.map(|error| error.code).as_deref(),
            Some("replay_playing"),
            "{order:?}"
        );
    }
    let status = ask(AgentCommand::ReplayStatus).result.unwrap();
    assert_eq!(status["state"], "playing");
    assert_eq!(status["end_tick"], 60);
    assert_eq!(status["first_mismatch"], serde_json::Value::Null);
    assert!(ask(AgentCommand::StateChecksum).ok);
    // The player's brush, gestures, pills and keys act for the session's player swarm.
    assert_eq!(
        run.app().world().resource::<SessionRules>().player_swarm,
        None
    );
}

/// Claiming a cell the swarm already claims by itself changes no owner, yet
/// makes the claim the player's: the log must hold it.
#[test]
fn an_order_is_logged_with_its_tick_and_source_even_when_the_claim_was_already_there() {
    let directory = Directory::new("logged");
    let spec = MatchSpec {
        seed: 0,
        setup: None,
        orders: Vec::new(),
    };
    let mut run = record(&directory, &spec);
    run.advance_to(10);
    let cell = IVec2::new(1, 0);
    let world = run.app().world_mut();
    world
        .resource_mut::<ClaimGrid>()
        .claim_as(cell, SwarmId::PLAYER, ClaimClass::Automatic);
    let changed = replay::give_order(
        world,
        SwarmId::PLAYER,
        OrderSource::AgentControl,
        Order::Claim(cell),
    );
    assert_eq!(changed, Ok(false));
    assert_eq!(
        world
            .resource::<ClaimGrid>()
            .claim_class(SwarmId::PLAYER, cell),
        Some(ClaimClass::Controller)
    );
    replay::give_order(
        world,
        SwarmId::PLAYER,
        OrderSource::Player,
        Order::DefenderTarget(30),
    )
    .unwrap();
    assert!(
        !world
            .resource::<DefenderTargets>()
            .is_driven(SwarmId::PLAYER),
        "the player's keys are no outside driver"
    );
    let refused = replay::give_order(
        world,
        SwarmId::PLAYER,
        OrderSource::Player,
        Order::CancelAttack(cell),
    );
    assert_eq!(refused.unwrap_err().0, "no_attack");
    let logged = world
        .resource::<MatchRecorder>()
        .replay()
        .orders
        .iter()
        .map(|order| (order.tick, order.source, order.order.clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        logged,
        [
            (10, OrderSource::AgentControl, Order::Claim(cell)),
            (10, OrderSource::Player, Order::DefenderTarget(30)),
        ]
    );
}

#[test]
fn a_match_that_ends_is_saved_once_with_its_outcome_and_recorded_no_further() {
    let directory = Directory::new("outcome");
    let spec = MatchSpec {
        seed: 0,
        setup: None,
        orders: vec![
            (40, Order::DefenderTarget(20)),
            (80, Order::DefenderTarget(90)),
        ],
    };
    let mut run = record(&directory, &spec);
    let replays = directory.0.join("replays");
    {
        let mut settings = run.app().world_mut().resource_mut::<ReplaySettings>();
        settings.directory = Some(replays.clone());
        settings.save_at_outcome = true;
    }
    run.advance_to(70);
    run.app()
        .world_mut()
        .insert_resource(MatchOutcome::Winner(SwarmId::PLAYER));
    run.advance_to(130);

    let files = std::fs::read_dir(&replays)
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect::<Vec<_>>();
    let [path] = &files[..] else {
        panic!("one match, one file: {files:?}");
    };
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(name.ends_with("-standard.nsreplay.json"), "{name}");
    let file = ReplayFile::load(path).unwrap();
    assert_eq!(file.outcome.as_deref(), Some("victory"));
    assert_eq!(file.end_tick, 71);
    assert_eq!(file.checksums.last().unwrap().tick, 71);
    assert_eq!(file.orders.len(), 1);
    assert_eq!(
        saved(&directory, &mut run),
        file,
        "nothing is recorded after it"
    );
}
