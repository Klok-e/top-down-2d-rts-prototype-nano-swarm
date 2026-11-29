use super::{
    economy::OwnedDeposit,
    frontline::Frontline,
    lifecycle::WorkBudget,
    materialize::{paint_cell_is_reachable, world_to_intent_cell},
    *,
};

const GROWTH_WORK_RESERVE: usize = 8_192;
const CANDIDATE_WORK_LIMIT: usize = 256;
const INCONCLUSIVE_WORK_LIMIT: usize = GROWTH_WORK_RESERVE / 2;
const IDLE_TICKS: u64 = crate::SIMULATION_HZ as u64 / 2;
const SHRINK_TICKS: u64 = 20 * crate::SIMULATION_HZ as u64;
const NEIGHBORS: [IVec2; 4] = [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y];
const GUARD_RADIUS_SQUARED: i32 = 81;
const ECONOMIC_SURROUNDINGS_RADIUS: i32 = 4;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum GuardArea {
    Home,
    Mine(u64),
}

struct GuardAnchor {
    area: GuardArea,
    cells: Vec<IVec2>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GrowthCell {
    cell: IVec2,
    area: GuardArea,
}

#[derive(Default)]
pub(super) struct GuardAreas(Vec<GuardAnchor>);

impl GuardAreas {
    pub(super) fn observe<'a>(
        home: IVec2,
        mines: impl Iterator<Item = &'a OwnedDeposit>,
        owner: SwarmId,
        state: &GameState<'_>,
        budget: &mut WorkBudget,
    ) -> Option<Self> {
        if !budget.spend(state.structures.len()) {
            return None;
        }
        let home_cells = std::iter::once(home)
            .chain(state.structures.iter().filter_map(|structure| {
                (structure.owner == owner
                    && structure.health > 0
                    && structure.kind == StructureKind::Facility)
                    .then_some(structure.position)
                    .flatten()
                    .map(world_to_intent_cell)
            }))
            .collect();
        let mut anchors = vec![GuardAnchor {
            area: GuardArea::Home,
            cells: home_cells,
        }];
        for mine in mines {
            if !budget.spend(1) {
                return None;
            }
            anchors.push(GuardAnchor {
                area: GuardArea::Mine(mine.id),
                cells: vec![mine.gather_cell, mine.build_cell],
            });
        }
        Some(Self(anchors))
    }

    fn point_count(&self) -> usize {
        self.0.iter().map(|anchor| anchor.cells.len()).sum()
    }

    fn nearest(&self, cell: IVec2) -> Option<(i32, GuardArea, bool)> {
        let mut nearest = (i32::MAX, GuardArea::Home);
        let mut in_surroundings = false;
        for anchor in &self.0 {
            for &point in &anchor.cells {
                let offset = cell - point;
                nearest = nearest.min((offset.length_squared(), anchor.area));
                in_surroundings |= offset.abs().max_element() <= ECONOMIC_SURROUNDINGS_RADIUS;
            }
        }
        let (distance, area) = nearest;
        (distance <= GUARD_RADIUS_SQUARED).then_some((distance, area, in_surroundings))
    }

    pub(super) fn allows_growth_at(
        &self,
        cell: IVec2,
        protected_home: Option<IVec2>,
        frontline: Option<&Frontline>,
        budget: &mut WorkBudget,
    ) -> Option<bool> {
        if Some(cell) == protected_home {
            return Some(false);
        }
        let Some(edge_distance) = forward_edge_distance(cell, frontline) else {
            return Some(true);
        };
        budget.spend(self.point_count()).then(|| {
            self.nearest(cell)
                .is_some_and(|(anchor_distance, _, in_surroundings)| {
                    in_surroundings || anchor_distance < edge_distance
                })
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct SurplusGrowth {
    idle_since: Option<u64>,
    unsupported_since: Option<u64>,
    cells: Vec<GrowthCell>,
    attached: Arc<HashSet<IVec2>>,
    last_retried_cells: BTreeMap<GuardArea, IVec2>,
    last_search_window: Option<u64>,
}

impl SurplusGrowth {
    pub(super) fn observe(&mut self, eligible: bool, tick: u64) {
        if eligible {
            self.idle_since.get_or_insert(tick);
        } else {
            self.idle_since = None;
        }
    }

    pub(super) fn ready(&self, tick: u64) -> bool {
        self.idle_since
            .is_some_and(|since| tick.saturating_sub(since) >= IDLE_TICKS)
    }

    pub(super) fn observe_support(&mut self, supported: bool, tick: u64) {
        if supported || self.cells.is_empty() {
            self.unsupported_since = None;
        } else {
            self.unsupported_since.get_or_insert(tick);
        }
    }

    pub(super) fn should_shrink(&self, tick: u64) -> bool {
        !self.cells.is_empty()
            && self
                .unsupported_since
                .is_some_and(|since| tick.saturating_sub(since) >= SHRINK_TICKS)
    }

    pub(super) fn reserve(&self, tick: u64, plan: Option<&IntentPlan>) -> usize {
        let retention = self.cells.len() * (1 + CANDIDATE_WORK_LIMIT);
        if self.ready(tick) {
            GROWTH_WORK_RESERVE
        } else if retention > 0 {
            (plan.map_or(0, |plan| plan.desired.len()) + retention).min(GROWTH_WORK_RESERVE)
        } else {
            0
        }
    }

    pub(super) fn attached_cells(&self) -> &Arc<HashSet<IVec2>> {
        &self.attached
    }

    pub(super) fn apply(
        &mut self,
        plan: &mut IntentPlan,
        owner: SwarmId,
        state: &GameState<'_>,
        budget: &mut WorkBudget,
        retained_plan: bool,
        mines_clear: bool,
    ) -> bool {
        if !budget.spend(plan.desired.len() + self.cells.len()) {
            return false;
        }
        let search_window = state.tick / WORK_WINDOW_TICKS;
        let may_expand = mines_clear
            && plan.mine_defense.is_none()
            && self.ready(state.tick)
            && self.last_search_window != Some(search_window);
        let areas = if (may_expand || !retained_plan && !self.cells.is_empty())
            && let Some(swarm) = state.swarms.iter().find(|swarm| swarm.id == owner)
        {
            let Some(areas) = GuardAreas::observe(
                world_to_intent_cell(swarm.home),
                plan.owned_deposits.iter(),
                owner,
                state,
                budget,
            ) else {
                return false;
            };
            areas
        } else {
            GuardAreas::default()
        };
        let mut desired = plan.desired.as_ref().clone();
        let front = plan.frontline.as_ref();
        if self.should_shrink(state.tick)
            && let Some(&GrowthCell { cell, .. }) = self.cells.last()
            && (!retained_plan
                || !self.attached.contains(&cell)
                || budget.spend(state.frontline_support.chargers.len()))
        {
            // A Charger can come to rely on existing Defend paint between full reviews.
            let supports_charger = retained_plan
                && self.attached.contains(&cell)
                && state.frontline_support.chargers.iter().any(|charger| {
                    charger.owner == owner
                        && crate::nanobot::footprint_intent_cells(charger.center, charger.half)
                            .any(|footprint_cell| footprint_cell == cell)
                });
            self.cells.pop();
            if Arc::make_mut(&mut self.attached).remove(&cell) && retained_plan && !supports_charger
            {
                desired.remove(&defend(cell));
            }
            self.unsupported_since = Some(state.tick);
        }
        let mut territory: HashSet<_> = desired.iter().map(|intent| intent.cell).collect();
        if !retained_plan {
            let attached = Arc::make_mut(&mut self.attached);
            attached.clear();
            self.cells.retain(|&GrowthCell { cell, .. }| {
                if desired.len() >= plan.paint_capacity
                    || territory.contains(&cell)
                    || areas.allows_growth_at(cell, plan.protected_home, front, budget)
                        != Some(true)
                {
                    return true;
                }
                let mut reachable = None;
                let can_attach = budget.bounded_probe(CANDIDATE_WORK_LIMIT, |budget| {
                    if !budget.spend(1) {
                        return false;
                    }
                    reachable = paint_cell_is_reachable(owner, state, cell, true, budget);
                    reachable == Some(true)
                });
                if can_attach {
                    desired.insert(defend(cell));
                    attached.insert(cell);
                    territory.insert(cell);
                }
                reachable != Some(false)
            });
        }

        if may_expand
            && self.cells.len() < EXPANSION_PLAN_CELLS
            && desired.len() < plan.paint_capacity
            && !areas.0.is_empty()
            && budget.spend(NEIGHBORS.len() * territory.len())
        {
            self.last_search_window = Some(search_window);
            self.last_retried_cells
                .retain(|area, _| areas.0.iter().any(|anchor| anchor.area == *area));
            let mut frontier = growth_frontier(&territory);
            let remembered: HashSet<_> = self.cells.iter().map(|growth| growth.cell).collect();
            frontier
                .retain(|&cell| !remembered.contains(&cell) && Some(cell) != plan.protected_home);
            let defended: Vec<_> = desired
                .iter()
                .filter_map(|intent| {
                    (intent.kind == IntentKind::Defend && !self.attached.contains(&intent.cell))
                        .then_some(intent.cell)
                })
                .collect();
            let candidates =
                guard_candidates(&areas, &defended, &self.cells, &frontier, front, budget);
            if let Some(candidate @ GrowthCell { cell, area }) =
                self.reachable_candidate(&candidates, budget, |cell, budget| {
                    paint_cell_is_reachable(owner, state, cell, true, budget)
                })
            {
                desired.insert(defend(cell));
                Arc::make_mut(&mut self.attached).insert(cell);
                self.cells.push(candidate);
                self.idle_since = Some(state.tick);
                bevy::log::trace!(swarm = owner.0, ?area, ?cell, "surplus growth");
            }
        }
        if desired == *plan.desired {
            return false;
        }
        plan.desired = Arc::new(desired);
        true
    }

    fn reachable_candidate(
        &mut self,
        candidates: &[GrowthCell],
        budget: &mut WorkBudget,
        mut is_reachable: impl FnMut(IVec2, &mut WorkBudget) -> Option<bool>,
    ) -> Option<GrowthCell> {
        let groups: Vec<_> = candidates.chunk_by(|a, b| a.area == b.area).collect();
        let mut selected = None;
        budget.bounded_probe(GROWTH_WORK_RESERVE, |budget| {
            for (index, group) in groups.iter().enumerate() {
                let slice = budget.remaining() / (groups.len() - index);
                if budget.bounded_probe(slice, |budget| {
                    selected = self.reachable_candidate_in_area(group, budget, &mut is_reachable);
                    selected.is_some()
                }) {
                    return true;
                }
            }
            false
        });
        selected
    }

    fn reachable_candidate_in_area(
        &mut self,
        candidates: &[GrowthCell],
        budget: &mut WorkBudget,
        is_reachable: &mut impl FnMut(IVec2, &mut WorkBudget) -> Option<bool>,
    ) -> Option<GrowthCell> {
        let mut inconclusive = Vec::new();
        let mut selected = None;
        budget.bounded_probe(budget.remaining() / 2, |budget| {
            selected = check_growth_candidates(candidates, budget, is_reachable, &mut inconclusive);
            selected.is_some()
        });
        if selected.is_some() {
            return selected;
        }
        let first = *inconclusive.first()?;
        let area = first.area;
        let candidate = self
            .last_retried_cells
            .get(&area)
            .and_then(|&last| {
                inconclusive
                    .iter()
                    .position(|candidate| candidate.cell == last)
            })
            .and_then(|index| inconclusive.get(index + 1))
            .copied()
            .unwrap_or(first);
        budget
            .bounded_probe(INCONCLUSIVE_WORK_LIMIT, |budget| {
                if !budget.spend(1) {
                    return false;
                }
                self.last_retried_cells.insert(area, candidate.cell);
                is_reachable(candidate.cell, budget) == Some(true)
            })
            .then_some(candidate)
    }
}

fn check_growth_candidates(
    candidates: &[GrowthCell],
    budget: &mut WorkBudget,
    is_reachable: &mut impl FnMut(IVec2, &mut WorkBudget) -> Option<bool>,
    inconclusive: &mut Vec<GrowthCell>,
) -> Option<GrowthCell> {
    for &candidate in candidates {
        if !budget.spend(1) {
            break;
        }
        let mut checked = None;
        budget.bounded_probe(CANDIDATE_WORK_LIMIT, |budget| {
            if budget.spend(1) {
                checked = Some(is_reachable(candidate.cell, budget));
            }
            checked == Some(Some(true))
        });
        match checked {
            Some(Some(true)) => return Some(candidate),
            Some(Some(false)) => {}
            Some(None) => inconclusive.push(candidate),
            None => break,
        }
    }
    None
}

fn forward_edge_distance(cell: IVec2, frontline: Option<&Frontline>) -> Option<i32> {
    let front = frontline?;
    let offset = cell - front.edge;
    let distance = offset.length_squared();
    (distance <= GUARD_RADIUS_SQUARED && offset.dot(front.direction) > 0).then_some(distance)
}

fn defend(cell: IVec2) -> DesiredIntent {
    DesiredIntent {
        cell,
        kind: IntentKind::Defend,
    }
}

fn growth_frontier(territory: &HashSet<IVec2>) -> HashSet<IVec2> {
    territory
        .iter()
        .flat_map(|&cell| NEIGHBORS.map(|offset| cell + offset))
        .filter(|cell| !territory.contains(cell))
        .collect()
}

fn guard_candidates(
    areas: &GuardAreas,
    defended: &[IVec2],
    growth: &[GrowthCell],
    frontier: &HashSet<IVec2>,
    frontline: Option<&Frontline>,
    budget: &mut WorkBudget,
) -> Vec<GrowthCell> {
    if !budget.spend(areas.point_count() * (defended.len() + frontier.len()) + growth.len()) {
        return Vec::new();
    }
    let mut coverage = BTreeMap::<_, usize>::new();
    for &cell in defended {
        if let Some((_, area, _)) = areas.nearest(cell) {
            *coverage.entry(area).or_default() += 1;
        }
    }
    let mut allocations = BTreeMap::<_, usize>::new();
    for tile in growth {
        *allocations.entry(tile.area).or_default() += 1;
    }
    let mut ranked: Vec<_> = frontier
        .iter()
        .filter_map(|&cell| {
            let (distance, area, in_surroundings) = areas.nearest(cell)?;
            if !in_surroundings
                && forward_edge_distance(cell, frontline).is_some_and(|edge| distance >= edge)
            {
                return None;
            }
            Some((
                allocations.get(&area).copied().unwrap_or_default(),
                coverage.get(&area).copied().unwrap_or_default(),
                area,
                distance,
                cell.y,
                cell.x,
            ))
        })
        .collect();
    ranked.sort_unstable();
    ranked
        .into_iter()
        .map(|(_, _, area, _, y, x)| GrowthCell {
            cell: IVec2::new(x, y),
            area,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::Obstacle;
    use crate::strategic_controller::tests::{empty_state, world};

    fn home_growth(cell: IVec2) -> GrowthCell {
        GrowthCell {
            cell,
            area: GuardArea::Home,
        }
    }

    fn plan(capacity: usize) -> IntentPlan {
        IntentPlan {
            objective: PlanCandidate::hold_home(IVec2::ZERO).objective,
            owned_deposits: Vec::new(),
            mine_recovery: Default::default(),
            attack: None,
            mine_defense: None,
            protected_home: None,
            frontline: None,
            key_charger: None,
            supported_chargers: None,
            paint_capacity: capacity,
            desired: Arc::new(HashSet::from([DesiredIntent {
                cell: IVec2::ZERO,
                kind: IntentKind::Build,
            }])),
            withdrawal: None,
            reachability: None,
            grid_size: IVec2::splat(16),
        }
    }

    #[test]
    fn growth_skips_blocked_candidates_and_respects_capacity_and_mine_defense() {
        let grid = IntentGrid::new(16, 16);
        let owner = SwarmId::PLAYER;
        let swarms = [SwarmState {
            id: owner,
            home: world(IVec2::ZERO),
            minerals: 1_000,
            mineral_income_per_second: 0.0,
        }];
        let rocks = [Obstacle::Circle {
            center: world(IVec2::NEG_Y),
            radius: crate::ZONE_BLOCK_SIZE * 0.75,
        }];
        let mut state = GameState {
            swarms: &swarms,
            terrain: &rocks,
            ..empty_state(&grid, IDLE_TICKS)
        };
        let mut growth = SurplusGrowth::default();
        growth.observe(true, 0);
        let mut full = plan(1);
        let mut defending = plan(2);
        defending.mine_defense = Some(1);
        let mut budget = WorkBudget::planning(0);
        assert!(!growth.apply(&mut full, owner, &state, &mut budget, false, true));
        assert!(!growth.apply(&mut defending, owner, &state, &mut budget, false, true));
        let mut available = plan(2);
        assert!(growth.apply(&mut available, owner, &state, &mut budget, false, true));
        assert_eq!(growth.cells, [home_growth(IVec2::NEG_X)]);
        state.tick += IDLE_TICKS;
        let mut next = plan(2);
        assert!(growth.apply(&mut next, owner, &state, &mut budget, false, true));
        assert_eq!(available.desired, next.desired);
    }

    #[test]
    fn unsupported_growth_retires_newest_first_at_spaced_intervals() {
        let grid = IntentGrid::new(16, 16);
        let owner = SwarmId::PLAYER;
        let mut base = plan(3);
        let older = IVec2::X;
        let newer = IVec2::Y;
        Arc::make_mut(&mut base.desired).extend([defend(older), defend(newer)]);
        let mut growth = SurplusGrowth {
            cells: vec![home_growth(older), home_growth(newer)],
            attached: Arc::new(HashSet::from([older, newer])),
            ..Default::default()
        };
        growth.observe_support(false, 0);
        let mut budget = WorkBudget::planning(0);
        for (tick, changed) in [(SHRINK_TICKS - 1, false), (SHRINK_TICKS, true)] {
            assert_eq!(
                growth.apply(
                    &mut base,
                    owner,
                    &empty_state(&grid, tick),
                    &mut budget,
                    true,
                    false
                ),
                changed
            );
        }
        assert!(!base.desired.contains(&defend(newer)));
        assert!(base.desired.contains(&defend(older)));
        assert!(!growth.should_shrink(SHRINK_TICKS + 1));
        assert!(growth.should_shrink(2 * SHRINK_TICKS));
        growth.observe_support(true, 2 * SHRINK_TICKS);
        assert!(!growth.should_shrink(2 * SHRINK_TICKS));
    }

    #[test]
    fn growth_reattaches_after_capacity_or_required_paint_displaces_it() {
        let grid = IntentGrid::new(16, 16);
        let owner = SwarmId::PLAYER;
        let cell = IVec2::X;
        let state = empty_state(&grid, 0);
        let mut growth = SurplusGrowth {
            cells: vec![home_growth(cell)],
            attached: Arc::new(HashSet::from([cell])),
            ..Default::default()
        };
        let mut budget = WorkBudget::planning(0);
        let mut squeezed = plan(1);
        assert!(!growth.apply(&mut squeezed, owner, &state, &mut budget, false, true));
        assert!(growth.attached_cells().is_empty());

        let mut required = plan(2);
        Arc::make_mut(&mut required.desired).insert(defend(cell));
        assert!(!growth.apply(&mut required, owner, &state, &mut budget, false, true));
        assert!(growth.attached_cells().is_empty());
        assert_eq!(growth.cells, [home_growth(cell)]);

        let mut room = plan(2);
        assert!(growth.apply(&mut room, owner, &state, &mut budget, false, true));
        assert!(room.desired.contains(&defend(cell)));
        assert!(growth.attached_cells().contains(&cell));
    }

    #[test]
    fn growth_retries_inconclusive_reachability_and_forgets_proven_unreachable_cells() {
        let grid = IntentGrid::new(16, 16);
        let owner = SwarmId::PLAYER;
        let cell = IVec2::X;
        let distant = Obstacle::Circle {
            center: world(IVec2::splat(5)),
            radius: 1.0,
        };
        let rocks = [distant; CANDIDATE_WORK_LIMIT];
        let mut growth = SurplusGrowth {
            cells: vec![home_growth(cell)],
            ..Default::default()
        };
        let mut budget = WorkBudget::planning(0);
        let mut fresh = plan(2);
        let mut state = GameState {
            terrain: &rocks,
            ..empty_state(&grid, 0)
        };
        assert!(!growth.apply(&mut fresh, owner, &state, &mut budget, false, true));
        assert_eq!(growth.cells, [home_growth(cell)]);

        state.terrain = &[];
        assert!(growth.apply(&mut fresh, owner, &state, &mut budget, false, true));
        assert!(fresh.desired.contains(&defend(cell)));

        let blocking = [Obstacle::Circle {
            center: world(cell),
            radius: 10.0,
        }];
        state.terrain = &blocking;
        assert!(!growth.apply(&mut plan(2), owner, &state, &mut budget, false, true));
        assert!(growth.cells.is_empty());
    }

    #[test]
    fn interruption_restarts_the_idle_delay() {
        let mut growth = SurplusGrowth::default();
        growth.observe(true, 1);
        assert!(!growth.ready(IDLE_TICKS));
        assert!(growth.ready(IDLE_TICKS + 1));
        growth.observe(false, IDLE_TICKS + 1);
        growth.observe(true, IDLE_TICKS + 2);
        assert!(!growth.ready(IDLE_TICKS + 2));
    }

    #[test]
    fn growth_retries_inconclusive_candidates_with_a_larger_allowance() {
        let grid = IntentGrid::new(16, 16);
        let rocks = [Obstacle::Circle {
            center: world(IVec2::splat(5)),
            radius: 1.0,
        }; CANDIDATE_WORK_LIMIT];
        let state = GameState {
            swarms: &[home_swarm()],
            terrain: &rocks,
            ..empty_state(&grid, IDLE_TICKS)
        };
        let mut growth = SurplusGrowth::default();
        growth.observe(true, 0);
        let mut plan = plan(8);
        assert!(growth.apply(
            &mut plan,
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
            false,
            true,
        ));
        assert!(plan.desired.contains(&defend(IVec2::NEG_Y)));
    }

    #[test]
    fn growth_retry_wraps_within_the_checked_prefix_when_the_first_pass_runs_out() {
        let grid = IntentGrid::new(32, 32);
        let rocks = [Obstacle::Circle {
            center: world(IVec2::splat(5)),
            radius: 1.0,
        }; CANDIDATE_WORK_LIMIT];
        let state = GameState {
            terrain: &rocks,
            ..empty_state(&grid, IDLE_TICKS)
        };
        let checked = (GROWTH_WORK_RESERVE / 4).div_ceil(CANDIDATE_WORK_LIMIT + 1);
        let mut candidates: Vec<_> = (0..=checked)
            .map(|index| GrowthCell {
                cell: IVec2::new(index as i32 - 8, 0),
                area: GuardArea::Mine(1),
            })
            .collect();
        let first = candidates[0];
        let second = candidates[1];
        let mut growth = SurplusGrowth {
            last_retried_cells: BTreeMap::from([(first.area, candidates[checked - 1].cell)]),
            ..Default::default()
        };
        candidates.push(home_growth(IVec2::Y));
        for expected in [first, second] {
            assert_eq!(
                growth.reachable_candidate(
                    &candidates,
                    &mut WorkBudget::planning(0),
                    |cell, budget| {
                        paint_cell_is_reachable(SwarmId::PLAYER, &state, cell, true, budget)
                    },
                ),
                Some(expected)
            );
        }
    }

    #[test]
    fn growth_checks_the_next_area_after_an_inconclusive_area_uses_its_slice() {
        let checked_mines = (GROWTH_WORK_RESERVE / 4).div_ceil(CANDIDATE_WORK_LIMIT + 1);
        let mut candidates: Vec<_> = (0..=checked_mines)
            .map(|index| GrowthCell {
                cell: IVec2::new(index as i32, 0),
                area: GuardArea::Mine(1),
            })
            .collect();
        let home = home_growth(IVec2::Y);
        candidates.push(home);
        let retried_mine = candidates[0];
        for (retry_succeeds, expected) in [(true, retried_mine), (false, home)] {
            let mut growth = SurplusGrowth::default();
            let mut checked = Vec::new();
            let selected = growth.reachable_candidate(
                &candidates,
                &mut WorkBudget::planning(0),
                |cell, budget| {
                    checked.push(cell);
                    if cell == home.cell
                        || retry_succeeds && budget.remaining() >= CANDIDATE_WORK_LIMIT
                    {
                        return Some(true);
                    }
                    assert!(budget.spend(budget.remaining()));
                    None
                },
            );
            assert_eq!(checked[checked_mines], retried_mine.cell);
            assert_eq!(
                checked.len(),
                checked_mines + if retry_succeeds { 1 } else { 2 }
            );
            assert_eq!(checked.last(), Some(&expected.cell));
            assert_eq!(selected, Some(expected));
        }

        let mut growth = SurplusGrowth::default();
        let reachable_mine = candidates[1];
        let selected = growth.reachable_candidate(
            &candidates,
            &mut WorkBudget::planning(0),
            |cell, budget| {
                assert_ne!(cell, home.cell);
                if cell == reachable_mine.cell {
                    return Some(true);
                }
                assert!(budget.spend(budget.remaining()));
                None
            },
        );
        assert_eq!(selected, Some(reachable_mine));
    }

    #[test]
    fn frontier_has_unique_adjacent_cells() {
        let territory = HashSet::from([IVec2::X, IVec2::Y]);
        assert_eq!(
            growth_frontier(&territory),
            HashSet::from([
                IVec2::ZERO,
                IVec2::new(1, -1),
                IVec2::new(-1, 1),
                IVec2::ONE,
                2 * IVec2::X,
                2 * IVec2::Y,
            ])
        );
    }

    #[test]
    fn overlapping_areas_balance_growth_and_keep_candidates_near_their_own_anchors() {
        let mine = IVec2::new(4, 0);
        let second_mine = IVec2::new(0, 4);
        let areas = GuardAreas(vec![
            GuardAnchor {
                area: GuardArea::Home,
                cells: vec![IVec2::ZERO],
            },
            GuardAnchor {
                area: GuardArea::Mine(1),
                cells: vec![mine],
            },
            GuardAnchor {
                area: GuardArea::Mine(2),
                cells: vec![second_mine],
            },
        ]);
        let mut territory = HashSet::from([IVec2::ZERO, mine, second_mine]);
        let required = [mine, second_mine];
        let mut growth = Vec::new();
        let mut budget = WorkBudget::planning(0);
        for expected in [
            home_growth(IVec2::NEG_Y),
            GrowthCell {
                cell: mine + IVec2::NEG_Y,
                area: GuardArea::Mine(1),
            },
            GrowthCell {
                cell: second_mine + IVec2::NEG_Y,
                area: GuardArea::Mine(2),
            },
        ] {
            let frontier = growth_frontier(&territory);
            let chosen =
                guard_candidates(&areas, &required, &growth, &frontier, None, &mut budget)[0];
            assert_eq!(chosen, expected);
            territory.insert(chosen.cell);
            growth.push(chosen);
        }
    }

    #[test]
    fn apply_uses_a_retained_mine_as_a_separate_anchor() {
        let grid = IntentGrid::new(32, 32);
        let mine = IVec2::new(12, 0);
        let mut plan = plan(8);
        plan.owned_deposits.push(OwnedDeposit::at_cell(1, mine));
        Arc::make_mut(&mut plan.desired).extend([
            defend(IVec2::ZERO),
            DesiredIntent {
                cell: mine,
                kind: IntentKind::Corridor,
            },
        ]);
        let mut growth = SurplusGrowth::default();
        growth.observe(true, 0);
        let state = GameState {
            swarms: &[home_swarm()],
            ..empty_state(&grid, IDLE_TICKS)
        };
        assert!(growth.apply(
            &mut plan,
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
            false,
            true
        ));
        assert_eq!(
            growth.cells,
            [GrowthCell {
                cell: mine + IVec2::NEG_Y,
                area: GuardArea::Mine(1),
            }]
        );
    }

    #[test]
    fn apply_skips_the_protected_home_even_when_it_is_the_first_candidate() {
        let grid = IntentGrid::new(16, 16);
        let state = GameState {
            swarms: &[home_swarm()],
            ..empty_state(&grid, IDLE_TICKS)
        };
        let protected = IVec2::NEG_Y;
        for cells in [vec![], vec![home_growth(protected)]] {
            let mut plan = plan(4);
            plan.protected_home = Some(protected);
            let mut growth = SurplusGrowth {
                cells,
                ..Default::default()
            };
            growth.observe(true, 0);
            assert!(growth.apply(
                &mut plan,
                SwarmId::PLAYER,
                &state,
                &mut WorkBudget::planning(0),
                false,
                true
            ));
            assert!(!plan.desired.contains(&defend(protected)));
            assert_eq!(
                growth.attached_cells().as_ref(),
                &HashSet::from([IVec2::NEG_X])
            );
        }
    }

    #[test]
    fn apply_anchors_home_growth_at_an_owned_production_facility() {
        let grid = IntentGrid::new(32, 32);
        let facility = IVec2::new(9, 0);
        let structures = [StructureState {
            id: 1,
            owner: SwarmId::PLAYER,
            position: Some(world(facility)),
            kind: StructureKind::Facility,
            operational: true,
            health: 100,
            max_health: 100,
            minerals: 0,
        }];
        let mut plan = plan(8);
        plan.protected_home = Some(IVec2::NEG_Y);
        Arc::make_mut(&mut plan.desired).extend([
            defend(IVec2::ZERO),
            DesiredIntent {
                cell: facility,
                kind: IntentKind::Build,
            },
        ]);
        let state = GameState {
            swarms: &[home_swarm()],
            structures: &structures,
            ..empty_state(&grid, IDLE_TICKS)
        };
        let mut growth = SurplusGrowth::default();
        growth.observe(true, 0);
        assert!(growth.apply(
            &mut plan,
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
            false,
            true
        ));
        assert_eq!(growth.cells, [home_growth(facility + IVec2::NEG_Y)]);
    }

    #[test]
    fn home_growth_cannot_follow_or_reattach_along_a_flanking_chain() {
        let grid = IntentGrid::new(32, 32);
        let edge = IVec2::new(ECONOMIC_SURROUNDINGS_RADIUS + 1, 0);
        let offsets = [
            IVec2::new(0, 2),
            IVec2::new(1, 2),
            IVec2::new(2, 2),
            IVec2::new(2, 1),
            IVec2::new(3, 1),
            IVec2::new(3, 0),
        ];
        let chain = offsets.map(|offset| edge + offset);
        let mut base = plan(64);
        let mut front = Frontline::at_home(world(edge), 0);
        front.direction = IVec2::X;
        base.frontline = Some(front);
        let state = GameState {
            swarms: &[home_swarm()],
            ..empty_state(&grid, IDLE_TICKS)
        };
        let areas = GuardAreas::observe(
            IVec2::ZERO,
            base.owned_deposits.iter(),
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
        )
        .unwrap();
        for pair in chain.windows(2) {
            let frontier = growth_frontier(&HashSet::from([pair[0]]));
            let ranked = guard_candidates(
                &areas,
                &[],
                &[],
                &frontier,
                base.frontline.as_ref(),
                &mut WorkBudget::planning(0),
            );
            assert!(!ranked.iter().any(|tile| tile.cell == pair[1]));
        }
        let mut growth = SurplusGrowth {
            cells: chain.into_iter().map(home_growth).collect(),
            ..Default::default()
        };
        growth.observe(true, 0);
        assert!(growth.apply(
            &mut base,
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
            false,
            true,
        ));
        assert!(base.desired.contains(&defend(chain[0])));
        assert!(growth.attached_cells().iter().all(|cell| cell.x <= edge.x));
    }

    #[test]
    fn forward_growth_is_allowed_when_a_facility_or_mine_is_closer_than_the_edge() {
        let mut front = Frontline::at_home(world(IVec2::ZERO), 0);
        front.direction = IVec2::Y;
        let outside = ECONOMIC_SURROUNDINGS_RADIUS + 1;
        let facility = IVec2::new(2 * outside, 1);
        let mine = IVec2::new(1, 2 * outside);
        let areas = GuardAreas(vec![
            GuardAnchor {
                area: GuardArea::Home,
                cells: vec![IVec2::ZERO, facility],
            },
            GuardAnchor {
                area: GuardArea::Mine(1),
                cells: vec![mine],
            },
        ]);
        let mut budget = WorkBudget::planning(0);
        let mut allowed = |cell, protected_home| {
            areas.allows_growth_at(cell, protected_home, Some(&front), &mut budget)
        };
        assert_eq!(allowed(outside * IVec2::Y, None), Some(false));
        assert_eq!(allowed(facility - outside * IVec2::X, None), Some(true));
        assert_eq!(allowed(mine - outside * IVec2::Y, None), Some(true));
        assert_eq!(allowed(mine, Some(mine)), Some(false));
    }

    #[test]
    fn home_surroundings_ahead_of_an_adjacent_frontline_can_grow_and_reattach() {
        let grid = IntentGrid::new(16, 16);
        let edge = IVec2::Y;
        let forward = IVec2::splat(ECONOMIC_SURROUNDINGS_RADIUS);
        let mut base = plan(8);
        let mut front = Frontline::at_home(world(edge), 0);
        front.direction = IVec2::Y;
        base.frontline = Some(front);
        Arc::make_mut(&mut base.desired).insert(DesiredIntent {
            cell: forward - IVec2::X,
            kind: IntentKind::Corridor,
        });
        let rocks = [
            IVec2::NEG_X,
            IVec2::X,
            IVec2::NEG_Y,
            IVec2::Y,
            forward - 2 * IVec2::X,
            forward - IVec2::X + IVec2::Y,
            forward - IVec2::X - IVec2::Y,
        ]
        .map(|cell| Obstacle::Circle {
            center: world(cell),
            radius: 10.0,
        });
        let state = GameState {
            swarms: &[home_swarm()],
            terrain: &rocks,
            ..empty_state(&grid, IDLE_TICKS)
        };
        let mut growth = SurplusGrowth::default();
        growth.observe(true, 0);
        let mut painted = base.clone();
        assert!(growth.apply(
            &mut painted,
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
            false,
            true
        ));
        assert!(painted.desired.contains(&defend(forward)));
        assert!(growth.apply(
            &mut base,
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
            false,
            true
        ));
        assert!(base.desired.contains(&defend(forward)));
        assert_eq!(growth.cells, [home_growth(forward)]);
    }

    #[test]
    fn growth_falls_through_when_the_least_defended_area_has_no_reachable_cell() {
        let grid = IntentGrid::new(32, 32);
        let mine = IVec2::new(12, 0);
        let rocks = NEIGHBORS.map(|offset| Obstacle::Circle {
            center: world(mine + offset),
            radius: 10.0,
        });
        let mut plan = plan(8);
        plan.owned_deposits.push(OwnedDeposit::at_cell(1, mine));
        Arc::make_mut(&mut plan.desired).extend([
            defend(IVec2::ZERO),
            DesiredIntent {
                cell: mine,
                kind: IntentKind::Corridor,
            },
        ]);
        let state = GameState {
            swarms: &[home_swarm()],
            terrain: &rocks,
            ..empty_state(&grid, IDLE_TICKS)
        };
        let mut growth = SurplusGrowth::default();
        growth.observe(true, 0);
        assert!(growth.apply(
            &mut plan,
            SwarmId::PLAYER,
            &state,
            &mut WorkBudget::planning(0),
            false,
            true,
        ));
        assert_eq!(growth.cells, [home_growth(IVec2::NEG_Y)]);
    }

    fn home_swarm() -> SwarmState {
        SwarmState {
            id: SwarmId::PLAYER,
            home: world(IVec2::ZERO),
            minerals: 1_000,
            mineral_income_per_second: 0.0,
        }
    }
}
