use super::{
    lifecycle::WorkBudget,
    materialize::{
        cell_is_reachable, intent_cell_center, query_route, visible_ground, world_to_intent_cell,
    },
    raid::{EdgeForce, RaidForces, fighter_strength},
    *,
};

const DEFENDERS_PER_ROTATION_SLOT: usize = 2;
const STALL_TICKS: u64 = 20 * crate::SIMULATION_HZ as u64;
const STALL_CLAIM_RETRY_TICKS: u64 = crate::SIMULATION_HZ as u64;

#[derive(Debug, Clone)]
pub(super) struct Frontline {
    pub(super) edge: IVec2,
    pub(super) previous_edge: IVec2,
    pub(super) direction: IVec2,
    pub(super) shortfall_since: Option<u64>,
    pub(super) holding: bool,
    pub(super) last_withdrawal: Option<u64>,
    pub(super) timely_slots: usize,
    pub(super) cells: Arc<HashSet<IVec2>>,
    pub(super) secured: bool,
    pub(super) ground: Vec2,
    last_progress_tick: u64,
    claimed_during_stall: bool,
    last_stall_claim_attempt: Option<u64>,
}

impl Frontline {
    pub(super) fn at_home(home: Vec2, tick: u64) -> Self {
        let cell = world_to_intent_cell(home);
        Self {
            edge: cell,
            previous_edge: cell,
            ground: home,
            direction: IVec2::ZERO,
            shortfall_since: None,
            holding: true,
            last_withdrawal: None,
            timely_slots: 0,
            cells: Arc::default(),
            secured: false,
            last_progress_tick: tick,
            claimed_during_stall: false,
            last_stall_claim_attempt: None,
        }
    }
    pub(super) fn record_progress(&mut self, tick: u64) {
        self.last_progress_tick = tick;
        self.claimed_during_stall = false;
        self.last_stall_claim_attempt = None;
    }

    pub(super) fn can_claim_after_stall(&self, tick: u64) -> bool {
        !self.claimed_during_stall
            && tick.saturating_sub(self.last_progress_tick) >= STALL_TICKS
            && self
                .last_stall_claim_attempt
                .is_none_or(|last| tick.saturating_sub(last) >= STALL_CLAIM_RETRY_TICKS)
    }

    pub(super) fn record_stall_claim_attempt(&mut self, tick: u64, accepted: bool) {
        self.last_stall_claim_attempt = Some(tick);
        self.claimed_during_stall = accepted;
    }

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
    sustainable_strength: f32,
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
        let front = prior
            .cloned()
            .unwrap_or_else(|| Frontline::at_home(home, state.tick));
        let forces = RaidForces::observe(owner, state, budget);
        let at_edge = forces.at_edge(front.ground, &front.cells, owner, state, budget)?;
        let (timely_slots, sustainable_strength) = if state.charge.drain_per_tick == 0.0 {
            (
                at_edge.fighters.len().div_ceil(DEFENDERS_PER_ROTATION_SLOT),
                at_edge.strength,
            )
        } else {
            let timely = state.frontline_service.map_or_else(Vec::new, |service| {
                service(owner, &at_edge.fighters, &mut || budget.spend(1))
            });
            if !budget.spend(timely.len() + at_edge.fighters.len()) {
                return None;
            }
            let timely: HashSet<_> = timely.into_iter().collect();
            let mut served = 0;
            let mut served_strength = 0.0;
            for bot in &at_edge.fighters {
                if timely.contains(&bot.id) {
                    served += 1;
                    served_strength += fighter_strength(bot, state.charge);
                }
            }
            // At most half the force rotates at once. Estimate two waves at
            // the actual effective strength of the Defenders service can reach.
            (served, served_strength * DEFENDERS_PER_ROTATION_SLOT as f32)
        };
        if budget.exhausted {
            return None;
        }
        Some(Self {
            base: front,
            forces,
            at_edge,
            timely_slots,
            sustainable_strength,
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
            if self.timely_slots == 0
                && (!self.at_edge.fighters.is_empty()
                    || front.shortfall_since.is_some()
                    || state.bots.iter().any(|bot| {
                        budget.spend(1)
                            && is_local_defender(bot, owner, front.edge)
                            && bot.charge <= state.charge.low_threshold
                    }))
            {
                return self.shortfall(front, owner, state, budget);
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
        let slots_needed = (required.ceil() as usize).div_ceil(DEFENDERS_PER_ROTATION_SLOT);
        let can_sustain = timely_slots >= slots_needed && self.sustainable_strength >= required;
        if !at_edge.fighters.is_empty() && timely_slots == 0 || ready_to_fight && !can_sustain {
            return self.shortfall(front, owner, state, budget);
        }
        if !ready_to_fight || !at_edge.arrived {
            if can_sustain {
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
            front.record_progress(state.tick);
        }
        Some(front)
    }

    fn shortfall(
        &self,
        mut front: Frontline,
        owner: SwarmId,
        state: &GameState<'_>,
        budget: &mut WorkBudget,
    ) -> Option<Frontline> {
        let since = *front.shortfall_since.get_or_insert(state.tick);
        if state.tick.saturating_sub(since)
            < u64::from(crate::nanobot::CHARGER_DELIVERY_ALLOWANCE_TICKS)
            || front
                .last_withdrawal
                .is_some_and(|tick| state.tick.saturating_sub(tick) < WORK_WINDOW_TICKS)
        {
            return Some(front);
        }

        let mut local_defenders = Vec::new();
        let mut local_ids = HashSet::new();
        for bot in state.bots {
            if !budget.spend(1) {
                return None;
            }
            if is_local_defender(bot, owner, front.edge) {
                local_defenders.push(bot);
                local_ids.insert(bot.id);
            }
        }
        let mut stocked = Vec::new();
        for site in state.frontline_support.chargers {
            if !budget.spend(1) {
                return None;
            }
            if site.owner != owner {
                continue;
            }
            if site.pending
                && site
                    .promised
                    .iter()
                    .any(|id| budget.spend(1) && local_ids.contains(id))
            {
                return Some(front);
            }
            if site.stocked {
                stocked.push(site);
            }
        }
        stocked.sort_by(|a, b| {
            front
                .ground
                .distance_squared(a.center)
                .total_cmp(&front.ground.distance_squared(b.center))
                .then_with(|| a.id.cmp(&b.id))
        });
        let home = state.swarms.iter().find(|s| s.id == owner)?.home;
        for site in stocked.into_iter().map(Some).chain(std::iter::once(None)) {
            // A home Production Facility can obstruct the exact swarm origin.
            let home_ground = RouteGoal::Range {
                center: intent_cell_center(world_to_intent_cell(home)),
                radius: crate::ZONE_BLOCK_SIZE / 2.0 - crate::nanobot::STOP_THRESHOLD,
            };
            let goal = site.map_or(home_ground, |site| RouteGoal::Interaction(site.region));
            let waypoints = if state.route_query.is_some() {
                let Some(route) = query_route(state, front.ground, goal, budget) else {
                    continue;
                };
                route.waypoints
            } else {
                let end = site.map_or(home, |site| site.region.approach(front.ground));
                if !state
                    .terrain
                    .iter()
                    .all(|rock| budget.spend(1) && rock.segment_clear(front.ground, end))
                {
                    continue;
                }
                vec![end]
            };
            let destination = waypoints.last().copied().unwrap_or(front.ground);
            let target = world_to_intent_cell(destination);
            if !cell_is_reachable(owner, state, target, budget)? {
                continue;
            }
            if let Some(site) = site
                && !state
                    .frontline_support
                    .withdrawal_service
                    .is_some_and(|service| {
                        service(
                            owner,
                            site.id,
                            target == front.edge,
                            &local_defenders,
                            &mut || budget.spend(1),
                        )
                    })
            {
                continue;
            }
            if target == front.edge {
                return Some(front);
            }
            let Some(next) = first_adjacent_ground(&front, target, waypoints, owner, state, budget)
            else {
                continue;
            };
            front.ground = next;
            front.edge = world_to_intent_cell(next);
            front.direction = front.edge - self.base.edge;
            front.previous_edge = front.edge;
            front.holding = false;
            front.timely_slots = 0;
            front.last_withdrawal = Some(state.tick);
            break;
        }
        Some(front)
    }
}

fn is_local_defender(bot: &BotState, owner: SwarmId, edge: IVec2) -> bool {
    bot.owner == owner
        && bot.kind == NanobotType::Defender
        && bot.health > 0
        && (world_to_intent_cell(bot.position) - edge)
            .abs()
            .max_element()
            <= 1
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
    let start = front.ground;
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
    first_adjacent_ground(front, target, waypoints, owner, state, budget)
}

fn first_adjacent_ground(
    front: &Frontline,
    target: IVec2,
    waypoints: Vec<Vec2>,
    owner: SwarmId,
    state: &GameState<'_>,
    budget: &mut WorkBudget,
) -> Option<Vec2> {
    let mut start = front.ground;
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
