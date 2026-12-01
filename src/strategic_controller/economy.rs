//! Mines, the base's Build room, and the Corridors that connect them.

use std::fmt;

use bevy::prelude::{IVec2, Vec2};

use super::{
    CellSet, Context, DepositState, Observation, StructureKind, chebyshev, footprint_cells,
    paint::Desired, terrain::cell_order, world_to_cell,
};
use crate::{
    intent::IntentKind,
    nanobot::{SwarmId, gather_worker_slots},
};

#[derive(Debug, Default)]
pub(super) struct EconomyState {
    /// Claimed Resource Deposits by ID.
    pub(super) mines: std::collections::BTreeSet<u64>,
    last_claim: Option<u64>,
    build_room: CellSet,
}

pub(super) struct EconomyPlan {
    pub(super) mines: Vec<(u64, IVec2)>,
    /// Neutral deposits worth securing, nearest first.
    pub(super) unclaimed: Vec<(u64, IVec2)>,
    /// Own stockpile cells, where Haulers pick up minerals for Chargers.
    pub(super) stock_cells: Vec<IVec2>,
    claimed: Option<u64>,
    income: f32,
    banked: u32,
}

impl fmt::Display for EconomyPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "mines {:?}, income {:.1}/s, banked {}",
            self.mines.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            self.income,
            self.banked
        )?;
        if let Some(id) = self.claimed {
            write!(f, ", claimed deposit {id}")?;
        }
        Ok(())
    }
}

/// Cells this swarm's economy radiates from: its structures, mines, and home.
pub(super) fn anchor_cells(
    owner: SwarmId,
    observation: &Observation<'_>,
    mines: &std::collections::BTreeSet<u64>,
    home: Vec2,
) -> Vec<IVec2> {
    let mut cells: Vec<_> = observation
        .structures
        .iter()
        .filter(|structure| structure.owner == owner && structure.kind != StructureKind::Charger)
        .map(|structure| world_to_cell(structure.center))
        .chain(
            observation
                .deposits
                .iter()
                .filter(|deposit| mines.contains(&deposit.id))
                .map(|deposit| world_to_cell(deposit.position)),
        )
        .collect();
    cells.push(world_to_cell(home));
    cells
}

impl EconomyState {
    pub(super) fn plan(
        &mut self,
        context: &Context<'_>,
        front: Option<IVec2>,
        desired: &mut Desired,
    ) -> EconomyPlan {
        let observation = context.observation;
        let owner = context.owner;
        let usable = |deposit: &&DepositState| {
            deposit.amount > 0
                && deposit.exclusive.is_none_or(|swarm| swarm == owner)
                && context
                    .base
                    .reached(context.terrain, world_to_cell(deposit.position))
        };
        let deposits: Vec<&DepositState> = observation.deposits.iter().filter(usable).collect();
        self.mines
            .retain(|id| deposits.iter().any(|deposit| deposit.id == *id));
        for deposit in &deposits {
            if deposit.exclusive == Some(owner) {
                self.mines.insert(deposit.id);
            }
        }
        let claimed = self.claim(context, front, &deposits);

        let facility_cells: CellSet = context
            .own_structures()
            .filter(|structure| structure.kind == StructureKind::Facility)
            .flat_map(footprint_cells)
            .collect();
        let facility_field = if facility_cells.is_empty() {
            context.terrain.field([(context.home_cell(), 0.0)])
        } else {
            context
                .terrain
                .field(facility_cells.iter().map(|cell| (cell, 0.0)))
        };

        let mut mines = Vec::new();
        for deposit in deposits
            .iter()
            .filter(|deposit| self.mines.contains(&deposit.id))
        {
            let cell = gather_cell(deposit);
            mines.push((deposit.id, cell));
            desired.add(cell, IntentKind::Gather);
            // Nearer mines' Corridors come first when territory is scarce.
            let priority =
                1 + (facility_field.get(context.terrain, cell) / crate::ZONE_BLOCK_SIZE) as u32;
            for step in facility_field.path_from(context.terrain, cell) {
                if !facility_cells.contains(step) {
                    desired.offer(priority, step, IntentKind::Corridor);
                }
            }
        }
        for structure in context.own_structures() {
            match structure.kind {
                StructureKind::Facility | StructureKind::Sink => {
                    for cell in footprint_cells(structure) {
                        desired.add(cell, IntentKind::Build);
                    }
                }
                StructureKind::Source => {
                    let serves_mine = deposits.iter().any(|deposit| {
                        self.mines.contains(&deposit.id)
                            && chebyshev(
                                world_to_cell(deposit.position),
                                world_to_cell(structure.center),
                            ) <= 1
                    });
                    if serves_mine {
                        for cell in footprint_cells(structure) {
                            desired.add(cell, IntentKind::Gather);
                        }
                    }
                }
                StructureKind::Charger => {}
            }
        }
        self.keep_build_room(context, &facility_field, &facility_cells, &mines, desired);

        let mut unclaimed: Vec<_> = deposits
            .iter()
            .filter(|deposit| !self.mines.contains(&deposit.id) && deposit.exclusive.is_none())
            .map(|deposit| (deposit.id, gather_cell(deposit)))
            .collect();
        unclaimed.sort_by(|a, b| {
            context
                .base
                .get(context.terrain, a.1)
                .total_cmp(&context.base.get(context.terrain, b.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        let stock_cells = context
            .own_structures()
            .filter(|structure| {
                matches!(structure.kind, StructureKind::Source | StructureKind::Sink)
                    && structure.operational
            })
            .map(|structure| world_to_cell(structure.center))
            .collect();
        EconomyPlan {
            mines,
            unclaimed,
            stock_cells,
            claimed,
            income: context.me.income,
            banked: context.me.banked,
        }
    }

    /// Add one mine at a time. A deposit the Frontline holds is claimed
    /// whatever the economy needs, since its stock lets a Charger extend
    /// supply from there. Otherwise mines grow up to the expansion target as
    /// soon as the opening allows, and beyond it whenever existing mines are
    /// saturated; contested deposits qualify when no farther from this swarm's
    /// anchors than from a hostile home, so both sides can mine them.
    fn claim(
        &mut self,
        context: &Context<'_>,
        front: Option<IVec2>,
        deposits: &[&DepositState],
    ) -> Option<u64> {
        let tuning = context.tuning;
        let tick = context.observation.tick;
        if self
            .last_claim
            .is_some_and(|last| tick.saturating_sub(last) < tuning.claim_cooldown_ticks)
        {
            return None;
        }
        let terrain = context.terrain;
        let forces = &context.forces;
        let nearest = |a: &(&DepositState, IVec2), b: &(&DepositState, IVec2)| {
            context
                .base
                .get(terrain, a.1)
                .total_cmp(&context.base.get(terrain, b.1))
                .then_with(|| a.0.id.cmp(&b.0.id))
        };
        let candidates = deposits
            .iter()
            .filter(|deposit| !self.mines.contains(&deposit.id))
            .map(|deposit| (*deposit, gather_cell(deposit)));
        let held = candidates
            .clone()
            .filter(|(_, cell)| {
                let own = forces.own_near(*cell, 2);
                front.is_some_and(|front| chebyshev(front, *cell) <= 1)
                    && own >= tuning.defense_min_strength
                    && own >= tuning.advance_ratio * forces.hostile_near(*cell, 2)
            })
            .min_by(nearest);
        let candidate = match held {
            Some(held) => held,
            None => {
                let slots: u32 = deposits
                    .iter()
                    .filter(|deposit| self.mines.contains(&deposit.id))
                    .map(|deposit| gather_worker_slots(deposit.radius))
                    .sum();
                let saturated =
                    context.me.gather_quota as f32 >= tuning.expansion_saturation * slots as f32;
                if tick < tuning.early_expansion_ticks
                    || !saturated && self.mines.len() >= tuning.expansion_mines as usize
                    || context.me.banked < tuning.claim_bank
                {
                    return None;
                }
                candidates
                    .filter(|(_, cell)| {
                        context.base.get(terrain, *cell)
                            <= context.hostile_homes.get(terrain, *cell)
                            && forces.hostile_near(*cell, 2)
                                <= forces.own_near(*cell, 2) + tuning.defense_min_strength
                    })
                    .min_by(nearest)?
            }
        };
        self.mines.insert(candidate.0.id);
        self.last_claim = Some(tick);
        Some(candidate.0.id)
    }

    /// A small, stable allowance of Build cells beside the Production Facilities.
    fn keep_build_room(
        &mut self,
        context: &Context<'_>,
        facility_field: &super::Field,
        facility_cells: &CellSet,
        mines: &[(u64, IVec2)],
        desired: &mut Desired,
    ) {
        let terrain = context.terrain;
        let excluded = |cell: &IVec2| {
            mines.iter().any(|(_, mine)| mine == cell)
                || !terrain.is_open(*cell)
                || facility_field.get(terrain, *cell)
                    > context.tuning.build_room_radius_cells as f32 * crate::ZONE_BLOCK_SIZE
        };
        if self.build_room.is_empty() {
            // Adopt the scenario's Build paint beside the base.
            self.build_room = context
                .observation
                .grid
                .iter_active_cells()
                .filter(|(cell, intent)| {
                    intent.has_owned(IntentKind::Build, context.owner) && !excluded(cell)
                })
                .map(|(cell, _)| cell)
                .collect();
        }
        self.build_room
            .retain(|cell| !excluded(&cell) && !facility_cells.contains(cell));
        let wanted = context.tuning.build_room_cells as usize;
        if self.build_room.len() < wanted {
            let mut candidates: Vec<_> = terrain
                .open_cells()
                .filter(|cell| {
                    !excluded(cell)
                        && !facility_cells.contains(*cell)
                        && !self.build_room.contains(*cell)
                })
                .collect();
            candidates.sort_by(|a, b| {
                facility_field
                    .get(terrain, *a)
                    .total_cmp(&facility_field.get(terrain, *b))
                    .then_with(|| cell_order(*a, *b))
            });
            self.build_room
                .extend(candidates.into_iter().take(wanted - self.build_room.len()));
        }
        for cell in self.build_room.iter() {
            desired.add(cell, IntentKind::Build);
        }
    }
}

/// The cell whose Gather paint lets Workers extract from this deposit: the
/// one holding its center always overlaps its circle.
fn gather_cell(deposit: &DepositState) -> IVec2 {
    world_to_cell(deposit.position)
}
