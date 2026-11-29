use super::{
    economy::{EconomyPlan, SUPPORT_PAINT_RESERVE},
    frontline::Frontline,
    growth::GuardAreas,
    lifecycle::WorkBudget,
    spending::{DefenderBudget, keep_charger_support},
    *,
};
use crate::{nanobot::footprint_intent_cells, navigation::Route};
use std::collections::{HashMap, VecDeque};

#[allow(clippy::too_many_arguments)]
pub(super) fn materialize_plan(
    candidate: &PlanCandidate,
    economy: &EconomyPlan,
    frontline: Option<&Frontline>,
    previous: Option<&IntentPlan>,
    growth_cells: &HashSet<IVec2>,
    owner: SwarmId,
    state: &GameState<'_>,
    tuning: &AutonomyTuning,
    budget: &mut WorkBudget,
) -> Option<IntentPlan> {
    let PlanCandidate {
        objective,
        attack,
        anchor,
        attack_target,
        approach: _,
        score: _,
        protected_home,
    } = *candidate;
    let anchor = frontline.map_or(attack_target.unwrap_or(anchor), |front| front.edge);
    let swarm = state.swarms.iter().find(|swarm| swarm.id == owner);
    let home = swarm.map_or(Vec2::ZERO, |swarm| swarm.home);
    let home_cell = world_to_intent_cell(home);
    let replacement = economy
        .expansion
        .as_ref()
        .and_then(|claim| claim.replacement.as_ref());
    let base_paint =
        replacement.map_or(&economy.desired, |replacement| &replacement.retained_paint);
    let mines = economy
        .owned_deposits
        .iter()
        .filter(|mine| replacement.is_none_or(|replacement| replacement.retires != mine.id))
        .chain(economy.expansion.iter().map(|claim| &claim.mine));
    let extra_paint = economy
        .expansion
        .as_ref()
        .map_or(&[][..], |claim| &claim.mine.desired);
    if !budget.spend(base_paint.len() + extra_paint.len()) {
        return None;
    }
    let mut desired = base_paint.clone();
    desired.extend(extra_paint.iter().copied());

    push_desired(
        &mut desired,
        owner,
        DesiredIntent {
            cell: home_cell,
            kind: IntentKind::Corridor,
        },
        state,
        true,
        budget,
    );
    push_desired(
        &mut desired,
        owner,
        DesiredIntent {
            cell: home_cell,
            kind: IntentKind::Build,
        },
        state,
        true,
        budget,
    );
    keep_spare_build_room(
        owner,
        tuning.strategy_production_room_cells,
        std::iter::once(home_cell).chain(mines.clone().map(|mine| mine.build_cell)),
        state,
        &mut desired,
        budget,
    );
    let paint_capacity = if economy.expansion.is_some() {
        EXPANSION_PLAN_CELLS
    } else {
        EXPANSION_PLAN_CELLS
            .max(desired.len() + SUPPORT_PAINT_RESERVE)
            .min(MAX_PLAN_CELLS)
    };

    let defense = DefenderBudget::estimate(tuning, owner, swarm, state, budget);
    let key_charger = keep_charger_support(
        &defense,
        frontline.map(|front| front.edge),
        tuning.strategy_charger_reserve,
        owner,
        state,
        &mut desired,
        paint_capacity.saturating_sub(1),
        budget,
    );
    let withdrawal = if attack.is_some()
        && desired.len() < paint_capacity
        && [IntentKind::Build, IntentKind::Corridor]
            .into_iter()
            .all(|kind| {
                desired.contains(&DesiredIntent {
                    cell: home_cell,
                    kind,
                })
            }) {
        if !budget.spend(desired.len() + 1) {
            return None;
        }
        // Snapshot the shared support before the military objective adds paint.
        let mut desired = desired.clone();
        desired.insert(DesiredIntent {
            cell: home_cell,
            kind: IntentKind::Defend,
        });
        Some(WithdrawalPaint {
            desired: Arc::new(desired),
        })
    } else {
        None
    };
    let supported_chargers = super::spending::retain_service_footprints(
        &mut desired,
        economy.threatened.is_some(),
        previous,
        owner,
        state,
        budget,
    )?;
    let anchor_ground = frontline
        .map(|front| (front.edge, front.ground))
        .or_else(|| {
            state.reachability.and_then(|map| {
                map.planning_point_with_budget(owner, anchor, state.grid, &mut || budget.spend(1))
                    .ok()
                    .flatten()
                    .map(|point| (anchor, point))
            })
        });
    let defend = |cell| DesiredIntent {
        cell,
        kind: IntentKind::Defend,
    };
    let mut primary_defend_cells = HashSet::new();
    if !budget.spend(desired.len() + growth_cells.len()) {
        return None;
    }
    let rear = if let Some(front) = frontline {
        let areas = if growth_cells.is_empty() || front.holding && !front.cells.is_empty() {
            GuardAreas::default()
        } else {
            GuardAreas::observe(home_cell, mines.clone(), owner, state, budget)?
        };
        rear_guard_cell(
            &desired,
            growth_cells,
            anchor,
            front,
            defense.field_defenders,
            |cell| areas.allows_growth_at(cell, protected_home, Some(front), budget),
        )?
    } else {
        None
    };
    for cell in std::iter::once(anchor).chain(rear) {
        if Some(cell) != protected_home
            && (desired.contains(&defend(cell))
                || push_desired(&mut desired, owner, defend(cell), state, true, budget))
        {
            primary_defend_cells.insert(cell);
        }
    }
    if !primary_defend_cells.contains(&anchor) {
        return None;
    }

    if anchor != home_cell && mines.clone().all(|mine| mine.gather_cell != anchor) {
        paint_corridor(
            &mut desired,
            owner,
            state,
            budget,
            home,
            anchor_ground.unwrap_or_else(|| (anchor, intent_cell_center(anchor))),
            protected_home,
        )?;
    }

    let supported = defense.supported_defenders(frontline.map_or(0, |front| front.timely_slots));
    if let Some(front) = frontline.filter(|front| front.holding && !front.cells.is_empty()) {
        for &cell in front.cells.iter() {
            if !budget.spend(1) {
                return None;
            }
            if desired.contains(&defend(cell))
                || push_desired(&mut desired, owner, defend(cell), state, true, budget)
            {
                primary_defend_cells.insert(cell);
            }
        }
    }
    if frontline.is_some()
        && let Some(safe) = state.frontline_support.rout_safe
        && budget.spend(desired.len())
        && !desired
            .iter()
            .any(|intent| intent.kind == IntentKind::Defend && safe(owner, intent.cell))
    {
        // Rout chooses owned Defend first. Keep a safe rear destination while
        // the fighting tiles are threatened, including one on economic ground.
        let mut fallback = None;
        for (cell, intent) in state.grid.iter_active_cells() {
            if !budget.spend(1) {
                return None;
            }
            if intent.owned_mask(owner) == 0
                || Some(cell) == protected_home
                || !safe(owner, cell)
                || !cell_is_reachable(owner, state, cell, budget)?
            {
                continue;
            }
            let rank = (
                !intent.has_owned(IntentKind::Defend, owner),
                (cell - anchor).length_squared(),
                cell.y,
                cell.x,
            );
            if fallback.is_none_or(|(best, _)| rank < best) {
                fallback = Some((rank, cell));
            }
        }
        if let Some((_, cell)) = fallback {
            push_desired(&mut desired, owner, defend(cell), state, true, budget);
        }
    }
    if economy.threatened.is_none()
        && !frontline.is_some_and(|front| front.holding && !front.cells.is_empty())
        && (frontline.is_none() || supported > tuning.strategy_defender_baseline)
    {
        widen_frontline(
            anchor,
            anchor_ground.map(|(_, ground)| ground),
            frontline,
            protected_home,
            supported,
            paint_capacity,
            owner,
            state,
            &mut desired,
            &mut primary_defend_cells,
            growth_cells,
            budget,
        )?;
    }
    if let Some((_, target)) = economy.threatened {
        reinforce_mine(
            target,
            supported,
            paint_capacity,
            owner,
            state,
            &mut desired,
            growth_cells,
            budget,
        )?;
    }
    if budget.exhausted || desired.len() > paint_capacity || !budget.spend(desired.len()) {
        return None;
    }
    let owned_deposits = mines
        .map(|mine| budget.spend(mine.desired.len() + 1).then(|| mine.clone()))
        .collect::<Option<Vec<_>>>()?;
    let frontline = frontline.cloned().map(|mut front| {
        front.cells = Arc::new(primary_defend_cells);
        front
    });
    if !budget.spend(economy.recovery.retired.len() + economy.recovery.source_gather.len()) {
        return None;
    }
    let mut mine_recovery = economy.recovery.clone();
    if let Some(replacement) = replacement {
        mine_recovery.retired.insert(replacement.retires);
    } else if economy.expansion.is_some() {
        mine_recovery.vacancies = mine_recovery.vacancies.saturating_sub(1);
    }
    let plan = IntentPlan {
        objective,
        owned_deposits,
        mine_recovery,
        attack,
        mine_defense: economy.threatened.map(|(deposit, _)| deposit),
        protected_home,
        frontline,
        key_charger,
        supported_chargers: Some(supported_chargers),
        paint_capacity,
        desired: Arc::new(desired),
        withdrawal,
        reachability: state.reachability.cloned(),
        grid_size: IVec2::new(state.grid.width(), state.grid.height()),
    };
    plan.is_coordinated().then_some(plan)
}

fn rear_guard_cell(
    desired: &HashSet<DesiredIntent>,
    growth_cells: &HashSet<IVec2>,
    anchor: IVec2,
    frontline: &Frontline,
    field_defenders: usize,
    mut growth_allowed: impl FnMut(IVec2) -> Option<bool>,
) -> Option<Option<IVec2>> {
    let rear = frontline.previous_edge;
    if frontline.holding && !frontline.cells.is_empty() {
        return Some(frontline.cells.contains(&rear).then_some(rear));
    }
    if desired.contains(&DesiredIntent {
        cell: rear,
        kind: IntentKind::Defend,
    }) {
        return Some(Some(rear));
    }
    let desired_tiles: HashSet<_> = desired.iter().map(|intent| intent.cell).collect();
    let required = desired
        .iter()
        .filter(|intent| intent.kind == IntentKind::Defend)
        .count()
        + usize::from(!desired.contains(&DesiredIntent {
            cell: anchor,
            kind: IntentKind::Defend,
        }));
    let mut retained_growth = 0;
    for &cell in growth_cells {
        if cell != anchor && !desired_tiles.contains(&cell) && growth_allowed(cell)? {
            retained_growth += 1;
        }
    }
    // Extra rear paint must leave a Defender for the newly reached leading tile.
    Some((required + retained_growth < field_defenders).then_some(rear))
}

#[cfg(test)]
#[test]
fn retained_growth_uses_a_defender_slot_before_adding_rear_paint() {
    let mut front = Frontline::at_home(Vec2::ZERO, 0);
    front.direction = IVec2::X;
    front.previous_edge = IVec2::NEG_X;
    front.holding = false;
    let desired = HashSet::new();
    let growth = HashSet::from([IVec2::Y, IVec2::X]);
    let mut budget = WorkBudget::planning(0);
    let areas = GuardAreas::default();
    let mut allowed = |cell| areas.allows_growth_at(cell, None, Some(&front), &mut budget);
    assert_eq!(
        rear_guard_cell(
            &desired,
            &HashSet::new(),
            front.edge,
            &front,
            2,
            &mut allowed
        ),
        Some(Some(front.previous_edge))
    );
    assert_eq!(
        rear_guard_cell(&desired, &growth, front.edge, &front, 2, &mut allowed),
        Some(None)
    );
    assert_eq!(
        rear_guard_cell(&desired, &growth, front.edge, &front, 3, &mut allowed),
        Some(Some(front.previous_edge))
    );
}

pub(super) fn materialize_withdrawal(
    previous: &IntentPlan,
    state: &GameState<'_>,
    budget: &mut WorkBudget,
) -> Option<IntentPlan> {
    let withdrawal = previous.withdrawal.as_ref()?;
    let mine_work = previous
        .owned_deposits
        .iter()
        .map(|mine| mine.desired.len() + 1)
        .sum::<usize>();
    if !budget.spend(
        mine_work
            + previous.mine_recovery.retired.len()
            + previous.mine_recovery.source_gather.len()
            + withdrawal.desired.len(),
    ) {
        return None;
    }
    if !withdrawal
        .desired
        .iter()
        .all(|intent| state.grid.in_bounds(intent.cell))
    {
        return None;
    }
    Some(IntentPlan {
        objective: Objective::HoldHome,
        owned_deposits: previous.owned_deposits.clone(),
        mine_recovery: previous.mine_recovery.clone(),
        attack: None,
        mine_defense: None,
        protected_home: None,
        frontline: None,
        key_charger: previous.key_charger,
        supported_chargers: None,
        paint_capacity: previous.paint_capacity,
        desired: Arc::clone(&withdrawal.desired),
        withdrawal: None,
        reachability: state.reachability.cloned(),
        grid_size: IVec2::new(state.grid.width(), state.grid.height()),
    })
}

pub(super) fn retain_build_footprints(
    owner: SwarmId,
    state: &GameState<'_>,
    paint_limit: usize,
    budget: &mut WorkBudget,
) -> Option<HashSet<DesiredIntent>> {
    let mut desired = HashSet::new();
    let mut required = Vec::new();
    for footprint in state.build_footprints {
        if !budget.spend(1) {
            return None;
        }
        if footprint.owner != owner {
            continue;
        }
        if let Some(map) = state.reachability
            && !map
                .position_is_reachable_with_budget(owner, footprint.center, state.grid, &mut || {
                    budget.spend(1)
                })
                .ok()?
        {
            continue;
        }
        required.clear();
        let mut accessible = true;
        for cell in footprint_intent_cells(footprint.center, footprint.half) {
            if !budget.spend(1) {
                return None;
            }
            if !cell_is_reachable(owner, state, cell, budget)? {
                accessible = false;
                break;
            }
            required.push(DesiredIntent {
                cell,
                kind: IntentKind::Build,
            });
        }
        if accessible {
            desired.extend(required.iter().copied());
            if desired.len() > paint_limit {
                return None;
            }
        }
    }
    Some(desired)
}

fn keep_spare_build_room(
    owner: SwarmId,
    allowance: u32,
    origins: impl Iterator<Item = IVec2>,
    state: &GameState<'_>,
    desired: &mut HashSet<DesiredIntent>,
    budget: &mut WorkBudget,
) {
    const MAX_SPARE_CELL_WORK: usize = 512;

    for origin in origins {
        let mut remaining = allowance;
        for offset in [IVec2::X, -IVec2::X, IVec2::Y, -IVec2::Y] {
            if remaining == 0 {
                break;
            }
            if desired.len() >= MAX_PLAN_CELLS - SUPPORT_PAINT_RESERVE || budget.exhausted {
                return;
            }
            let cell = origin + offset;
            if desired.contains(&DesiredIntent {
                cell,
                kind: IntentKind::Gather,
            }) {
                continue;
            }
            if budget.optional_probe(MAX_SPARE_CELL_WORK, |budget| {
                push_desired(
                    desired,
                    owner,
                    DesiredIntent {
                        cell,
                        kind: IntentKind::Build,
                    },
                    state,
                    true,
                    budget,
                )
            }) {
                remaining -= 1;
            }
        }
    }
}

struct TerritoryPaint {
    existing_tiles: usize,
    growth_only: HashSet<IVec2>,
    new_tiles: HashSet<IVec2>,
    threats: u32,
}

impl TerritoryPaint {
    fn observe(
        owner: SwarmId,
        state: &GameState<'_>,
        desired: &HashSet<DesiredIntent>,
        growth_cells: &HashSet<IVec2>,
        budget: &mut WorkBudget,
    ) -> Option<Self> {
        if !budget.spend(desired.len() + growth_cells.len()) {
            return None;
        }
        let mut growth_only: HashSet<_> = growth_cells
            .iter()
            .copied()
            .filter(|&cell| {
                state
                    .grid
                    .cell(cell)
                    .is_some_and(|intent| intent.owned_mask(owner) == IntentKind::Defend.bit())
            })
            .collect();
        for intent in desired {
            growth_only.remove(&intent.cell);
        }
        Some(Self {
            existing_tiles: state.grid.swarm_tile_count(owner) - growth_only.len(),
            growth_only,
            new_tiles: desired
                .iter()
                .map(|intent| intent.cell)
                .filter(|&cell| !owns_tile(owner, state, cell))
                .collect(),
            threats: 0,
        })
    }

    fn owns_required_tile(&self, owner: SwarmId, state: &GameState<'_>, cell: IVec2) -> bool {
        !self.growth_only.contains(&cell) && owns_tile(owner, state, cell)
    }

    fn project_threats(
        &mut self,
        owner: SwarmId,
        state: &GameState<'_>,
        may_add: impl Fn(IVec2) -> bool,
        budget: &mut WorkBudget,
    ) -> Option<ProjectedThreats> {
        let threats = ProjectedThreats::observe(
            owner,
            state,
            |cell| {
                self.owns_required_tile(owner, state, cell)
                    || self.new_tiles.contains(&cell)
                    || may_add(cell)
            },
            budget,
        )?;
        for &cell in threats.positions.keys() {
            if !budget.spend(1) {
                return None;
            }
            if self.owns_required_tile(owner, state, cell) || self.new_tiles.contains(&cell) {
                self.threats = self
                    .threats
                    .saturating_add(threats.count_at(owner, state, cell, budget)?);
            }
        }
        Some(threats)
    }

    fn adds_tile(&self, owner: SwarmId, state: &GameState<'_>, cell: IVec2) -> bool {
        !self.owns_required_tile(owner, state, cell) && !self.new_tiles.contains(&cell)
    }

    fn try_add_tile(
        &mut self,
        cell: IVec2,
        supported: u32,
        threats: &ProjectedThreats,
        owner: SwarmId,
        state: &GameState<'_>,
        budget: &mut WorkBudget,
    ) -> Option<bool> {
        let added_threats = threats.count_at(owner, state, cell, budget)?;
        if self.demand_with(true, added_threats) > supported {
            return Some(false);
        }
        self.new_tiles.insert(cell);
        self.threats = self.threats.saturating_add(added_threats);
        Some(true)
    }

    fn demand_with(&self, added_tile: bool, added_threats: u32) -> u32 {
        let tiles = self.existing_tiles + self.new_tiles.len() + usize::from(added_tile);
        crate::nanobot::defender_population_demand(
            u32::try_from(tiles).unwrap_or(u32::MAX),
            self.threats.saturating_add(added_threats),
        )
    }
}

fn owns_tile(owner: SwarmId, state: &GameState<'_>, cell: IVec2) -> bool {
    state
        .grid
        .cell(cell)
        .is_some_and(|intent| intent.owned_mask(owner) != 0)
}

struct ProjectedThreats {
    positions: HashMap<IVec2, Vec<Vec2>>,
}

impl ProjectedThreats {
    fn observe(
        owner: SwarmId,
        state: &GameState<'_>,
        is_potential_tile: impl Fn(IVec2) -> bool,
        budget: &mut WorkBudget,
    ) -> Option<Self> {
        if !budget.spend(state.bots.len() + state.structures.len()) {
            return None;
        }
        let hostiles = state
            .bots
            .iter()
            .filter(|bot| bot.owner != owner && bot.health > 0)
            .map(|bot| bot.position)
            .chain(
                state
                    .structures
                    .iter()
                    .filter(|structure| {
                        structure.owner != owner
                            && structure.health > 0
                            && structure.kind != StructureKind::Planned
                    })
                    .filter_map(|structure| structure.position),
            );
        let mut positions = HashMap::<IVec2, Vec<Vec2>>::new();
        for position in hostiles {
            let cell = world_to_intent_cell(position);
            if is_potential_tile(cell) {
                positions.entry(cell).or_default().push(position);
            }
        }
        Some(Self { positions })
    }

    fn count_at(
        &self,
        owner: SwarmId,
        state: &GameState<'_>,
        cell: IVec2,
        budget: &mut WorkBudget,
    ) -> Option<u32> {
        let Some(positions) = self.positions.get(&cell) else {
            return Some(0);
        };
        if !budget.spend(positions.len()) {
            return None;
        }
        let mut count = 0u32;
        for &position in positions {
            if let Some(map) = state.reachability
                && !map
                    .position_is_reachable_with_budget(owner, position, state.grid, &mut || {
                        budget.spend(1)
                    })
                    .ok()?
            {
                continue;
            }
            count = count.saturating_add(1);
        }
        Some(count)
    }
}

#[allow(clippy::too_many_arguments)]
fn reinforce_mine(
    target: IVec2,
    supported: u32,
    paint_capacity: usize,
    owner: SwarmId,
    state: &GameState<'_>,
    desired: &mut HashSet<DesiredIntent>,
    growth_cells: &HashSet<IVec2>,
    budget: &mut WorkBudget,
) -> Option<()> {
    let mut territory = TerritoryPaint::observe(owner, state, desired, growth_cells, budget)?;
    let ground = if let Some(map) = state.reachability {
        map.planning_point_with_budget(owner, target, state.grid, &mut || budget.spend(1))
            .ok()??
    } else {
        intent_cell_center(target)
    };
    let mut cells =
        [IVec2::ZERO, IVec2::X, -IVec2::X, IVec2::Y, -IVec2::Y].map(|offset| target + offset);
    cells.sort_by_key(|&cell| territory.adds_tile(owner, state, cell));
    let threats = territory.project_threats(owner, state, |cell| cells.contains(&cell), budget)?;
    for cell in cells {
        if desired.len() >= paint_capacity {
            break;
        }
        let added_tile = territory.adds_tile(owner, state, cell);
        if added_tile && territory.demand_with(true, 0) > supported {
            continue;
        }
        if visible_ground(owner, state, ground, cell, budget)?.is_none() {
            continue;
        }
        if added_tile && !territory.try_add_tile(cell, supported, &threats, owner, state, budget)? {
            continue;
        }
        desired.insert(DesiredIntent {
            cell,
            kind: IntentKind::Defend,
        });
    }
    Some(())
}

#[cfg(test)]
#[test]
fn retained_growth_does_not_block_required_mine_reinforcement() {
    let owner = SwarmId::PLAYER;
    let mut grid = IntentGrid::new(16, 16);
    let target = IVec2::ZERO;
    let growth = [IVec2::splat(2), IVec2::splat(3)];
    for cell in growth {
        grid.paint(cell, IntentKind::Defend, owner);
    }
    grid.paint(target, IntentKind::Gather, owner);
    let state = super::tests::empty_state(&grid, 0);
    let base = HashSet::from([DesiredIntent {
        cell: target,
        kind: IntentKind::Gather,
    }]);
    let mut ordinary = base.clone();
    let mut with_growth = base;
    for (desired, excluded) in [
        (&mut ordinary, &HashSet::new()),
        (&mut with_growth, &HashSet::from(growth)),
    ] {
        reinforce_mine(
            target,
            1,
            8,
            owner,
            &state,
            desired,
            excluded,
            &mut WorkBudget::planning(0),
        )
        .unwrap();
    }
    assert_eq!(with_growth.len(), ordinary.len() + 1);
}

#[allow(clippy::too_many_arguments)]
fn widen_frontline(
    anchor: IVec2,
    ground: Option<Vec2>,
    frontline: Option<&Frontline>,
    protected: Option<IVec2>,
    supported: u32,
    paint_capacity: usize,
    owner: SwarmId,
    state: &GameState<'_>,
    desired: &mut HashSet<DesiredIntent>,
    primary: &mut HashSet<IVec2>,
    growth_cells: &HashSet<IVec2>,
    budget: &mut WorkBudget,
) -> Option<()> {
    let mut territory = TerritoryPaint::observe(owner, state, desired, growth_cells, budget)?;
    if territory.demand_with(false, 0) > supported || desired.len() >= paint_capacity {
        return Some(());
    }
    let heading = frontline.map_or(IVec2::ZERO, |front| front.direction);
    let can_widen_at = |cell| {
        let offset: IVec2 = cell - anchor;
        let depth = offset.dot(heading);
        // The fighting band is at most two tiles deep. Width grows sideways,
        // so a rich economy cannot project new paint ahead of its Defenders.
        offset.abs().max_element() <= 4
            && depth <= 0
            && depth >= -heading.length_squared().max(1)
            && protected != Some(cell)
            && state.grid.in_bounds(cell)
            && (frontline.is_none()
                || [IVec2::ZERO, IVec2::X, -IVec2::X, IVec2::Y, -IVec2::Y]
                    .iter()
                    .any(|offset| {
                        state
                            .grid
                            .cell(cell + *offset)
                            .is_some_and(|cell| cell.has_owned(IntentKind::Defend, owner))
                    }))
    };
    let threats = territory.project_threats(owner, state, can_widen_at, budget)?;
    if territory.demand_with(false, 0) > supported {
        return Some(());
    }
    let mut queue =
        VecDeque::from([(anchor, ground.unwrap_or_else(|| intent_cell_center(anchor)))]);
    let mut visited = HashSet::from([anchor]);
    while let Some((cell, ground)) = queue.pop_front() {
        for step in [IVec2::Y, -IVec2::Y, IVec2::X, -IVec2::X] {
            if !budget.spend(1) {
                return None;
            }
            let next = cell + step;
            if visited.contains(&next) || !can_widen_at(next) {
                continue;
            }
            let intent = DesiredIntent {
                cell: next,
                kind: IntentKind::Defend,
            };
            if desired.len() >= paint_capacity {
                return Some(());
            }
            let added_tile = territory.adds_tile(owner, state, next);
            if territory.demand_with(added_tile, 0) > supported {
                visited.insert(next);
                continue;
            }
            let Some(next_ground) = visible_ground(owner, state, ground, next, budget)? else {
                continue;
            };
            visited.insert(next);
            if added_tile
                && !territory.try_add_tile(next, supported, &threats, owner, state, budget)?
            {
                continue;
            }
            desired.insert(intent);
            primary.insert(next);
            queue.push_back((next, next_ground));
        }
    }
    Some(())
}

pub(super) fn visible_ground(
    owner: SwarmId,
    state: &GameState<'_>,
    from: Vec2,
    cell: IVec2,
    budget: &mut WorkBudget,
) -> Option<Option<Vec2>> {
    if !state.grid.in_bounds(cell) {
        return Some(None);
    }
    if let Some(map) = state.reachability {
        return map
            .visible_ground_from(owner, from, cell, state.grid, &mut || budget.spend(1))
            .ok();
    }
    let point = intent_cell_center(cell);
    for rock in state.terrain {
        if !budget.spend(1) {
            return None;
        }
        if !rock.admits_body(point) || !rock.segment_clear(from, point) {
            return Some(None);
        }
    }
    Some(Some(point))
}

pub(super) fn cell_is_reachable(
    owner: SwarmId,
    state: &GameState<'_>,
    cell: IVec2,
    budget: &mut WorkBudget,
) -> Option<bool> {
    if !state.grid.in_bounds(cell) {
        return Some(false);
    }
    state.reachability.map_or(Some(true), |map| {
        map.contains_with_budget(owner, cell, state.grid, &mut || budget.spend(1))
            .ok()
    })
}

pub(super) fn push_desired(
    desired: &mut HashSet<DesiredIntent>,
    owner: SwarmId,
    intent: DesiredIntent,
    state: &GameState<'_>,
    avoid_terrain: bool,
    budget: &mut WorkBudget,
) -> bool {
    if !budget.spend(1) || desired.len() >= MAX_PLAN_CELLS || desired.contains(&intent) {
        return false;
    }
    paint_cell_is_reachable(owner, state, intent.cell, avoid_terrain, budget) == Some(true)
        && desired.insert(intent)
}

pub(super) fn paint_cell_is_reachable(
    owner: SwarmId,
    state: &GameState<'_>,
    cell: IVec2,
    avoid_terrain: bool,
    budget: &mut WorkBudget,
) -> Option<bool> {
    if !cell_is_reachable(owner, state, cell, budget)? {
        return Some(false);
    }
    if avoid_terrain && state.reachability.is_none() {
        let center = intent_cell_center(cell);
        for obstacle in state.terrain {
            if !budget.spend(1) {
                return None;
            }
            if !obstacle.admits_body(center) {
                return Some(false);
            }
        }
    }
    Some(true)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn intent_edits(
    owner: SwarmId,
    state: &GameState<'_>,
    previous: Option<&HashSet<DesiredIntent>>,
    plan: &IntentPlan,
    previous_growth: &HashSet<IVec2>,
    cleanup_cursor: &mut Option<IVec2>,
    unreachable_cleanup_cursor: &mut Option<IVec2>,
    budget: &mut WorkBudget,
) -> Vec<IntentEdit> {
    let desired = &*plan.desired;
    let grid = state.grid;
    let mut edits = Vec::new();
    for intent in previous.into_iter().flatten() {
        if !desired.contains(intent)
            && grid
                .cell(intent.cell)
                .is_some_and(|cell| cell.has_owned(intent.kind, owner))
        {
            edits.push(IntentEdit {
                cell: intent.cell,
                kind: intent.kind,
                action: IntentEditAction::Erase,
            });
        }
    }
    for intent in desired {
        if !grid
            .cell(intent.cell)
            .is_some_and(|cell| cell.has_owned(intent.kind, owner))
        {
            edits.push(IntentEdit {
                cell: intent.cell,
                kind: intent.kind,
                action: IntentEditAction::Paint,
            });
        }
    }
    let previous_cursor = *cleanup_cursor;
    let mut last_completed = None;
    let mut active_cells = grid.iter_active_cells_after(previous_cursor).peekable();
    let mut scanned = 0;
    'cleanup: while scanned < MAX_ACTIVE_CELLS {
        let Some((cell, existing)) = active_cells.next() else {
            *cleanup_cursor = None;
            break;
        };
        for kind in IntentKind::ALL {
            if !budget.spend(1) {
                *cleanup_cursor = last_completed.or(previous_cursor);
                break 'cleanup;
            }
            if existing.has_owned(kind, owner) && !desired.contains(&DesiredIntent { cell, kind }) {
                edits.push(IntentEdit {
                    cell,
                    kind,
                    action: IntentEditAction::Erase,
                });
            }
        }
        last_completed = Some(cell);
        scanned += 1;
        if active_cells.peek().is_none() {
            *cleanup_cursor = None;
            break;
        }
        *cleanup_cursor = last_completed;
    }
    // Remove one obsolete reachable guard destination per review so the shared
    // allocator can move the force as the front changes. Unreachable orders
    // below still clear immediately.
    if let Some(front) = &plan.frontline {
        let retire = edits
            .iter()
            .filter(|edit| {
                edit.kind == IntentKind::Defend
                    && edit.action == IntentEditAction::Erase
                    && !previous_growth.contains(&edit.cell)
            })
            .max_by_key(|edit| {
                (
                    (edit.cell - front.edge).length_squared(),
                    edit.cell.y,
                    edit.cell.x,
                )
            })
            .map(|edit| edit.cell);
        edits.retain(|edit| {
            edit.kind != IntentKind::Defend
                || edit.action != IntentEditAction::Erase
                || previous_growth.contains(&edit.cell)
                || Some(edit.cell) == retire
        });
    }
    if let Some(reachability) = state.reachability {
        let previous_cursor = *unreachable_cleanup_cursor;
        let mut last_completed = None;
        let mut active_cells = grid.iter_active_cells_after(previous_cursor).peekable();
        let mut scanned = 0;
        while scanned < MAX_ACTIVE_CELLS {
            let Some((cell, existing)) = active_cells.next() else {
                *unreachable_cleanup_cursor = None;
                break;
            };
            if !budget.spend(1) {
                *unreachable_cleanup_cursor = last_completed.or(previous_cursor);
                break;
            }
            if IntentKind::ALL
                .into_iter()
                .any(|kind| existing.has_owned(kind, owner))
            {
                let Ok(reachable) =
                    reachability.contains_with_budget(owner, cell, grid, &mut || budget.spend(1))
                else {
                    *unreachable_cleanup_cursor = last_completed.or(previous_cursor);
                    break;
                };
                if !reachable {
                    for kind in IntentKind::ALL {
                        if existing.has_owned(kind, owner) {
                            edits.push(IntentEdit {
                                cell,
                                kind,
                                action: IntentEditAction::Erase,
                            });
                        }
                    }
                }
            }
            last_completed = Some(cell);
            scanned += 1;
        }
        if scanned == MAX_ACTIVE_CELLS {
            *unreachable_cleanup_cursor = last_completed;
        }
    }
    edits.sort_by_key(|edit| {
        (
            edit.action == IntentEditAction::Erase,
            edit.cell.y,
            edit.cell.x,
            edit.kind.index(),
        )
    });
    edits.dedup();
    edits
}

pub(super) fn route_exposure(
    start: Vec2,
    end: Vec2,
    terrain: &[Obstacle],
    budget: &mut WorkBudget,
) -> f32 {
    let mut exposed = 0.0;
    let mut samples = 0.0;
    for step in 1..=6 {
        let position = start.lerp(end, step as f32 / 7.0);
        let mut sample_is_exposed = false;
        for obstacle in terrain {
            if !budget.spend(1) {
                // Incomplete terrain inspection is never evidence of a clear route.
                return 1.0;
            }
            if obstacle.surface_distance(position) < crate::navigation::BODY_RADIUS * 2.0 {
                sample_is_exposed = true;
                break;
            }
        }
        samples += 1.0;
        exposed += if sample_is_exposed { 1.0 } else { 0.0 };
    }
    exposed / samples
}

pub(super) fn world_to_intent_cell(position: Vec2) -> IVec2 {
    (position / crate::ZONE_BLOCK_SIZE).floor().as_ivec2()
}

pub(super) fn intent_cell_center(cell: IVec2) -> Vec2 {
    (cell.as_vec2() + Vec2::splat(0.5)) * crate::ZONE_BLOCK_SIZE
}

pub(super) fn query_route(
    state: &GameState<'_>,
    start: Vec2,
    goal: RouteGoal,
    budget: &mut WorkBudget,
) -> Option<Route> {
    let route_query = state.route_query?;
    if !budget.spend(1) {
        return None;
    }
    match route_query(start, goal, &mut || budget.spend(1))? {
        RouteOutcome::Found(route) => Some(route),
        RouteOutcome::Unreachable => None,
    }
}

fn paint_corridor(
    desired: &mut HashSet<DesiredIntent>,
    owner: SwarmId,
    state: &GameState<'_>,
    budget: &mut WorkBudget,
    start: Vec2,
    (target, ground): (IVec2, Vec2),
    protected_home: Option<IVec2>,
) -> Option<()> {
    let center = intent_cell_center(target);
    let goal = RouteGoal::Point(ground);
    let (cells, _) = match corridor_route(owner, state, budget, start, target, goal).ok()? {
        Some(route) => route,
        None if state.route_query.is_some() && !budget.exhausted => corridor_route(
            owner,
            state,
            budget,
            start,
            target,
            RouteGoal::Range {
                center,
                radius: crate::ZONE_BLOCK_SIZE / 2.0 - crate::nanobot::STOP_THRESHOLD,
            },
        )
        .ok()??,
        None => return None,
    };
    if !budget.spend(cells.len()) || !cells.contains(&target) {
        return None;
    }
    if protected_home.is_some_and(|home| cells.contains(&home)) {
        // An approach to a mine may cross the opposing home, which its raid leaves unpainted.
        return Some(());
    }
    for cell in cells {
        let intent = DesiredIntent {
            cell,
            kind: IntentKind::Corridor,
        };
        if desired.contains(&intent) {
            continue;
        }
        if desired.len() >= EXPANSION_PLAN_CELLS
            || !push_desired(desired, owner, intent, state, false, budget)
        {
            return None;
        }
    }
    Some(())
}

#[derive(Debug)]
pub(super) struct CorridorPaintLimit;

pub(super) fn corridor_route(
    owner: SwarmId,
    state: &GameState<'_>,
    budget: &mut WorkBudget,
    mut start: Vec2,
    target: IVec2,
    goal: RouteGoal,
) -> Result<Option<(Vec<IVec2>, f32)>, CorridorPaintLimit> {
    let Route { waypoints, cost } = if state.route_query.is_some() {
        let Some(route) = query_route(state, start, goal, budget) else {
            return Ok(None);
        };
        route
    } else {
        start = intent_cell_center(world_to_intent_cell(start));
        let end = match goal {
            RouteGoal::Point(point) => point,
            _ => intent_cell_center(target),
        };
        for obstacle in state.terrain {
            if !budget.spend(1) || !obstacle.segment_clear(start, end) {
                return Ok(None);
            }
        }
        Route {
            waypoints: vec![end],
            cost: start.distance(end),
        }
    };
    let origin = start;
    let mut samples = state.reachability.map(|_| vec![start]);
    let mut cells = vec![world_to_intent_cell(start)];
    let mut visited = HashSet::from([cells[0]]);
    for &end in &waypoints {
        let span = (end - start).abs().max_element() / crate::ZONE_BLOCK_SIZE;
        let steps = (span.ceil() as usize).max(1);
        for step in 1..=steps {
            if !budget.spend(1) {
                return Ok(None);
            }
            let point = start.lerp(end, step as f32 / steps as f32);
            let cell = world_to_intent_cell(point);
            if !visited.insert(cell) {
                continue;
            }
            if cells.len() >= MAX_PLAN_CELLS {
                return Err(CorridorPaintLimit);
            }
            cells.push(cell);
            if let Some(samples) = &mut samples {
                samples.push(point);
            }
        }
        start = end;
    }
    if let Some(map) = state.reachability
        && let Some(samples) = samples
        && map
            .remember_route_ground(owner, origin, &waypoints, &samples, &mut || budget.spend(1))
            .is_err()
    {
        return Ok(None);
    }
    Ok(Some((cells, cost)))
}
