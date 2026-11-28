use super::{
    lifecycle::WorkBudget,
    materialize::{
        cell_is_reachable, intent_cell_center, query_route, visible_ground, world_to_intent_cell,
    },
    raid::{EdgeForce, RaidForces},
    *,
};

#[derive(Debug, Clone)]
pub(super) struct Frontline {
    pub(super) edge: IVec2,
    pub(super) previous_edge: IVec2,
    pub(super) direction: IVec2,
    pub(super) shortfall_since: Option<u64>,
    pub(super) holding: bool,
    pub(super) timely_slots: usize,
    pub(super) cells: Arc<HashSet<IVec2>>,
    pub(super) secured: bool,
    pub(super) ground: Vec2,
}

impl Frontline {
    pub(super) fn covers(&self, target: IVec2, owner: SwarmId, state: &GameState<'_>) -> bool {
        self.cells.contains(&target)
            && state
                .grid
                .cell(target)
                .is_some_and(|cell| cell.has_owned(IntentKind::Defend, owner))
    }
}

pub(super) struct FrontlineReview<'a> {
    base: Frontline,
    forces: RaidForces<'a>,
    at_edge: EdgeForce<'a>,
    timely_slots: usize,
}

impl<'a> FrontlineReview<'a> {
    pub(super) fn observe(
        current: Option<&IntentPlan>,
        owner: SwarmId,
        state: &GameState<'a>,
        budget: &mut WorkBudget,
    ) -> Option<Self> {
        let prior = current.and_then(|p| p.frontline.as_ref());
        let prior = match prior {
            Some(front) if cell_is_reachable(owner, state, front.edge, budget)? => Some(front),
            _ => None,
        };
        let home = state.swarms.iter().find(|s| s.id == owner)?.home;
        let front = prior.cloned().unwrap_or_else(|| Frontline {
            edge: world_to_intent_cell(home),
            previous_edge: world_to_intent_cell(home),
            ground: home,
            direction: IVec2::ZERO,
            shortfall_since: None,
            holding: true,
            timely_slots: 0,
            cells: Arc::default(),
            secured: false,
        });
        let forces = RaidForces::observe(owner, state, budget);
        let at_edge = forces.at_edge(front.ground, &front.cells, owner, state, budget)?;
        let timely_slots = if state.charge.drain_per_tick == 0.0 {
            at_edge.fighters.len().div_ceil(2)
        } else {
            state
                .frontline_service
                .map_or_else(Vec::new, |service| {
                    service(owner, &at_edge.fighters, &mut || budget.spend(1))
                })
                .len()
        };
        if budget.exhausted {
            return None;
        }
        Some(Self {
            base: front,
            forces,
            at_edge,
            timely_slots,
        })
    }

    pub(super) fn approach(
        &self,
        candidate: &PlanCandidate,
        incumbent: bool,
        owner: SwarmId,
        state: &GameState<'_>,
        budget: &mut WorkBudget,
    ) -> Option<Frontline> {
        let target = candidate.attack_target?;
        let mut front = self.base.clone();
        if front.cells.is_empty()
            && candidate.objective.needs_ready_force()
            && !self.forces.can_launch()
        {
            return None;
        }
        front.holding = true;
        front.secured = false;
        // An incumbent without a supplied fighter on its edge has no next step to route yet.
        if incumbent && (!self.at_edge.arrived || self.timely_slots == 0) {
            if !self.at_edge.fighters.is_empty() && self.timely_slots == 0 {
                front.shortfall_since.get_or_insert(state.tick);
            } else if self.timely_slots > 0 {
                front.shortfall_since = None;
            }
            return Some(front);
        }
        // Use the actual approach point within the leading tile. Its center can lie
        // across a rock even when the advancing force can pass along the tile edge.
        let destination = intent_cell_center(target);
        let goal = candidate.approach.unwrap_or(RouteGoal::Range {
            center: destination,
            radius: crate::ZONE_BLOCK_SIZE / 2.0,
        });
        let next = if candidate.attack.is_some() && front.covers(target, owner, state) {
            front.ground
        } else {
            next_ground(&front, target, goal, owner, state, budget)?
        };
        let next = if candidate.protected_home == Some(world_to_intent_cell(next)) {
            if candidate.protected_home == Some(target) {
                return None;
            }
            route_beside_home(
                &front,
                world_to_intent_cell(next),
                target,
                owner,
                state,
                budget,
            )?
        } else {
            next
        };
        let next_cell = world_to_intent_cell(next);
        let at_edge = &self.at_edge;
        let timely_slots = self.timely_slots;
        let opposition = self.forces.opposition(front.ground, next, budget)?;
        front.secured = false;
        front.holding = true;
        let required = EdgeForce::required_strength(opposition);
        let ready_to_fight = at_edge.can_fight(required);
        let slots_needed = (required.ceil() as usize).div_ceil(2);
        if !at_edge.fighters.is_empty() && timely_slots == 0
            || ready_to_fight && timely_slots < slots_needed
        {
            front.shortfall_since.get_or_insert(state.tick);
            return Some(front);
        }
        if !ready_to_fight || !at_edge.arrived {
            if timely_slots >= slots_needed {
                front.shortfall_since = None;
            }
            return Some(front);
        }
        front.shortfall_since = None;
        front.holding = false;
        front.timely_slots = timely_slots;
        front.secured = front.edge == target;
        if next_cell != front.edge {
            front.previous_edge = front.edge;
            front.direction = next_cell - front.edge;
            front.edge = next_cell;
            front.ground = next;
        }
        Some(front)
    }
}

fn next_ground(
    front: &Frontline,
    target: IVec2,
    goal: RouteGoal,
    owner: SwarmId,
    state: &GameState<'_>,
    budget: &mut WorkBudget,
) -> Option<Vec2> {
    if front.edge == target {
        return Some(front.ground);
    }
    let mut start = front.ground;
    let waypoints = if state.route_query.is_some() {
        query_route(state, start, goal, budget)?.waypoints
    } else {
        let end = intent_cell_center(target);
        if !state
            .terrain
            .iter()
            .all(|rock| budget.spend(1) && rock.segment_clear(start, end))
        {
            return None;
        }
        vec![end]
    };
    for end in waypoints {
        let steps = (((end - start).abs().max_element() / (crate::ZONE_BLOCK_SIZE / 4.0)).ceil()
            as u32)
            .max(1);
        for step in 1..=steps {
            if !budget.spend(1) {
                return None;
            }
            let point = start.lerp(end, step as f32 / steps as f32);
            let cell = world_to_intent_cell(point);
            if cell != front.edge {
                return adjacent_ground(front.edge, start, point, owner, state, budget);
            }
        }
        start = end;
    }
    // A ranged approach can end beside the enemy. Shared Threat acquisition
    // requires ownership of the enemy's tile itself.
    if (target - front.edge).abs().max_element() <= 1 {
        let point = visible_ground(owner, state, start, target, budget)??;
        return adjacent_ground(front.edge, start, point, owner, state, budget);
    }
    None
}

fn adjacent_ground(
    edge: IVec2,
    start: Vec2,
    point: Vec2,
    owner: SwarmId,
    state: &GameState<'_>,
    budget: &mut WorkBudget,
) -> Option<Vec2> {
    let next = world_to_intent_cell(point);
    let direction = next - edge;
    if direction.abs().element_sum() <= 1 {
        return cell_is_reachable(owner, state, next, budget)?.then_some(point);
    }
    // A diagonal sample can cross two tile boundaries. Follow the intermediate
    // tile on the actual segment, or use reachable side ground at an exact corner.
    let boundary = (edge + direction.max(IVec2::ZERO)).as_vec2() * crate::ZONE_BLOCK_SIZE;
    let times = (boundary - start) / (point - start);
    let between = start.lerp(point, (times.x + times.y) * 0.5);
    if (world_to_intent_cell(between) - edge).abs().element_sum() == 1 {
        return cell_is_reachable(owner, state, world_to_intent_cell(between), budget)?
            .then_some(between);
    }
    for offset in [IVec2::new(direction.x, 0), IVec2::new(0, direction.y)] {
        let cell = edge + offset;
        if let Some(point) = visible_ground(owner, state, start, cell, budget)? {
            return Some(point);
        }
    }
    None
}

fn route_beside_home(
    front: &Frontline,
    protected: IVec2,
    target: IVec2,
    owner: SwarmId,
    state: &GameState<'_>,
    budget: &mut WorkBudget,
) -> Option<Vec2> {
    let mut neighbors =
        [IVec2::X, -IVec2::X, IVec2::Y, -IVec2::Y].map(|offset| front.edge + offset);
    neighbors.sort_by_key(|&cell| ((target - cell).length_squared(), cell.y, cell.x));
    for cell in neighbors {
        if cell == protected
            || cell == front.previous_edge
            || (cell - protected).abs().max_element() > 1
        {
            continue;
        }
        if let Some(point) = visible_ground(owner, state, front.ground, cell, budget)? {
            return Some(point);
        }
    }
    None
}
