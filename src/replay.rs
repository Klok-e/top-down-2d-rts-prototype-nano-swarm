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
mod library;
mod order;
mod playback;
mod record;

pub use file::{ChecksumMark, Controller, FORMAT, LoggedOrder, ReplayFile};
pub use library::{REPLAYS_A_PAGE, ReplayLibrary, ReplayRow, ReplaySummary};
pub use order::{MatchOrder, OrderRefusal, OrderSource, apply_order, give_order};
pub use playback::{ReplayPlayback, install};
pub use record::{MatchRecorder, SavedReplay, save, start_recording};

pub(crate) use playback::leave;
pub(crate) use record::save_unfinished;

use std::path::PathBuf;

use bevy::{app::FixedMainScheduleOrder, ecs::schedule::ScheduleLabel, prelude::*};

/// Fixed ticks between two checksums of a recorded match.
pub const MARK_EVERY: u64 = 600;

/// Fixed ticks a match without an outcome must have run to be saved by itself.
pub const SHORTEST_UNFINISHED: u64 = 60 * crate::SIMULATION_HZ as u64;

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
    /// Another directory whose replays the menu lists.
    pub extra_directory: Option<PathBuf>,
    /// Save every match that ends: at its outcome or, once it has run for
    /// [`SHORTEST_UNFINISHED`], when its session ends without one.
    pub save_by_itself: bool,
}

impl Default for ReplaySettings {
    fn default() -> Self {
        Self {
            mark_every: MARK_EVERY,
            directory: crate::user_config::directory().map(|root| root.join("replays")),
            extra_directory: None,
            save_by_itself: false,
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
            )
            .add_systems(Last, record::save_unfinished.run_if(on_message::<AppExit>));
        let mut order = app.world_mut().resource_mut::<FixedMainScheduleOrder>();
        order.insert_before(FixedFirst, BeforeTick);
        order.insert_after(FixedLast, AfterTick);
    }
}

/// Whether uncommitted changes went into this build: its revision does not say
/// which rules it plays by.
const MODIFIED_BUILD: bool = matches!(env!("NANO_SWARM_DIRTY_WORKTREE").as_bytes(), b"true");

/// `at` by the clock and calendar of this machine.
fn local_time(at: std::time::SystemTime) -> libc::tm {
    let seconds = at
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as libc::time_t);
    let mut parts = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: both pointers are valid for the call, and a zeroed `tm` is a
    // valid value should the conversion fail.
    unsafe {
        libc::localtime_r(&seconds, parts.as_mut_ptr());
        parts.assume_init()
    }
}

/// The match clock's reading after `ticks` fixed ticks.
pub(crate) fn clock(ticks: u64) -> String {
    crate::watch::minutes_text(std::time::Duration::from_secs(
        ticks / crate::SIMULATION_HZ as u64,
    ))
}
