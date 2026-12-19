use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::{
    app::{AppExit, PluginsState, TerminalCtrlCHandlerPlugin},
    prelude::*,
    time::TimeUpdateStrategy,
};

use crate::agent_control::{AgentControlConfig, AgentControlPlugin, AgentControlServerError};
use crate::{
    Presentation,
    ai_battle::{AiBattleConfig, AiBattleLayout},
    battle_statistics::{BattleCounters, BattleStatisticsConfig},
    brush_policy::BrushModel,
    build_app_with_logging,
    replay::{self, ReplayFile, ReplayPlayback, ReplaySettings},
    scenario_selection::{Scenario, ScenarioSelection},
    strategic_runtime::{ControllerKind, DefaultController, OutsideOpponent},
};

pub const DEFAULT_HEADLESS_WIDTH: u32 = 1280;
pub const DEFAULT_HEADLESS_HEIGHT: u32 = 720;
pub const MAX_HEADLESS_DIMENSION: u32 = 8192;
pub const MAX_HEADLESS_PIXELS: u64 = 16_777_216;
const HEADLESS_FRAME_DURATION: Duration = Duration::from_nanos(16_666_667);

/// Startup-selected pacing policy for a headless process.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeadlessPacing {
    pub unbounded: bool,
}

/// No-window application runner with an explicit startup pacing policy.
pub struct HeadlessRunnerPlugin;

impl Plugin for HeadlessRunnerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HeadlessPacing>()
            .init_resource::<TimeUpdateStrategy>()
            .add_systems(PreStartup, configure_headless_time_strategy)
            .set_runner(run_dynamic_headless);
    }
}

fn configure_headless_time_strategy(
    pacing: Res<HeadlessPacing>,
    mut strategy: ResMut<TimeUpdateStrategy>,
) {
    *strategy = if pacing.unbounded {
        TimeUpdateStrategy::FixedTimesteps(1)
    } else {
        TimeUpdateStrategy::Automatic
    };
}

/// A frozen battle or an ended replay has nothing left to simulate, so even an unbounded loop paces itself.
fn headless_frame_delay(unbounded: bool, frozen: bool, elapsed: Duration) -> Duration {
    if unbounded && !frozen {
        Duration::ZERO
    } else {
        HEADLESS_FRAME_DURATION.saturating_sub(elapsed)
    }
}

fn run_dynamic_headless(mut app: App) -> AppExit {
    if app.plugins_state() != PluginsState::Cleaned {
        while app.plugins_state() == PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
    }

    loop {
        let started = Instant::now();
        app.update();
        if let Some(exit) = app.should_exit() {
            return exit;
        }
        let frozen = app
            .world()
            .get_resource::<BattleCounters>()
            .is_some_and(BattleCounters::is_frozen)
            || app
                .world()
                .get_resource::<ReplayPlayback>()
                .is_some_and(ReplayPlayback::ended);
        let delay = headless_frame_delay(
            app.world().resource::<HeadlessPacing>().unbounded,
            frozen,
            started.elapsed(),
        );
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
    }
}

pub const RUNTIME_HELP: &str = "\
Usage: top-down-2d-rts-prototype-nano-swarm [OPTIONS]\n\
\n\
Options:\n\
    --headless         Run without a desktop window, drawing only the frames that frame.wait frames or screenshot.capture ask for\n\
    --simulation-only Run AI Battle without graphics or frame pacing\n\
    --max-ticks <COUNT>  Freeze AI Battle after COUNT simulation ticks\n\
    --width <PIXELS>   Set headless width (default: 1280, max: 8192)\n\
    --height <PIXELS>  Set headless height (default: 720, max: 8192)\n\
    --scenario <NAME>  Select standard, sandbox, or ai-battle for this run\n\
    --tuning-file <PATH>  Override the tracked balance file\n\
    --policy <PATH>    Play automatic swarms with this ONNX policy instead of the Expand plan\n\
    --outside-opponent  Leave Standard's Opponent Swarm to a driver over agent control\n\
    --seed <INTEGER>   Battle starting seed (default: 0)\n\
    --layout <NAME>   Select standard or flanks for AI Battle\n\
    --replay <PATH>    Watch a recorded match\n\
    --replay-dir <DIR> List the replays in this directory too in the menu\n\
    --unbounded       Run headless simulation without frame pacing (a frozen battle is still throttled)\n\
    -h, --help         Print help\n\
\n\
`--unbounded` requires `--headless` and applies to every scenario.\n\
`--simulation-only` and `--max-ticks` require `--scenario ai-battle`.\n\
`--outside-opponent` applies to Standard matches and cannot be combined with another `--scenario`.\n\
`--replay` takes the scenario, seed, layout, controllers and tuning from its file.\n\
\n\
The agent control interface always reads its control FIFO at $XDG_RUNTIME_DIR/nano-swarm/control.fifo.\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeOptions {
    pub headless: bool,
    pub unbounded: bool,
    pub simulation_only: bool,
    pub max_ticks: Option<std::num::NonZeroU64>,
    pub width: u32,
    pub height: u32,
    pub scenario: Option<Scenario>,
    pub tuning_file: PathBuf,
    pub policy: Option<PathBuf>,
    /// Standard matches leave their Opponent Swarm to an outside driver.
    pub outside_opponent: bool,
    pub seed: u64,
    pub ai_battle: AiBattleConfig,
    /// Play this recorded match instead of starting one.
    pub replay: Option<PathBuf>,
    /// Another directory whose replays the menu lists.
    pub replay_dir: Option<PathBuf>,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            headless: false,
            unbounded: false,
            simulation_only: false,
            max_ticks: None,
            width: DEFAULT_HEADLESS_WIDTH,
            height: DEFAULT_HEADLESS_HEIGHT,
            scenario: None,
            tuning_file: crate::tuning::default_path(),
            policy: None,
            outside_opponent: false,
            seed: 0,
            ai_battle: AiBattleConfig::default(),
            replay: None,
            replay_dir: None,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RuntimeOptionsError {
    #[error("missing value for {0}")]
    MissingValue(String),
    #[error("invalid positive integer for {flag}: {value}")]
    InvalidDimension { flag: String, value: String },
    #[error("{flag} cannot exceed {max} pixels, got {value}")]
    DimensionTooLarge {
        flag: &'static str,
        value: u32,
        max: u32,
    },
    #[error("headless resolution {width}x{height} exceeds {max_pixels} pixels")]
    ResolutionTooLarge {
        width: u32,
        height: u32,
        max_pixels: u64,
    },
    #[error("unknown scenario: {0}; expected standard, sandbox, or ai-battle")]
    UnknownScenario(String),
    #[error("invalid unsigned integer for --seed: {0}")]
    InvalidSeed(String),
    #[error("invalid positive integer for --max-ticks: {0}")]
    InvalidMaxTicks(String),
    #[error("--simulation-only cannot be combined with {flag}")]
    ConflictingSimulationOption { flag: &'static str },
    #[error("unknown AI Battle layout: {0}; expected standard or flanks")]
    UnknownLayout(String),
    #[error("{flag} is valid only with --scenario ai-battle")]
    OptionRequiresAiBattle { flag: String },
    #[error("--outside-opponent applies only to Standard")]
    OutsideOpponentRequiresStandard,
    #[error("--replay takes the match from its file and cannot be combined with {flag}")]
    ReplayConflict { flag: &'static str },
    #[error("{flag} requires --headless")]
    OptionRequiresHeadless { flag: String },
    #[error("unknown argument: {0}")]
    UnknownArgument(String),
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeBuildError {
    #[error(transparent)]
    InvalidOptions(#[from] RuntimeOptionsError),
    #[error("cannot load tuning: {0}")]
    Tuning(String),
    #[error("cannot play the replay: {0}")]
    Replay(String),
    #[error("cannot load policy: {0}")]
    Policy(#[from] crate::brush_policy::ModelError),
    #[error(transparent)]
    AgentControl(#[from] AgentControlServerError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeCommand {
    Run(RuntimeOptions),
    Help,
}

impl RuntimeCommand {
    pub fn parse<I, S>(args: I) -> Result<Self, RuntimeOptionsError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let args = args
            .into_iter()
            .map(|argument| argument.as_ref().to_string())
            .collect::<Vec<_>>();
        if args
            .iter()
            .any(|argument| argument == "--help" || argument == "-h")
        {
            return Ok(Self::Help);
        }
        RuntimeOptions::parse(args).map(Self::Run)
    }
}

impl RuntimeOptions {
    pub fn parse<I, S>(args: I) -> Result<Self, RuntimeOptionsError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut options = Self::default();
        let mut layout_requested = false;
        let mut dimensions_requested = false;
        let mut args = args.into_iter();
        while let Some(argument) = args.next() {
            match argument.as_ref() {
                "--headless" => options.headless = true,
                "--simulation-only" => options.simulation_only = true,
                "--unbounded" => options.unbounded = true,
                "--outside-opponent" => options.outside_opponent = true,
                flag @ ("--scenario" | "--seed" | "--layout" | "--tuning-file" | "--policy"
                | "--max-ticks" | "--replay" | "--replay-dir") => {
                    let value = args
                        .next()
                        .ok_or_else(|| RuntimeOptionsError::MissingValue(flag.to_string()))?;
                    let value = value.as_ref();
                    match flag {
                        "--scenario" => {
                            options.scenario = Some(match value {
                                "standard" => Scenario::Standard,
                                "sandbox" => Scenario::Sandbox,
                                "ai-battle" => Scenario::AiBattle,
                                unknown => {
                                    return Err(RuntimeOptionsError::UnknownScenario(
                                        unknown.to_string(),
                                    ));
                                }
                            })
                        }
                        "--tuning-file" => options.tuning_file = PathBuf::from(value),
                        "--policy" => options.policy = Some(PathBuf::from(value)),
                        "--replay" => options.replay = Some(PathBuf::from(value)),
                        "--replay-dir" => options.replay_dir = Some(PathBuf::from(value)),
                        "--seed" => {
                            options.seed = value
                                .parse()
                                .map_err(|_| RuntimeOptionsError::InvalidSeed(value.to_string()))?
                        }
                        "--max-ticks" => {
                            options.max_ticks = Some(value.parse().map_err(|_| {
                                RuntimeOptionsError::InvalidMaxTicks(value.to_string())
                            })?);
                        }
                        "--layout" => {
                            layout_requested = true;
                            options.ai_battle.layout = value
                                .parse::<AiBattleLayout>()
                                .map_err(|_| RuntimeOptionsError::UnknownLayout(value.into()))?;
                        }
                        _ => unreachable!(),
                    }
                }
                flag @ ("--width" | "--height") => {
                    dimensions_requested = true;
                    let value = args
                        .next()
                        .ok_or_else(|| RuntimeOptionsError::MissingValue(flag.to_string()))?;
                    let value = value.as_ref();
                    let parsed = value
                        .parse::<u32>()
                        .ok()
                        .filter(|value| *value > 0)
                        .ok_or_else(|| RuntimeOptionsError::InvalidDimension {
                            flag: flag.to_string(),
                            value: value.to_string(),
                        })?;
                    if flag == "--width" {
                        options.width = parsed;
                    } else {
                        options.height = parsed;
                    }
                }
                unknown => {
                    return Err(RuntimeOptionsError::UnknownArgument(unknown.to_string()));
                }
            }
        }
        if layout_requested && options.scenario != Some(Scenario::AiBattle) {
            return Err(RuntimeOptionsError::OptionRequiresAiBattle {
                flag: "--layout".to_string(),
            });
        }
        options.validate(dimensions_requested)
    }

    fn validate(self, dimensions_requested: bool) -> Result<Self, RuntimeOptionsError> {
        if self.replay.is_some() {
            let default = Self::default();
            for (flag, present) in [
                ("--scenario", self.scenario.is_some()),
                ("--seed", self.seed != default.seed),
                ("--tuning-file", self.tuning_file != default.tuning_file),
                ("--policy", self.policy.is_some()),
                ("--outside-opponent", self.outside_opponent),
                ("--simulation-only", self.simulation_only),
                ("--max-ticks", self.max_ticks.is_some()),
            ] {
                if present {
                    return Err(RuntimeOptionsError::ReplayConflict { flag });
                }
            }
        }
        for (flag, present) in [
            ("--simulation-only", self.simulation_only),
            ("--max-ticks", self.max_ticks.is_some()),
        ] {
            if present && self.scenario != Some(Scenario::AiBattle) {
                return Err(RuntimeOptionsError::OptionRequiresAiBattle {
                    flag: flag.to_string(),
                });
            }
        }
        if self.simulation_only {
            for (flag, present) in [
                ("--headless", self.headless),
                ("--unbounded", self.unbounded),
                (
                    "--width or --height",
                    dimensions_requested
                        || self.width != DEFAULT_HEADLESS_WIDTH
                        || self.height != DEFAULT_HEADLESS_HEIGHT,
                ),
            ] {
                if present {
                    return Err(RuntimeOptionsError::ConflictingSimulationOption { flag });
                }
            }
        }
        if self.outside_opponent && self.scenario.is_some_and(|it| it != Scenario::Standard) {
            return Err(RuntimeOptionsError::OutsideOpponentRequiresStandard);
        }
        if self.unbounded && !self.headless {
            return Err(RuntimeOptionsError::OptionRequiresHeadless {
                flag: "--unbounded".to_string(),
            });
        }
        for (flag, value) in [("--width", self.width), ("--height", self.height)] {
            if value > MAX_HEADLESS_DIMENSION {
                return Err(RuntimeOptionsError::DimensionTooLarge {
                    flag,
                    value,
                    max: MAX_HEADLESS_DIMENSION,
                });
            }
        }
        let pixels = u64::from(self.width) * u64::from(self.height);
        if pixels > MAX_HEADLESS_PIXELS {
            return Err(RuntimeOptionsError::ResolutionTooLarge {
                width: self.width,
                height: self.height,
                max_pixels: MAX_HEADLESS_PIXELS,
            });
        }
        Ok(self)
    }
}

/// Builds the runtime app. The game binary always passes `control`; code that
/// must not take over the user's control FIFO, such as tests, passes `None`.
pub fn build_runtime_app(
    options: RuntimeOptions,
    control: Option<AgentControlConfig>,
) -> Result<App, RuntimeBuildError> {
    let options = options.validate(false)?;
    let replay = options
        .replay
        .as_deref()
        .map(ReplayFile::load)
        .transpose()
        .map_err(RuntimeBuildError::Replay)?;
    let mut selection = ScenarioSelection::from_environment();
    if let Some(scenario) = options.scenario {
        selection.current = scenario;
    }
    let presentation = if options.simulation_only {
        Presentation::SimulationOnly
    } else if options.headless {
        Presentation::Offscreen {
            width: options.width,
            height: options.height,
        }
    } else {
        Presentation::Windowed
    };
    let headless = options.simulation_only || options.headless;
    let unbounded = options.simulation_only || options.unbounded;
    let mut app = build_app_with_logging(presentation, &options.tuning_file, headless)
        .map_err(RuntimeBuildError::Tuning)?;
    if headless {
        app.add_plugins((HeadlessRunnerPlugin, TerminalCtrlCHandlerPlugin));
    }
    if let Some(path) = &options.policy {
        let model = Arc::new(BrushModel::load(path)?);
        app.insert_resource(DefaultController(ControllerKind::Policy(model)));
    }
    if options.outside_opponent {
        app.insert_resource(OutsideOpponent);
    }
    app.insert_resource(selection);
    app.insert_resource(HeadlessPacing { unbounded });
    app.insert_resource(crate::session::SimulationSeed(options.seed));
    app.insert_resource(options.ai_battle.clone());
    app.insert_resource(BattleStatisticsConfig {
        seed: options.seed,
        headless,
        unbounded,
        simulation_only: options.simulation_only,
        max_ticks: options.max_ticks,
    });
    app.world_mut()
        .resource_mut::<ReplaySettings>()
        .extra_directory = options.replay_dir;
    if let Some(replay) = replay {
        replay::install(app.world_mut(), replay);
    }
    if let Some(control) = control {
        // Only the game itself leaves files with the player's.
        app.world_mut()
            .resource_mut::<ReplaySettings>()
            .save_by_itself = !options.simulation_only;
        app.add_plugins(AgentControlPlugin::bind(control)?);
    }
    Ok(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        app::TerminalCtrlCHandlerPlugin, log::LogPlugin, prelude::Window, winit::WinitPlugin,
    };

    #[test]
    fn ai_battle_options_are_accepted_for_an_explicit_scenario() {
        let options =
            RuntimeOptions::parse(["--headless", "--scenario", "ai-battle", "--seed", "42"])
                .unwrap();
        assert!(options.headless);
        assert_eq!(options.scenario, Some(Scenario::AiBattle));
        assert_eq!(options.seed, 42);
        assert_eq!(options.ai_battle, AiBattleConfig::default());
    }

    #[test]
    fn ai_battle_options_describe_the_layout() {
        let options = RuntimeOptions::parse([
            "--headless",
            "--scenario",
            "ai-battle",
            "--layout",
            "flanks",
        ])
        .unwrap();

        assert_eq!(
            options.ai_battle,
            AiBattleConfig {
                layout: AiBattleLayout::Flanks,
            }
        );
    }

    #[test]
    fn ai_battle_options_require_the_explicit_ai_battle_scenario() {
        assert!(matches!(
            RuntimeOptions::parse(["--layout", "flanks"]),
            Err(RuntimeOptionsError::OptionRequiresAiBattle { .. })
        ));
    }

    #[test]
    fn the_outside_opponent_applies_to_standard_only() {
        for args in [
            &["--outside-opponent"][..],
            &["--outside-opponent", "--scenario", "standard"],
        ] {
            assert!(RuntimeOptions::parse(args).unwrap().outside_opponent);
        }
        for scenario in ["sandbox", "ai-battle"] {
            assert_eq!(
                RuntimeOptions::parse(["--outside-opponent", "--scenario", scenario]),
                Err(RuntimeOptionsError::OutsideOpponentRequiresStandard)
            );
        }
    }

    #[test]
    fn unbounded_headless_execution_is_available_to_every_scenario() {
        for scenario in ["standard", "sandbox", "ai-battle"] {
            let options =
                RuntimeOptions::parse(["--headless", "--unbounded", "--scenario", scenario])
                    .unwrap();
            assert!(options.unbounded);
        }
        assert_eq!(
            RuntimeOptions::parse(["--unbounded"]),
            Err(RuntimeOptionsError::OptionRequiresHeadless {
                flag: "--unbounded".to_string(),
            })
        );
    }

    #[test]
    fn invalid_ai_battle_arguments_fail_before_runtime_startup() {
        assert_eq!(
            RuntimeOptions::parse(["--scenario", "unknown"]),
            Err(RuntimeOptionsError::UnknownScenario("unknown".into()))
        );
        assert_eq!(
            RuntimeOptions::parse(["--seed", "-1"]),
            Err(RuntimeOptionsError::InvalidSeed("-1".into()))
        );
        assert_eq!(
            RuntimeOptions::parse(["--seed", "18446744073709551616"]),
            Err(RuntimeOptionsError::InvalidSeed(
                "18446744073709551616".into()
            ))
        );
        assert_eq!(
            RuntimeOptions::parse(["--output-root", "/tmp/results"]),
            Err(RuntimeOptionsError::UnknownArgument("--output-root".into()))
        );
        for flag in ["--scenario", "--seed", "--layout"] {
            assert_eq!(
                RuntimeOptions::parse([flag]),
                Err(RuntimeOptionsError::MissingValue(flag.into()))
            );
        }
    }

    #[test]
    fn the_removed_agent_socket_flag_is_rejected() {
        assert_eq!(
            RuntimeOptions::parse(["--agent-socket"]),
            Err(RuntimeOptionsError::UnknownArgument(
                "--agent-socket".into()
            ))
        );
    }

    #[test]
    fn parses_headless_resolution() {
        let options =
            RuntimeOptions::parse(["--headless", "--width", "1600", "--height", "900"]).unwrap();

        assert_eq!(
            options,
            RuntimeOptions {
                headless: true,
                width: 1600,
                height: 900,
                ..RuntimeOptions::default()
            }
        );
    }

    #[test]
    fn headless_runtime_uses_a_no_window_schedule_runner() {
        let mut app = build_runtime_app(
            RuntimeOptions {
                headless: true,
                scenario: Some(Scenario::Standard),
                ..RuntimeOptions::default()
            },
            None,
        )
        .unwrap();

        assert!(app.is_plugin_added::<HeadlessRunnerPlugin>());
        assert!(app.is_plugin_added::<TerminalCtrlCHandlerPlugin>());
        assert!(app.is_plugin_added::<LogPlugin>());
        assert!(!app.is_plugin_added::<WinitPlugin>());
        assert_eq!(
            app.world_mut().query::<&Window>().iter(app.world()).count(),
            0
        );
        assert_eq!(
            app.world().resource::<AiBattleConfig>(),
            &AiBattleConfig::default()
        );
        assert_eq!(
            app.world().resource::<HeadlessPacing>(),
            &HeadlessPacing::default()
        );
    }

    #[test]
    fn runtime_installs_startup_unbounded_pacing_independently_of_scenario() {
        let options =
            RuntimeOptions::parse(["--headless", "--unbounded", "--scenario", "standard"]).unwrap();
        let app = build_runtime_app(options, None).unwrap();

        assert!(app.world().resource::<HeadlessPacing>().unbounded);
    }

    #[test]
    fn headless_delay_accounts_for_the_complete_app_update() {
        assert_eq!(
            headless_frame_delay(false, false, Duration::from_millis(10)),
            HEADLESS_FRAME_DURATION - Duration::from_millis(10),
        );
        assert_eq!(
            headless_frame_delay(false, false, Duration::from_millis(20)),
            Duration::ZERO,
        );
        assert_eq!(
            headless_frame_delay(true, false, Duration::ZERO),
            Duration::ZERO
        );
        assert_eq!(
            headless_frame_delay(true, true, Duration::from_millis(1)),
            HEADLESS_FRAME_DURATION - Duration::from_millis(1),
        );
    }

    #[test]
    fn a_replay_takes_the_match_from_its_file_alone() {
        let options = RuntimeOptions::parse(["--headless", "--replay", "match.json"]).unwrap();
        assert_eq!(options.replay, Some(PathBuf::from("match.json")));
        let options =
            RuntimeOptions::parse(["--replay", "match.json", "--replay-dir", "kept"]).unwrap();
        assert_eq!(options.replay_dir, Some(PathBuf::from("kept")));
        for (flag, value) in [
            ("--scenario", "standard"),
            ("--seed", "3"),
            ("--tuning-file", "other.ron"),
            ("--policy", "policy.onnx"),
        ] {
            assert_eq!(
                RuntimeOptions::parse(["--replay", "match.json", flag, value]),
                Err(RuntimeOptionsError::ReplayConflict { flag })
            );
        }
        let missing = RuntimeOptions {
            replay: Some(PathBuf::from("no-such-replay.json")),
            ..RuntimeOptions::default()
        };
        assert!(matches!(
            build_runtime_app(missing, None),
            Err(RuntimeBuildError::Replay(error)) if error.contains("no-such-replay.json")
        ));
    }

    #[test]
    fn help_is_parsed_without_starting_a_runtime() {
        assert_eq!(RuntimeCommand::parse(["--help"]), Ok(RuntimeCommand::Help));
    }

    #[test]
    fn rejects_invalid_cli_values_and_unknown_arguments() {
        assert!(matches!(
            RuntimeOptions::parse(["--width", "0"]),
            Err(RuntimeOptionsError::InvalidDimension { .. })
        ));
        assert_eq!(
            RuntimeOptions::parse(["--height"]),
            Err(RuntimeOptionsError::MissingValue("--height".to_string()))
        );
        assert_eq!(
            RuntimeOptions::parse(["--windowed"]),
            Err(RuntimeOptionsError::UnknownArgument(
                "--windowed".to_string()
            ))
        );
        assert!(matches!(
            RuntimeOptions::parse(["--headless", "--width", "100000"]),
            Err(RuntimeOptionsError::DimensionTooLarge { .. })
        ));
        assert!(matches!(
            RuntimeOptions::parse(["--headless", "--width", "8192", "--height", "8192"]),
            Err(RuntimeOptionsError::ResolutionTooLarge { .. })
        ));
    }
}
