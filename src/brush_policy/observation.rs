//! The game state a policy observes.

use bevy::prelude::{IVec2, Vec2};

use crate::{
    claim::ClaimGrid,
    nanobot::{DefenderRoles, HeldCell, NanobotType, SwarmId},
    navigation::Obstacle,
    reachability::SwarmReachabilityMap,
    tuning::Tuning,
};

/// One swarm's home and economy as a policy sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwarmState {
    pub id: SwarmId,
    pub home: Vec2,
    /// Minerals per second extracted over the recent window.
    pub income: f32,
    /// Minerals per second the swarm's ground can yield (`income_capacity`).
    pub income_capacity: f32,
    /// Minerals held in operational Stockpiles and Production Facilities.
    pub banked: u32,
    /// An operational Production Facility has a full hopper and no demand to fill.
    pub production_idle: bool,
    /// Workers the swarm wants gathering.
    pub gather_quota: u32,
    /// Population Demand in [`NanobotType::index`] order.
    pub demand: [u32; NanobotType::COUNT],
    /// Living Defenders by role, as agent control reports them.
    pub defenders: DefenderRoles,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BotState {
    pub id: u64,
    pub owner: SwarmId,
    pub kind: NanobotType,
    pub position: Vec2,
    pub health: u32,
    pub max_health: u32,
    /// Whether the Defender stands on its swarm's live ground.
    pub buffed: bool,
    /// False while routing.
    pub available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructureKind {
    Facility,
    Source,
    Sink,
    Filament,
}

impl StructureKind {
    pub const COUNT: usize = 4;
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StructureState {
    pub id: u64,
    pub owner: SwarmId,
    pub kind: StructureKind,
    /// A Planned Structure that is not yet complete.
    pub planned: bool,
    pub center: Vec2,
    pub half: Vec2,
    pub operational: bool,
    /// Remaining share of full health.
    pub condition: f32,
    pub minerals: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepositState {
    pub id: u64,
    /// Scenario-assigned extraction rights; `None` for neutral deposits.
    pub exclusive: Option<SwarmId>,
    pub position: Vec2,
    pub radius: f32,
    pub amount: u32,
    pub capacity: u32,
}

/// One Stronghold, and the Attack ordered from it, as its swarm's controller
/// sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrongholdState {
    pub owner: SwarmId,
    pub cell: IVec2,
    /// Percent of the swarm's Defenders it calls.
    pub share: u32,
    /// The Defenders its share asks for.
    pub size: u32,
    /// Called Defenders standing in it.
    pub standing: u32,
    /// The Attack ordered from it, if one is out.
    pub attack: Option<AttackState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackState {
    pub target: IVec2,
    /// Living members of its Wave.
    pub alive: u32,
    /// Members that have set out.
    pub set_out: u32,
}

pub struct Observation<'a> {
    pub tick: u64,
    pub grid: &'a ClaimGrid,
    pub reachability: &'a SwarmReachabilityMap,
    pub terrain: &'a [Obstacle],
    pub swarms: &'a [SwarmState],
    pub bots: &'a [BotState],
    pub structures: &'a [StructureState],
    pub deposits: &'a [DepositState],
    /// Every swarm's Strongholds.
    pub strongholds: &'a [StrongholdState],
    /// Every swarm's Held Cells.
    pub held: &'a [(IVec2, HeldCell)],
    pub tuning: &'a Tuning,
}
