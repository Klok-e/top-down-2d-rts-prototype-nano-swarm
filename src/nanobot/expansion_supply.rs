//! Rolling Worker replenishment and uncommitted Hauler time for facility expansion.

use std::collections::{BTreeMap, HashMap, VecDeque};

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    navigation::{
        BODY_RADIUS, CELL_WIDTH, ConnectivityStatus, Navigation, Obstacle, Route, RouteGoal,
        RouteRequestId, RouteStatus, ShapeBits, separated,
    },
    resources::{ResourceKind, Stockpile, StockpileRole},
    tuning::Tuning,
};

use super::{
    Cargo, GatherQuotas, HaulerAssignment, HaulerLoading, Health, InteractionRegion, Nanobot,
    NanobotType, OwnerSwarm, PowerStation, STOP_THRESHOLD, SupportCondition, Swarm, SwarmId,
    SwarmMember, charge_upkeep, interaction::CandidateParts,
};

const WINDOW_SECONDS: u64 = 20;
const WINDOW_TICKS: u64 = WINDOW_SECONDS * crate::SIMULATION_HZ as u64;
const DELIVERY_VALIDATION_WORK: usize = 256;

#[derive(Default, Resource)]
pub struct ExpansionHistory {
    tick: u64,
    observed_since: HashMap<Entity, u64>,
    drops: VecDeque<(u64, SwarmId, Entity, u32)>,
    replenishment: HashMap<(SwarmId, Entity), u64>,
    haulers: HashMap<(SwarmId, Entity), HaulerTime>,
}

#[derive(Default)]
struct HaulerTime {
    ticks: VecDeque<bool>,
    idle: u32,
    last_seen: u64,
}

impl HaulerTime {
    fn observe(&mut self, tick: u64, idle: bool) {
        self.ticks.push_back(idle);
        self.idle += u32::from(idle);
        if self.ticks.len() > WINDOW_TICKS as usize {
            self.idle -= u32::from(self.ticks.pop_front().expect("window is full"));
        }
        self.last_seen = tick;
    }
}

impl ExpansionHistory {
    pub(crate) fn record_dropoff(&mut self, swarm: SwarmId, source: Entity, amount: u32) {
        // Gather delivery runs before observation in the same fixed tick.
        self.drops.push_back((self.tick + 1, swarm, source, amount));
        *self.replenishment.entry((swarm, source)).or_default() += u64::from(amount);
    }

    fn window_complete(&self, owner: Entity) -> bool {
        self.observed_since
            .get(&owner)
            .is_some_and(|since| self.tick - since >= WINDOW_TICKS)
    }
}

type Crew<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Transform,
        &'static SwarmMember,
        &'static NanobotType,
        Option<&'static Health>,
        Has<HaulerAssignment>,
        Has<HaulerLoading>,
        Has<Cargo>,
    ),
    With<Nanobot>,
>;

pub(crate) fn observe_expansion_supply(
    mut history: ResMut<ExpansionHistory>,
    swarms: Query<Entity, With<Swarm>>,
    crew: Crew,
) {
    history.tick += 1;
    let tick = history.tick;
    while let Some(&(then, swarm, source, amount)) = history.drops.front() {
        if tick - then < WINDOW_TICKS {
            break;
        }
        history.drops.pop_front();
        let key = (swarm, source);
        let remaining = history.replenishment[&key] - u64::from(amount);
        if remaining == 0 {
            history.replenishment.remove(&key);
        } else {
            history.replenishment.insert(key, remaining);
        }
    }
    history
        .observed_since
        .retain(|owner, _| swarms.contains(*owner));
    for owner in &swarms {
        history.observed_since.entry(owner).or_insert(tick - 1);
    }
    for (entity, _, member, kind, health, assigned, loading, carrying) in &crew {
        if *kind == NanobotType::Hauler && health.is_none_or(|health| health.current > 0) {
            history
                .haulers
                .entry((member.0, entity))
                .or_default()
                .observe(tick, !(assigned || loading || carrying));
        }
    }
    history.haulers.retain(|_, time| time.last_seen == tick);
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct ExpansionSupply<'w, 's> {
    history: Option<Res<'w, ExpansionHistory>>,
    gather: Option<Res<'w, GatherQuotas>>,
    navigation: Res<'w, Navigation>,
    paths: Local<'s, DeliveryPaths>,
    crew: Crew<'w, 's>,
    stockpiles: Query<
        'w,
        's,
        (
            Entity,
            &'static Stockpile,
            &'static Transform,
            &'static OwnerSwarm,
            Option<&'static StockpileRole>,
            Option<&'static SupportCondition>,
        ),
    >,
    stations: Query<
        'w,
        's,
        (
            &'static PowerStation,
            &'static Transform,
            &'static OwnerSwarm,
            Option<&'static SupportCondition>,
        ),
    >,
}

struct Source {
    center: Vec2,
    half: Vec2,
    region: InteractionRegion,
    minerals: f64,
    load: f64,
    transfer_ticks_per_mineral: f64,
    spending: Vec<usize>,
    pending_spending: Vec<usize>,
}

pub(super) struct SupplyBudget {
    sources: Vec<Source>,
    spending: Vec<f64>,
    haulers: Vec<(Vec2, u32)>,
    expansion: f64,
    speed: f64,
}

impl ExpansionSupply<'_, '_> {
    pub(super) fn begin_search(&mut self) {
        self.paths.begin(&self.navigation);
    }

    /// Supply for one more facility. Under surplus pressure the stock banked in
    /// every Stockpile stands in for recent Worker drop-offs, and every Hauler
    /// counts as uncommitted.
    pub(super) fn budget(
        &self,
        owner: Entity,
        swarm: SwarmId,
        facilities: &[Transform],
        tuning: &Tuning,
        surplus_pressure: bool,
    ) -> Option<SupplyBudget> {
        let history = self.history.as_ref()?;
        if !history.window_complete(owner) {
            return None;
        }

        let rate = f64::from(tuning.production.cost_per_bot)
            / f64::from(tuning.production.ticks_per_bot.max(1));
        let expansion = rate * WINDOW_TICKS as f64;
        let mut defenders = 0;
        let mut haulers = Vec::new();
        for (entity, transform, member, kind, health, ..) in &self.crew {
            if member.0 != swarm || health.is_some_and(|health| health.current == 0) {
                continue;
            }
            match *kind {
                NanobotType::Defender => defenders += 1,
                NanobotType::Hauler => {
                    // The Haul Quota leaves no spare Hauler time for another
                    // facility; it adds Haulers once that facility raises
                    // Spending Capacity.
                    let idle = if surplus_pressure {
                        WINDOW_TICKS as u32
                    } else {
                        history
                            .haulers
                            .get(&(swarm, entity))
                            .map_or(0, |time| time.idle)
                    };
                    if idle > 0 {
                        haulers.push((transform.translation.truncate(), idle));
                    }
                }
                NanobotType::Worker => {}
            }
        }
        if haulers.is_empty() {
            return None;
        }

        let charge = f64::from(
            self.gather
                .as_ref()
                .and_then(|gather| gather.economy(swarm))
                .map_or_else(
                    || charge_upkeep(defenders, tuning),
                    |economy| economy.charge_demand,
                ),
        ) * WINDOW_SECONDS as f64;
        let logistics = &tuning.logistics;
        let carry = logistics.hauler_carry_capacity.max(1);
        let mut sources = self
            .stockpiles
            .iter()
            .filter_map(
                |(entity, stockpile, transform, stockpile_owner, role, condition)| {
                    let minerals = if surplus_pressure {
                        (stockpile.amount > 0).then_some(f64::from(stockpile.amount))?
                    } else if role == Some(&StockpileRole::Sink) {
                        return None;
                    } else {
                        *history.replenishment.get(&(swarm, entity))? as f64
                    };
                    let load = carry.min(stockpile.capacity);
                    if load == 0 {
                        return None;
                    }
                    (stockpile_owner.0 == owner
                        && stockpile.kind == ResourceKind::Minerals
                        && condition.is_none_or(SupportCondition::is_operational))
                    .then_some((
                        entity.to_bits(),
                        Source {
                            center: transform.translation.truncate(),
                            half: interaction_bounds(transform),
                            region: InteractionRegion::structure(transform),
                            minerals,
                            load: f64::from(load),
                            transfer_ticks_per_mineral: transfer_ticks(load, tuning)
                                / f64::from(load),
                            spending: Vec::new(),
                            pending_spending: Vec::new(),
                        },
                    ))
                },
            )
            .collect::<Vec<_>>();
        let total_spending = expansion * facilities.len() as f64 + charge;
        if !covers(
            sources.iter().map(|(_, source)| source.minerals).sum(),
            total_spending + expansion,
        ) {
            return None;
        }
        let fastest_transfer = sources
            .iter()
            .map(|(_, source)| source.transfer_ticks_per_mineral)
            .min_by(f64::total_cmp)?;
        if !covers(
            haulers.iter().map(|(_, idle)| f64::from(*idle)).sum(),
            expansion * fastest_transfer,
        ) {
            return None;
        }

        let mut spending = vec![expansion; facilities.len()];
        if charge > 0.0 {
            spending.push(charge);
        }
        let stations = self
            .stations
            .iter()
            .filter_map(|(_, transform, station_owner, condition)| {
                (station_owner.0 == owner && condition.is_none_or(SupportCondition::is_operational))
                    .then_some(transform)
            })
            .collect::<Vec<_>>();

        sources.sort_unstable_by_key(|(entity, _)| *entity);
        let mut sources = sources
            .into_iter()
            .map(|(_, source)| source)
            .collect::<Vec<_>>();
        for source in &mut sources {
            for (index, terminal) in facilities.iter().enumerate() {
                match can_supply(&self.navigation, source, terminal) {
                    Some(true) => source.spending.push(index),
                    Some(false) => {}
                    None => source.pending_spending.push(index),
                }
            }
            if charge == 0.0 {
                continue;
            }
            // Until a Power Station is available, reserve charge demand where the current economy can use it.
            let mut connected = !source.spending.is_empty() && stations.is_empty();
            let mut pending = !source.pending_spending.is_empty() && stations.is_empty();
            for terminal in &stations {
                match can_supply(&self.navigation, source, terminal) {
                    Some(true) => {
                        connected = true;
                        break;
                    }
                    Some(false) => {}
                    None => pending = true,
                }
            }
            if connected {
                source.spending.push(facilities.len());
            } else if pending {
                source.pending_spending.push(facilities.len());
            }
        }
        // Skip the placement search if even the most favorable pending links cannot cover current spending.
        if spending.iter().enumerate().any(|(target, &need)| {
            !covers(
                sources
                    .iter()
                    .filter(|source| {
                        source.spending.contains(&target)
                            || source.pending_spending.contains(&target)
                    })
                    .map(|source| source.minerals)
                    .sum(),
                need,
            )
        }) {
            return None;
        }

        Some(SupplyBudget {
            sources,
            spending,
            haulers,
            expansion,
            speed: f64::from(tuning.logistics.bot_speed),
        })
    }

    /// An unresolved earlier site can still pass and must keep its place in the search.
    pub(super) fn supplies_site(
        &mut self,
        budget: &SupplyBudget,
        site: &Transform,
    ) -> Option<bool> {
        let destination = InteractionRegion::structure(site);
        let footprint = Obstacle::structure(site);
        let (center, _) = footprint.bounds();
        let half = interaction_bounds(site);
        let mut confirmed = budget.rates();
        let mut possible = budget.rates();
        for (index, source) in budget.sources.iter().enumerate() {
            let dropoff = destination.approach(source.center);
            let pickup = source.region.approach(dropoff);
            if delivery_clear(&self.navigation, footprint, dropoff, pickup) {
                let ticks = budget.trip_cost(source, f64::from(dropoff.distance(pickup)));
                for (hauler, &(position, _)) in budget.haulers.iter().enumerate() {
                    if delivery_clear(&self.navigation, footprint, position, pickup) {
                        confirmed[hauler][index] = ticks;
                    }
                }
            }

            // Straight-line separation of the work areas bounds any route between them.
            let gap = (center - source.center).abs() - source.half - half;
            let ticks = budget.trip_cost(source, f64::from(gap.max(Vec2::ZERO).length()));
            for rates in &mut possible {
                rates[index] = ticks;
            }
        }

        if budget.covers_site(&confirmed, false) {
            return Some(true);
        }
        if !budget.covers_site(&possible, true) {
            return Some(false);
        }

        possible.clone_from(&confirmed);
        let dropoff_parts = destination.approach_parts();
        let mut routes = SiteRoutes {
            navigation: &self.navigation,
            paths: &mut self.paths,
            footprint,
            destination,
            dropoff_parts: &dropoff_parts,
            budget,
            confirmed,
            possible,
            probe: None,
            pending_route_check: false,
        };
        for (index, source) in budget.sources.iter().enumerate() {
            let dropoffs = destination.candidates_from(&dropoff_parts, source.center);
            let mut pickups = source.region.candidates(center);
            for &dropoff in &dropoffs {
                let pickup = source.region.approach(dropoff);
                if pickups
                    .iter()
                    .all(|old| old.distance_squared(pickup) > 0.01)
                {
                    pickups.push(pickup);
                }
            }
            for pickup in pickups {
                routes.add_pickup(index, source, pickup, &dropoffs);
            }
        }
        routes.result()
    }
}

fn transfer_ticks(load: u32, tuning: &Tuning) -> f64 {
    let logistics = &tuning.logistics;
    let production = &tuning.production;
    let load = u64::from(load);
    let transfer = u64::from(logistics.hauler_transfer_per_pulse.max(1));
    let hopper = u64::from(production.input_capacity.max(1));
    let work = u64::from(logistics.material_work_ticks.max(1));
    let cycle = u64::from(production.ticks_per_bot.max(1));
    let cost = u64::from(production.cost_per_bot.max(1));
    let unload_pulse = transfer.min(hopper);
    let loading = (load.div_ceil(transfer) * work) as f64;
    let unloading = (load.div_ceil(unload_pulse) * work) as f64;
    let needed_space = load.saturating_sub(hopper);
    let starts = needed_space.div_ceil(cost);
    if starts == 0 {
        return loading + unloading;
    }

    let last_space = needed_space - (starts - 1) * cost;
    // Extra stock can help fund the first start but takes equal room after the
    // last. Each end needs a pulse. The span can end on the first final pulse.
    let endpoint_pulses = (cost + last_space).div_ceil(unload_pulse).max(2);
    let cycle_pulses = ((starts - 1) * cycle).div_ceil(work);
    let minimum_starts = (cycle_pulses + endpoint_pulses - 1) as f64 * work as f64;
    let extra_start = ((starts * cycle).div_ceil(work) * work) as f64;
    let space_wait = minimum_starts.min(extra_start);
    loading + unloading.max(space_wait)
}

fn interaction_bounds(transform: &Transform) -> Vec2 {
    let (_, half) = Obstacle::structure(transform).bounds();
    let x = (transform.rotation * Vec3::X).truncate().abs();
    let y = (transform.rotation * Vec3::Y).truncate().abs();
    x * half.x + y * half.y + Vec2::splat(BODY_RADIUS + 2.0 * STOP_THRESHOLD + 0.001)
}

fn delivery_clear(navigation: &Navigation, footprint: Obstacle, start: Vec2, end: Vec2) -> bool {
    footprint.segment_clear(start, end)
        && navigation.point_clear_for_entry(start)
        && navigation.movement_clear(start, end)
}

impl SupplyBudget {
    fn rates(&self) -> Vec<Vec<f64>> {
        vec![vec![f64::INFINITY; self.sources.len()]; self.haulers.len()]
    }

    fn trip_cost(&self, source: &Source, distance: f64) -> f64 {
        2.0 * distance / self.speed / source.load + source.transfer_ticks_per_mineral
    }

    fn covers_site(&self, rates: &[Vec<f64>], include_pending: bool) -> bool {
        let reachable_supply = self
            .sources
            .iter()
            .enumerate()
            .filter(|(index, _)| rates.iter().any(|hauler| hauler[*index].is_finite()))
            .map(|(_, source)| source.minerals)
            .sum();
        if !covers(reachable_supply, self.expansion) {
            return false;
        }

        // Every Hauler needs only its cheapest accessible route to each Source.
        // Haulers with the same options can share one idle-time constraint.
        let mut pools = BTreeMap::<Vec<(usize, u64)>, u64>::new();
        let mut idle_capacity = 0.0;
        for (&(_, time), rates) in self.haulers.iter().zip(rates) {
            let fastest = rates.iter().copied().fold(f64::INFINITY, f64::min);
            idle_capacity += f64::from(time) / fastest;
            let reachable: Vec<_> = rates
                .iter()
                .enumerate()
                .filter_map(|(source, &ticks)| {
                    ticks.is_finite().then_some((source, ticks.to_bits()))
                })
                .collect();
            if !reachable.is_empty() {
                *pools.entry(reachable).or_default() += u64::from(time);
            }
        }
        if !covers(idle_capacity, self.expansion) {
            return false;
        }

        let limits = self
            .sources
            .iter()
            .map(|source| source.minerals)
            .chain(self.spending.iter().copied())
            .chain([self.expansion])
            .chain(pools.values().map(|&time| time as f64));
        let mut flow = Consumption::new(limits.collect());
        let target_start = self.sources.len();
        let expansion_row = target_start + self.spending.len();
        for (index, source) in self.sources.iter().enumerate() {
            for &target in &source.spending {
                flow.allow(&[(index, 1.0), (target_start + target, 1.0)]);
            }
            if include_pending {
                for &target in &source.pending_spending {
                    flow.allow(&[(index, 1.0), (target_start + target, 1.0)]);
                }
            }
        }
        for (index, reachable) in pools.into_keys().enumerate() {
            for (source, ticks) in reachable {
                flow.allow(&[
                    (source, 1.0),
                    (expansion_row, 1.0),
                    (expansion_row + 1 + index, f64::from_bits(ticks)),
                ]);
            }
        }

        // All spending, including one new facility, has a cap. The total can reach the
        // sum of those caps only if every terminal gets its full rate simultaneously.
        covers(
            flow.maximum(),
            self.spending.iter().sum::<f64>() + self.expansion,
        )
    }
}

fn connects(navigation: &Navigation, start: Vec2, goal: RouteGoal, approach: Vec2) -> Option<bool> {
    if navigation.movement_clear(start, approach) {
        return Some(true);
    }
    match navigation.query_connectivity(start, goal) {
        ConnectivityStatus::Connected { .. } => Some(true),
        ConnectivityStatus::Unreachable => Some(false),
        ConnectivityStatus::Pending => None,
    }
}

fn can_supply(navigation: &Navigation, source: &Source, terminal: &Transform) -> Option<bool> {
    let target = InteractionRegion::structure(terminal);
    let center = terminal.translation.truncate();
    let best = source.region.approach(center);
    if navigation.point_clear_for_entry(best)
        && navigation.movement_clear(best, target.approach(best))
    {
        return Some(true);
    }
    let mut pending = false;
    for pickup in std::iter::once(best).chain(source.region.candidates(center)) {
        if !navigation.point_clear_for_entry(pickup) {
            continue;
        }
        match connects(
            navigation,
            pickup,
            RouteGoal::Interaction(target),
            target.approach(pickup),
        ) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => pending = true,
        }
    }
    (!pending).then_some(false)
}

struct SiteRoutes<'a> {
    navigation: &'a Navigation,
    paths: &'a mut DeliveryPaths,
    footprint: Obstacle,
    destination: InteractionRegion,
    dropoff_parts: &'a CandidateParts,
    budget: &'a SupplyBudget,
    confirmed: Vec<Vec<f64>>,
    possible: Vec<Vec<f64>>,
    probe: Option<PathProbe>,
    pending_route_check: bool,
}

impl SiteRoutes<'_> {
    fn add_pickup(&mut self, index: usize, source: &Source, pickup: Vec2, dropoffs: &[Vec2]) {
        if !self.footprint.admits_body(pickup) || !self.navigation.point_clear_for_entry(pickup) {
            return;
        }

        let candidates = self.destination.candidates_from(self.dropoff_parts, pickup);
        let nearest = candidates
            .first()
            .map_or(f64::INFINITY, |point| f64::from(pickup.distance(*point)));
        let mut direct = if self.destination.contains(pickup) {
            0.0
        } else {
            f64::INFINITY
        };
        for &point in candidates.iter().chain(dropoffs) {
            let distance = f64::from(pickup.distance(point));
            if distance < direct && delivery_clear(self.navigation, self.footprint, pickup, point) {
                direct = distance;
            }
        }
        let delivery = if nearest < direct {
            self.paths.estimate(
                self.navigation,
                self.footprint,
                PathProbe {
                    start: pickup,
                    goal: RouteGoal::Interaction(self.destination),
                },
                [pickup],
            )
        } else {
            RouteEstimate::Known(direct)
        };
        let (distance, lower_bound) = match delivery {
            RouteEstimate::Known(distance) => (distance.min(direct), distance.min(direct)),
            RouteEstimate::Missing => (direct, direct),
            RouteEstimate::Checking | RouteEstimate::Pending(_) => (direct, nearest),
        };
        if !lower_bound.is_finite() {
            return;
        }
        let cost = self.budget.trip_cost(source, distance);
        let possible_cost = self.budget.trip_cost(source, lower_bound);

        for (hauler, &(position, _)) in self.budget.haulers.iter().enumerate() {
            let possible = &mut self.possible[hauler][index];
            let confirmed = &mut self.confirmed[hauler][index];
            if *possible <= possible_cost && *confirmed <= cost {
                continue;
            }
            let reach =
                self.paths
                    .estimate_pickup(self.navigation, self.footprint, position, pickup);
            if matches!(reach, RouteEstimate::Missing) {
                continue;
            }
            if matches!(reach, RouteEstimate::Known(_)) {
                *confirmed = confirmed.min(cost);
            }
            if possible_cost >= *possible {
                continue;
            }
            *possible = possible_cost;
            if possible_cost < *confirmed {
                for estimate in [delivery, reach] {
                    match estimate {
                        RouteEstimate::Pending(probe) => {
                            self.probe.get_or_insert(probe);
                        }
                        RouteEstimate::Checking => self.pending_route_check = true,
                        _ => {}
                    }
                }
            }
        }
    }

    fn result(self) -> Option<bool> {
        if self.budget.covers_site(&self.confirmed, false) {
            return Some(true);
        }
        let pending = self.pending_route_check
            || self.probe.is_some()
            || self
                .budget
                .sources
                .iter()
                .any(|source| !source.pending_spending.is_empty());
        if !pending || !self.budget.covers_site(&self.possible, true) {
            return Some(false);
        }
        if let Some(probe) = self.probe {
            self.paths.request(self.navigation, self.footprint, probe);
        }
        None
    }
}

type PathKey = (ShapeBits, DeliveryGoal);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DeliveryGoal {
    Pickup([u32; 2]),
    Dropoff([u32; 2], super::interaction::InteractionBits),
}

#[derive(Clone, Copy)]
struct PathProbe {
    start: Vec2,
    goal: RouteGoal,
}

impl PathProbe {
    fn key(self, footprint: Obstacle) -> PathKey {
        let goal = match self.goal {
            RouteGoal::Point(point) => DeliveryGoal::Pickup(point.to_array().map(f32::to_bits)),
            RouteGoal::Interaction(region) => {
                DeliveryGoal::Dropoff(self.start.to_array().map(f32::to_bits), region.bits())
            }
            RouteGoal::Range { .. } => unreachable!(),
        };
        (footprint.bits(), goal)
    }
}

#[derive(Clone, Copy)]
enum RouteEstimate {
    Known(f64),
    Checking,
    Pending(PathProbe),
    Missing,
}

#[cfg(test)]
pub(super) enum DropoffDistance {
    Found(f32),
    Pending,
    Unreachable,
}

struct DeliveryRoute {
    route: Route,
    min: Vec2,
    max: Vec2,
    checked_obstacles: usize,
    next_segment: usize,
}

enum DeliveryValidation {
    Clear,
    Blocked,
    Pending,
}

impl DeliveryRoute {
    fn new(start: Vec2, route: Route, checked_obstacles: usize) -> Self {
        let (min, max) = route
            .waypoints
            .iter()
            .fold((start, start), |(min, max), &point| {
                (min.min(point), max.max(point))
            });
        Self {
            route,
            min,
            max,
            checked_obstacles,
            next_segment: 0,
        }
    }

    fn validate(
        &mut self,
        start: Vec2,
        added: &[Obstacle],
        work: &mut usize,
    ) -> DeliveryValidation {
        while let Some(&shape) = added.get(self.checked_obstacles) {
            if *work == 0 {
                return DeliveryValidation::Pending;
            }
            *work -= 1;
            let waypoints = &self.route.waypoints;
            if waypoints.is_empty() {
                return DeliveryValidation::Blocked;
            }
            let bounds = shape.reach_box();
            if self.next_segment == 0 && separated(self.min, self.max, bounds) {
                self.checked_obstacles += 1;
                continue;
            }

            let from = match self.next_segment {
                0 => start,
                index => waypoints[index - 1],
            };
            let to = waypoints[self.next_segment];
            if !separated(from.min(to), from.max(to), bounds)
                && !(shape.admits_body(from)
                    && shape.admits_body(to)
                    && shape.segment_clear(from, to))
            {
                return DeliveryValidation::Blocked;
            }
            self.next_segment += 1;
            if self.next_segment == waypoints.len() {
                self.next_segment = 0;
                self.checked_obstacles += 1;
            }
        }
        DeliveryValidation::Clear
    }
}

struct CompletedDelivery {
    start: Vec2,
    route: Option<DeliveryRoute>,
}

#[derive(Default)]
pub(super) struct DeliveryPaths {
    geometry: Option<(u64, u64)>,
    pending: Option<(PathKey, PathProbe, RouteRequestId)>,
    finished: HashMap<PathKey, Vec<CompletedDelivery>>,
    added_obstacles: Vec<Obstacle>,
    validation_work: usize,
}

impl DeliveryPaths {
    pub(super) fn begin(&mut self, navigation: &Navigation) {
        self.validation_work = DELIVERY_VALIDATION_WORK;
        let instance = navigation.instance_identity();
        let clearance = navigation.clearance_identity();
        if let Some((previous_instance, previous_clearance)) =
            self.geometry.replace((instance, clearance))
            && previous_clearance != clearance
        {
            let added = navigation.prospective_obstacles_added_since(previous_clearance);
            if added.is_none_or(|obstacles| !obstacles.is_empty())
                && let Some((_, _, id)) = self.pending.take()
                && previous_instance == instance
            {
                navigation.cancel(id);
            }
            if let Some(added) = added {
                if !self.finished.is_empty() {
                    self.added_obstacles.extend_from_slice(added);
                }
            } else {
                self.finished.clear();
                self.added_obstacles.clear();
            }
        }
        let Some((key, probe, id)) = self.pending else {
            return;
        };
        let result = match navigation.poll(id) {
            RouteStatus::Pending => return,
            RouteStatus::Unreachable => None,
            RouteStatus::Found(route) => Some(DeliveryRoute::new(
                probe.start,
                route,
                self.added_obstacles.len(),
            )),
        };
        navigation.cancel(id);
        self.finished
            .entry(key)
            .or_default()
            .push(CompletedDelivery {
                start: probe.start,
                route: result,
            });
        self.pending = None;
    }

    #[cfg(test)]
    pub(super) fn dropoff_distance(
        &mut self,
        navigation: &Navigation,
        footprint: Obstacle,
        start: Vec2,
        destination: InteractionRegion,
    ) -> DropoffDistance {
        if !footprint.admits_body(start) {
            return DropoffDistance::Unreachable;
        }
        let probe = PathProbe {
            start,
            goal: RouteGoal::Interaction(destination),
        };
        match self.estimate(navigation, footprint, probe, [start]) {
            RouteEstimate::Known(distance) => DropoffDistance::Found(distance as f32),
            RouteEstimate::Pending(probe) => {
                self.request(navigation, footprint, probe);
                DropoffDistance::Pending
            }
            RouteEstimate::Checking => DropoffDistance::Pending,
            RouteEstimate::Missing => DropoffDistance::Unreachable,
        }
    }

    fn estimate_pickup(
        &mut self,
        navigation: &Navigation,
        footprint: Obstacle,
        position: Vec2,
        pickup: Vec2,
    ) -> RouteEstimate {
        if delivery_clear(navigation, footprint, position, pickup) {
            return RouteEstimate::Known(0.0);
        }
        if !footprint.admits_body(position) || !navigation.point_clear_for_entry(position) {
            return RouteEstimate::Missing;
        }
        let cell_center = ((position / CELL_WIDTH).floor() + Vec2::splat(0.5)) * CELL_WIDTH;
        let connectors = [0.0, -1.0, 1.0]
            .into_iter()
            .flat_map(|y| [0.0, -1.0, 1.0].map(|x| cell_center + Vec2::new(x, y) * CELL_WIDTH))
            .filter(|&start| delivery_clear(navigation, footprint, position, start));
        self.estimate(
            navigation,
            footprint,
            PathProbe {
                start: position,
                goal: RouteGoal::Point(pickup),
            },
            connectors,
        )
    }

    fn estimate(
        &mut self,
        navigation: &Navigation,
        footprint: Obstacle,
        probe: PathProbe,
        starts: impl IntoIterator<Item = Vec2>,
    ) -> RouteEstimate {
        let key = probe.key(footprint);
        let can_attach = |point| {
            probe.start == point
                || (matches!(key.1, DeliveryGoal::Pickup(_))
                    && delivery_clear(navigation, footprint, probe.start, point))
        };
        if let Some(estimate) = self.cached_estimate(key, &can_attach) {
            return estimate;
        }
        if let Some((active_key, active, _)) = self.pending
            && key == active_key
            && can_attach(active.start)
        {
            return RouteEstimate::Pending(active);
        }

        let finished = self.finished.get(&key).map_or(&[][..], Vec::as_slice);
        for start in starts {
            // Failure at one start only covers its grid connections.
            if finished
                .iter()
                .any(|delivery| delivery.start == start && delivery.route.is_none())
            {
                continue;
            }
            let candidate = PathProbe { start, ..probe };
            if matches!(probe.goal, RouteGoal::Point(point) if navigation.movement_clear(start, point))
            {
                return RouteEstimate::Pending(candidate);
            }
            // Disconnected paths in current geometry cannot be opened by the added footprint.
            match navigation.query_connectivity(start, probe.goal) {
                ConnectivityStatus::Connected { .. } => return RouteEstimate::Pending(candidate),
                ConnectivityStatus::Unreachable => {}
                ConnectivityStatus::Pending => return RouteEstimate::Checking,
            }
        }
        RouteEstimate::Missing
    }

    fn cached_estimate(
        &mut self,
        key: PathKey,
        can_attach: &impl Fn(Vec2) -> bool,
    ) -> Option<RouteEstimate> {
        let finished = self.finished.get_mut(&key)?;
        let mut index = 0;
        while let Some(delivery) = finished.get_mut(index) {
            if let Some(route) = &mut delivery.route
                && can_attach(delivery.start)
            {
                // The original search swept this route against the old geometry and the keyed footprint.
                match route.validate(
                    delivery.start,
                    &self.added_obstacles,
                    &mut self.validation_work,
                ) {
                    DeliveryValidation::Clear => {
                        return Some(RouteEstimate::Known(match key.1 {
                            DeliveryGoal::Pickup(_) => 0.0,
                            DeliveryGoal::Dropoff(..) => f64::from(route.route.cost),
                        }));
                    }
                    DeliveryValidation::Blocked => {
                        finished.swap_remove(index);
                        continue;
                    }
                    DeliveryValidation::Pending => return Some(RouteEstimate::Checking),
                }
            }
            index += 1;
        }
        None
    }

    fn request(&mut self, navigation: &Navigation, footprint: Obstacle, probe: PathProbe) {
        // One forecast at a time shares the same navigation budget as normal movement.
        if self.pending.is_none() {
            let id = navigation.request_delivery_route(probe.start, probe.goal, footprint);
            self.pending = Some((probe.key(footprint), probe, id));
        }
    }
}

fn covers(available: f64, required: f64) -> bool {
    available + 1e-8 * required.max(1.0) >= required
}

/// Fractional mineral flows. Slack variables give a feasible empty allocation,
/// so simplex can maximize covered demand without a separate feasibility pass.
struct Consumption {
    limits: Vec<f64>,
    flows: Vec<Vec<(usize, f64)>>,
}

impl Consumption {
    fn new(limits: Vec<f64>) -> Self {
        Self {
            limits,
            flows: Vec::new(),
        }
    }

    fn allow(&mut self, constraints: &[(usize, f64)]) {
        self.flows.push(constraints.to_vec());
    }

    fn maximum(self) -> f64 {
        const EPSILON: f64 = 1e-10;
        let rows = self.limits.len();
        let flows = self.flows.len();
        let rhs = rows + flows;
        let mut table = vec![vec![0.0; rhs + 1]; rows + 1];
        let mut basic = (flows..rhs).collect::<Vec<_>>();
        for (row, limit) in self.limits.into_iter().enumerate() {
            table[row][rhs] = limit;
            table[row][flows + row] = 1.0;
        }
        for (column, constraints) in self.flows.into_iter().enumerate() {
            table[rows][column] = -1.0;
            for (row, coefficient) in constraints {
                table[row][column] = coefficient;
            }
        }

        // Bland's rule gives deterministic pivots and terminates with coincident caps.
        while let Some(column) = (0..rhs).find(|&column| table[rows][column] < -EPSILON) {
            let leaving = (0..rows)
                .filter(|&row| table[row][column] > EPSILON)
                .min_by(|&a, &b| {
                    let ratio = |row: usize| table[row][rhs] / table[row][column];
                    ratio(a)
                        .total_cmp(&ratio(b))
                        .then_with(|| basic[a].cmp(&basic[b]))
                });
            let Some(leaving) = leaving else {
                return 0.0;
            };
            basic[leaving] = column;
            let pivot = table[leaving][column];
            let (above, remainder) = table.split_at_mut(leaving);
            let (pivot_row, below) = remainder.split_first_mut().expect("pivot row exists");
            for value in &mut *pivot_row {
                *value /= pivot;
            }
            for row in above.iter_mut().chain(below.iter_mut()) {
                let coefficient = row[column];
                if coefficient.abs() > EPSILON {
                    for (value, pivot) in row.iter_mut().zip(pivot_row.iter()) {
                        *value -= coefficient * pivot;
                    }
                }
            }
        }
        table[rows][rhs]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::IntentGrid;

    struct DropoffForecast {
        grid: IntentGrid,
        navigation: Navigation,
        paths: DeliveryPaths,
        start: Vec2,
        footprint: Obstacle,
        destination: InteractionRegion,
    }

    impl DropoffForecast {
        fn new(obstacles: Vec<Obstacle>, start: Vec2, destination: Vec2) -> Self {
            let grid = IntentGrid::new(4, 4);
            let navigation = Navigation::new(&grid, obstacles);
            let site =
                Transform::from_translation(destination.extend(0.0)).with_scale(Vec3::splat(1.125));
            Self {
                grid,
                navigation,
                paths: DeliveryPaths::default(),
                start,
                footprint: Obstacle::structure(&site),
                destination: InteractionRegion::structure(&site),
            }
        }

        fn detour(rock: Obstacle) -> Self {
            Self::new(vec![rock], Vec2::new(-324.0, 36.0), Vec2::new(324.0, 36.0))
        }

        fn estimate(&mut self) -> DropoffDistance {
            self.paths.begin(&self.navigation);
            self.paths.dropoff_distance(
                &self.navigation,
                self.footprint,
                self.start,
                self.destination,
            )
        }

        fn resolve(&mut self) -> DropoffDistance {
            for _ in 0..128 {
                let estimate = self.estimate();
                if !matches!(estimate, DropoffDistance::Pending) {
                    return estimate;
                }
                self.navigation.advance(&self.grid, 4096);
            }
            panic!("delivery forecast did not finish within its route allowance");
        }

        fn probe(&self) -> PathProbe {
            PathProbe {
                start: self.start,
                goal: RouteGoal::Interaction(self.destination),
            }
        }
    }

    #[test]
    fn delivery_detour_survives_a_distant_obstacle_addition() {
        let rock = Obstacle::planned(Vec2::new(0.0, 36.0));
        let mut forecast = DropoffForecast::detour(rock);
        let DropoffDistance::Found(detour) = forecast.resolve() else {
            panic!("the dropoff should be reachable around the rock");
        };
        assert!(
            detour
                > forecast
                    .start
                    .distance(forecast.destination.approach(forecast.start))
        );

        let distant = Obstacle::planned(Vec2::splat(720.0));
        forecast
            .navigation
            .refresh(&forecast.grid, vec![rock, distant]);

        assert!(matches!(
            forecast.estimate(),
            DropoffDistance::Found(distance) if distance == detour
        ));
    }

    #[test]
    fn delivery_detour_survives_remote_clearing_activation() {
        let rock = Obstacle::planned(Vec2::new(0.0, 36.0));
        let remote = Obstacle::planned(Vec2::splat(720.0));
        let mut forecast = DropoffForecast::detour(rock);
        forecast
            .navigation
            .refresh_with_clearing(&forecast.grid, vec![rock], vec![remote]);
        let DropoffDistance::Found(detour) = forecast.resolve() else {
            panic!("the dropoff should be reachable while the remote footprint clears");
        };

        forecast
            .navigation
            .refresh_with_clearing(&forecast.grid, vec![rock, remote], Vec::new());

        assert!(matches!(
            forecast.estimate(),
            DropoffDistance::Found(distance) if distance == detour
        ));
        assert_eq!(forecast.paths.validation_work, DELIVERY_VALIDATION_WORK);
    }

    #[test]
    fn delivery_validation_resumes_a_long_detour_without_rerouting() {
        let rock = Obstacle::planned(Vec2::new(0.0, 36.0));
        let mut forecast = DropoffForecast::detour(rock);
        let start = forecast.start;
        let endpoint = forecast.destination.approach(start);
        let first_turn = Vec2::new(start.x, 180.0);
        let second_turn = Vec2::new(endpoint.x, 180.0);
        let corners = [start, first_turn, second_turn, endpoint];
        let obstruction = Obstacle::deposit(Vec2::new(-180.0, 72.0), 3.0);
        let mut detour = 0.0;
        for pair in corners.windows(2) {
            assert!(delivery_clear(
                &forecast.navigation,
                forecast.footprint,
                pair[0],
                pair[1]
            ));
            assert!(obstruction.segment_clear(pair[0], pair[1]));
            detour += pair[0].distance(pair[1]);
        }
        let segments = DELIVERY_VALIDATION_WORK + 1;
        let waypoints = std::iter::once(first_turn)
            .chain(
                (1..=segments)
                    .map(|step| first_turn.lerp(second_turn, step as f32 / segments as f32)),
            )
            .chain([endpoint])
            .collect();
        let route = DeliveryRoute::new(
            start,
            Route {
                waypoints,
                cost: detour,
            },
            0,
        );
        assert!(!separated(route.min, route.max, obstruction.reach_box()));
        let key = forecast.probe().key(forecast.footprint);
        forecast.paths.begin(&forecast.navigation);
        forecast.paths.finished.insert(
            key,
            vec![CompletedDelivery {
                start,
                route: Some(route),
            }],
        );
        forecast
            .navigation
            .refresh(&forecast.grid, vec![rock, obstruction]);

        assert!(matches!(forecast.estimate(), DropoffDistance::Pending));
        assert_eq!(forecast.paths.validation_work, 0);
        assert!(forecast.paths.pending.is_none());
        assert!(matches!(
            forecast.paths.dropoff_distance(
                &forecast.navigation,
                forecast.footprint,
                start,
                forecast.destination
            ),
            DropoffDistance::Pending
        ));

        assert!(
            matches!(forecast.estimate(), DropoffDistance::Found(distance) if distance == detour)
        );
        assert!(forecast.paths.pending.is_none());
    }

    #[test]
    fn a_new_obstacle_along_a_delivery_detour_reopens_the_probe() {
        let rock = Obstacle::planned(Vec2::new(0.0, 36.0));
        let mut forecast = DropoffForecast::detour(rock);
        assert!(matches!(forecast.resolve(), DropoffDistance::Found(_)));

        let key = forecast.probe().key(forecast.footprint);
        let detour = forecast.paths.finished[&key][0].route.as_ref().unwrap();
        let waypoints = &detour.route.waypoints;
        let endpoint = *waypoints.last().unwrap();
        let start = forecast.start;
        let middle = std::iter::once(start)
            .chain(waypoints.iter().copied())
            .zip(waypoints.iter().copied())
            .map(|(a, b)| a.midpoint(b))
            .find(|&point| point.distance(start) > 100.0 && point.distance(endpoint) > 100.0)
            .expect("the route should have an interior segment far from its endpoints");
        let obstruction = Obstacle::deposit(middle, 3.0);
        forecast
            .navigation
            .refresh(&forecast.grid, vec![rock, obstruction]);

        assert!(forecast.navigation.point_clear_for_entry(start));
        assert!(forecast.navigation.point_clear_for_entry(endpoint));
        assert!(matches!(forecast.estimate(), DropoffDistance::Pending));
        assert!(matches!(forecast.resolve(), DropoffDistance::Found(_)));
    }

    #[test]
    fn removing_a_delivery_obstacle_reopens_a_shorter_route() {
        let rock = Obstacle::planned(Vec2::new(0.0, 36.0));
        let mut forecast = DropoffForecast::detour(rock);
        let DropoffDistance::Found(detour) = forecast.resolve() else {
            panic!("the dropoff should be reachable around the rock");
        };

        forecast.navigation.refresh(&forecast.grid, Vec::new());
        let DropoffDistance::Found(direct) = forecast.resolve() else {
            panic!("the dropoff should be reachable directly");
        };

        assert_eq!(
            direct,
            forecast
                .start
                .distance(forecast.destination.approach(forecast.start))
        );
        assert!(direct < detour);
    }

    #[test]
    fn removing_a_delivery_obstacle_reopens_a_failed_probe() {
        let lower_wall = Obstacle::Rectangle {
            center: Vec2::new(0.0, -512.0),
            half: Vec2::new(36.0, 512.0),
        };
        let upper_wall = Obstacle::Rectangle {
            center: Vec2::new(0.0, 584.0),
            half: Vec2::new(36.0, 512.0),
        };
        let mut forecast = DropoffForecast::new(
            vec![lower_wall, upper_wall],
            Vec2::new(-180.0, 36.0),
            Vec2::new(0.0, 36.0),
        );
        forecast.destination = forecast.destination.within_cell(IVec2::ZERO);
        assert!(matches!(forecast.resolve(), DropoffDistance::Unreachable));
        let key = forecast.probe().key(forecast.footprint);
        assert!(forecast.paths.finished[&key][0].route.is_none());

        forecast
            .navigation
            .refresh(&forecast.grid, vec![upper_wall]);

        assert!(matches!(forecast.resolve(), DropoffDistance::Found(_)));
    }

    #[test]
    fn replacing_navigation_does_not_cancel_an_unrelated_new_request() {
        let mut forecast =
            DropoffForecast::new(Vec::new(), Vec2::new(-324.0, 36.0), Vec2::new(324.0, 36.0));
        let probe = forecast.probe();
        forecast.paths.begin(&forecast.navigation);
        forecast
            .paths
            .request(&forecast.navigation, forecast.footprint, probe);

        forecast.navigation = Navigation::new(&forecast.grid, Vec::new());
        let request =
            forecast
                .navigation
                .request_delivery_route(probe.start, probe.goal, forecast.footprint);
        forecast.paths.begin(&forecast.navigation);
        forecast.navigation.advance(&forecast.grid, 4096);

        assert!(matches!(
            forecast.navigation.poll(request),
            RouteStatus::Found(_)
        ));
    }

    #[test]
    fn a_failed_pickup_probe_does_not_rule_out_a_moved_haulers_route() {
        let grid = IntentGrid::new(8, 8);
        let rock = Obstacle::Rectangle {
            center: Vec2::new(36.0, 134.75),
            half: Vec2::new(108.0, 65.25),
        };
        let navigation = Navigation::new(&grid, vec![rock]);
        let footprint = Obstacle::Rectangle {
            center: Vec2::new(36.0, -108.0),
            half: Vec2::splat(108.0),
        };
        let pickup = Vec2::new(36.0, -254.0);
        let original = Vec2::new(36.0, 35.0);
        let moved = Vec2::new(181.0, 35.0);
        let mut paths = DeliveryPaths::default();
        paths.begin(&navigation);

        let probe = PathProbe {
            start: original,
            goal: RouteGoal::Point(pickup),
        };
        paths.request(&navigation, footprint, probe);
        for _ in 0..20 {
            navigation.advance(&grid, 4096);
            paths.begin(&navigation);
            if paths.pending.is_none() {
                break;
            }
        }
        assert!(matches!(
            paths.estimate(&navigation, footprint, probe, [original]),
            RouteEstimate::Missing
        ));
        assert!(delivery_clear(&navigation, footprint, moved, original));

        let mut estimate = paths.estimate_pickup(&navigation, footprint, moved, pickup);
        for _ in 0..20 {
            match estimate {
                RouteEstimate::Known(_) | RouteEstimate::Missing => break,
                RouteEstimate::Pending(probe) => paths.request(&navigation, footprint, probe),
                RouteEstimate::Checking => {}
            }
            navigation.advance(&grid, 4096);
            paths.begin(&navigation);
            estimate = paths.estimate_pickup(&navigation, footprint, moved, pickup);
        }
        assert!(matches!(estimate, RouteEstimate::Known(0.0)));
    }

    #[test]
    fn a_full_hopper_needs_pulses_to_fund_the_first_start_and_finish_unloading() {
        let mut tuning = Tuning::default();
        tuning.production.cost_per_bot = 10;
        tuning.production.input_capacity = 10;
        tuning.production.ticks_per_bot = 120;
        tuning.logistics.hauler_transfer_per_pulse = 2;
        tuning.logistics.material_work_ticks = 4;

        assert_eq!(transfer_ticks(100, &tuning), 200.0 + 996.0);
    }

    #[test]
    fn a_moving_hauler_reuses_pickup_access_when_its_cell_center_is_blocked() {
        let grid = IntentGrid::new(8, 8);
        let navigation =
            Navigation::new(&grid, vec![Obstacle::deposit(Vec2::new(30.0, 36.0), 3.0)]);
        let footprint = Obstacle::deposit(Vec2::splat(400.0), 40.0);
        let pickup = Vec2::new(-180.0, 36.0);
        let original = Vec2::new(70.0, 18.0);
        let moved = Vec2::new(70.0, 21.0);
        let mut paths = DeliveryPaths::default();
        paths.begin(&navigation);

        assert!(!navigation.point_clear_for_entry(Vec2::splat(36.0)));
        assert!(delivery_clear(&navigation, footprint, original, moved));
        for position in [original, moved] {
            assert!(!delivery_clear(&navigation, footprint, position, pickup));
        }

        let mut estimate = paths.estimate_pickup(&navigation, footprint, original, pickup);
        for _ in 0..20 {
            if !matches!(estimate, RouteEstimate::Checking) {
                break;
            }
            navigation.advance(&grid, 4096);
            estimate = paths.estimate_pickup(&navigation, footprint, original, pickup);
        }
        let RouteEstimate::Pending(probe) = estimate else {
            panic!("the original pickup approach should need a budgeted route");
        };
        paths.request(&navigation, footprint, probe);

        assert!(matches!(
            paths.estimate_pickup(&navigation, footprint, moved, pickup),
            RouteEstimate::Pending(active) if active.start == probe.start
        ));
        for _ in 0..20 {
            navigation.advance(&grid, 4096);
            paths.begin(&navigation);
            if paths.pending.is_none() {
                break;
            }
        }
        assert!(matches!(
            paths.estimate_pickup(&navigation, footprint, moved, pickup),
            RouteEstimate::Known(0.0)
        ));
    }
}
