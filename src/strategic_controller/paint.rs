//! The desired Intent Plan, territory growth, and edits that reconcile paint.

use std::{collections::BTreeMap, fmt};

use bevy::prelude::IVec2;

use super::{CellSet, Context, IntentEdit, IntentEditAction, terrain::cell_order};
use crate::{
    intent::{IntentGrid, IntentKind},
    nanobot::SwarmId,
    tuning::StrategyTuning,
};

/// Wanted intent kinds by cell, as [`IntentKind::bit`] masks, plus optional
/// paint that territory admits by priority.
#[derive(Debug, Default)]
pub(super) struct Desired {
    cells: BTreeMap<(i32, i32), u8>,
    optional: Vec<(u32, IVec2, IntentKind)>,
}

impl Desired {
    /// Paint the plan needs regardless of territory: structure support,
    /// mines, and Defend paint.
    pub(super) fn add(&mut self, cell: IVec2, kind: IntentKind) {
        *self.cells.entry((cell.y, cell.x)).or_default() |= kind.bit();
    }

    /// Paint admitted while territory allows, lower `priority` first. It is
    /// free on a cell that is already a tile.
    pub(super) fn offer(&mut self, priority: u32, cell: IVec2, kind: IntentKind) {
        self.optional.push((priority, cell, kind));
    }

    pub(super) fn contains(&self, cell: IVec2) -> bool {
        self.cells.contains_key(&(cell.y, cell.x))
    }

    pub(super) fn tiles(&self) -> usize {
        self.cells.len()
    }

    fn cells(&self) -> impl Iterator<Item = IVec2> + '_ {
        self.cells.keys().map(|&(y, x)| IVec2::new(x, y))
    }

    /// Paint missing intent and erase owned intent the plan no longer wants.
    /// Paint is ordered by the structures it supports, then Defend, then
    /// Corridor, and precedes erasure; both are capped per review.
    pub(super) fn edits(
        &self,
        owner: SwarmId,
        grid: &IntentGrid,
        tuning: &StrategyTuning,
        can_paint: &mut dyn FnMut(IVec2) -> bool,
    ) -> Vec<IntentEdit> {
        const PAINT_ORDER: [IntentKind; 4] = [
            IntentKind::Gather,
            IntentKind::Build,
            IntentKind::Defend,
            IntentKind::Corridor,
        ];
        let mut edits = Vec::new();
        for kind in PAINT_ORDER {
            for (&(y, x), &mask) in &self.cells {
                let cell = IVec2::new(x, y);
                let owned = grid.cell(cell).map_or(0, |intent| intent.owned_mask(owner));
                if mask & kind.bit() != 0 && owned & kind.bit() == 0 && can_paint(cell) {
                    edits.push(IntentEdit {
                        cell,
                        kind,
                        action: IntentEditAction::Paint,
                    });
                }
            }
        }
        edits.truncate(tuning.max_paint_per_review as usize);
        let mut erasures = 0;
        'cells: for (cell, intent) in grid.iter_active_cells() {
            let owned = intent.owned_mask(owner);
            if owned == 0 {
                continue;
            }
            let wanted = self.cells.get(&(cell.y, cell.x)).copied().unwrap_or(0);
            for kind in PAINT_ORDER {
                if owned & kind.bit() != 0 && wanted & kind.bit() == 0 {
                    if erasures == tuning.max_erase_per_review {
                        break 'cells;
                    }
                    erasures += 1;
                    edits.push(IntentEdit {
                        cell,
                        kind,
                        action: IntentEditAction::Erase,
                    });
                }
            }
        }
        edits
    }
}

/// Extra territory claimed as Corridor around the economy. Every two Swarm
/// Tiles demand a Defender, so territory grows while minerals bank up and
/// the army has filled current demand, turning the bank into Defenders as
/// fast as production can, and shrinks when the bank runs dry. Growing
/// ahead of production would let the Defender shortage outrank Workers and
/// Haulers and starve the economy.
#[derive(Debug, Default)]
pub(super) struct TerritoryState {
    target: usize,
    cells: CellSet,
}

pub(super) struct TerritoryPlan {
    tiles: usize,
    target: usize,
}

impl fmt::Display for TerritoryPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "territory {} of {} tiles", self.tiles, self.target)
    }
}

impl TerritoryState {
    pub(super) fn plan(&mut self, context: &Context<'_>, desired: &mut Desired) -> TerritoryPlan {
        let tuning = context.tuning;
        let me = context.me;
        let essential = desired.tiles();
        if self.target == 0 {
            self.target = essential + tuning.initial_territory as usize;
        }
        let army_caught_up =
            context.forces.own_count + tuning.territory_lead as usize >= self.target.div_ceil(2);
        if me.banked >= tuning.bank_high && army_caught_up {
            self.target += tuning.territory_step as usize;
        } else if me.banked <= tuning.bank_low && !me.production_idle {
            self.target = self.target.saturating_sub(tuning.territory_step as usize);
        }
        self.target = self.target.max(essential);
        let mut budget = self.target - essential;

        let mut optional = std::mem::take(&mut desired.optional);
        optional.sort_by_key(|&(priority, cell, _)| (priority, cell.y, cell.x));
        for (_, cell, kind) in optional {
            if desired.contains(cell) {
                desired.add(cell, kind);
            } else if budget > 0 {
                desired.add(cell, kind);
                budget -= 1;
            }
        }

        let terrain = context.terrain;
        let eligible = |cell: IVec2| {
            terrain.is_open(cell)
                && context.on_our_side(cell)
                && context.forces.hostile_near(cell, 1) < 1.0
        };
        self.cells
            .retain(|cell| eligible(cell) && !desired.contains(cell));
        if self.cells.len() > budget {
            let mut kept: Vec<_> = self.cells.iter().collect();
            kept.sort_by(|a, b| {
                context
                    .base
                    .get(terrain, *a)
                    .total_cmp(&context.base.get(terrain, *b))
                    .then_with(|| cell_order(*a, *b))
            });
            kept.truncate(budget);
            self.cells = kept.into_iter().collect();
        }
        while self.cells.len() < budget {
            let mut frontier: Vec<IVec2> = desired
                .cells()
                .chain(self.cells.iter())
                .flat_map(|cell| terrain.neighbors(cell).map(|(next, _)| next))
                .filter(|&cell| {
                    eligible(cell) && !desired.contains(cell) && !self.cells.contains(cell)
                })
                .collect();
            if frontier.is_empty() {
                break;
            }
            frontier.sort_by(|a, b| {
                context
                    .base
                    .get(terrain, *a)
                    .total_cmp(&context.base.get(terrain, *b))
                    .then_with(|| cell_order(*a, *b))
            });
            frontier.dedup();
            let missing = budget - self.cells.len();
            self.cells.extend(frontier.into_iter().take(missing));
        }
        for cell in self.cells.iter() {
            desired.add(cell, IntentKind::Corridor);
        }
        // Without eligible cells the target would outgrow the map and then
        // take as long to shrink.
        self.target = self.target.min(desired.tiles());
        TerritoryPlan {
            tiles: desired.tiles(),
            target: self.target,
        }
    }
}
