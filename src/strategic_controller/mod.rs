//! Pure strategic intent planning.
//!
//! Controllers receive an immutable snapshot of the exact simulation state and
//! return edits which the runtime applies only for [`Controller::owner`]. The
//! module never writes ECS state or chooses work for individual nanobots.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use crate::tuning::{AutonomyTuning, ChargeTuning, LogisticsTuning};

use bevy::prelude::{IVec2, Vec2};

use crate::{
    intent::{IntentGrid, IntentKind},
    nanobot::{HaulEconomy, NanobotType, SwarmEconomy, SwarmId},
    navigation::{Obstacle, RouteGoal, RouteOutcome},
    reachability::SwarmReachabilityMap,
};

/// Maximum accounted planner operations shared by all decisions in one review window.
pub const PLANNING_WORK_BUDGET: usize = 100_000;
const WORK_WINDOW_TICKS: u64 = crate::SIMULATION_HZ as u64 / 2;
pub(crate) const MINE_OBSERVATION_TICKS: u64 = 12 * crate::SIMULATION_HZ as u64;

const EDIT_WORK_RESERVE: usize = 4_096;
const MAX_ACTIVE_CELLS: usize = 256;
const EXPANSION_PLAN_CELLS: usize = 96;
const MAX_PLAN_CELLS: usize = EDIT_WORK_RESERVE / 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwarmState {
    pub id: SwarmId,
    pub home: Vec2,
    /// Minerals currently held in this swarm’s operational structure buffers.
    pub minerals: u32,
    pub mineral_income_per_second: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BotState {
    pub id: u64,
    pub owner: SwarmId,
    pub kind: NanobotType,
    pub position: Vec2,
    pub health: u32,
    pub max_health: u32,
    pub charge: f32,
    pub max_charge: f32,
    pub cargo: u32,
    pub displacement: Vec2,
    pub defender_duty: DefenderDuty,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum DefenderDuty {
    #[default]
    Available,
    Unavailable,
    RespondingTo(Vec2),
    StagingAt(IVec2),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureKind {
    Facility,
    Source,
    Sink,
    Charger,
    Planned,
    Other,
}

impl StructureKind {
    fn counts_for_elimination(self) -> bool {
        matches!(
            self,
            Self::Facility | Self::Source | Self::Sink | Self::Charger
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StructureState {
    pub id: u64,
    pub owner: SwarmId,
    pub position: Option<Vec2>,
    pub kind: StructureKind,
    pub operational: bool,
    pub health: u32,
    pub max_health: u32,
    pub minerals: u32,
}

/// The physical bounds of an owned structure that still relies on Build intent.
#[derive(Debug, Clone, Copy)]
pub struct BuildFootprint {
    pub owner: SwarmId,
    pub center: Vec2,
    pub half: Vec2,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepositState {
    pub id: u64,
    pub owner: Option<SwarmId>,
    pub position: Vec2,
    pub amount: u32,
    pub radius: f32,
}

/// A shared navigation query. Ask for each work unit and return no outcome
/// if the planner denies further work.
pub type RouteQuery<'a> =
    dyn Fn(Vec2, RouteGoal, &mut dyn FnMut() -> bool) -> Option<RouteOutcome> + 'a;

#[derive(Debug, Clone, Copy, Default)]
pub struct MineObservation {
    pub worker_capacity: u32,
    pub active_workers: u32,
    pub unladen_gatherers: u32,
    pub delivered_minerals: u64,
    pub completed_dropoffs: u32,
    pub observation_ticks: u64,
    pub ticks_since_dropoff: Option<u64>,
    /// Physically supported Sources in drop-off range, even during an interruption.
    pub covered_sources: u32,
    /// Source viability for the requested service check.
    /// None means the snapshot did not establish whether service is possible.
    pub source_path: Option<bool>,
    pub sustained_dropoffs: bool,
    pub pressure: MinePressure,
}

impl MineObservation {
    pub fn is_saturated(&self) -> bool {
        self.worker_capacity > 0
            && self.active_workers >= self.worker_capacity
            && self.sustained_dropoffs
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MinePressure {
    /// Resolved damage in the Gather and Build areas, in that order.
    pub recent_damage: [u64; 2],
    pub ongoing_damage: u64,
    pub armed_defenders: u32,
    pub armed_presence_ticks: u64,
    pub ticks_since_attack_during_presence: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub enum SourceCheck {
    Existing,
    Restore,
    Claim {
        allow_construction: bool,
        defer_placement: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub enum MineObservationAt<'a> {
    Service {
        gather: IVec2,
        other_gather: &'a [IVec2],
        source_check: SourceCheck,
    },
    Defense([IVec2; 2]),
}

/// Recent Worker activity and completed deliveries, with Source or hostile observations.
pub type MineQuery<'a> = dyn Fn(
        SwarmId,
        &DepositState,
        MineObservationAt<'_>,
        &mut dyn FnMut() -> bool,
    ) -> Option<MineObservation>
    + 'a;

#[derive(Debug, Clone, Copy, Default)]
pub struct EconomyObservation {
    pub delivered_per_second: f32,
    pub gather: SwarmEconomy,
    pub haul: Option<HaulEconomy>,
    pub low_reserve_ticks: u64,
    pub upkeep_workers: u32,
    pub committed_haulers: u32,
    /// An operational Production Facility has a full hopper and nothing to produce.
    pub idle_full_production: bool,
}

#[derive(Clone, Copy)]
pub struct SupplyState<'a> {
    pub economies: &'a BTreeMap<SwarmId, EconomyObservation>,
    pub logistics: &'a LogisticsTuning,
}

/// Requested fighting Defenders with timely first-pulse service under the review allowance.
pub type FrontlineServiceQuery<'a> =
    dyn Fn(SwarmId, &[&BotState], &mut dyn FnMut() -> bool) -> Vec<u64> + 'a;

pub struct ChargerSupport {
    pub region: crate::nanobot::InteractionRegion,
    pub id: u64,
    pub owner: SwarmId,
    pub center: Vec2,
    pub half: Vec2,
    pub stocked: bool,
    pub planned: bool,
    pub pending: bool,
    pub rotating: bool,
    pub promised: Vec<u64>,
    /// Defenders whose most recent rotation used this Charger.
    pub users: Vec<u64>,
}

/// Count timely first pulses for these Defenders using only the retained Charger IDs.
pub type HandoffServiceQuery<'a> =
    dyn Fn(SwarmId, &[u64], &[&BotState], &mut dyn FnMut() -> bool) -> usize + 'a;

/// Check recovery service for the displaced force, including empty Defenders that can still rotate.
pub type WithdrawalServiceQuery<'a> =
    dyn Fn(SwarmId, u64, bool, &[&BotState], &mut dyn FnMut() -> bool) -> bool + 'a;

#[derive(Clone, Copy, Default)]
pub struct FrontlineSupport<'a> {
    pub chargers: &'a [ChargerSupport],
    pub handoff_service: Option<&'a HandoffServiceQuery<'a>>,
    pub withdrawal_service: Option<&'a WithdrawalServiceQuery<'a>>,
    pub rout_safe: Option<&'a dyn Fn(SwarmId, IVec2) -> bool>,
}

pub struct GameState<'a> {
    pub frontline_support: FrontlineSupport<'a>,
    pub frontline_service: Option<&'a FrontlineServiceQuery<'a>>,
    pub grid: &'a IntentGrid,
    pub swarms: &'a [SwarmState],
    pub bots: &'a [BotState],
    pub structures: &'a [StructureState],
    pub build_footprints: &'a [BuildFootprint],
    pub deposits: &'a [DepositState],
    pub terrain: &'a [Obstacle],
    pub charge: &'a ChargeTuning,
    /// Present for gameplay controllers; omitted by terrain-agnostic unit fixtures.
    pub reachability: Option<&'a SwarmReachabilityMap>,
    pub route_query: Option<&'a RouteQuery<'a>>,
    pub mine_query: Option<&'a MineQuery<'a>>,
    pub supply: Option<SupplyState<'a>>,
    pub tick: u64,
    pub finished: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentEditAction {
    Paint,
    Erase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntentEdit {
    pub cell: IVec2,
    pub kind: IntentKind,
    pub action: IntentEditAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub edits: Vec<IntentEdit>,
    pub explanation: String,
    pub reviewed: bool,
    pub work_units: usize,
}

impl Decision {
    fn idle(explanation: impl Into<String>) -> Self {
        Self {
            edits: Vec::new(),
            explanation: explanation.into(),
            reviewed: false,
            work_units: 0,
        }
    }
}

#[derive(Debug)]
pub struct Controller {
    owner: SwarmId,
    state: lifecycle::PlannerState,
}

#[derive(Debug, Clone)]
struct IntentPlan {
    objective: Objective,
    owned_deposits: Vec<economy::OwnedDeposit>,
    mine_recovery: economy::MineRecovery,
    attack: Option<AttackObligation>,
    mine_defense: Option<u64>,
    protected_home: Option<IVec2>,
    frontline: Option<frontline::Frontline>,
    key_charger: Option<u64>,
    /// Cached withdrawal paint is reconciled against current service when selected.
    supported_chargers: Option<BTreeSet<u64>>,
    paint_capacity: usize,
    desired: Arc<HashSet<DesiredIntent>>,
    withdrawal: Option<WithdrawalPaint>,
    reachability: Option<SwarmReachabilityMap>,
    grid_size: IVec2,
}

#[derive(Debug, Clone)]
struct WithdrawalPaint {
    desired: Arc<HashSet<DesiredIntent>>,
}

#[derive(Debug, Default)]
struct PlanValidation {
    unreachable_paint: HashSet<DesiredIntent>,
    lost_deposit: Option<u64>,
    invalidation: Option<String>,
    can_reuse_economic_paint: bool,
    attack_progressed: bool,
    covered_attack: bool,
    covered_attack_movement: bool,
}

#[derive(Debug, Clone)]
struct PlanCandidate {
    objective: Objective,
    attack: Option<AttackObligation>,
    anchor: IVec2,
    attack_target: Option<IVec2>,
    approach: Option<RouteGoal>,
    score: f32,
    protected_home: Option<IVec2>,
}

impl PlanCandidate {
    fn hold_home(anchor: IVec2) -> Self {
        Self {
            objective: Objective::HoldHome,
            anchor,
            attack: None,
            attack_target: None,
            approach: None,
            score: 0.0,
            protected_home: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttackTargetKind {
    Structure,
    Nanobot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AttackObligation {
    kind: AttackTargetKind,
    id: u64,
    cell: IVec2,
    health: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Objective {
    HoldHome,
    ContestDeposit(u64),
    RaidDeposit { deposit: u64, target: u64 },
    DenyDeposit(u64),
    PushHome(SwarmId),
    AttackStructure(u64),
    HuntRemnant(u64),
}

impl Objective {
    fn needs_ready_force(self) -> bool {
        matches!(
            self,
            Self::RaidDeposit { .. }
                | Self::DenyDeposit(_)
                | Self::PushHome(_)
                | Self::AttackStructure(_)
                | Self::HuntRemnant(_)
        )
    }

    fn priority(self) -> u8 {
        match self {
            Self::ContestDeposit(_) => 5,
            Self::RaidDeposit { .. }
            | Self::DenyDeposit(_)
            | Self::PushHome(_)
            | Self::AttackStructure(_)
            | Self::HuntRemnant(_) => 3,
            Self::HoldHome => 0,
        }
    }

    fn label(self) -> String {
        match self {
            Self::HoldHome => "hold the home economy".to_string(),
            Self::ContestDeposit(id) => format!("contest neutral Resource Deposit {id}"),
            Self::RaidDeposit { deposit, target } => {
                format!("raid enemy Resource Deposit {deposit} at target {target}")
            }
            Self::DenyDeposit(id) => format!("raid enemy Resource Deposit {id}"),
            Self::PushHome(swarm) => format!("push enemy home of Swarm {}", swarm.0),
            Self::AttackStructure(id) => format!("attack remaining structure {id}"),
            Self::HuntRemnant(id) => format!("hunt remaining Nanobot {id}"),
        }
    }
}

impl IntentPlan {
    fn append_context(&self, explanation: &mut String) {
        if let Some(front) = &self.frontline {
            explanation.push_str(&format!(", Frontline at {}", front.edge));
        }
        if let Some(deposit) = self.mine_defense {
            explanation.push_str(&format!(", temporary Defend at Resource Deposit {deposit}"));
        }
        explanation.push_str(&format!(
            ", owned Resource Deposits {:?}",
            self.owned_deposits
                .iter()
                .map(|mine| mine.id)
                .collect::<Vec<_>>()
        ));
    }

    fn is_coordinated(&self) -> bool {
        let mut kinds = [false; IntentKind::COUNT];
        for intent in self.desired.iter() {
            kinds[intent.kind.index()] = true;
        }
        kinds[IntentKind::Build.index()]
            && kinds[IntentKind::Defend.index()]
            && kinds[IntentKind::Corridor.index()]
            && (self.owned_deposits.is_empty() || kinds[IntentKind::Gather.index()])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct DesiredIntent {
    cell: IVec2,
    kind: IntentKind,
}

#[derive(Debug, Default)]
struct ForceEstimate {
    friendly_strength: f32,
    enemy_strength: f32,
}

mod economy;
mod frontline;
mod growth;
mod lifecycle;
mod materialize;
mod raid;
mod spending;
mod strategy;

#[cfg(test)]
mod tests;
