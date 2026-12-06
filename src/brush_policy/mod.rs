//! The learned brush policy's view of the game: what it sees, the edits it can
//! choose, and the cadence it plays at.
//!
//! Every [`DECISION_PERIOD_TICKS`] a swarm's controller encodes the board from
//! that swarm's perspective and chooses single-cell edits until it stops,
//! waiting by stopping before the first. Edits go through the same write rules
//! as player paint.

pub mod action;
pub mod board;
pub mod encoding;
pub mod model;
pub mod observation;
pub mod worker;

pub use action::{BrushAction, IntentEdit, IntentEditAction};
pub use board::{Board, CELLS, SIDE};
pub use encoding::{Encoder, INPUT_BYTES, PLANES, SCALARS};
pub use model::{BrushModel, ModelError, gameplay_balance};
pub use observation::{
    BotState, DepositState, Observation, StructureKind, StructureState, SwarmState,
};

/// Fixed ticks between a swarm's decisions.
pub const DECISION_PERIOD_TICKS: u64 = 30;

/// Identifies the observation and action layout a model was trained on.
pub const SCHEMA_VERSION: u32 = 2;
