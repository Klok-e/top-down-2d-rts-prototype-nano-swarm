//! The policy's observation: byte planes over the board plus byte scalars,
//! always from the acting swarm's perspective.

use std::collections::VecDeque;

use bevy::prelude::{IVec2, Vec2};

use super::{
    Board, BotState, CELLS, IntentEdit, IntentEditAction, Observation, SIDE, StructureKind,
    StructureState,
};
use crate::{
    ZONE_BLOCK_SIZE,
    intent::IntentKind,
    nanobot::{NanobotType, SwarmId, defender_strength_multiplier, footprint_intent_cells},
};

/// Defender positions this many decisions ago show where forces are heading.
const HISTORY_DECISIONS: usize = 10;
/// Per-decision decay of the marks that own edits leave.
const EDIT_DECAY: f32 = 0.9;
/// Terrain samples per cell side.
const TERRAIN_SAMPLES: i32 = 8;
/// Full scale of the elapsed-time scalar.
const LONG_MATCH_TICKS: f32 = 108_000.0;

macro_rules! layout {
    ($name:ident, $enum:ident { $($variant:ident),* $(,)? }) => {
        #[derive(Clone, Copy)]
        #[allow(dead_code)] // Groups are written from their first member.
        enum $enum { $($variant),* }

        /// Input names in storage order.
        pub const $name: &[&str] = &[$(stringify!($variant)),*];
    };
}

// The first five planes decide which edits are legal.
layout!(
    PLANES,
    Plane {
        OwnGather,
        OwnBuild,
        OwnDefend,
        OwnCorridor,
        Reachable,
        OpenGround,
        Column,
        Row,
        OwnHome,
        HostileHome,
        Deposit,
        OwnDeposit,
        HostileDeposit,
        OwnFacility,
        OwnSource,
        OwnSink,
        OwnStation,
        OwnLine,
        OwnPlan,
        OwnMinerals,
        OwnCondition,
        OwnUnpowered,
        NeedsGather,
        NeedsBuild,
        NeedsDefend,
        HostileFacility,
        HostileSource,
        HostileSink,
        HostileStation,
        HostileLine,
        HostilePlan,
        HostileMinerals,
        HostileCondition,
        HostileUnpowered,
        OwnWorkers,
        OwnHaulers,
        OwnDefenders,
        OwnAvailable,
        HostileWorkers,
        HostileHaulers,
        HostileDefenders,
        PastOwnDefenders,
        PastHostileDefenders,
        RecentPaint,
        RecentErase,
        OwnHeld,
        HostileHeld,
        OwnCutOff,
        OwnObjective,
        OwnMuster,
    }
);

layout!(
    SCALARS,
    Scalar {
        Elapsed,
        OwnWorkers,
        OwnHaulers,
        OwnDefenders,
        OwnStrength,
        OwnAvailable,
        OwnBanked,
        OwnIncome,
        OwnFacilities,
        OwnSources,
        OwnSinks,
        OwnStations,
        OwnLines,
        OwnPower,
        OwnPlans,
        OwnTiles,
        HostileWorkers,
        HostileHaulers,
        HostileDefenders,
        HostileStrength,
        HostileAvailable,
        HostileBanked,
        HostileIncome,
        HostileFacilities,
        HostileSources,
        HostileSinks,
        HostileStations,
        HostileLines,
        HostilePower,
        HostilePlans,
        WorkerDemand,
        HaulerDemand,
        DefenderDemand,
        GatherQuota,
        ProductionIdle,
        ActsFirst,
        OwnHeld,
        HostileHeld,
        OwnRoot,
        HostileRoot,
        OwnContested,
        OwnReserve,
        OwnGathered,
        OwnWaveReady,
        OwnWave,
    }
);

/// Planes a model may read that the game does not encode, fed as zeros: the
/// Charger and Charge inputs, which no game structure has.
pub const RETIRED_PLANES: &[&str] = &["OwnCharger", "OwnCharge", "HostileCharger", "HostileCharge"];
/// Scalars a model may read that the game does not encode, fed as zeros.
pub const RETIRED_SCALARS: &[&str] = &[
    "OwnCharge",
    "OwnChargers",
    "HostileCharge",
    "HostileChargers",
];

/// The names of the inputs an observation encodes, in storage order, and of
/// the retired inputs a model may still name.
#[derive(Debug, Clone, Copy)]
pub struct InputNames<'a> {
    pub planes: &'a [&'a str],
    pub scalars: &'a [&'a str],
    pub retired_planes: &'a [&'a str],
    pub retired_scalars: &'a [&'a str],
}

impl InputNames<'static> {
    /// The game's observation.
    pub const ENCODED: Self = Self {
        planes: PLANES,
        scalars: SCALARS,
        retired_planes: RETIRED_PLANES,
        retired_scalars: RETIRED_SCALARS,
    };
}

/// Bytes in one encoded observation: every plane, then every scalar.
pub const INPUT_BYTES: usize = PLANES.len() * CELLS + SCALARS.len();

/// Scalars each side writes as one run, from its workers to its plans.
const SIDE_SCALARS: usize = Scalar::OwnPlans as usize - Scalar::OwnWorkers as usize + 1;
const _: () =
    assert!(Scalar::HostilePlans as usize - Scalar::HostileWorkers as usize + 1 == SIDE_SCALARS);

fn share(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Square-root scale that keeps small counts apart and saturates at `full`.
fn root(value: f32, full: f32) -> u8 {
    share((value.max(0.0) / full).sqrt())
}

fn log(value: f32, full: f32) -> u8 {
    share(value.max(0.0).ln_1p() / full.ln_1p())
}

/// Per-swarm totals behind the scalars.
#[derive(Default)]
struct Totals {
    bots: [u32; NanobotType::COUNT],
    strength: f32,
    available: f32,
    structures: [u32; StructureKind::COUNT],
    /// Minerals in built Power Stations.
    power: u32,
    plans: u32,
    /// Cells with the swarm's paint, counted only for the observing swarm.
    tiles: u32,
    held: u32,
}

#[derive(Debug, Clone)]
struct Forces {
    own: Vec<f32>,
    hostile: Vec<f32>,
}

/// Encodes one swarm's observations over a match, keeping the short history
/// they include.
#[derive(Debug, Clone)]
pub struct Encoder {
    board: Board,
    terrain: Vec<u8>,
    past: VecDeque<Forces>,
    painted: Vec<f32>,
    erased: Vec<f32>,
}

impl Encoder {
    /// Start a match for `owner`; `None` when it has no home.
    pub fn new(owner: SwarmId, observation: &Observation<'_>) -> Option<Self> {
        let home = observation
            .swarms
            .iter()
            .find(|swarm| swarm.id == owner)?
            .home;
        let board = Board::for_home(home);
        let mut terrain = vec![0; 2 * CELLS];
        for (index, corner) in board.world_cells() {
            let cell = board.cell(index);
            terrain[index] = share(f32::from(observation.reachability.contains(
                owner,
                cell,
                observation.grid,
            )));
            terrain[CELLS + index] = share(open_ground(corner, observation));
        }
        Some(Self {
            board,
            terrain,
            past: VecDeque::with_capacity(HISTORY_DECISIONS + 1),
            painted: vec![0.0; CELLS],
            erased: vec![0.0; CELLS],
        })
    }

    pub fn board(&self) -> Board {
        self.board
    }

    /// Remember accepted edits so later observations show recent activity.
    pub fn note_edits(&mut self, edits: &[IntentEdit]) {
        for mark in self.painted.iter_mut().chain(&mut self.erased) {
            *mark *= EDIT_DECAY;
        }
        for edit in edits {
            let Some(index) = self.board.index(edit.cell) else {
                continue;
            };
            let marks = match edit.action {
                IntentEditAction::Paint => &mut self.painted,
                IntentEditAction::Erase => &mut self.erased,
            };
            marks[index] = 1.0;
        }
    }

    /// Encode the current state for `owner`. Call once per decision.
    pub fn encode(&mut self, owner: SwarmId, observation: &Observation<'_>) -> Vec<u8> {
        let mut input = Input(vec![0; INPUT_BYTES]);
        let mut totals = [Totals::default(), Totals::default()];
        self.encode_terrain(owner, observation, &mut input);
        self.encode_intent(owner, observation, &mut input, &mut totals);
        self.encode_structures(owner, observation, &mut input, &mut totals);
        let forces = self.encode_bots(owner, observation, &mut input, &mut totals);
        let past = self.past.front().unwrap_or(&forces);
        for index in 0..CELLS {
            input.set(
                Plane::PastOwnDefenders,
                index,
                root(past.own[index], FULL_BOTS),
            );
            input.set(
                Plane::PastHostileDefenders,
                index,
                root(past.hostile[index], FULL_BOTS),
            );
            input.set(Plane::RecentPaint, index, share(self.painted[index]));
            input.set(Plane::RecentErase, index, share(self.erased[index]));
        }
        self.past.push_back(forces);
        if self.past.len() > HISTORY_DECISIONS {
            self.past.pop_front();
        }
        self.encode_ground(owner, observation, &mut input, &mut totals);
        encode_scalars(owner, observation, &totals, &mut input);
        input.0
    }

    /// Both swarms' Held Cells, the observer's cut-off cells, and its Objective
    /// and Muster Cell.
    fn encode_ground(
        &self,
        owner: SwarmId,
        observation: &Observation<'_>,
        input: &mut Input,
        totals: &mut [Totals; 2],
    ) {
        for (cell, held) in observation.held {
            let own = held.holder == owner;
            totals[usize::from(!own)].held += 1;
            let Some(index) = self.board.index(*cell) else {
                continue;
            };
            input.set(
                if own {
                    Plane::OwnHeld
                } else {
                    Plane::HostileHeld
                },
                index,
                255,
            );
            if own && held.cut_off {
                input.set(Plane::OwnCutOff, index, 255);
            }
        }
        let objective = observation
            .swarms
            .iter()
            .find(|swarm| swarm.id == owner)
            .and_then(|swarm| swarm.objective);
        for (plane, cell) in objective.into_iter().flat_map(|it| {
            [
                (Plane::OwnObjective, it.cell),
                (Plane::OwnMuster, it.muster),
            ]
        }) {
            if let Some(index) = self.board.index(cell) {
                input.set(plane, index, 255);
            }
        }
    }

    fn encode_terrain(&self, owner: SwarmId, observation: &Observation<'_>, input: &mut Input) {
        for index in 0..CELLS {
            input.set(Plane::Reachable, index, self.terrain[index]);
            input.set(Plane::OpenGround, index, self.terrain[CELLS + index]);
            input.set(
                Plane::Column,
                index,
                share((index % SIDE) as f32 / (SIDE - 1) as f32),
            );
            input.set(
                Plane::Row,
                index,
                share((index / SIDE) as f32 / (SIDE - 1) as f32),
            );
        }
        for swarm in observation.swarms {
            if let Some(index) = self.index_at(swarm.home) {
                let plane = if swarm.id == owner {
                    Plane::OwnHome
                } else {
                    Plane::HostileHome
                };
                input.set(plane, index, 255);
            }
        }
        for deposit in observation.deposits {
            let Some(index) = self.index_at(deposit.position) else {
                continue;
            };
            let remaining = deposit.amount as f32 / deposit.capacity.max(1) as f32;
            input.set(Plane::Deposit, index, root(remaining, 1.0));
            match deposit.exclusive {
                Some(swarm) if swarm == owner => input.set(Plane::OwnDeposit, index, 255),
                Some(_) => input.set(Plane::HostileDeposit, index, 255),
                None => {}
            }
        }
    }

    fn encode_intent(
        &self,
        owner: SwarmId,
        observation: &Observation<'_>,
        input: &mut Input,
        totals: &mut [Totals; 2],
    ) {
        // A policy sees only its own paint, as a player does.
        const OWN: [Plane; IntentKind::COUNT] = [
            Plane::OwnGather,
            Plane::OwnBuild,
            Plane::OwnDefend,
            Plane::OwnCorridor,
        ];
        for (cell, intent) in observation.grid.iter_active_cells() {
            let Some(index) = self.board.index(cell) else {
                continue;
            };
            let mut painted = false;
            for kind in IntentKind::ALL {
                if intent.has_owned(kind, owner) {
                    input.set(OWN[kind.index()], index, 255);
                    painted = true;
                }
            }
            totals[0].tiles += u32::from(painted);
        }
    }

    fn encode_structures(
        &self,
        owner: SwarmId,
        observation: &Observation<'_>,
        input: &mut Input,
        totals: &mut [Totals; 2],
    ) {
        let mut lines = [vec![0.0f32; CELLS], vec![0.0; CELLS]];
        for structure in observation.structures {
            let own = structure.owner == owner;
            if own {
                let plane = match structure.kind.placement_intent() {
                    IntentKind::Gather => Plane::NeedsGather,
                    IntentKind::Build => Plane::NeedsBuild,
                    _ => Plane::NeedsDefend,
                };
                for cell in footprint_intent_cells(structure.center, structure.half) {
                    if let Some(index) = self.board.index(cell) {
                        input.set(plane, index, 255);
                    }
                }
            }
            let side = usize::from(!own);
            let total = &mut totals[side];
            if structure.planned {
                total.plans += 1;
            } else {
                total.structures[structure.kind as usize] += 1;
                if structure.kind == StructureKind::PowerStation {
                    total.power += structure.minerals;
                }
            }
            let Some(index) = self.index_at(structure.center) else {
                continue;
            };
            if structure.kind == StructureKind::Filament {
                lines[side][index] += 1.0;
                continue;
            }
            let planes = structure_planes(structure, own);
            input.add(planes.kind, index, 64);
            if !structure.planned {
                input.add(
                    planes.minerals,
                    index,
                    root(structure.minerals as f32, 400.0),
                );
                input.lower(planes.condition, index, share(structure.condition));
                if !structure.powered {
                    input.set(planes.unpowered, index, 255);
                }
            }
        }
        for (plane, lines) in [Plane::OwnLine, Plane::HostileLine].into_iter().zip(&lines) {
            for (index, &count) in lines.iter().enumerate() {
                input.set(plane, index, root(count, FULL_LINES));
            }
        }
    }

    fn encode_bots(
        &self,
        owner: SwarmId,
        observation: &Observation<'_>,
        input: &mut Input,
        totals: &mut [Totals; 2],
    ) -> Forces {
        let mut forces = Forces {
            own: vec![0.0; CELLS],
            hostile: vec![0.0; CELLS],
        };
        let mut counts = vec![[0.0f32; CELLS]; COUNTED_PLANES.len()];
        for bot in observation.bots.iter().filter(|bot| bot.health > 0) {
            let side = usize::from(bot.owner != owner);
            let total = &mut totals[side];
            total.bots[bot.kind as usize] += 1;
            let index = self.index_at(bot.position);
            let count = |counts: &mut Vec<[f32; CELLS]>, plane: usize, amount: f32| {
                if let Some(index) = index {
                    counts[plane][index] += amount;
                }
            };
            match bot.kind {
                NanobotType::Worker => count(&mut counts, [0, 2][side], 1.0),
                NanobotType::Hauler => count(&mut counts, [1, 3][side], 1.0),
                NanobotType::Defender => {
                    let strength = strength(bot, observation);
                    total.strength += strength;
                    if bot.available {
                        total.available += strength;
                    }
                    if let Some(index) = index {
                        let side_forces = [&mut forces.own, &mut forces.hostile];
                        side_forces[side][index] += strength;
                        if side == 0 && bot.available {
                            counts[4][index] += strength;
                        }
                    }
                }
            }
        }
        for (plane, counts) in COUNTED_PLANES.into_iter().zip(&counts) {
            for (index, &count) in counts.iter().enumerate() {
                input.set(plane, index, root(count, FULL_BOTS));
            }
        }
        for index in 0..CELLS {
            for (plane, value) in [
                (Plane::OwnDefenders, forces.own[index]),
                (Plane::HostileDefenders, forces.hostile[index]),
            ] {
                input.set(plane, index, root(value, FULL_BOTS));
            }
        }
        forces
    }

    fn index_at(&self, position: Vec2) -> Option<usize> {
        self.board.index(crate::nanobot::world_to_cell(position))
    }
}

/// Bots in one cell that saturate a plane.
const FULL_BOTS: f32 = 64.0;

/// Filaments in one cell that saturate a plane; a line crossing a cell has
/// about seven.
const FULL_LINES: f32 = 16.0;

const COUNTED_PLANES: [Plane; 5] = [
    Plane::OwnWorkers,
    Plane::OwnHaulers,
    Plane::HostileWorkers,
    Plane::HostileHaulers,
    Plane::OwnAvailable,
];

/// The planes one structure other than a Filament shows on.
struct StructurePlanes {
    kind: Plane,
    minerals: Plane,
    condition: Plane,
    unpowered: Plane,
}

fn structure_planes(structure: &StructureState, own: bool) -> StructurePlanes {
    if own {
        let kind = match structure.kind {
            _ if structure.planned => Plane::OwnPlan,
            StructureKind::Facility => Plane::OwnFacility,
            StructureKind::Source => Plane::OwnSource,
            StructureKind::Sink => Plane::OwnSink,
            StructureKind::PowerStation => Plane::OwnStation,
            StructureKind::Filament => Plane::OwnLine,
        };
        StructurePlanes {
            kind,
            minerals: Plane::OwnMinerals,
            condition: Plane::OwnCondition,
            unpowered: Plane::OwnUnpowered,
        }
    } else {
        let kind = match structure.kind {
            _ if structure.planned => Plane::HostilePlan,
            StructureKind::Facility => Plane::HostileFacility,
            StructureKind::Source => Plane::HostileSource,
            StructureKind::Sink => Plane::HostileSink,
            StructureKind::PowerStation => Plane::HostileStation,
            StructureKind::Filament => Plane::HostileLine,
        };
        StructurePlanes {
            kind,
            minerals: Plane::HostileMinerals,
            condition: Plane::HostileCondition,
            unpowered: Plane::HostileUnpowered,
        }
    }
}

/// Combat strength of one Defender: its health share scaled by its strength
/// relative to a buffed Defender, so a buffed Defender at full health counts
/// one.
fn strength(bot: &BotState, observation: &Observation<'_>) -> f32 {
    let health = bot.health.min(bot.max_health) as f32 / bot.max_health.max(1) as f32;
    let tuning = observation.tuning;
    health * defender_strength_multiplier(bot.buffed, tuning)
        / defender_strength_multiplier(true, tuning)
}

fn open_ground(corner: Vec2, observation: &Observation<'_>) -> f32 {
    let step = ZONE_BLOCK_SIZE / TERRAIN_SAMPLES as f32;
    let near: Vec<_> = observation
        .terrain
        .iter()
        .filter(|rock| {
            rock.overlaps_rectangle(
                corner + Vec2::splat(ZONE_BLOCK_SIZE / 2.0),
                Vec2::splat(ZONE_BLOCK_SIZE / 2.0),
                0.0,
            )
        })
        .collect();
    let mut open = 0;
    for y in 0..TERRAIN_SAMPLES {
        for x in 0..TERRAIN_SAMPLES {
            let point = corner + (IVec2::new(x, y).as_vec2() + Vec2::splat(0.5)) * step;
            open += u32::from(near.iter().all(|rock| rock.surface_distance(point) > 0.0));
        }
    }
    open as f32 / (TERRAIN_SAMPLES * TERRAIN_SAMPLES) as f32
}

fn encode_scalars(
    owner: SwarmId,
    observation: &Observation<'_>,
    totals: &[Totals; 2],
    input: &mut Input,
) {
    input.scalar(
        Scalar::Elapsed,
        share(observation.tick as f32 / LONG_MATCH_TICKS),
    );
    for (total, first) in totals
        .iter()
        .zip([Scalar::OwnWorkers, Scalar::HostileWorkers])
    {
        let state = observation
            .swarms
            .iter()
            .filter(|swarm| (swarm.id == owner) == (first as usize == Scalar::OwnWorkers as usize));
        let (banked, income) = state.fold((0, 0.0), |(banked, income), swarm| {
            (banked + swarm.banked, income + swarm.income)
        });
        let values: [u8; SIDE_SCALARS] = [
            log(total.bots[NanobotType::Worker as usize] as f32, 200.0),
            log(total.bots[NanobotType::Hauler as usize] as f32, 200.0),
            log(total.bots[NanobotType::Defender as usize] as f32, 200.0),
            log(total.strength, 200.0),
            log(total.available, 200.0),
            log(banked as f32, 2000.0),
            log(income, 50.0),
            log(
                total.structures[StructureKind::Facility as usize] as f32,
                32.0,
            ),
            log(
                total.structures[StructureKind::Source as usize] as f32,
                32.0,
            ),
            log(total.structures[StructureKind::Sink as usize] as f32, 32.0),
            log(
                total.structures[StructureKind::PowerStation as usize] as f32,
                32.0,
            ),
            log(
                total.structures[StructureKind::Filament as usize] as f32,
                256.0,
            ),
            log(total.power as f32, 400.0),
            log(total.plans as f32, 32.0),
        ];
        input.scalars_from(first, &values);
    }
    input.scalar(Scalar::OwnTiles, log(totals[0].tiles as f32, CELLS as f32));
    for (total, scalar) in totals.iter().zip([Scalar::OwnHeld, Scalar::HostileHeld]) {
        input.scalar(scalar, log(total.held as f32, CELLS as f32));
    }
    for swarm in observation.swarms {
        let scalar = if swarm.id == owner {
            Scalar::OwnRoot
        } else {
            Scalar::HostileRoot
        };
        input.scalar(scalar, share(swarm.root_health));
    }
    // Shared systems resolve lower swarm IDs first, which can decide even fights.
    let acts_first = observation.swarms.iter().all(|swarm| owner <= swarm.id);
    input.scalar(Scalar::ActsFirst, share(f32::from(acts_first)));
    if let Some(me) = observation.swarms.iter().find(|swarm| swarm.id == owner) {
        let contested = me.objective.is_some_and(|objective| objective.contested);
        input.scalar(Scalar::OwnContested, share(f32::from(contested)));
        let roles = me.defenders;
        for (scalar, count) in [
            (Scalar::OwnReserve, roles.reserve),
            (Scalar::OwnGathered, roles.gathered),
            (Scalar::OwnWaveReady, me.wave_ready),
            (Scalar::OwnWave, roles.wave),
        ] {
            input.scalar(scalar, log(count as f32, 200.0));
        }
        let demand = me.demand.map(|demand| log(demand as f32, 200.0));
        input.scalars_from(Scalar::WorkerDemand, &demand);
        input.scalar(Scalar::GatherQuota, log(me.gather_quota as f32, 200.0));
        input.scalar(Scalar::ProductionIdle, share(f32::from(me.production_idle)));
    }
}

struct Input(Vec<u8>);

impl Input {
    fn set(&mut self, plane: Plane, index: usize, value: u8) {
        self.0[plane as usize * CELLS + index] = value;
    }

    fn add(&mut self, plane: Plane, index: usize, value: u8) {
        let slot = &mut self.0[plane as usize * CELLS + index];
        *slot = slot.saturating_add(value);
    }

    /// Keep the smallest nonzero value, so the weakest of several shows.
    fn lower(&mut self, plane: Plane, index: usize, value: u8) {
        let slot = &mut self.0[plane as usize * CELLS + index];
        let value = value.max(1);
        *slot = if *slot == 0 { value } else { value.min(*slot) };
    }

    fn scalar(&mut self, scalar: Scalar, value: u8) {
        self.scalars_from(scalar, &[value]);
    }

    fn scalars_from(&mut self, first: Scalar, values: &[u8]) {
        let start = PLANES.len() * CELLS + first as usize;
        self.0[start..start + values.len()].copy_from_slice(values);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ai::get_world_from_zone,
        brush_policy::SwarmState,
        intent::IntentGrid,
        nanobot::{DefenderRoles, HeldCell, Objective},
        reachability::SwarmReachabilityMap,
        tuning::Tuning,
    };

    const PLAYER: SwarmId = SwarmId(0);
    const OPPONENT: SwarmId = SwarmId(1);
    const PLAYER_HOME: IVec2 = IVec2::new(0, 0);
    const OPPONENT_HOME: IVec2 = IVec2::new(24, 24);

    fn swarm(id: SwarmId, home: IVec2, objective: IVec2, root_health: f32) -> SwarmState {
        SwarmState {
            id,
            home: get_world_from_zone(home),
            income: 0.0,
            banked: 0,
            production_idle: false,
            gather_quota: 0,
            demand: [0; NanobotType::COUNT],
            objective: Some(Objective {
                cell: objective,
                contested: false,
                hostile_defenders: 0,
                muster: home,
            }),
            root_health,
            defenders: DefenderRoles::default(),
            wave_ready: 0,
        }
    }

    fn held(holder: SwarmId, cells: &[(i32, i32, bool)]) -> Vec<(IVec2, HeldCell)> {
        cells
            .iter()
            .map(|&(x, y, cut_off)| (IVec2::new(x, y), HeldCell { holder, cut_off }))
            .collect()
    }

    fn plane<'a>(input: &'a [u8], name: &str) -> &'a [u8] {
        let plane = PLANES.iter().position(|&plane| plane == name).unwrap();
        &input[plane * CELLS..(plane + 1) * CELLS]
    }

    fn scalar(input: &[u8], name: &str) -> u8 {
        input[PLANES.len() * CELLS + SCALARS.iter().position(|&it| it == name).unwrap()]
    }

    /// The board indices at which `plane` shows.
    fn shown(input: &[u8], name: &str) -> Vec<usize> {
        let mut out = plane(input, name)
            .iter()
            .enumerate()
            .filter(|(_, value)| **value > 0)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        out.sort_unstable();
        out
    }

    fn indices(board: Board, cells: impl IntoIterator<Item = IVec2>) -> Vec<usize> {
        let mut out = cells
            .into_iter()
            .map(|cell| board.index(cell).unwrap())
            .collect::<Vec<_>>();
        out.sort_unstable();
        out
    }

    #[test]
    fn each_swarm_sees_both_swarms_ground_and_its_own_cut_off_cells_objective_and_root() {
        let grid = IntentGrid::new(64, 64);
        let reachability = SwarmReachabilityMap::new(
            &grid,
            [],
            [
                (PLAYER, get_world_from_zone(PLAYER_HOME)),
                (OPPONENT, get_world_from_zone(OPPONENT_HOME)),
            ],
        )
        .unwrap();
        let swarms = [
            swarm(PLAYER, PLAYER_HOME, IVec2::new(1, 0), 1.0),
            swarm(OPPONENT, OPPONENT_HOME, IVec2::new(24, 22), 0.5),
        ];
        let player_ground = held(PLAYER, &[(0, 0, false), (0, 1, true)]);
        let opponent_ground = held(
            OPPONENT,
            &[(24, 24, false), (24, 23, false), (24, 21, true)],
        );
        let ground = [player_ground.clone(), opponent_ground.clone()].concat();
        let tuning = Tuning::default();
        let observation = Observation {
            tick: 0,
            grid: &grid,
            reachability: &reachability,
            terrain: &[],
            swarms: &swarms,
            bots: &[],
            structures: &[],
            deposits: &[],
            held: &ground,
            tuning: &tuning,
        };
        let sides = [
            (PLAYER, &player_ground, &opponent_ground, 1.0, 0.5),
            (OPPONENT, &opponent_ground, &player_ground, 0.5, 1.0),
        ];
        let mut home_indices = Vec::new();
        for (owner, own, hostile, own_root, hostile_root) in sides {
            let mut encoder = Encoder::new(owner, &observation).unwrap();
            let board = encoder.board();
            let input = encoder.encode(owner, &observation);
            let cells = |ground: &[(IVec2, HeldCell)], cut_off_only: bool| {
                indices(
                    board,
                    ground
                        .iter()
                        .filter(|(_, held)| held.cut_off || !cut_off_only)
                        .map(|(cell, _)| *cell),
                )
            };
            assert_eq!(shown(&input, "OwnHeld"), cells(own, false));
            assert_eq!(shown(&input, "HostileHeld"), cells(hostile, false));
            assert_eq!(shown(&input, "OwnCutOff"), cells(own, true));
            let objective = swarms[owner.0 as usize].objective.unwrap();
            assert_eq!(
                shown(&input, "OwnObjective"),
                indices(board, [objective.cell])
            );
            let count = |ground: &[(IVec2, HeldCell)]| log(ground.len() as f32, CELLS as f32);
            assert_eq!(scalar(&input, "OwnHeld"), count(own));
            assert_eq!(scalar(&input, "HostileHeld"), count(hostile));
            assert_eq!(scalar(&input, "OwnRoot"), share(own_root));
            assert_eq!(scalar(&input, "HostileRoot"), share(hostile_root));
            home_indices.push(board.index(own[0].0).unwrap());
        }
        assert_eq!(
            home_indices[0], home_indices[1],
            "the opponent's rotated board shows its home where the player's shows the player's"
        );
    }

    #[test]
    fn each_swarm_sees_only_its_own_muster_cell_reserve_and_wave() {
        let grid = IntentGrid::new(64, 64);
        let reachability = SwarmReachabilityMap::new(
            &grid,
            [],
            [
                (PLAYER, get_world_from_zone(PLAYER_HOME)),
                (OPPONENT, get_world_from_zone(OPPONENT_HOME)),
            ],
        )
        .unwrap();
        let mut player = swarm(PLAYER, PLAYER_HOME, IVec2::new(2, 0), 1.0);
        player.objective.as_mut().unwrap().muster = IVec2::new(1, 0);
        player.defenders = DefenderRoles {
            garrison: 8,
            wave: 0,
            reserve: 5,
            gathered: 3,
        };
        let mut opponent = swarm(OPPONENT, OPPONENT_HOME, IVec2::new(24, 21), 1.0);
        let objective = opponent.objective.as_mut().unwrap();
        objective.muster = IVec2::new(24, 22);
        objective.contested = true;
        opponent.defenders = DefenderRoles {
            garrison: 4,
            wave: 13,
            reserve: 11,
            gathered: 7,
        };
        opponent.wave_ready = 9;
        let swarms = [player, opponent];
        let tuning = Tuning::default();
        let observation = Observation {
            tick: 0,
            grid: &grid,
            reachability: &reachability,
            terrain: &[],
            swarms: &swarms,
            bots: &[],
            structures: &[],
            deposits: &[],
            held: &[],
            tuning: &tuning,
        };
        for own in swarms {
            let mut encoder = Encoder::new(own.id, &observation).unwrap();
            let board = encoder.board();
            let input = encoder.encode(own.id, &observation);
            let objective = own.objective.unwrap();
            assert_eq!(
                shown(&input, "OwnMuster"),
                indices(board, [objective.muster])
            );
            let count = |value: u32| log(value as f32, 200.0);
            let roles = own.defenders;
            assert_eq!(scalar(&input, "OwnReserve"), count(roles.reserve));
            assert_eq!(scalar(&input, "OwnGathered"), count(roles.gathered));
            assert_eq!(scalar(&input, "OwnWaveReady"), count(own.wave_ready));
            assert_eq!(scalar(&input, "OwnWave"), count(roles.wave));
            assert_eq!(
                scalar(&input, "OwnContested"),
                share(f32::from(objective.contested))
            );
        }
    }
}
