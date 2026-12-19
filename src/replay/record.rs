//! Recording: the log of the match being played, its checksums, and saving it.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use bevy::prelude::*;

use super::{
    ChecksumMark, Controller, FORMAT, LoggedOrder, MatchOrder, OrderRefusal, OrderSource,
    ReplayFile, ReplayPlayback, ReplaySettings, SHORTEST_UNFINISHED, file::Seat,
    library::EXTENSION, local_time,
};
use crate::{
    ai_battle::AiBattleConfig,
    nanobot::{MatchOutcome, SwarmId},
    scenario_selection::ScenarioSelection,
    session::{SessionRules, SimulationSeed},
    sim_checksum::sim_checksum,
    strategic_runtime::{ControllerKind, StrategicController},
    tuning::{Tuning, fixed_tick},
};

/// The match being played as a replay that grows with it. A new session
/// starts a new one; there is none while a replay plays.
#[derive(Resource, Debug)]
pub struct MatchRecorder {
    replay: ReplayFile,
    /// Why a replay of this match would not repeat it.
    incomplete: Option<String>,
}

impl MatchRecorder {
    /// Log an accepted order. An order after the match's end changes nothing a
    /// replay shows.
    pub fn record(&mut self, swarm: SwarmId, source: OrderSource, order: MatchOrder) {
        if self.replay.outcome.is_none() {
            self.replay.orders.push(LoggedOrder {
                tick: self.replay.end_tick,
                swarm,
                source,
                order,
            });
        }
    }

    /// The replay of the match so far.
    pub fn replay(&self) -> &ReplayFile {
        &self.replay
    }
}

/// Start recording the session just populated, unless it plays a replay.
pub fn start_recording(world: &mut World) {
    if world.contains_resource::<ReplayPlayback>() {
        world.remove_resource::<MatchRecorder>();
        return;
    }
    let mut incomplete = None;
    let mut controllers = world
        .get_resource_or_init::<SessionRules>()
        .player_swarm
        .map(|swarm| Seat {
            swarm,
            controller: Controller::Player,
        })
        .into_iter()
        .collect::<Vec<_>>();
    for controller in world.query::<&StrategicController>().iter(world) {
        let swarm = controller.owner();
        let controller = match controller.kind() {
            ControllerKind::Scripted(plan) => Controller::Plan(*plan),
            ControllerKind::Outside => Controller::Outside,
            ControllerKind::Policy(_) | ControllerKind::Driven => {
                incomplete = Some(format!(
                    "swarm {} is played by a trained policy or an in-process driver, whose \
                     orders are not recorded",
                    swarm.0
                ));
                continue;
            }
        };
        controllers.push(Seat { swarm, controller });
    }
    controllers.sort_by_key(|seat| seat.swarm);
    if let Some(reason) = &incomplete {
        info!("This match cannot be saved as a replay: {reason}");
    }
    let replay = ReplayFile {
        format: FORMAT,
        code_revision: env!("NANO_SWARM_CODE_REVISION").into(),
        dirty_worktree: super::MODIFIED_BUILD,
        scenario: world.get_resource_or_init::<ScenarioSelection>().current,
        layout: world.get_resource_or_init::<AiBattleConfig>().layout,
        seed: world.get_resource_or_init::<SimulationSeed>().0,
        controllers,
        end_tick: 0,
        outcome: None,
        orders: Vec::new(),
        checksums: Vec::new(),
        tuning: world.get_resource_or_init::<Tuning>().clone(),
    };
    world.insert_resource(MatchRecorder { replay, incomplete });
}

/// Count the tick, take its checksum when it is due and end the recording with
/// the match.
pub(super) fn record_tick(world: &mut World) {
    if world.resource::<MatchRecorder>().replay.outcome.is_some() {
        return;
    }
    let tick = fixed_tick(world);
    let outcome = outcome_name(world, *world.resource::<SessionRules>());
    let settings = world.resource::<ReplaySettings>();
    let (due, save_now) = (
        tick.is_multiple_of(settings.mark_every) || outcome.is_some(),
        settings.save_by_itself && outcome.is_some(),
    );
    let mark = due.then(|| mark(world, tick));
    let replay = &mut world.resource_mut::<MatchRecorder>().replay;
    replay.end_tick = tick;
    replay.outcome = outcome;
    replay.checksums.extend(mark);
    if save_now {
        save_by_itself(world);
    }
}

fn save_by_itself(world: &mut World) {
    match save(world, None) {
        Ok(saved) => info!("Saved the match's replay to {}", saved.path.display()),
        Err((_, message)) => warn!("The match's replay is not saved: {message}"),
    }
}

/// End the recording with a session that ends before its match does, as when
/// another is started or the game quits, and save what it holds.
pub(crate) fn save_unfinished(world: &mut World) {
    let Some(recorder) = world.get_resource::<MatchRecorder>() else {
        return;
    };
    if world
        .get_resource::<ReplaySettings>()
        .is_some_and(|settings| settings.save_by_itself)
        && recorder.incomplete.is_none()
        && recorder.replay.outcome.is_none()
        && recorder.replay.end_tick >= SHORTEST_UNFINISHED
    {
        save_by_itself(world);
    }
    world.remove_resource::<MatchRecorder>();
}

pub(super) fn mark(world: &mut World, tick: u64) -> ChecksumMark {
    ChecksumMark {
        tick,
        total: sim_checksum(world).total,
    }
}

/// The match's outcome under `rules`, once it has one.
pub(super) fn outcome_name(world: &World, rules: SessionRules) -> Option<String> {
    let outcome = world
        .get_resource::<MatchOutcome>()
        .copied()
        .unwrap_or_default();
    rules
        .outcome_label(outcome)
        .map(|_| rules.outcome_name(outcome))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedReplay {
    pub path: PathBuf,
    pub bytes: usize,
    pub orders: usize,
    pub checksums: usize,
    pub end_tick: u64,
}

/// Save the match so far as a replay to `path`, or under a name of its own in
/// the replay directory. Changes nothing in the match.
pub fn save(world: &mut World, path: Option<PathBuf>) -> Result<SavedReplay, OrderRefusal> {
    if world.contains_resource::<ReplayPlayback>() {
        return Err(("replay_playing", "a replay is playing".into()));
    }
    let recorder = world
        .get_resource::<MatchRecorder>()
        .ok_or_else(|| ("replay_unavailable", "no match is recorded".to_string()))?;
    if let Some(reason) = &recorder.incomplete {
        return Err(("replay_incomplete", reason.clone()));
    }
    let mut replay = recorder.replay.clone();
    let at_end = |tick: Option<u64>| tick == Some(replay.end_tick);
    if at_end(replay.orders.last().map(|order| order.tick))
        || !at_end(replay.checksums.last().map(|mark| mark.tick))
    {
        replay.checksums.push(mark(world, replay.end_tick));
    }
    let failed = |message: String| ("replay_failed", message);
    let named_here = path.is_none();
    let path = match path {
        Some(path) => path,
        None => {
            let directory = world
                .resource::<ReplaySettings>()
                .directory
                .clone()
                .ok_or_else(|| failed("no directory for replays is available".into()))?;
            let scenario = replay.scenario.definition().rules.scenario_name;
            new_file(&directory, &format!("{}-{scenario}", file_time())).map_err(|error| {
                failed(format!("cannot write to {}: {error}", directory.display()))
            })?
        }
    };
    let path = std::path::absolute(&path).unwrap_or(path);
    let bytes = replay.write(&path).map_err(|error| {
        if named_here {
            let _ = fs::remove_file(&path);
        }
        failed(format!("cannot write {}: {error}", path.display()))
    })?;
    Ok(SavedReplay {
        path,
        bytes,
        orders: replay.orders.len(),
        checksums: replay.checksums.len(),
        end_tick: replay.end_tick,
    })
}

/// Create an empty replay file called `stem` in `directory`, with a number after
/// it when the name is taken: another game may save the same scenario in the
/// same second.
fn new_file(directory: &Path, stem: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let mut copy = 1;
    loop {
        let path = match copy {
            1 => directory.join(format!("{stem}{EXTENSION}")),
            _ => directory.join(format!("{stem}-{copy}{EXTENSION}")),
        };
        match File::create_new(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => copy += 1,
            Err(error) => return Err(error),
        }
    }
}

/// The local date and time for a file name.
fn file_time() -> String {
    let now = local_time(std::time::SystemTime::now());
    format!(
        "{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        now.tm_year + 1900,
        now.tm_mon + 1,
        now.tm_mday,
        now.tm_hour,
        now.tm_min,
        now.tm_sec
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_that_save_in_the_same_second_each_get_a_file_of_their_own() {
        let directory =
            std::env::temp_dir().join(format!("nano-swarm-new-file-{}", std::process::id()));
        let mut paths = std::thread::scope(|scope| {
            let savers = (0..8)
                .map(|_| scope.spawn(|| new_file(&directory, "now-standard").unwrap()))
                .collect::<Vec<_>>();
            savers
                .into_iter()
                .map(|saver| saver.join().unwrap())
                .collect::<Vec<_>>()
        });
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 8);
        assert!(paths.contains(&directory.join("now-standard.nsreplay.json")));
        assert!(paths.contains(&directory.join("now-standard-8.nsreplay.json")));
        fs::remove_dir_all(&directory).unwrap();
    }
}
