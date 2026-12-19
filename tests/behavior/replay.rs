//! A match recorded as it is played and played again from its file alone.

#[path = "../common/same_match.rs"]
mod harness;

use bevy::{camera::CameraProjection, prelude::*, time::TimeUpdateStrategy};
use harness::{
    Churn, MatchSpec, Mode, Order, Pacing, Render, Run, contact_match, two_armies_in_contact,
};
use std::{path::PathBuf, time::Duration};
use top_down_2d_rts_prototype_nano_swarm::{
    agent_control::{AgentCommand, AgentControlCorePlugin, AgentRequest, RequestId},
    ai::get_world_from_zone,
    ai_battle::AiBattleLayout,
    battle_statistics::BattleStatisticsConfig,
    claim::{ClaimAction, ClaimClass, ClaimGrid},
    fly_camera::FlyCamera2d,
    nanobot::{DefenderTargets, MatchOutcome, SwarmId},
    replay::{self, MatchRecorder, OrderSource, ReplayFile, ReplayPlayback, ReplaySettings},
    scenario_selection::Scenario,
    session::SessionRules,
    session_lifecycle::StartReplay,
    tuning::{Tuning, TuningStore},
    ui::{
        NanoswarmUiSetupPlugin,
        scenario_menu::{MenuAction, MenuRoot, ScenarioMenu, ScenarioMenuPlugin, SessionKind},
    },
    watch::{WatchSpeed, WatchedSession},
    zones::{BrushFeedback, StrongholdGesture, stronghold_gesture_system, zone_brush_system},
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
fn a_replay_watched_at_16x_with_pauses_and_speed_changes_agrees_and_stops_at_its_end() {
    let directory = Directory::new("watched");
    let spec = recorded_match();
    let mut recording = record(&directory, &spec);
    // No whole number of frames at any speed ends here.
    let end = TICKS + 7;
    recording.advance_to(end);
    let file = saved(&directory, &mut recording);

    let spec = MatchSpec {
        orders: Vec::new(),
        ..spec
    };
    let mut run = Run::start(Mode::reference(), &spec, |app| {
        app.insert_resource(TuningStore::new(directory.0.join("viewer.ron")));
        replay::install(app.world_mut(), file.clone());
    });
    let timestep = run.app().world().resource::<Time<Fixed>>().timestep();
    run.app()
        .insert_resource(TimeUpdateStrategy::ManualDuration(timestep));
    let mut most_ticks_a_frame = 0;
    for frame in 0..TICKS {
        let mut speed = run.app().world_mut().resource_mut::<WatchSpeed>();
        match frame % 24 {
            0 => assert!(speed.run_at(16)),
            12 => speed.slower(),
            15 => speed.pause(),
            19 => assert!(speed.run_at(2)),
            _ => {}
        }
        let before = run.ticks();
        run.app().update();
        let ticks = run.ticks() - before;
        most_ticks_a_frame = most_ticks_a_frame.max(ticks);
        // The speed set before a frame holds from the next one on.
        if (16..19).contains(&(frame % 24)) {
            assert_eq!(ticks, 0, "a paused replay stands still");
        }
    }

    assert!(
        most_ticks_a_frame > 4,
        "a frame ran at most {most_ticks_a_frame} ticks"
    );
    assert_every_checksum_matched(&mut run, &file);
    assert_eq!(run.ticks(), end, "no speed carries a replay past its end");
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
        let mut last = None;
        for turn in [290, 310, 905, TICKS] {
            recording.advance_to(turn);
            let file = last.insert(saved(&directory, &mut recording));
            assert_eq!(file.end_tick, turn);
            assert_eq!(
                file.checksums.last().unwrap().tick,
                turn,
                "a save adds a checksum at its own tick"
            );
        }
        let file = last.unwrap();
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
    assert!(ask(AgentCommand::WatchSpeed { speed: Some(8) }).ok);
    let status = ask(AgentCommand::ReplayStatus).result.unwrap();
    assert_eq!(status["speed"], 8);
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
        settings.save_by_itself = true;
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

/// Orders given while the match stands at the count it is saved at, as by a
/// player who pauses, orders and saves, are played and checked too.
#[test]
fn orders_given_at_the_very_end_are_applied_and_checked() {
    for end in [130, 180] {
        let directory = Directory::new("end");
        let mut recording = record(&directory, &recorded_match());
        recording.advance_to(end);
        for order in [
            Order::Claim(IVec2::new(1, 0)),
            Order::Tuning {
                key: "combat.base_attack".into(),
                value: 33.0,
            },
            Order::DefenderTarget(77),
        ] {
            harness::apply_order(recording.app().world_mut(), order);
        }
        recording
            .app()
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
        for _ in 0..5 {
            recording.app().update();
        }
        let file = saved(&directory, &mut recording);
        assert_eq!(file.end_tick, end);
        assert_eq!(file.orders.last().unwrap().tick, end);
        assert_eq!(file.checksums.last().unwrap().tick, end);

        let mut played = play(&directory, &file, recorded_match().setup);
        assert_every_checksum_matched(&mut played, &file);
        assert_eq!(
            played
                .app()
                .world()
                .resource::<DefenderTargets>()
                .get(SwarmId::PLAYER),
            Some(77)
        );

        let mut without_the_last = file;
        without_the_last.orders.pop();
        let mut played = play(&directory, &without_the_last, recorded_match().setup);
        assert_eq!(playback(&mut played).first_mismatch(), Some(end));
    }
}

#[test]
fn the_line_says_what_was_checked_refused_and_by_which_build() {
    let directory = Directory::new("line");
    let mut recording = record(&directory, &recorded_match());
    recording.advance_to(130);
    let mut file = saved(&directory, &mut recording);
    file.dirty_worktree = true;
    file.orders.push(replay::LoggedOrder {
        tick: 100,
        swarm: SwarmId::PLAYER,
        source: OrderSource::AgentControl,
        order: Order::CancelAttack(IVec2::ZERO),
    });
    let mut played = play(&directory, &file, recorded_match().setup);
    let line = playback(&mut played).line();
    for part in [
        "Replay ended: all 3/3 checksums matched",
        "1 recorded order was refused",
        "Recorded by a modified build",
    ] {
        assert!(line.contains(part), "{part:?} in {line:?}");
    }

    file.checksums.clear();
    let mut played = play(&directory, &file, recorded_match().setup);
    let line = playback(&mut played).line();
    assert!(line.contains("only 0/0 checksums compared"), "{line:?}");
}

fn files_in(directory: &std::path::Path) -> Vec<ReplayFile> {
    std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .map(|file| ReplayFile::load(&file.unwrap().path()).unwrap())
        .collect()
}

#[test]
fn a_match_left_unfinished_after_a_minute_is_saved_when_another_starts_or_the_game_quits() {
    for quits in [false, true] {
        for (ticks, files) in [(3599, 0), (3601, 1)] {
            let directory = Directory::new("unfinished");
            let replays = directory.0.join("replays");
            let mut run = record(&directory, &recorded_match());
            {
                let mut settings = run.app().world_mut().resource_mut::<ReplaySettings>();
                settings.directory = Some(replays.clone());
                settings.save_by_itself = true;
            }
            run.advance_to(ticks);
            if quits {
                run.app()
                    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO))
                    .world_mut()
                    .write_message(AppExit::Success);
                run.app().update();
                run.app().update();
            } else {
                run.restart(Vec::new());
            }
            let saved = files_in(&replays);
            assert_eq!(saved.len(), files, "quits: {quits}, after {ticks} ticks");
            for file in saved {
                assert_eq!(file.end_tick, ticks);
                assert_eq!(file.outcome, None);
                assert_eq!(file.orders.len(), recorded_match().orders.len());
            }
        }
    }
}

#[test]
fn starting_a_scenario_during_a_replay_leaves_it_and_records_the_new_match() {
    let directory = Directory::new("left");
    let mut spec = recorded_match();
    spec.seed = 7;
    let mut recording = record(&directory, &spec);
    recording.advance_to(200);
    let mut file = saved(&directory, &mut recording);
    file.tuning.combat.base_attack = 44.0;
    let viewer = directory.0.join("viewer.ron");
    let store = TuningStore::new(&viewer);
    let replays = directory.0.join("replays");
    let mut run = Run::start(
        Mode::reference(),
        &MatchSpec {
            seed: 3,
            orders: Vec::new(),
            ..spec
        },
        |app| {
            app.insert_resource(store)
                .insert_resource(Tuning::default());
            replay::install(app.world_mut(), file);
            let mut settings = app.world_mut().resource_mut::<ReplaySettings>();
            settings.directory = Some(replays.clone());
            settings.save_by_itself = true;
        },
    );
    run.advance_to(100);
    run.restart(vec![(30, Order::DefenderTarget(50))]);
    run.advance_to(130);

    assert!(files_in(&replays).is_empty(), "a replay is not recorded");
    let world = run.app().world();
    assert!(!world.contains_resource::<ReplayPlayback>());
    assert!(!world.contains_resource::<WatchedSession>());
    assert_eq!(
        world.resource::<SessionRules>().player_swarm,
        Some(SwarmId::PLAYER)
    );
    assert_eq!(world.resource::<BattleStatisticsConfig>().seed, 3);
    let recorded = world.resource::<MatchRecorder>().replay();
    assert_eq!(
        (recorded.seed, recorded.end_tick),
        (3, 130),
        "a match after a replay starts from what the process was launched with"
    );
    assert_eq!(recorded.tuning, Tuning::default());
    assert_eq!(recorded.orders.len(), 1);
}

/// The camera follows the tuning of the session in play, as after an edit.
#[test]
fn a_replays_tuning_reaches_the_camera_and_leaves_it_with_the_replay() {
    let directory = Directory::new("camera");
    let mut recording = record(&directory, &short_match());
    recording.advance_to(60);
    let mut file = saved(&directory, &mut recording);
    file.tuning.presentation.camera_max_speed = 123.0;
    file.orders.push(replay::LoggedOrder {
        tick: 50,
        swarm: SwarmId::PLAYER,
        source: OrderSource::Player,
        order: Order::Tuning {
            key: "presentation.camera_max_speed".into(),
            value: 456.0,
        },
    });
    let mut run = run_with_menu(&directory);
    let usual = run
        .app()
        .world()
        .resource::<Tuning>()
        .presentation
        .camera_max_speed;
    let camera = run
        .app()
        .world_mut()
        .spawn(FlyCamera2d {
            max_speed: usual,
            ..default()
        })
        .id();
    let speed = |run: &mut Run| {
        let camera = run.app().world().get::<FlyCamera2d>(camera);
        camera.unwrap().max_speed
    };
    run.app().world_mut().write_message(StartReplay(file));
    update_standing(&mut run);
    assert_eq!(speed(&mut run), 123.0);
    run.advance_to(60);
    assert_eq!(speed(&mut run), 456.0);
    run.restart(Vec::new());
    assert_eq!(speed(&mut run), usual);
}

const WINDOW: Vec2 = Vec2::new(1280.0, 720.0);

/// A match played with the simulated mouse and keys of the player.
#[test]
fn a_match_played_by_mouse_and_keys_plays_again_from_its_file() {
    let directory = Directory::new("by-hand");
    let spec = MatchSpec {
        seed: 3,
        setup: None,
        orders: Vec::new(),
    };
    let mut run = Run::start(Mode::reference(), &spec, |app| {
        app.add_plugins((
            bevy::asset::AssetPlugin::default(),
            bevy::diagnostic::FrameCountPlugin,
        ))
        .init_asset::<Font>()
        .init_asset::<Image>()
        .init_asset_loader::<bevy::text::FontLoader>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<BrushFeedback>()
        .add_plugins(NanoswarmUiSetupPlugin)
        .add_systems(
            PostUpdate,
            (stronghold_gesture_system, zone_brush_system).chain(),
        )
        .insert_resource(TuningStore::new(directory.0.join("balance.ron")))
        .world_mut()
        .resource_mut::<ReplaySettings>()
        .mark_every = 60;
    });
    let window = run
        .app()
        .world_mut()
        .spawn(Window {
            resolution: (WINDOW.x as u32, WINDOW.y as u32).into(),
            ..default()
        })
        .id();
    let home = get_world_from_zone(IVec2::ZERO);
    let mut camera = Camera::default();
    camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
        physical_size: WINDOW.as_uvec2(),
        scale_factor: 1.0,
    });
    let mut projection = OrthographicProjection::default_2d();
    projection.scale = 3.0;
    projection.update(WINDOW.x, WINDOW.y);
    camera.computed.clip_from_view = projection.get_clip_from_view();
    run.app().world_mut().spawn((
        Camera2d,
        camera,
        Transform::from_translation(home.extend(0.0)),
    ));
    let over = |run: &mut Run, cell: IVec2| {
        let offset = (get_world_from_zone(cell) - home) / 3.0;
        run.app()
            .world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .set_cursor_position(Some(WINDOW / 2.0 + Vec2::new(offset.x, -offset.y)));
    };
    let frames = |run: &mut Run, count: u64| {
        for _ in 0..count {
            let next = run.ticks() + 1;
            run.advance_to(next);
            let world = run.app().world_mut();
            world.resource_mut::<ButtonInput<KeyCode>>().clear();
            world.resource_mut::<ButtonInput<MouseButton>>().clear();
        }
    };
    let press = |run: &mut Run, button| {
        run.app()
            .world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(button)
    };
    let release = |run: &mut Run, button| {
        run.app()
            .world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(button)
    };

    frames(&mut run, 20);
    // A stroke of the brush east and back with the other button.
    for (button, cells) in [
        (MouseButton::Left, [IVec2::new(1, 0), IVec2::new(2, 0)]),
        (MouseButton::Right, [IVec2::new(2, 0), IVec2::new(2, 0)]),
    ] {
        over(&mut run, cells[0]);
        press(&mut run, button);
        frames(&mut run, 2);
        over(&mut run, cells[1]);
        frames(&mut run, 2);
        release(&mut run, button);
        frames(&mut run, 3);
    }
    // The Defender Target by key.
    run.app()
        .world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Equal);
    frames(&mut run, 2);
    // A Stronghold from the radial menu on the home cell.
    over(&mut run, IVec2::ZERO);
    press(&mut run, MouseButton::Left);
    frames(&mut run, 40);
    let menu = run
        .app()
        .world()
        .resource::<StrongholdGesture>()
        .menu
        .expect("the menu is open");
    run.app()
        .world_mut()
        .get_mut::<Window>(window)
        .unwrap()
        .set_cursor_position(Some(menu.center + Vec2::new(0.0, -79.0)));
    frames(&mut run, 2);
    release(&mut run, MouseButton::Left);
    frames(&mut run, 600);

    let file = saved(&directory, &mut run);
    let orders = file
        .orders
        .iter()
        .map(|order| order.order.clone())
        .collect::<Vec<_>>();
    assert!(
        file.orders
            .iter()
            .all(|order| order.source == OrderSource::Player)
    );
    assert_eq!(
        orders,
        [
            Order::Claim(IVec2::new(1, 0)),
            Order::Claim(IVec2::new(2, 0)),
            Order::Release(IVec2::new(2, 0)),
            Order::DefenderTarget(26),
            Order::Stronghold {
                cell: IVec2::ZERO,
                share: 5
            },
        ]
    );
    let mut played = play(&directory, &file, None);
    assert_every_checksum_matched(&mut played, &file);
}

/// A game with the Escape menu, whose replays are in `directory`.
fn run_with_menu(directory: &Directory) -> Run {
    let spec = MatchSpec {
        seed: 5,
        setup: None,
        orders: Vec::new(),
    };
    Run::start(Mode::reference(), &spec, |app| {
        app.init_resource::<ButtonInput<KeyCode>>()
            .add_plugins(ScenarioMenuPlugin)
            .insert_resource(TuningStore::new(directory.0.join("balance.ron")));
        let mut settings = app.world_mut().resource_mut::<ReplaySettings>();
        settings.directory = Some(directory.0.clone());
        settings.mark_every = 60;
    })
}

fn update_standing(run: &mut Run) {
    run.app()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    run.app().update();
}

fn toggle_menu(run: &mut Run) {
    run.app()
        .world_mut()
        .resource_mut::<ScenarioMenu>()
        .toggle();
    update_standing(run);
}

/// Press a button of the menu, which shows it, for one frame.
fn press_menu(run: &mut Run, action: MenuAction) {
    let world = run.app().world_mut();
    assert!(
        world
            .resource::<ScenarioMenu>()
            .offers(action, SessionKind::of(world)),
        "{action:?} is offered"
    );
    let button = world
        .query::<(Entity, &MenuAction)>()
        .iter(world)
        .find_map(|(entity, of)| (*of == action).then_some(entity))
        .unwrap();
    world.entity_mut(button).insert(Interaction::Pressed);
    update_standing(run);
    run.app()
        .world_mut()
        .entity_mut(button)
        .insert(Interaction::None);
}

/// The texts of the menu in view, top to bottom, a line for each button or label.
fn menu_lines(run: &mut Run) -> Vec<String> {
    fn collect(world: &World, entity: Entity, texts: &mut Vec<String>) {
        if world
            .get::<Node>(entity)
            .is_some_and(|node| node.display == Display::None)
        {
            return;
        }
        if let Some(text) = world.get::<Text>(entity) {
            texts.push(text.0.clone());
        }
        let Some(children) = world.get::<Children>(entity) else {
            return;
        };
        if world.get::<Button>(entity).is_some() {
            let mut cells = Vec::new();
            for child in children {
                collect(world, *child, &mut cells);
            }
            cells.retain(|cell| !cell.is_empty());
            texts.push(cells.join(" | "));
        } else {
            for child in children {
                collect(world, *child, texts);
            }
        }
    }
    let world = run.app().world_mut();
    let root = world
        .query_filtered::<Entity, With<MenuRoot>>()
        .single(world)
        .unwrap();
    let mut texts = Vec::new();
    collect(world, root, &mut texts);
    texts
}

/// Writes `text` as a replay last written `minutes` after a fixed time.
fn put_file(directory: &Directory, name: &str, minutes: u64, text: &str) {
    let path = directory.0.join(format!("{name}.nsreplay.json"));
    std::fs::write(&path, text).unwrap();
    std::fs::File::options()
        .append(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_750_000_000 + 60 * minutes))
        .unwrap();
}

fn short_match() -> MatchSpec {
    MatchSpec {
        seed: 9,
        setup: None,
        orders: vec![
            (20, Order::Claim(IVec2::new(1, 0))),
            (90, Order::DefenderTarget(30)),
        ],
    }
}

#[test]
fn the_menu_lists_the_saved_replays_newest_first_with_what_each_holds() {
    let source = Directory::new("list-source");
    let mut recording = record(&source, &short_match());
    recording.advance_to(100);
    let played = saved(&source, &mut recording);
    let directory = Directory::new("list");
    put_file(&directory, "oldest", 0, "{\"format\": 1");
    put_file(
        &directory,
        "won",
        1,
        &ReplayFile {
            code_revision: "abc".into(),
            end_tick: 25 * 3600 + 60,
            outcome: Some("victory".into()),
            ..played.clone()
        }
        .to_text(),
    );
    put_file(&directory, "later-format", 2, "{\"format\": 9}");
    put_file(
        &directory,
        "battle",
        3,
        &ReplayFile {
            scenario: Scenario::AiBattle,
            layout: AiBattleLayout::Flanks,
            controllers: vec![played.controllers[1].clone(), played.controllers[1].clone()],
            outcome: Some("swarm_1_wins".into()),
            ..played.clone()
        }
        .to_text(),
    );
    put_file(&directory, "newest", 4, &played.to_text());
    std::fs::write(directory.0.join("notes.txt"), "no replay").unwrap();

    let mut run = run_with_menu(&directory);
    toggle_menu(&mut run);
    press_menu(&mut run, MenuAction::WatchReplays);

    let lines = menu_lines(&mut run);
    assert_eq!(&lines[..2], ["Watch replay", "1 to 5 of 5, newest first"]);
    for (line, parts) in lines[2..7].iter().zip([
        &[
            "Standard | 0:01 | Player vs Expand plan | unfinished",
            "newest",
        ][..],
        &[
            "AI Battle, Flanks | 0:01 | Expand plan vs Expand plan | swarm 1 wins",
            "battle",
        ],
        &[
            "cannot be played: replay format 9 is not supported",
            "later-format",
        ],
        &["25:01 | Player vs Expand plan | victory | another build | won"],
        &["cannot be played: not a replay", "oldest"],
    ]) {
        for part in parts {
            assert!(line.contains(part), "{part:?} in {line:?}");
        }
    }
    assert!(!lines[2].contains("another build"), "{:?}", lines[2]);
    assert_eq!(lines[7..], ["Back"]);
    let world = run.app().world();
    let menu = world.resource::<ScenarioMenu>();
    let offered = (0..6)
        .filter(|row| menu.offers(MenuAction::Replay(*row), SessionKind::of(world)))
        .collect::<Vec<_>>();
    assert_eq!(offered, [0, 1, 3], "a broken file cannot be chosen");

    press_menu(&mut run, MenuAction::Back);
    assert!(menu_lines(&mut run).contains(&"Start selected scenario".to_string()));
}

#[test]
fn the_list_of_replays_turns_its_pages_and_holds_an_extra_directory() {
    let directory = Directory::new("pages");
    let extra = Directory::new("pages-extra");
    for index in 0..13 {
        put_file(&directory, &format!("file-{index}"), 2 * index, "{}");
    }
    put_file(&extra, "elsewhere", 23, "{}");
    let mut run = run_with_menu(&directory);
    run.app()
        .world_mut()
        .resource_mut::<ReplaySettings>()
        .extra_directory = Some(extra.0.clone());
    toggle_menu(&mut run);
    press_menu(&mut run, MenuAction::WatchReplays);
    let lines = menu_lines(&mut run);
    assert_eq!(lines[1], "1 to 10 of 14, newest first");
    assert!(lines[2].ends_with("file-12"), "{lines:?}");
    assert!(lines[3].ends_with("elsewhere"), "{lines:?}");
    assert_eq!(lines[12..], ["Back", "Older"]);

    press_menu(&mut run, MenuAction::OlderReplays);
    let lines = menu_lines(&mut run);
    assert_eq!(lines[1], "11 to 14 of 14, newest first");
    assert!(lines[5].ends_with("file-0"), "{lines:?}");
    assert_eq!(lines[6..], ["Back", "Newer"]);

    press_menu(&mut run, MenuAction::NewerReplays);
    assert_eq!(menu_lines(&mut run)[1], "1 to 10 of 14, newest first");
}

#[test]
fn choosing_a_row_leaves_the_session_and_plays_that_file() {
    let directory = Directory::new("choose");
    let mut recording = record(&directory, &short_match());
    recording.advance_to(400);
    let file = saved(&directory, &mut recording);
    let mut run = run_with_menu(&directory);
    run.advance_to(50);
    toggle_menu(&mut run);
    press_menu(&mut run, MenuAction::WatchReplays);
    press_menu(&mut run, MenuAction::Replay(0));

    assert!(!run.app().world().resource::<ScenarioMenu>().open);
    assert!(run.app().world().contains_resource::<WatchedSession>());
    assert_eq!(run.ticks(), 0, "the recorded match starts afresh");
    run.advance_to(file.end_tick);
    assert_every_checksum_matched(&mut run, &file);
}

#[test]
fn a_replay_that_went_away_is_named_in_the_menu_and_the_session_stays() {
    let directory = Directory::new("gone");
    let mut recording = record(&directory, &short_match());
    recording.advance_to(60);
    saved(&directory, &mut recording);
    let mut run = run_with_menu(&directory);
    run.advance_to(10);
    toggle_menu(&mut run);
    press_menu(&mut run, MenuAction::WatchReplays);
    std::fs::remove_file(directory.0.join("match.nsreplay.json")).unwrap();
    press_menu(&mut run, MenuAction::Replay(0));
    assert!(
        menu_lines(&mut run)
            .iter()
            .any(|line| line.contains("cannot read") && line.contains("match.nsreplay.json"))
    );
    assert!(!run.app().world().contains_resource::<ReplayPlayback>());
    assert_eq!(run.ticks(), 10);
}

#[test]
fn save_replay_in_the_menu_writes_the_match_and_names_the_file_or_the_error() {
    let directory = Directory::new("menu-save");
    let mut run = run_with_menu(&directory);
    toggle_menu(&mut run);
    press_menu(&mut run, MenuAction::SaveReplay);
    assert!(
        menu_lines(&mut run)
            .iter()
            .any(|line| line.contains("the match has not begun yet"))
    );
    toggle_menu(&mut run);
    run.advance_to(130);
    toggle_menu(&mut run);
    press_menu(&mut run, MenuAction::SaveReplay);
    let notice = menu_lines(&mut run)
        .into_iter()
        .find(|line| line.starts_with("Replay saved to "))
        .expect("the menu names the file");
    let path = PathBuf::from(notice.strip_prefix("Replay saved to ").unwrap());
    assert_eq!(path.parent(), Some(directory.0.as_path()));
    assert_eq!(ReplayFile::load(&path).unwrap().end_tick, 130);

    // The list holds it at once.
    press_menu(&mut run, MenuAction::WatchReplays);
    assert!(menu_lines(&mut run)[2].contains("Player vs Expand plan"));
    press_menu(&mut run, MenuAction::Back);
    assert!(
        !menu_lines(&mut run)
            .iter()
            .any(|line| line.starts_with("Replay saved")),
        "a notice goes with the next action"
    );

    let blocked = directory.0.join("a-file");
    std::fs::write(&blocked, "").unwrap();
    run.app()
        .world_mut()
        .resource_mut::<ReplaySettings>()
        .directory = Some(blocked);
    press_menu(&mut run, MenuAction::SaveReplay);
    assert!(
        menu_lines(&mut run)
            .iter()
            .any(|line| line.starts_with("The replay is not saved: cannot write"))
    );
}

#[test]
fn an_ended_replay_says_how_to_go_on_and_watch_again_restarts_the_same_file() {
    let directory = Directory::new("again");
    let mut recording = record(&directory, &short_match());
    recording.advance_to(400);
    let file = saved(&directory, &mut recording);
    let mut run = run_with_menu(&directory);
    toggle_menu(&mut run);
    let offers = |run: &mut Run, action| {
        let world = run.app().world();
        world
            .resource::<ScenarioMenu>()
            .offers(action, SessionKind::of(world))
    };
    assert!(!offers(&mut run, MenuAction::WatchAgain));
    press_menu(&mut run, MenuAction::WatchReplays);
    press_menu(&mut run, MenuAction::Replay(0));
    assert!(!playback(&mut run).line().contains("Escape"));
    for _ in 0..2 {
        run.advance_to(file.end_tick);
        assert_every_checksum_matched(&mut run, &file);
        assert!(
            playback(&mut run)
                .line()
                .contains("Press Escape for the menu")
        );
        toggle_menu(&mut run);
        assert_eq!(menu_lines(&mut run)[0], "Replay ended");
        assert!(
            !offers(&mut run, MenuAction::SaveReplay),
            "a replay is not saved again"
        );
        press_menu(&mut run, MenuAction::WatchAgain);
        assert!(!run.app().world().resource::<ScenarioMenu>().open);
        assert_eq!(run.ticks(), 0);
        assert!(!playback(&mut run).ended());
    }
}
