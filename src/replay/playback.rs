//! Playback: the recorded match simulated again from its file, with nobody's
//! input, checked against the recorded checksums.

use bevy::prelude::*;

use super::{Controller, ReplayFile, apply_order, clock, record};
use crate::{
    ai_battle::AiBattleConfig,
    scenario_selection::ScenarioSelection,
    session::SimulationSeed,
    strategic_runtime::{ControllerKind, DefaultController, OutsideOpponent},
    tuning::{Tuning, TuningStore, fixed_tick},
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

    /// Whether another code revision recorded the file.
    pub fn from_another_revision(&self) -> bool {
        self.file.code_revision != env!("NANO_SWARM_CODE_REVISION")
    }

    /// The line the viewer reads: where the replay is and what is wrong with it.
    pub fn line(&self) -> String {
        let mut line = format!(
            "{} {} / {}",
            if self.ended() {
                "Replay ended"
            } else {
                "Replay"
            },
            clock(self.tick),
            clock(self.file.end_tick)
        );
        if let Some(tick) = self.first_mismatch {
            line.push_str(&format!("\nDIVERGED at {}", clock(tick)));
        }
        if self.from_another_revision() {
            line.push_str("\nRecorded by another version of the game");
        }
        line
    }

    /// What `replay.status` reports.
    pub(crate) fn status(&self, world: &World) -> serde_json::Value {
        serde_json::json!({
            "state": if self.ended() { "ended" } else { "playing" },
            "tick": self.tick,
            "end_tick": self.file.end_tick,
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
            "running_dirty_worktree": env!("NANO_SWARM_DIRTY_WORKTREE") == "true",
        })
    }
}

/// Make the session that starts next play `file`.
pub fn install(world: &mut World, file: ReplayFile) {
    world.get_resource_or_init::<ScenarioSelection>().current = file.scenario;
    world.insert_resource(SimulationSeed(file.seed));
    world.insert_resource(AiBattleConfig {
        layout: file.layout,
    });
    world.remove_resource::<OutsideOpponent>();
    for seat in &file.controllers {
        match seat.controller {
            Controller::Player => {}
            Controller::Plan(plan) => {
                world.insert_resource(DefaultController(ControllerKind::Scripted(plan)));
            }
            Controller::Outside => world.insert_resource(OutsideOpponent),
        }
    }
    world.insert_resource(file.tuning.clone());
    let playback = ReplayPlayback::new(file);
    info!(
        "Playing a replay of {} with {} orders",
        clock(playback.file.end_tick),
        playback.file.orders.len()
    );
    if playback.from_another_revision() {
        warn!(
            "The replay was recorded by revision {}; this is {}, so the match may diverge",
            playback.file.code_revision,
            env!("NANO_SWARM_CODE_REVISION")
        );
    }
    world.insert_resource(playback);
}

/// Put back what [`install`] changed, so that the next session is an ordinary
/// one. Does nothing when no replay plays.
pub(crate) fn leave(world: &mut World) {
    if world.remove_resource::<ReplayPlayback>().is_none() {
        return;
    }
    world.insert_resource(SimulationSeed::default());
    world.insert_resource(AiBattleConfig::default());
    world.remove_resource::<OutsideOpponent>();
    world.remove_resource::<DefaultController>();
    let saved = world
        .get_resource::<TuningStore>()
        .map(|store| TuningStore::load(store.path()));
    match saved {
        Some(Ok((_, tuning))) => world.insert_resource::<Tuning>(tuning),
        Some(Err(error)) => warn!("The replay's tuning stays: {error}"),
        None => {}
    }
}

/// Apply the orders given after the tick before this one, in log order.
pub(super) fn apply_due_orders(world: &mut World) {
    let completed = fixed_tick(world) - 1;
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
    let playback = world.resource::<ReplayPlayback>();
    let recorded = playback
        .file
        .checksums
        .get(playback.compared)
        .filter(|mark| mark.tick == tick)
        .copied();
    let differs = recorded.map(|recorded| record::mark(world, tick) != recorded);
    let mut playback = world.resource_mut::<ReplayPlayback>();
    playback.tick = tick;
    if let Some(differs) = differs {
        playback.compared += 1;
        if differs && playback.first_mismatch.is_none() {
            playback.first_mismatch = Some(tick);
            error!("Replay DIVERGED at {} (tick {tick})", clock(tick));
        }
    }
    if !playback.ended() {
        return;
    }
    match playback.first_mismatch {
        None => info!(
            "Replay ended at {}: all {} checksums matched",
            clock(tick),
            playback.compared
        ),
        Some(first) => warn!(
            "Replay ended at {}: it diverged at {}",
            clock(tick),
            clock(first)
        ),
    }
    world.resource_mut::<Time<Virtual>>().pause();
    let mut fixed = world.resource_mut::<Time<Fixed>>();
    let overstep = fixed.overstep();
    fixed.discard_overstep(overstep);
}
