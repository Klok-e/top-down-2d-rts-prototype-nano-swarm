//! The Frontline: a small block of Defend paint that positions the army.
//!
//! Defenders stage evenly across Defend cells, so the Frontline's position is
//! where the army fights. Charge limits how far a Defender can operate from a
//! Charger, so the Frontline stages at the supply edge: the supplied cell
//! nearest the objective, reached one step at a time with local superiority.
//! From there the army strikes once it is gathered, charged, and stronger than
//! the opposition: the Frontline jumps to an objective within the range its
//! Charge allows and returns to staging when that Charge is spent or the army
//! is beaten. Chargers are planned automatically in Defend paint near stock,
//! so holding a mine moves the supply edge forward.

use std::fmt;

use bevy::prelude::IVec2;

use super::{
    Context, StructureKind, chebyshev,
    economy::EconomyPlan,
    footprint_cells,
    paint::Desired,
    terrain::{Field, TerrainGraph, cell_order},
    world_to_cell,
};
use crate::{ZONE_BLOCK_SIZE, intent::IntentKind};

/// Structures this close to a strike's target are attacked with it.
const STRIKE_SWEEP_CELLS: i32 = 2;
/// Chebyshev radius of the Frontline's Defend block.
const FRONT_RADIUS: i32 = 2;
/// Hostile Defenders this close to a target meet a strike first.
const DEFENSE_RADIUS: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Objective {
    /// Destroy a hostile structure.
    Destroy { structure: u64, cell: IVec2 },
    /// Hold a neutral deposit so the economy can claim it.
    Secure { deposit: u64, cell: IVec2 },
    /// Drive hostile Defenders off an own structure or mine.
    Relieve { cell: IVec2 },
}

impl Objective {
    fn cell(self) -> IVec2 {
        match self {
            Self::Destroy { cell, .. } | Self::Secure { cell, .. } | Self::Relieve { cell } => cell,
        }
    }
}

impl fmt::Display for Objective {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Destroy { structure, cell } => {
                write!(f, "destroy structure {structure} at {cell}")
            }
            Self::Secure { deposit, cell } => write!(f, "secure deposit {deposit} at {cell}"),
            Self::Relieve { cell } => write!(f, "relieve {cell}"),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct MilitaryState {
    front: Option<IVec2>,
    objective: Option<Objective>,
    home_depot: Option<IVec2>,
    /// Tick at which the current strike's Charge is spent.
    strike_until: Option<u64>,
    /// Own Defender strength when the current strike launched.
    strike_strength: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Moved toward the staging cell.
    Advanced,
    /// Held back by stronger hostiles ahead.
    Outnumbered,
    /// Fell back toward supply from stronger hostiles.
    Retreated,
    /// Staged, waiting for the army to gather.
    Gathering,
    /// Staged, waiting for Charge.
    Recharging,
    /// Staged, not strong enough to strike.
    Outmatched,
    /// Staged, the objective is beyond the army's Charge.
    OutOfRange,
    Striking,
    /// A strike ended and the Frontline returned to staging.
    Withdrew,
    Relieving,
    Arrived,
    Holding,
}

/// Where Defenders can recharge: within reach of a working Charger or, before
/// the first one, beside a depot.
struct Supply {
    field: Field,
    reach: f32,
}

impl Supply {
    fn covers(&self, terrain: &TerrainGraph, cell: IVec2) -> bool {
        self.field.get(terrain, cell) <= self.reach
    }

    /// Path distance beyond supply, in cells.
    fn beyond_cells(&self, terrain: &TerrainGraph, cell: IVec2) -> f32 {
        (self.field.get(terrain, cell) - self.reach).max(0.0) / ZONE_BLOCK_SIZE
    }
}

pub(super) struct MilitaryPlan {
    objective: Option<Objective>,
    front: IVec2,
    step: Step,
    own_near: f32,
    hostile_near: f32,
    own_total: f32,
    hostile_total: f32,
    hunting: usize,
}

impl fmt::Display for MilitaryPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.objective {
            Some(objective) => write!(f, "{objective}")?,
            None => write!(f, "hold")?,
        }
        write!(
            f,
            ", Frontline at {} ({:?}), local {:.1} vs {:.1}, army {:.1} vs {:.1}",
            self.front,
            self.step,
            self.own_near,
            self.hostile_near,
            self.own_total,
            self.hostile_total
        )?;
        if self.hunting > 0 {
            write!(f, ", hunting {} structures", self.hunting)?;
        }
        Ok(())
    }
}

impl MilitaryState {
    pub(super) fn front(&self) -> Option<IVec2> {
        self.front
    }

    pub(super) fn plan(
        &mut self,
        context: &Context<'_>,
        economy: &EconomyPlan,
        desired: &mut Desired,
    ) -> MilitaryPlan {
        let terrain = context.terrain;
        let forces = &context.forces;
        let tuning = context.tuning;
        let mut front = self
            .front
            .filter(|cell| context.base.reached(terrain, *cell))
            .unwrap_or_else(|| initial_front(context));

        let own_chargers: Vec<_> = context
            .own_structures()
            .filter(|structure| structure.kind == StructureKind::Charger)
            .collect();
        // Chargers are planned only in Defend paint that Haulers can supply in
        // time, so keep a depot cell near each stockpile cluster.
        let depots = self.depots(context, economy);
        let working: Vec<IVec2> = own_chargers
            .iter()
            .filter(|charger| charger.operational)
            .flat_map(|charger| footprint_cells(charger))
            .collect();
        let supply = if working.is_empty() {
            Supply {
                field: terrain.field(depots.iter().map(|&cell| (cell, 0.0))),
                reach: ZONE_BLOCK_SIZE,
            }
        } else {
            Supply {
                field: terrain.field(working.into_iter().map(|cell| (cell, 0.0))),
                reach: tuning.charger_reach_cells as f32 * ZONE_BLOCK_SIZE,
            }
        };
        let broken = forces.own_count >= tuning.hunt_min_defenders as usize
            && forces.hostile_total < tuning.hunt_ratio * forces.own_total;
        self.objective = self.choose_objective(context, economy, &supply, front, broken);
        let staging = self
            .objective
            .and_then(|objective| supply_edge(context, &supply, objective.cell()))
            .unwrap_or(front);
        let step = match self.objective {
            None => {
                self.strike_until = None;
                Step::Holding
            }
            Some(Objective::Relieve { cell }) => {
                self.strike_until = None;
                if front == cell {
                    Step::Arrived
                } else {
                    front = cell;
                    Step::Relieving
                }
            }
            Some(objective) => self.pursue(context, &supply, objective.cell(), staging, &mut front),
        };
        self.front = Some(front);
        let striking = self.strike_until.is_some();

        // Staging balances Defenders exactly across Defend cells, so the block's
        // share of all Defend cells is the army's share on the Frontline. The
        // block spans the area the strike readiness check measures.
        let front_field = terrain.field([(front, 0.0)]);
        let block_reach = 1.5 * FRONT_RADIUS as f32 * ZONE_BLOCK_SIZE;
        let mut block: Vec<IVec2> = (-FRONT_RADIUS..=FRONT_RADIUS)
            .flat_map(|y| (-FRONT_RADIUS..=FRONT_RADIUS).map(move |x| front + IVec2::new(x, y)))
            .filter(|&cell| front_field.get(terrain, cell) <= block_reach)
            .collect();
        if let Some(objective) = self.objective
            && chebyshev(objective.cell(), front) <= 1
            && terrain.is_open(objective.cell())
        {
            block.push(objective.cell());
        }
        // A strike concentrates the whole army on its target.
        let rear = if striking { &[][..] } else { &depots[..] };
        for &cell in block.iter().chain(rear) {
            desired.add(cell, IntentKind::Defend);
        }

        // A Charger serves only on its owner's Defend paint, and erasing the
        // paint under a planned one cancels it, so every Charger keeps it.
        for charger in &own_chargers {
            for cell in footprint_cells(charger) {
                desired.add(cell, IntentKind::Defend);
            }
        }
        // A Corridor speeds Haulers from stock to the Charger nearest staging.
        let staging_field = terrain.field([(staging, 0.0)]);
        let nearest_charger = own_chargers
            .iter()
            .map(|charger| world_to_cell(charger.center))
            .filter(|cell| staging_field.reached(terrain, *cell))
            .min_by(|a, b| {
                staging_field
                    .get(terrain, *a)
                    .total_cmp(&staging_field.get(terrain, *b))
                    .then_with(|| cell_order(*a, *b))
            });
        if !economy.stock_cells.is_empty() {
            let stock = terrain.field(economy.stock_cells.iter().map(|&cell| (cell, 0.0)));
            for cell in stock.path_from(terrain, nearest_charger.unwrap_or(staging)) {
                desired.offer(0, cell, IntentKind::Corridor);
            }
        }

        // With the opposing army broken, put every remaining structure under
        // paint; a strike also takes on the structures around its target.
        let mut targets: Vec<_> = context
            .hostile_structures()
            .filter(|structure| !structure.planned)
            .map(|structure| world_to_cell(structure.center))
            .filter(|cell| broken || striking && chebyshev(*cell, front) <= STRIKE_SWEEP_CELLS)
            .filter(|cell| front_field.reached(terrain, *cell))
            .collect();
        targets.sort_by(|a, b| {
            front_field
                .get(terrain, *a)
                .total_cmp(&front_field.get(terrain, *b))
                .then_with(|| cell_order(*a, *b))
        });
        targets.dedup();
        targets.truncate(tuning.hunt_cells as usize);
        for &cell in &targets {
            desired.add(cell, IntentKind::Defend);
        }

        MilitaryPlan {
            objective: self.objective,
            front,
            step,
            own_near: forces.own_near(front, 1),
            hostile_near: forces.hostile_near(front, 1),
            own_total: forces.own_total,
            hostile_total: forces.hostile_total,
            hunting: targets.len(),
        }
    }

    /// Stage at the supply edge toward `target`, and strike from there when
    /// the army is ready.
    fn pursue(
        &mut self,
        context: &Context<'_>,
        supply: &Supply,
        target: IVec2,
        staging: IVec2,
        front: &mut IVec2,
    ) -> Step {
        let terrain = context.terrain;
        let forces = &context.forces;
        let tuning = context.tuning;
        let tick = context.observation.tick;
        if let Some(until) = self.strike_until {
            // A new target after the first one falls must fit the Charge left,
            // and a strike that bleeds the army is called off.
            let left = until.saturating_sub(tick) as f32;
            if tick >= until
                || forces.own_total < (1.0 - tuning.strike_loss_limit) * self.strike_strength
                || travel_ticks(context, *front, target) > left
            {
                self.strike_until = None;
                *front = staging;
                return Step::Withdrew;
            }
            *front = target;
            return Step::Striking;
        }
        let own_near = forces.own_near(*front, 1);
        let hostile_here = forces.hostile_near(*front, 1);
        if hostile_here >= 1.0 && hostile_here > tuning.retreat_ratio * own_near {
            if let Some(back) = supply.field.downhill(terrain, *front) {
                *front = back;
            }
            return Step::Retreated;
        }
        if *front != staging {
            let next = terrain
                .field([(staging, 0.0)])
                .downhill(terrain, *front)
                .unwrap_or(staging);
            // Falling back toward supply needs no superiority.
            let forward = supply.field.get(terrain, next) >= supply.field.get(terrain, *front);
            if forward && own_near < tuning.advance_ratio * forces.hostile_near(next, 1) {
                return Step::Outnumbered;
            }
            *front = next;
            return Step::Advanced;
        }
        if staging == target {
            return Step::Arrived;
        }
        if forces.own_count < tuning.hunt_min_defenders as usize
            || forces.own_total < tuning.strike_ratio * forces.hostile_total
        {
            return Step::Outmatched;
        }
        // The force gathered at staging fights the target's defense first, then
        // Defenders responding from elsewhere, which arrive piecemeal.
        let defense = forces.hostile_near(target, DEFENSE_RADIUS);
        let responders = 0.5 * (forces.hostile_total - defense).max(0.0);
        let needed =
            (tuning.strike_local_ratio * (defense + responders)).max(tuning.defense_min_strength);
        if forces.own_near(staging, FRONT_RADIUS) < needed {
            return Step::Gathering;
        }
        if forces.mean_charge < tuning.strike_charge {
            return Step::Recharging;
        }
        // Defenders turn back to recharge at the rotation threshold wherever
        // they are, so a strike must arrive and fight within the Charge it has.
        let charge_ticks = charge_ticks(context, forces.mean_charge);
        if travel_ticks(context, staging, target) + tuning.strike_fight_ticks as f32 > charge_ticks
        {
            return Step::OutOfRange;
        }
        self.strike_until = Some(tick.saturating_add(charge_ticks.min(u32::MAX as f32) as u64));
        self.strike_strength = forces.own_total;
        *front = target;
        Step::Striking
    }

    /// Defend cells where Chargers can be supplied: an uncrowded cell a few
    /// steps from the Production Facilities and from each claimed mine with a
    /// Source, toward the opposition, so each new Charger extends supply.
    fn depots(&mut self, context: &Context<'_>, economy: &EconomyPlan) -> Vec<IVec2> {
        let terrain = context.terrain;
        let crowded: Vec<IVec2> = context
            .observation
            .structures
            .iter()
            .flat_map(footprint_cells)
            .chain(
                context
                    .observation
                    .deposits
                    .iter()
                    .map(|deposit| world_to_cell(deposit.position)),
            )
            .collect();
        // The farthest uncrowded cell within reach on the way to the nearest
        // hostile structure, else the nearest one past it.
        let reach = context.tuning.depot_cells as usize;
        let ahead = |anchor: IVec2| {
            let path = context.hostile.path_from(terrain, anchor);
            let (within, beyond) = path.split_at(reach.min(path.len()));
            within
                .iter()
                .rev()
                .chain(beyond)
                .copied()
                .find(|cell| !crowded.contains(cell))
        };
        let facility = context
            .own_structures()
            .filter(|structure| structure.kind == StructureKind::Facility && !structure.planned)
            .map(|structure| world_to_cell(structure.center))
            .min_by(|a, b| cell_order(*a, *b))
            .unwrap_or_else(|| context.home_cell());
        if self.home_depot.is_none_or(|cell| {
            crowded.contains(&cell) || chebyshev(cell, facility) > reach.max(1) as i32
        }) {
            self.home_depot = ahead(facility);
        }
        let mut depots: Vec<IVec2> = self.home_depot.into_iter().collect();
        for &(_, mine) in &economy.mines {
            let stocked = context.own_structures().any(|structure| {
                structure.kind == StructureKind::Source
                    && !structure.planned
                    && chebyshev(world_to_cell(structure.center), mine) <= 1
            });
            if let Some(cell) = ahead(mine).filter(|cell| stocked && !depots.contains(cell)) {
                depots.push(cell);
            }
        }
        depots
    }

    fn choose_objective(
        &self,
        context: &Context<'_>,
        economy: &EconomyPlan,
        supply: &Supply,
        front: IVec2,
        broken: bool,
    ) -> Option<Objective> {
        let forces = &context.forces;
        let tuning = context.tuning;
        // Incursions against the economy come first.
        let threshold = tuning
            .defense_min_strength
            .max(tuning.defense_trigger * forces.own_total);
        let mut anchors: Vec<IVec2> = context
            .own_structures()
            .filter(|structure| !structure.planned && structure.kind != StructureKind::Charger)
            .map(|structure| world_to_cell(structure.center))
            .chain(economy.mines.iter().map(|(_, cell)| *cell))
            .collect();
        anchors.sort_by(|a, b| cell_order(*a, *b));
        anchors.dedup();
        // Relieving into a stronger force only feeds it; such an anchor is lost.
        let winnable =
            |cell: IVec2| tuning.advance_ratio * forces.hostile_near(cell, 2) <= forces.own_total;
        let incursion = anchors
            .iter()
            .map(|&cell| (cell, forces.hostile_near(cell, 1)))
            .filter(|&(cell, threat)| {
                threat >= threshold && chebyshev(cell, front) > 1 && winnable(cell)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| cell_order(b.0, a.0)));
        if let Some((cell, _)) = incursion {
            return Some(Objective::Relieve { cell });
        }
        if let Some(Objective::Relieve { cell }) = self.objective
            && forces.hostile_near(cell, 1) >= 1.0
            && winnable(cell)
        {
            return self.objective;
        }

        let terrain = context.terrain;
        if self.strike_until.is_some()
            && let Some(current @ Objective::Destroy { structure, .. }) = self.objective
            && context
                .hostile_structures()
                .any(|hostile| hostile.id == structure)
        {
            return Some(current);
        }
        // How far beyond supply the army can strike on its current Charge.
        let reach = (charge_ticks(context, forces.mean_charge) - tuning.strike_fight_ticks as f32)
            .max(0.0)
            * context.observation.bot_speed
            / ZONE_BLOCK_SIZE;
        // With the opposing army broken, production in reach is the target:
        // without it the opponent cannot recover, while lesser structures get
        // rebuilt.
        if broken
            && let Some(facility) = context
                .hostile_structures()
                .filter(|hostile| hostile.kind == StructureKind::Facility && !hostile.planned)
                .map(|hostile| (hostile.id, world_to_cell(hostile.center)))
                .filter(|(_, cell)| supply.beyond_cells(terrain, *cell) <= reach)
                .min_by(|a, b| {
                    supply
                        .field
                        .get(terrain, a.1)
                        .total_cmp(&supply.field.get(terrain, b.1))
                        .then_with(|| a.0.cmp(&b.0))
                })
        {
            return Some(Objective::Destroy {
                structure: facility.0,
                cell: facility.1,
            });
        }
        // The army covers every cell beyond supply on the Charge it carries, so
        // value decays steeply with that distance, and targets out of strike
        // reach wait until nothing within it is left. Taking reachable targets
        // moves the supply edge toward the rest.
        let score = |value: f32, cell: IVec2| {
            let beyond = supply.beyond_cells(terrain, cell);
            if !beyond.is_finite() {
                return None;
            }
            let within = supply.field.get(terrain, cell).min(supply.reach) / ZONE_BLOCK_SIZE;
            let distance = beyond + 0.25 * within;
            let resistance = forces.hostile_near(cell, 2) / (forces.own_total + 1.0);
            let out_of_reach = if beyond > reach { 0.1 } else { 1.0 };
            Some(
                value * out_of_reach * (-distance / tuning.objective_distance_cells).exp()
                    / (1.0 + resistance),
            )
        };
        let mut candidates: Vec<(Objective, f32)> = Vec::new();
        for structure in context.hostile_structures() {
            let value = match structure.kind {
                StructureKind::Facility => tuning.facility_value,
                StructureKind::Charger => tuning.charger_value,
                StructureKind::Source | StructureKind::Sink => tuning.stockpile_value,
            } * if structure.planned { 0.25 } else { 1.0 };
            let cell = world_to_cell(structure.center);
            let objective = Objective::Destroy {
                structure: structure.id,
                cell,
            };
            if let Some(score) = score(value, cell) {
                candidates.push((objective, score));
            }
        }
        for &(deposit, cell) in &economy.unclaimed {
            // A hostile Source is the target while it stands; once it falls,
            // holding its deposit lets the economy take the mine over.
            let guarded = context.hostile_structures().any(|structure| {
                structure.kind == StructureKind::Source
                    && !structure.planned
                    && chebyshev(world_to_cell(structure.center), cell) <= 1
            });
            if guarded {
                continue;
            }
            if let Some(score) = score(tuning.deposit_value, cell) {
                candidates.push((Objective::Secure { deposit, cell }, score));
            }
        }
        let best = candidates.iter().copied().max_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then_with(|| cell_order(b.0.cell(), a.0.cell()))
        });
        let current = self.objective.and_then(|objective| {
            candidates
                .iter()
                .find(|(candidate, _)| *candidate == objective)
                .copied()
        });
        match (current, best) {
            // A strike commits to its target: retargeting mid-strike sent armies
            // past their Charge to whatever scored best from the advanced Frontline.
            (Some(current), _) if self.strike_until.is_some() => Some(current.0),
            (Some(current), Some(best)) if best.1 < tuning.objective_switch_margin * current.1 => {
                Some(current.0)
            }
            (_, best) => best.map(|(objective, _)| objective),
        }
    }
}

/// The supplied cell nearest `target` by path, where the army stages.
fn supply_edge(context: &Context<'_>, supply: &Supply, target: IVec2) -> Option<IVec2> {
    let terrain = context.terrain;
    let toward = terrain.field([(target, 0.0)]);
    terrain
        .open_cells()
        .filter(|&cell| supply.covers(terrain, cell) && toward.reached(terrain, cell))
        .min_by(|a, b| {
            toward
                .get(terrain, *a)
                .total_cmp(&toward.get(terrain, *b))
                .then_with(|| {
                    supply
                        .field
                        .get(terrain, *a)
                        .total_cmp(&supply.field.get(terrain, *b))
                })
                .then_with(|| cell_order(*a, *b))
        })
}

/// Ticks until Defenders at `mean_charge` (a share of the maximum) reach the
/// rotation threshold.
fn charge_ticks(context: &Context<'_>, mean_charge: f32) -> f32 {
    let charge = context.observation.charge;
    if charge.drain_per_tick > 0.0 {
        ((mean_charge * charge.max_charge - charge.low_threshold) / charge.drain_per_tick).max(0.0)
    } else {
        f32::INFINITY
    }
}

/// Ticks a Defender needs to walk from `from` to `to`.
fn travel_ticks(context: &Context<'_>, from: IVec2, to: IVec2) -> f32 {
    let distance = context
        .terrain
        .field([(to, 0.0)])
        .get(context.terrain, from);
    distance / context.observation.bot_speed.max(f32::EPSILON)
}

/// Start beside home on the side facing the nearest hostile anchor.
fn initial_front(context: &Context<'_>) -> IVec2 {
    let home = context.home_cell();
    let painted = context
        .observation
        .grid
        .iter_active_cells()
        .filter(|(_, intent)| intent.has_owned(IntentKind::Defend, context.owner))
        .map(|(cell, _)| cell)
        .filter(|cell| context.base.reached(context.terrain, *cell))
        .min_by(|a, b| {
            chebyshev(*a, home)
                .cmp(&chebyshev(*b, home))
                .then_with(|| cell_order(*a, *b))
        });
    painted
        .or_else(|| context.hostile.downhill(context.terrain, home))
        .unwrap_or(home)
}
