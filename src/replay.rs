//! Replays: the orders of a match are logged as it is played, saved with what
//! the match started from, and played again by the game, which checks itself
//! against the checksums the recorded match left ([ADR 0087]).
//!
//! The tick invariant: orders fall between fixed ticks, and an order logged at
//! a count of N completed ticks is in effect for tick N + 1. Playback applies
//! it in [`BeforeTick`] of tick N + 1, before any other system of that tick.
//!
//! [ADR 0087]: ../docs/adr/0087-a-replay-is-the-orders-of-a-match.md

mod file;
mod order;
mod playback;
mod record;

pub use file::{ChecksumMark, Controller, FORMAT, LoggedOrder, ReplayFile};
pub use order::{MatchOrder, OrderRefusal, OrderSource, apply_order, give_order};
pub use playback::{ReplayPlayback, install};
pub use record::{MatchRecorder, SavedReplay, save};

pub(crate) use playback::leave;
pub(crate) use record::start_session;

use std::path::PathBuf;

use bevy::{app::FixedMainScheduleOrder, ecs::schedule::ScheduleLabel, prelude::*};

/// Fixed ticks between two checksums of a recorded match.
pub const MARK_EVERY: u64 = 600;

/// Runs before everything else of a fixed tick, with the clock already at it.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct BeforeTick;

/// Runs after everything else of a fixed tick.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct AfterTick;

/// How matches are recorded and where they are saved.
#[derive(Resource, Debug, Clone)]
pub struct ReplaySettings {
    pub mark_every: u64,
    /// Where a replay goes when its saver names no path.
    pub directory: Option<PathBuf>,
    /// Save every match that ends in an outcome.
    pub save_at_outcome: bool,
}

impl Default for ReplaySettings {
    fn default() -> Self {
        Self {
            mark_every: MARK_EVERY,
            directory: crate::user_config::directory().map(|root| root.join("replays")),
            save_at_outcome: false,
        }
    }
}

pub struct ReplayPlugin;

impl Plugin for ReplayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ReplaySettings>()
            .init_schedule(BeforeTick)
            .init_schedule(AfterTick)
            .add_systems(
                BeforeTick,
                playback::apply_due_orders.run_if(resource_exists::<ReplayPlayback>),
            )
            .add_systems(
                AfterTick,
                (
                    record::record_tick.run_if(resource_exists::<MatchRecorder>),
                    playback::check_tick.run_if(resource_exists::<ReplayPlayback>),
                )
                    .chain(),
            );
        let mut order = app.world_mut().resource_mut::<FixedMainScheduleOrder>();
        order.insert_before(FixedFirst, BeforeTick);
        order.insert_after(FixedLast, AfterTick);
    }
}

/// Match time as minutes and seconds.
pub(crate) fn clock(ticks: u64) -> String {
    let seconds = ticks / crate::SIMULATION_HZ as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}
