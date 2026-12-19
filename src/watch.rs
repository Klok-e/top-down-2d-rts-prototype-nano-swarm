//! Watching a match: how fast its simulation runs, and what its clock shows.
//!
//! A session is watched while [`WatchedSession`] exists. Its speed is a whole
//! number of fixed ticks for each one a match runs at 1x, so it changes when
//! ticks run and never what they do. Where the machine cannot keep up, a frame
//! runs the ticks that fit [`FRAME_BUDGET`], so the match slows evenly while the
//! camera keeps moving.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use bevy::{
    app::{RunFixedMainLoop, RunFixedMainLoopSystems},
    prelude::*,
    time::Real,
};

use crate::{
    MAX_SIMULATION_STEPS_PER_FRAME,
    ui::{scenario_menu::ScenarioMenu, tuning_panel::TuningEditor},
    virtual_simulation_time,
};

/// Marks a session nobody plays: an AI Battle or a replay. Inserted when such a
/// session starts; the next session start removes it.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct WatchedSession;

/// The length of the match being watched, in fixed ticks, when it is known
/// beforehand, as a replay's is: the clock shows it after the time. The next
/// session start removes it.
#[derive(Resource, Debug, Clone, Copy)]
pub struct MatchLength(pub u64);

/// The speeds a watched session runs at, slowest first.
pub const WATCH_SPEEDS: [u32; 5] = [1, 2, 4, 8, 16];

/// The speed a watched session is asked to run at. It does nothing in a played
/// match, and every session starts at 1x.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchSpeed {
    rate: u32,
    paused: bool,
}

impl Default for WatchSpeed {
    fn default() -> Self {
        Self {
            rate: WATCH_SPEEDS[0],
            paused: false,
        }
    }
}

impl WatchSpeed {
    /// The speed, one of [`WATCH_SPEEDS`], that runs while not paused.
    pub fn rate(self) -> u32 {
        self.rate
    }

    pub fn is_paused(self) -> bool {
        self.paused
    }

    /// Run at `rate`. Returns whether it is one of [`WATCH_SPEEDS`]; nothing
    /// changes otherwise.
    pub fn run_at(&mut self, rate: u32) -> bool {
        let known = WATCH_SPEEDS.contains(&rate);
        if known {
            *self = Self {
                rate,
                paused: false,
            };
        }
        known
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
    }

    /// One speed up, or on from a pause at the speed it had.
    pub fn faster(&mut self) {
        self.step(1);
    }

    /// One speed down, or on from a pause at the speed it had.
    pub fn slower(&mut self) {
        self.step(-1);
    }

    fn step(&mut self, by: isize) {
        if std::mem::take(&mut self.paused) {
            return;
        }
        let at = WATCH_SPEEDS
            .iter()
            .position(|rate| *rate == self.rate)
            .and_then(|at| at.checked_add_signed(by));
        if let Some(rate) = at.and_then(|at| WATCH_SPEEDS.get(at)) {
            self.rate = *rate;
        }
    }
}

/// Wall-clock time a frame's fixed ticks may take together when the machine
/// cannot keep up with the speed asked for: the view still redraws about
/// twenty-five times a second.
const FRAME_BUDGET: Duration = Duration::from_millis(33);

/// The wall-clock cost of a fixed tick, averaged over the latest frames.
#[derive(Resource, Default)]
struct TickCost {
    loop_started: Option<(Instant, Duration)>,
    seconds: Option<f64>,
}

impl TickCost {
    /// Fixed ticks a frame may run at `rate`: as many as the budget holds, at
    /// least what every match is allowed, and no more than that at each step of
    /// the speed.
    fn ticks_a_frame(&self, rate: u32) -> u32 {
        let most = MAX_SIMULATION_STEPS_PER_FRAME * rate;
        self.seconds.map_or(most, |seconds| {
            ((FRAME_BUDGET.as_secs_f64() / seconds.max(1e-9)) as u32)
                .clamp(MAX_SIMULATION_STEPS_PER_FRAME, most)
        })
    }
}

/// The speed the latest second of a watched session reached.
#[derive(Resource, Default, Debug)]
pub struct ReachedSpeed {
    /// Real and simulated time at the end of each frame of that second.
    frames: VecDeque<(Duration, Duration)>,
}

const MEASURED_OVER: Duration = Duration::from_secs(1);
/// A speed within this share of the one asked for counts as reached.
const KEEPS_UP: f64 = 0.9;

impl ReachedSpeed {
    fn record(&mut self, real: Duration, simulated: Duration) {
        if self.frames.back().is_some_and(|last| last.1 > simulated) {
            self.frames.clear();
        }
        self.frames.push_back((real, simulated));
        while self
            .frames
            .get(1)
            .is_some_and(|frame| real - frame.0 >= MEASURED_OVER)
        {
            self.frames.pop_front();
        }
    }

    /// Simulated seconds for each real one over the last second, once a second
    /// has passed at the speed asked for.
    pub fn get(&self) -> Option<f64> {
        let (first, last) = (self.frames.front()?, self.frames.back()?);
        let real = last.0 - first.0;
        (real >= MEASURED_OVER).then(|| (last.1 - first.1).as_secs_f64() / real.as_secs_f64())
    }
}

/// Match time as minutes and seconds.
pub(crate) fn minutes_text(time: Duration) -> String {
    format!("{}:{:02}", time.as_secs() / 60, time.as_secs() % 60)
}

/// What the match clock reads at `time` of a match of `length`, in a session
/// watched at the given speed, which has reached the given one.
pub fn clock_text(
    time: Duration,
    length: Option<Duration>,
    watched: Option<(WatchSpeed, Option<f64>)>,
) -> String {
    let mut text = minutes_text(time);
    if let Some(length) = length {
        text.push_str(&format!(" / {}", minutes_text(length)));
    }
    let Some((speed, reached)) = watched else {
        return text;
    };
    if speed.is_paused() {
        text.push_str("  paused");
        return text;
    }
    text.push_str(&format!("  {}x", speed.rate()));
    if let Some(reached) = reached.filter(|it| *it < KEEPS_UP * f64::from(speed.rate())) {
        text.push_str(&format!(" ({reached:.1}x)"));
    }
    text
}

pub struct WatchPlugin;

impl Plugin for WatchPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WatchSpeed>()
            .init_resource::<TickCost>()
            .init_resource::<ReachedSpeed>()
            .add_systems(
                RunFixedMainLoop,
                (
                    start_tick_cost.in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop),
                    measure_tick_cost.in_set(RunFixedMainLoopSystems::AfterFixedMainLoop),
                ),
            )
            .add_systems(
                Update,
                watch_keys.run_if(
                    resource_exists::<WatchedSession>.and(resource_exists::<ButtonInput<KeyCode>>),
                ),
            )
            .add_systems(
                Last,
                (apply_watch_speed, measure_reached_speed)
                    .chain()
                    .run_if(resource_exists::<WatchedSession>),
            );
    }
}

/// End the watching of the session that is being replaced: the next one starts
/// as a played match does, at 1x with the ordinary catch-up.
pub(crate) fn end_session(world: &mut World) {
    world.remove_resource::<MatchLength>();
    if world.remove_resource::<WatchedSession>().is_some() {
        world.insert_resource(WatchSpeed::default());
        world.insert_resource(ReachedSpeed::default());
        world
            .resource_mut::<Time<Virtual>>()
            .set_max_delta(virtual_simulation_time().max_delta());
    }
}

/// Space pauses and resumes; `[` and `]` slow down and speed up. The keys do
/// nothing while a text field of the tuning panel has them or the menu is open.
fn watch_keys(
    keys: Res<ButtonInput<KeyCode>>,
    editor: Option<Res<TuningEditor>>,
    menu: Option<Res<ScenarioMenu>>,
    mut speed: ResMut<WatchSpeed>,
) {
    if editor.is_some_and(|editor| editor.keyboard_captured())
        || menu.is_some_and(|menu| menu.blocks_world_input)
    {
        return;
    }
    if keys.just_pressed(KeyCode::Space) {
        speed.toggle_pause();
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        speed.slower();
    }
    if keys.just_pressed(KeyCode::BracketRight) {
        speed.faster();
    }
}

fn start_tick_cost(time: Res<Time<Fixed>>, mut cost: ResMut<TickCost>) {
    cost.loop_started = Some((Instant::now(), time.elapsed()));
}

fn measure_tick_cost(time: Res<Time<Fixed>>, mut cost: ResMut<TickCost>) {
    let Some((started, from)) = cost.loop_started.take() else {
        return;
    };
    let ticks = time.elapsed().saturating_sub(from).as_secs_f64() / time.timestep().as_secs_f64();
    if ticks >= 1.0 {
        let latest = started.elapsed().as_secs_f64() / ticks;
        cost.seconds = Some(
            cost.seconds
                .map_or(latest, |average| average + (latest - average) * 0.1),
        );
    }
}

/// The speed goes into the virtual clock's relative speed, and a pause into a
/// relative speed of zero, so that the menu's and the battle's end's own pauses
/// of that clock stay theirs.
fn apply_watch_speed(
    speed: Res<WatchSpeed>,
    cost: Res<TickCost>,
    fixed: Res<Time<Fixed>>,
    mut time: ResMut<Time<Virtual>>,
) {
    let wanted = if speed.paused { 0 } else { speed.rate };
    time.set_relative_speed_f64(f64::from(wanted));
    // The clock bounds a frame's real time before it applies the speed.
    time.set_max_delta(fixed.timestep() * cost.ticks_a_frame(speed.rate) / speed.rate);
}

fn measure_reached_speed(
    speed: Res<WatchSpeed>,
    real: Res<Time<Real>>,
    time: Res<Time<Virtual>>,
    fixed: Res<Time<Fixed>>,
    mut reached: ResMut<ReachedSpeed>,
) {
    if speed.is_changed() || speed.paused || time.is_paused() {
        reached.frames.clear();
    }
    reached.record(real.elapsed(), fixed.elapsed());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_shows_the_time_the_length_and_in_a_watched_session_the_speed() {
        let at = Duration::from_millis(760_900);
        let mut speed = WatchSpeed::default();
        assert_eq!(clock_text(Duration::from_secs(5), None, None), "0:05");
        assert_eq!(clock_text(at, None, None), "12:40");
        assert_eq!(clock_text(at, None, Some((speed, None))), "12:40  1x");
        speed.run_at(4);
        assert_eq!(clock_text(at, None, Some((speed, Some(3.7)))), "12:40  4x");
        assert_eq!(
            clock_text(at, Some(Duration::from_secs(1501)), Some((speed, None))),
            "12:40 / 25:01  4x"
        );
        speed.run_at(8);
        assert_eq!(
            clock_text(at, None, Some((speed, Some(5.21)))),
            "12:40  8x (5.2x)"
        );
        speed.pause();
        assert_eq!(
            clock_text(at, None, Some((speed, Some(5.21)))),
            "12:40  paused"
        );
    }

    #[test]
    fn the_speed_steps_through_its_states_and_stops_at_both_ends() {
        let mut speed = WatchSpeed::default();
        speed.slower();
        assert_eq!(speed.rate(), 1);
        for rate in [2, 4, 8, 16, 16] {
            speed.faster();
            assert_eq!(speed.rate(), rate);
        }
        speed.toggle_pause();
        assert!(speed.is_paused());
        speed.slower();
        assert!(!speed.is_paused());
        assert_eq!(speed.rate(), 16, "a pause ends at the speed it had");
        assert!(!speed.run_at(3));
        assert_eq!(speed.rate(), 16);
    }

    #[test]
    fn the_reached_speed_is_that_of_the_last_second() {
        let mut reached = ReachedSpeed::default();
        let ms = Duration::from_millis;
        for frame in 0..20 {
            reached.record(ms(100 * frame), ms(100 * frame));
        }
        assert_eq!(reached.get(), Some(1.0));
        for frame in 20..40 {
            reached.record(ms(100 * frame), ms(1900 + 500 * (frame - 19)));
        }
        assert_eq!(reached.get(), Some(5.0));
        reached.record(ms(4000), ms(0));
        assert_eq!(reached.get(), None, "a new session measures afresh");
    }

    #[test]
    fn a_frame_runs_the_ticks_its_budget_holds_between_the_ordinary_cap_and_the_speeds() {
        let cost = |milliseconds: f64| TickCost {
            seconds: Some(milliseconds / 1000.0),
            ..default()
        };
        assert_eq!(cost(0.01).ticks_a_frame(16), 64);
        assert_eq!(cost(3.0).ticks_a_frame(16), 11);
        assert_eq!(cost(50.0).ticks_a_frame(16), 4);
        assert_eq!(cost(0.01).ticks_a_frame(1), 4);
    }
}
