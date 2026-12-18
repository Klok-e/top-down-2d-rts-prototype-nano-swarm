//! The Strategic Controller's view of the game: what it sees, the edits it can
//! choose, and the cadence it plays at.
//!
//! Every [`DECISION_PERIOD_TICKS`] a swarm's controller encodes the board from
//! that swarm's perspective and chooses single-cell edits until it stops,
//! waiting by stopping before the first. An edit claims or releases a cell and
//! goes through the same write rules as a player's.

pub mod action;
pub mod board;
pub mod encoding;
pub mod model;
pub mod observation;
pub mod plan;
pub mod worker;

pub use action::{BrushAction, ClaimEdit};
pub use board::{Board, CELLS, SIDE};
pub use encoding::{
    Encoder, INPUT_BYTES, InputNames, PLANES, RETIRED_PLANES, RETIRED_SCALARS, SCALARS,
    SCHEMA_VERSION,
};
pub use model::{BrushModel, ModelError, gameplay_balance};
pub use observation::{
    AttackState, BotState, DepositState, Observation, StrongholdState, StructureKind,
    StructureState, SwarmState,
};
pub use plan::{
    ATTACK_ODDS_MARGIN, ATTACK_READY_FRACTION, ArmyOrder, ArmyRules, CANCEL_BELOW_FRACTION,
    DEFENDER_TARGET_FLOOR, DEFENDERS_PER_HELD_CLAIM, Plan, SHARE_PER_WANTED_CELL,
    UPKEEP_SHARE_OF_INCOME_PERCENT, defender_target,
};

/// Fixed ticks between a swarm's decisions.
pub const DECISION_PERIOD_TICKS: u64 = 30;
