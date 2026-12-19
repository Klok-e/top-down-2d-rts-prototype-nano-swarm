//! Playback: the recorded match simulated again from its file, with nobody's
//! input, checked against the recorded checksums.

use bevy::prelude::*;

use super::{Controller, MODIFIED_BUILD, ReplayFile, apply_order, clock, record};
use crate::{
    ai_battle::AiBattleConfig,
    battle_statistics::BattleStatisticsConfig,
    scenario_selection::ScenarioSelection,
    session::SimulationSeed,
    strategic_runtime::{ControllerKind, DefaultController, OutsideOpponent},
    tuning::{Tuning, fixed_tick},
    watch::WatchSpeed,
};

/// The replay the session plays.
#[derive(Resource, Debug)]
pub struct ReplayPlayback {
    file: ReplayFile,
    tick: u64,
    next_order: usize,
    /// Checksums compared so far, which is also the next one's index.
    compared: usize,
    first_mismatch: Option<u64>,
    /// Orders the recorded match accepted and this one refused.
    refused_orders: u32,
}

impl ReplayPlayback {
    pub fn new(file: ReplayFile) -> Self {
        Self {
            file,
            tick: 0,
            next_order: 0,
            compared: 0,
            first_mismatch: None,
            refused_orders: 0,
        }
    }

    pub fn file(&self) -> &ReplayFile {
        &self.file
    }

    /// Whether the match has reached the file's last tick and stands still.
    pub fn ended(&self) -> bool {
        self.tick >= self.file.end_tick
    }

    /// The first tick whose checksum differed from the recorded one.
    pub fn first_mismatch(&self) -> Option<u64> {
        self.first_mismatch
    }

    pub fn checksums_compared(&self) -> usize {
        self.compared
    }

    pub fn refused_orders(&self) -> u32 {
        self.refused_orders
    }

    /// What the checksums said, and of how many.
    fn verdict(&self) -> String {
        let (compared, total) = (self.compared, self.file.checksums.len());
        match self.first_mismatch {
            Some(tick) => format!(
                "{compared}/{total} checksums compared, DIVERGED at {}",
                clock(tick)
            ),
            None if compared == total && total > 0 => {
                format!("all {compared}/{total} checksums matched")
            }
            None => format!("only {compared}/{total} checksums compared"),
        }
    }

    /// The lines the viewer reads: that this is a replay, what is wrong with it
    /// and, at its end, what the check came to. The match clock says where it is.
    pub fn line(&self) -> String {
        let mut lines = vec![if self.ended() {
            format!("Replay ended: {}", self.verdict())
        } else if let Some(tick) = self.first_mismatch {
            format!("Replay DIVERGED at {}", clock(tick))
        } else {
            "Replay".into()
        }];
        match self.refused_orders {
            0 => {}
            1 => lines.push("1 recorded order was refused".into()),
            count => lines.push(format!("{count} recorded orders were refused")),
        }
        if self.file.from_another_revision() {
            lines.push("Recorded by another version of the game".into());
        }
        if self.file.dirty_worktree {
            lines.push("Recorded by a modified build".into());
        }
        if MODIFIED_BUILD {
            lines.push("Played by a modified build".into());
        }
        if self.ended() {
            lines.push("Press Escape for the menu, to watch it again or leave".into());
        }
        lines.join("\n")
    }

    /// What `replay.status` reports.
    pub(crate) fn status(&self, world: &World) -> serde_json::Value {
        let speed = world.resource::<WatchSpeed>();
        serde_json::json!({
            "state": if self.ended() { "ended" } else { "playing" },
            "tick": self.tick,
            "end_tick": self.file.end_tick,
            "speed": if speed.is_paused() { 0 } else { speed.rate() },
            "orders_applied": self.next_order,
            "orders_total": self.file.orders.len(),
            "orders_refused": self.refused_orders,
            "checksums_compared": self.compared,
            "checksums_total": self.file.checksums.len(),
            "first_mismatch": self.first_mismatch,
            "recorded_outcome": self.file.outcome,
            "outcome": record::outcome_name(world, self.file.scenario.definition().rules),
            "recorded_revision": self.file.code_revision,
            "recorded_dirty_worktree": self.file.dirty_worktree,
            "running_revision": env!("NANO_SWARM_CODE_REVISION"),
            "running_dirty_worktree": MODIFIED_BUILD,
        })
    }
}

/// Sets the seed of the next session and of its battle statistics.
fn set_seed(world: &mut World, seed: SimulationSeed) {
    if let Some(mut statistics) = world.get_resource_mut::<BattleStatisticsConfig>() {
        statistics.seed = seed.0;
    }
    world.insert_resource(seed);
}

/// What the sessions of the process start from, put aside while a replay's
/// file gives it.
#[derive(Resource, Debug)]
struct PutAside {
    seed: SimulationSeed,
    layout: AiBattleConfig,
    controller: Option<DefaultController>,
    outside_opponent: Option<OutsideOpponent>,
    tuning: Tuning,
}

/// Make the session that starts next play `file`.
pub fn install(world: &mut World, file: ReplayFile) {
    let put_aside = PutAside {
        seed: *world.get_resource_or_init::<SimulationSeed>(),
        layout: world.get_resource_or_init::<AiBattleConfig>().clone(),
        controller: world.remove_resource(),
        outside_opponent: world.remove_resource(),
        tuning: world.get_resource_or_init::<Tuning>().clone(),
    };
    world.insert_resource(put_aside);
    world.get_resource_or_init::<ScenarioSelection>().current = file.scenario;
    set_seed(world, SimulationSeed(file.seed));
    world.insert_resource(AiBattleConfig {
        layout: file.layout,
    });
    for seat in &file.controllers {
        match seat.controller {
            Controller::Player => {}
            Controller::Plan(plan) => {
                world.insert_resource(DefaultController(ControllerKind::Scripted(plan)));
            }
            Controller::Outside => world.insert_resource(OutsideOpponent),
        }
    }
    crate::tuning::replace(world, file.tuning.clone());
    info!(
        "Playing a replay of {} with {} orders",
        clock(file.end_tick),
        file.orders.len()
    );
    if file.from_another_revision() {
        warn!(
            "The replay was recorded by revision {}; this is {}, so the match may diverge",
            file.code_revision,
            env!("NANO_SWARM_CODE_REVISION")
        );
    }
    world.insert_resource(ReplayPlayback::new(file));
}

/// Put back what [`install`] changed, so that the next session is an ordinary
/// one. Does nothing when no replay plays.
pub(crate) fn leave(world: &mut World) {
    world.remove_resource::<ReplayPlayback>();
    let Some(before) = world.remove_resource::<PutAside>() else {
        return;
    };
    set_seed(world, before.seed);
    world.insert_resource(before.layout);
    crate::tuning::replace(world, before.tuning);
    world.remove_resource::<DefaultController>();
    world.remove_resource::<OutsideOpponent>();
    if let Some(controller) = before.controller {
        world.insert_resource(controller);
    }
    if let Some(outside) = before.outside_opponent {
        world.insert_resource(outside);
    }
}

/// Apply the orders given after the tick before this one.
pub(super) fn apply_due_orders(world: &mut World) {
    let completed = fixed_tick(world) - 1;
    apply_orders_given_by(world, completed);
}

/// Apply the orders not yet applied that were given at a count of at most
/// `completed` ticks, in log order.
fn apply_orders_given_by(world: &mut World, completed: u64) {
    loop {
        let mut playback = world.resource_mut::<ReplayPlayback>();
        let Some(due) = playback
            .file
            .orders
            .get(playback.next_order)
            .filter(|order| order.tick <= completed)
            .cloned()
        else {
            return;
        };
        playback.next_order += 1;
        if let Err((code, message)) = apply_order(world, due.swarm, due.source, &due.order) {
            error!(
                "Replay: {:?} at {} was accepted when recorded and is now refused: {code}, {message}",
                due.order,
                clock(due.tick)
            );
            world.resource_mut::<ReplayPlayback>().refused_orders += 1;
        }
    }
}

/// Compare the tick's checksum when the file holds one, and stop the match at
/// the file's last tick.
pub(super) fn check_tick(world: &mut World) {
    let tick = fixed_tick(world);
    let mut playback = world.resource_mut::<ReplayPlayback>();
    playback.tick = tick;
    if !playback.ended() {
        compare_checksum(world, tick);
        return;
    }
    // The file's last checksum follows the orders given at its end.
    if playback.file.checksums.len() - playback.compared > 1 {
        compare_checksum(world, tick);
    }
    apply_orders_given_by(world, tick);
    compare_checksum(world, tick);
    let playback = world.resource::<ReplayPlayback>();
    let line = format!("Replay ended at {}: {}", clock(tick), playback.verdict());
    if playback.first_mismatch.is_none() && playback.compared == playback.file.checksums.len() {
        info!("{line}");
    } else {
        warn!("{line}");
    }
    world.resource_mut::<Time<Virtual>>().pause();
    let mut fixed = world.resource_mut::<Time<Fixed>>();
    let overstep = fixed.overstep();
    fixed.discard_overstep(overstep);
}

/// Compare the next recorded checksum when it is of `tick`, the tick just done.
fn compare_checksum(world: &mut World, tick: u64) {
    let playback = world.resource::<ReplayPlayback>();
    let Some(recorded) = playback
        .file
        .checksums
        .get(playback.compared)
        .filter(|mark| mark.tick == tick)
        .copied()
    else {
        return;
    };
    let differs = record::mark(world, tick) != recorded;
    let mut playback = world.resource_mut::<ReplayPlayback>();
    playback.compared += 1;
    if differs && playback.first_mismatch.is_none() {
        playback.first_mismatch = Some(tick);
        error!("Replay DIVERGED at {} (tick {tick})", clock(tick));
    }
}
