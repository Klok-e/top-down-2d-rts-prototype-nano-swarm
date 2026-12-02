//! Strategic intent planning.
//!
//! A [`Controller`] receives an immutable [`Observation`] of the simulation
//! and returns paint and erase edits that the runtime applies only for
//! [`Controller::owner`]. It never writes ECS state or chooses work for
//! individual nanobots.
//!
//! Each review rebuilds the whole Intent Plan from a few spatial fields over
//! a terrain graph computed once per scenario:
//! - the economy keeps mines, the base's Build room, and Corridors home;
//! - the military moves a Frontline of Defend paint toward one objective,
//!   advancing only with local superiority and Charger support nearby;
//! - territory grows while minerals bank up, which raises Defender demand.
//!
//! Persistent state is limited to commitments that need continuity: claimed
//! mines, the Frontline, the objective, and chosen Build room and territory.

use std::collections::{BTreeSet, HashMap};

use bevy::prelude::{IVec2, Vec2};

use crate::{
    ZONE_BLOCK_SIZE,
    intent::{IntentGrid, IntentKind},
    nanobot::{NanobotType, SwarmId},
    navigation::Obstacle,
    reachability::SwarmReachabilityMap,
    tuning::{ChargeTuning, StrategyTuning},
};

mod economy;
mod forces;
mod military;
mod paint;
mod terrain;

#[cfg(test)]
mod tests;

use forces::Forces;
use terrain::{Field, TerrainGraph};

/// One swarm's home and economy as the controller sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwarmState {
    pub id: SwarmId,
    pub home: Vec2,
    /// Minerals per second extracted over the recent window.
    pub income: f32,
    /// Minerals held in operational structures.
    pub banked: u32,
    /// An operational Production Facility has a full hopper and no demand to fill.
    pub production_idle: bool,
    /// Workers the swarm wants gathering.
    pub gather_quota: u32,
    /// Population Demand in [`NanobotType::index`] order.
    pub demand: [u32; NanobotType::COUNT],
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
    /// False while recharging, disengaged, or routing.
    pub available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructureKind {
    Facility,
    Source,
    Sink,
    Charger,
}

impl StructureKind {
    /// The owned intent that must cover the whole Building Footprint.
    pub fn placement_intent(self) -> IntentKind {
        match self {
            Self::Facility | Self::Sink => IntentKind::Build,
            Self::Source => IntentKind::Gather,
            Self::Charger => IntentKind::Defend,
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
    pub finished: bool,
    pub grid: &'a IntentGrid,
    pub reachability: &'a SwarmReachabilityMap,
    pub terrain: &'a [Obstacle],
    pub swarms: &'a [SwarmState],
    pub bots: &'a [BotState],
    pub structures: &'a [StructureState],
    pub deposits: &'a [DepositState],
    pub charge: &'a ChargeTuning,
    /// Nanobot travel speed in world units per tick.
    pub bot_speed: f32,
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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Decision {
    pub edits: Vec<IntentEdit>,
    /// Present when the controller reviewed its plan.
    pub explanation: Option<String>,
}

#[derive(Debug)]
pub struct Controller {
    owner: SwarmId,
    planner: Planner,
}

impl Controller {
    pub fn new(owner: SwarmId) -> Self {
        Self {
            owner,
            planner: Planner::default(),
        }
    }

    pub fn owner(&self) -> SwarmId {
        self.owner
    }

    /// Review on the next decision instead of waiting for the review period.
    pub fn request_review(&mut self) {
        self.planner.review_requested = true;
    }

    /// Mines this controller has committed to, by deposit ID.
    pub fn claimed_mines(&self) -> impl Iterator<Item = u64> + '_ {
        self.planner.economy.mines.iter().copied()
    }

    /// Whether the next decision at `tick` reviews the plan.
    pub fn due(&self, tuning: &StrategyTuning, tick: u64) -> bool {
        self.planner.review_requested
            || self
                .planner
                .last_review
                .is_none_or(|last| tick < last || tick - last >= tuning.review_period_ticks.max(1))
    }

    pub fn decide(&mut self, tuning: &StrategyTuning, observation: &Observation<'_>) -> Decision {
        if observation.finished || !self.due(tuning, observation.tick) {
            return Decision::default();
        }
        self.planner.review_requested = false;
        self.planner.last_review = Some(observation.tick);
        self.planner.review(self.owner, tuning, observation)
    }
}

#[derive(Debug, Default)]
struct Planner {
    review_requested: bool,
    last_review: Option<u64>,
    terrain: Option<(SwarmReachabilityMap, TerrainGraph)>,
    paintable: HashMap<IVec2, bool>,
    economy: economy::EconomyState,
    military: military::MilitaryState,
    territory: paint::TerritoryState,
}

/// Everything a review derives from one observation.
struct Context<'a> {
    owner: SwarmId,
    tuning: &'a StrategyTuning,
    observation: &'a Observation<'a>,
    terrain: &'a TerrainGraph,
    me: SwarmState,
    /// Path distance from this swarm's economic anchors.
    base: Field,
    /// Path distance from every hostile structure and home.
    hostile: Field,
    /// Path distance from hostile homes only.
    hostile_homes: Field,
    forces: Forces,
}

impl Context<'_> {
    fn own_structures(&self) -> impl Iterator<Item = &StructureState> + '_ {
        self.observation
            .structures
            .iter()
            .filter(|structure| structure.owner == self.owner)
    }

    fn hostile_structures(&self) -> impl Iterator<Item = &StructureState> + '_ {
        self.observation
            .structures
            .iter()
            .filter(|structure| structure.owner != self.owner)
    }

    fn home_cell(&self) -> IVec2 {
        world_to_cell(self.me.home)
    }

    /// Whether this cell lies on this swarm's side of the map.
    fn on_our_side(&self, cell: IVec2) -> bool {
        let base = self.base.get(self.terrain, cell);
        base.is_finite() && base <= self.hostile.get(self.terrain, cell)
    }
}

impl Planner {
    fn review(
        &mut self,
        owner: SwarmId,
        tuning: &StrategyTuning,
        observation: &Observation<'_>,
    ) -> Decision {
        let Some(me) = observation
            .swarms
            .iter()
            .find(|swarm| swarm.id == owner)
            .copied()
        else {
            return Decision {
                edits: Vec::new(),
                explanation: Some("the swarm has no home".into()),
            };
        };
        if self
            .terrain
            .as_ref()
            .is_none_or(|(map, _)| !map.same_boundary(observation.reachability))
        {
            let anchors = observation
                .deposits
                .iter()
                .map(|deposit| deposit.position)
                .chain(observation.swarms.iter().map(|swarm| swarm.home));
            let graph =
                TerrainGraph::build(me.home, observation.terrain, anchors, observation.grid);
            self.terrain = Some((observation.reachability.clone(), graph));
            self.paintable.clear();
        }
        let (_, terrain) = self.terrain.as_ref().expect("terrain was just analysed");
        let base = terrain.field(
            economy::anchor_cells(owner, observation, &self.economy.mines, me.home)
                .into_iter()
                .map(|cell| (cell, 0.0)),
        );
        let hostile = terrain.field(
            observation
                .structures
                .iter()
                .filter(|structure| structure.owner != owner && !structure.planned)
                .map(|structure| world_to_cell(structure.center))
                .chain(
                    observation
                        .swarms
                        .iter()
                        .filter(|swarm| swarm.id != owner)
                        .map(|swarm| world_to_cell(swarm.home)),
                )
                .map(|cell| (cell, 0.0)),
        );
        let hostile_homes = terrain.field(
            observation
                .swarms
                .iter()
                .filter(|swarm| swarm.id != owner)
                .map(|swarm| (world_to_cell(swarm.home), 0.0)),
        );
        let forces = Forces::observe(owner, observation, terrain);
        let context = Context {
            owner,
            tuning,
            observation,
            terrain,
            me,
            base,
            hostile,
            hostile_homes,
            forces,
        };
        let mut desired = paint::Desired::default();
        let economy = self
            .economy
            .plan(&context, self.military.front(), &mut desired);
        let military = self.military.plan(&context, &economy, &mut desired);
        let territory = self.territory.plan(&context, &mut desired);
        let paintable = &mut self.paintable;
        let mut can_paint = |cell: IVec2| {
            *paintable.entry(cell).or_insert_with(|| {
                terrain.is_open(cell)
                    && observation
                        .reachability
                        .contains(owner, cell, observation.grid)
            })
        };
        let edits = desired.edits(owner, observation.grid, tuning, &mut can_paint);
        Decision {
            explanation: Some(format!(
                "{military}; {economy}; {territory}; {} edits",
                edits.len()
            )),
            edits,
        }
    }
}

pub(crate) fn world_to_cell(position: Vec2) -> IVec2 {
    (position / ZONE_BLOCK_SIZE).floor().as_ivec2()
}

/// Intent cells covered by a Building Footprint.
fn footprint_cells(structure: &StructureState) -> impl Iterator<Item = IVec2> {
    crate::nanobot::footprint_intent_cells(structure.center, structure.half)
}

fn chebyshev(a: IVec2, b: IVec2) -> i32 {
    (a - b).abs().max_element()
}

/// Cells in row-major order, for deterministic iteration.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct CellSet(BTreeSet<(i32, i32)>);

impl CellSet {
    pub(crate) fn contains(&self, cell: IVec2) -> bool {
        self.0.contains(&(cell.y, cell.x))
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = IVec2> + '_ {
        self.0.iter().map(|&(y, x)| IVec2::new(x, y))
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(IVec2) -> bool) {
        self.0.retain(|&(y, x)| keep(IVec2::new(x, y)));
    }
}

impl FromIterator<IVec2> for CellSet {
    fn from_iter<I: IntoIterator<Item = IVec2>>(cells: I) -> Self {
        Self(cells.into_iter().map(|cell| (cell.y, cell.x)).collect())
    }
}

impl Extend<IVec2> for CellSet {
    fn extend<I: IntoIterator<Item = IVec2>>(&mut self, cells: I) {
        self.0
            .extend(cells.into_iter().map(|cell| (cell.y, cell.x)));
    }
}
