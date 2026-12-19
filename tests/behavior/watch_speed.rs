//! The speed of a watched session: fixed ticks for each one at 1x, and none
//! while paused. A played match has no speed.

use bevy::{prelude::*, time::TimeUpdateStrategy};
use top_down_2d_rts_prototype_nano_swarm::{
    Presentation, build_app_with_presentation, fixed_simulation_time,
    scenario_selection::{Scenario, ScenarioSelection},
    session_lifecycle::StartScenario,
    virtual_simulation_time,
    watch::{WATCH_SPEEDS, WatchPlugin, WatchSpeed, WatchedSession},
};

#[derive(Resource, Default)]
struct Ticks(u32);

/// An app whose frames each take as long as one fixed tick.
fn app(watched: bool) -> App {
    let mut app = App::new();
    app.add_plugins((bevy::time::TimePlugin, WatchPlugin))
        .insert_resource(fixed_simulation_time())
        .insert_resource(virtual_simulation_time())
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<Ticks>()
        .add_systems(FixedUpdate, |mut ticks: ResMut<Ticks>| ticks.0 += 1);
    if watched {
        app.insert_resource(WatchedSession);
    }
    for _ in 0..5 {
        app.update();
    }
    app
}

fn ticks_in(app: &mut App, frames: u32) -> u32 {
    let before = app.world().resource::<Ticks>().0;
    for _ in 0..frames {
        app.update();
    }
    app.world().resource::<Ticks>().0 - before
}

fn press(app: &mut App, key: KeyCode) {
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(key);
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.release(key);
    keys.clear();
}

#[test]
fn each_speed_runs_its_number_of_fixed_ticks_for_each_one_at_1x() {
    let mut app = app(true);
    for rate in WATCH_SPEEDS {
        assert!(app.world_mut().resource_mut::<WatchSpeed>().run_at(rate));
        app.update();
        assert_eq!(ticks_in(&mut app, 60), 60 * rate, "{rate}x");
    }
}

#[test]
fn a_paused_session_runs_no_tick_and_owes_none_when_it_goes_on() {
    let mut app = app(true);
    press(&mut app, KeyCode::Space);
    assert_eq!(ticks_in(&mut app, 60), 0);
    press(&mut app, KeyCode::Space);
    assert_eq!(ticks_in(&mut app, 60), 60);
}

#[test]
fn the_bracket_keys_change_the_speed_of_a_watched_session() {
    let mut app = app(true);
    press(&mut app, KeyCode::BracketRight);
    press(&mut app, KeyCode::BracketRight);
    assert_eq!(ticks_in(&mut app, 10), 40);
    press(&mut app, KeyCode::BracketLeft);
    assert_eq!(ticks_in(&mut app, 10), 20);
}

#[test]
fn in_a_played_match_the_keys_and_the_speed_do_nothing() {
    let mut app = app(false);
    for key in [KeyCode::BracketRight, KeyCode::Space] {
        press(&mut app, key);
        assert_eq!(*app.world().resource::<WatchSpeed>(), WatchSpeed::default());
    }
    app.world_mut().resource_mut::<WatchSpeed>().run_at(8);
    app.update();
    assert_eq!(ticks_in(&mut app, 10), 10);
}

#[test]
fn an_ai_battle_is_watched_and_the_match_played_after_it_starts_at_1x() {
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::AiBattle;
    app.insert_resource(selection)
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1));
    app.finish();
    app.cleanup();
    app.update();
    assert!(app.world().contains_resource::<WatchedSession>());
    app.world_mut().resource_mut::<WatchSpeed>().run_at(4);
    app.update();
    let ticks = |app: &App| {
        let time = app.world().resource::<Time<Fixed>>();
        (time.elapsed().as_nanos() / time.timestep().as_nanos()) as u64
    };
    let before = ticks(&app);
    app.update();
    assert_eq!(ticks(&app) - before, 4);

    app.world_mut()
        .write_message(StartScenario(Scenario::Standard));
    app.update();
    assert!(!app.world().contains_resource::<WatchedSession>());
    let clock = app.world().resource::<Time<Virtual>>();
    assert_eq!(clock.relative_speed(), 1.0);
    assert_eq!(clock.max_delta(), virtual_simulation_time().max_delta());
    let before = ticks(&app);
    app.update();
    assert_eq!(ticks(&app) - before, 1);
}

#[test]
fn agent_control_sets_the_speed_of_a_watched_session_and_of_no_other() {
    use top_down_2d_rts_prototype_nano_swarm::agent_control::{
        AgentControlCorePlugin, parse_request_line,
    };
    let ask = |watched: bool, speed: u32| {
        let mut app = app(watched);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let line = format!(r#"{{"id":1,"method":"watch.speed","params":{{"speed":{speed}}}}}"#);
        let reply = control
            .submit(parse_request_line(line.as_bytes()).unwrap())
            .unwrap();
        app.update();
        let response = reply.recv().unwrap();
        match response.error {
            Some(error) => error.code.to_string(),
            None => {
                let result = response.result.unwrap();
                format!("{} {}", result["speed"], result["paused"])
            }
        }
    };
    assert_eq!(ask(true, 8), "8 false");
    assert_eq!(ask(true, 0), "1 true");
    assert_eq!(ask(true, 3), "invalid_speed");
    assert_eq!(ask(false, 8), "session_not_watched");
}
