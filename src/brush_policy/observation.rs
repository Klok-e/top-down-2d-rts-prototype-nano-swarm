//! The game state a policy observes.

use bevy::prelude::{IVec2, Vec2};

use crate::{
    intent::{IntentGrid, IntentKind},
    nanobot::{DefenderRoles, HeldCell, NanobotType, Objective, SwarmId},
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
    /// Minerals held in operational Stockpiles and Production Facilities.
    pub banked: u32,
    /// An operational Production Facility has a full hopper and no demand to fill.
    pub production_idle: bool,
    /// Workers the swarm wants gathering.
    pub gather_quota: u32,
    /// Population Demand in [`NanobotType::index`] order.
    pub demand: [u32; NanobotType::COUNT],
    /// The cell the swarm is growing into, with its Muster Cell and whether it
    /// is contested.
    pub objective: Option<Objective>,
    /// The Root's health as a share of `root_health`; zero without a Root.
    pub root_health: f32,
    /// Living Defenders by role, as agent control reports them.
    pub defenders: DefenderRoles,
    /// While the Objective is contested, the gathered count that sets the
    /// next group of its Wave out; otherwise zero.
    pub wave_ready: u32,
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
    PowerStation,
    Filament,
}

impl StructureKind {
    pub const COUNT: usize = 5;

    /// The owned intent that must cover the whole Building Footprint.
    pub fn placement_intent(self) -> IntentKind {
        match self {
            Self::Source => IntentKind::Gather,
            Self::Facility | Self::Sink | Self::PowerStation | Self::Filament => IntentKind::Build,
        }
    }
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
    /// False for a built Production Facility without power.
    pub powered: bool,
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

pub struct Observation<'a> {
    pub tick: u64,
    pub grid: &'a IntentGrid,
    pub reachability: &'a SwarmReachabilityMap,
    pub terrain: &'a [Obstacle],
    pub swarms: &'a [SwarmState],
    pub bots: &'a [BotState],
    pub structures: &'a [StructureState],
    pub deposits: &'a [DepositState],
    /// Every swarm's Held Cells.
    pub held: &'a [(IVec2, HeldCell)],
    pub tuning: &'a Tuning,
}
