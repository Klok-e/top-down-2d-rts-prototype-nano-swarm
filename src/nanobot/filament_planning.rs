//! Plan Filaments into Growing Cells.
//!
//! Planning sees built and planned Filaments together, so a cell whose path is
//! under construction is not planned for again.
//! Paths are the cheapest four-connected paths of free navigation cells, with
//! the swarm's own Filaments free to reuse; a path's new Filaments are planned
//! all at once. Each review, per swarm:
//!
//! - every candidate no other swarm holds is a growing cell; the controller's
//!   other pending claims wait for wire or are blocked from it, and the swarm's
//!   Automatic Claims open a way to the blocked ones first (see `ways`);
//! - **Rejoin:** every group of its built Filaments that is not joined to its
//!   live wire, and stands in a cell of live ground or beside one, gets the
//!   cheapest path of Filaments to live wire, with new Filaments only in
//!   claimed cells it holds. Rejoin plans come before Grow plans, and Workers
//!   take them before other planned Filaments;
//! - **Grow:** into each growing cell, oldest claim first, the swarm plans
//!   the path from its live Filaments to the cell's growth point,
//!   or failing that the reachable navigation cell in it nearest that point,
//!   with new Filaments only in claimed cells it holds or is growing into.
//!   All paths come from one shortest-path tree, so they share its branches,
//!   and a growing cell its own Filaments already reach costs nothing.
//!
//! A swarm plans no Filament in a cell another swarm holds. Swarms are planned
//! in id order and each plan of the review is occupied ground for every plan
//! made after it.

mod ways;

use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::time::Duration;

use bevy::{
    ecs::system::SystemParam,
    platform::collections::{HashMap, HashSet},
    prelude::*,
};

use crate::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    ai::get_world_from_zone,
    claim::{ClaimClass, ClaimGrid},
    navigation::{CELL_WIDTH, Obstacle},
    reachability::SwarmReachabilityMap,
    resources::{ResourceDeposit, Stockpile},
    session_lifecycle::SessionLocal,
    terrain::RockFormation,
    tuning::Tuning,
};

use ways::{BlockedReasons, Reach, WayGround, joined_cells, open_ways};

use super::{
    AutomaticClaims, Cargo, Commitment, Filament, GatherAssignment, HeldGround,
    LogisticsReservation, Nanobot, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure,
    ProductionFacility, RegionalLease, SpareGathering, Structure, SupportCondition, Swarm, SwarmId,
    SwarmMember,
    allocation::{BusyNanobot, is_spare_gatherer, is_unassigned},
    choose_claims,
    claims::{BlockedClaim, BlockedReason, GrowingCells, PendingClaims, UngrownClaims},
    filament::{EDGE_NEIGHBOURS, footprint_cells, nav_cell_center},
    gather::world_to_cell,
};

const REVIEW_PERIOD: Duration = Duration::from_millis(100);
/// How long a search for ways to blocked claims stands while the swarm's claims
/// do not change.
const WAY_SEARCH_PERIOD: Duration = Duration::from_secs(5);

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct FilamentPlanningInputs<'w, 's> {
    swarms: Query<'w, 's, (Entity, &'static SwarmId), With<Swarm>>,
    structures: Query<
        'w,
        's,
        (
            Entity,
            &'static Transform,
            Option<&'static OwnerSwarm>,
            Option<&'static PlannedStructure>,
            Option<&'static SupportCondition>,
            Has<Filament>,
        ),
        Or<(
            With<PlannedStructure>,
            With<Structure>,
            With<Stockpile>,
            With<ProductionFacility>,
            With<Filament>,
        )>,
    >,
    deposits: Query<'w, 's, (&'static ResourceDeposit, &'static Transform)>,
    rocks: Query<'w, 's, (&'static RockFormation, &'static Transform)>,
    workers: Query<
        'w,
        's,
        (
            Entity,
            &'static NanobotType,
            &'static SwarmMember,
            &'static Commitment,
            Option<&'static RegionalLease>,
            (
                Has<SpareGathering>,
                Has<GatherAssignment>,
                Has<LogisticsReservation>,
            ),
            Option<&'static Cargo>,
        ),
        With<Nanobot>,
    >,
    busy: Query<'w, 's, (), BusyNanobot>,
    ids: Res<'w, super::SimIds>,
}

impl FilamentPlanningInputs<'_, '_> {
    /// The Workers of each swarm that are idle, by the allocator's own
    /// notions: unassigned Workers it could give work, and spare gatherers
    /// with nothing in their hands, whose optional trips any other job
    /// preempts.
    fn idle_workers(&self) -> HashMap<SwarmId, u32> {
        let mut idle = HashMap::<SwarmId, u32>::new();
        for (entity, kind, member, commitment, lease, (spare, assigned, reserved), cargo) in
            &self.workers
        {
            if *kind != NanobotType::Worker {
                continue;
            }
            if is_unassigned(commitment, lease, self.busy.contains(entity))
                || is_spare_gatherer(commitment, lease, spare && assigned && reserved, cargo)
            {
                *idle.entry(member.0).or_default() += 1;
            }
        }
        idle
    }
}

#[derive(Default)]
pub struct FilamentPlanning {
    last_review: Option<Duration>,
    /// Each swarm's latest search for ways to its blocked claims.
    way_searches: HashMap<SwarmId, WaySearch>,
    /// The terrain of the latest review, and whether it clears each navigation cell
    /// asked about since it last changed.
    terrain: Vec<Obstacle>,
    terrain_clear: RefCell<HashMap<IVec2, bool>>,
}

/// A search for ways to a swarm's blocked claims.
struct WaySearch {
    at: Duration,
    /// The claims it was made with: the swarm's own revision of the grid and the
    /// blocked ones.
    revision: u64,
    blocked: Vec<IVec2>,
    /// The claims it found no way to, and why.
    closed: BlockedReasons,
}

impl WaySearch {
    /// Whether searching again would find nothing new: the swarm's claims are
    /// as they were,
    /// and it is not yet time to look whether ground or structures did.
    fn still_holds(&self, now: Duration, revision: u64, blocked: &[IVec2]) -> bool {
        self.revision == revision
            && self.blocked == blocked
            && now.saturating_sub(self.at) < WAY_SEARCH_PERIOD
    }
}

/// A swarm's built or planned Filament.
struct Line {
    entity: Entity,
    /// A Rejoin plan.
    rejoin: bool,
    /// A Rejoin plan no Worker has begun.
    idle_rejoin: bool,
    /// Built, not planned.
    built: bool,
    cells: Vec<IVec2>,
}

/// The Claim Grid cell a navigation cell stands in.
fn stands_in(cell: IVec2) -> IVec2 {
    world_to_cell(nav_cell_center(cell))
}

/// What occupies navigation cells, for one swarm's planning.
struct CellMap<'a> {
    /// Footprint cells of every structure and plan, of any swarm, when the
    /// review began.
    occupied: &'a HashSet<IVec2>,
    /// Footprint cells of the plans this review has made, of any swarm.
    planned: HashSet<IVec2>,
    /// This swarm's built and planned Filament cells.
    own_lines: HashSet<IVec2>,
    terrain: &'a [Obstacle],
    /// Whether `terrain` clears each navigation cell asked about.
    terrain_clear: &'a RefCell<HashMap<IVec2, bool>>,
}

/// The Claim Grid cells a path of Filaments may use.
struct PathRule<'r> {
    /// Cells a new Filament may stand in.
    new: &'r dyn Fn(IVec2) -> bool,
    /// Cells in which the swarm's own Filaments may be reused.
    reuse: &'r dyn Fn(IVec2) -> bool,
}

impl CellMap<'_> {
    /// Open ground that no structure, plan or terrain holds.
    fn open(&self, cell: IVec2) -> bool {
        !self.occupied.contains(&cell)
            && !self.planned.contains(&cell)
            && !self.own_lines.contains(&cell)
            && self.clear_of_terrain(cell)
    }

    /// Whether no terrain overlaps navigation cell `cell`.
    fn clear_of_terrain(&self, cell: IVec2) -> bool {
        *self
            .terrain_clear
            .borrow_mut()
            .entry(cell)
            .or_insert_with(|| {
                self.terrain.iter().all(|obstacle| {
                    !obstacle.overlaps_rectangle(
                        nav_cell_center(cell),
                        Vec2::splat(CELL_WIDTH / 2.0),
                        0.0,
                    )
                })
            })
    }

    /// Record a Filament plan in `cell` for this swarm. Returns whether the
    /// cell was free of the swarm's own Filaments, so a plan is due.
    fn plan_line(&mut self, cell: IVec2) -> bool {
        let new = self.own_lines.insert(cell);
        self.planned.insert(cell);
        new
    }

    /// Cost of a path through `cell`, or `None` when `rule` forbids it.
    fn step_cost(&self, rule: &PathRule, cell: IVec2) -> Option<u32> {
        let intent_cell = stands_in(cell);
        let allowed = if self.own_lines.contains(&cell) {
            (rule.reuse)(intent_cell)
        } else {
            (rule.new)(intent_cell)
        };
        allowed.then(|| self.wire_cost(cell)).flatten()
    }

    /// New Filaments a path through `cell` takes, or `None` when the swarm's
    /// wire can neither stand in it nor be built there.
    fn wire_cost(&self, cell: IVec2) -> Option<u32> {
        if self.own_lines.contains(&cell) {
            Some(0)
        } else {
            self.open(cell).then_some(1)
        }
    }
}

/// The cheapest costs of reaching cells from beside `start`, and how.
struct Explored {
    cost: HashMap<IVec2, u32>,
    previous: HashMap<IVec2, IVec2>,
    /// The first cheapest cell `explore` found its goal in.
    best: Option<IVec2>,
}

impl Explored {
    fn path_to(&self, mut cell: IVec2) -> Vec<IVec2> {
        let mut path = vec![cell];
        while let Some(&before) = self.previous.get(&cell) {
            path.push(before);
            cell = before;
        }
        path.reverse();
        path
    }
}

/// Zero-one breadth-first search over `rule` from the cells beside `start`:
/// existing own Filaments cost nothing, new cells one. Ties prefer cells in
/// stable (y, x) order. A cell meeting `goal` is not expanded, and the search
/// ends once nothing cheaper than the first goal remains.
fn explore(
    map: &CellMap,
    rule: &PathRule,
    start: &[IVec2],
    goal: impl Fn(IVec2) -> bool,
) -> Explored {
    let own: HashSet<IVec2> = start.iter().copied().collect();
    let mut seeds = start
        .iter()
        .flat_map(|cell| EDGE_NEIGHBOURS.iter().map(move |step| *cell + *step))
        .filter(|cell| !own.contains(cell))
        .collect::<Vec<_>>();
    seeds.sort_unstable_by_key(|cell| (cell.y, cell.x));
    seeds.dedup();
    let mut explored = Explored {
        cost: HashMap::new(),
        previous: HashMap::new(),
        best: None,
    };
    let mut queue = VecDeque::new();
    for cell in seeds {
        if let Some(step) = map.step_cost(rule, cell)
            && explored.cost.get(&cell).is_none_or(|known| step < *known)
        {
            explored.cost.insert(cell, step);
            if step == 0 {
                queue.push_front(cell);
            } else {
                queue.push_back(cell);
            }
        }
    }
    let mut best_cost = None;
    while let Some(cell) = queue.pop_front() {
        let here = explored.cost[&cell];
        if best_cost.is_some_and(|found| here >= found) {
            continue;
        }
        if goal(cell) {
            best_cost = Some(here);
            explored.best = Some(cell);
            continue;
        }
        for step in EDGE_NEIGHBOURS {
            let next = cell + step;
            if own.contains(&next) {
                continue;
            }
            let Some(extra) = map.step_cost(rule, next) else {
                continue;
            };
            let total = here + extra;
            if explored.cost.get(&next).is_none_or(|known| total < *known) {
                explored.cost.insert(next, total);
                explored.previous.insert(next, cell);
                if extra == 0 {
                    queue.push_front(next);
                } else {
                    queue.push_back(next);
                }
            }
        }
    }
    explored
}

/// Cheapest path of Filament cells from beside `start` to a cell beside any
/// of `goal_cells`.
fn line_path(
    map: &CellMap,
    rule: &PathRule,
    start: &[IVec2],
    goal_cells: &HashSet<IVec2>,
) -> Option<Vec<IVec2>> {
    let explored = explore(map, rule, start, |cell| {
        EDGE_NEIGHBOURS
            .iter()
            .any(|step| goal_cells.contains(&(cell + *step)))
    });
    explored.best.map(|cell| explored.path_to(cell))
}

/// The cheapest path from `start` into `cell`, ending on the reachable
/// navigation cell standing in it nearest its centre.
fn centre_path(map: &CellMap, rule: &PathRule, start: &[IVec2], cell: IVec2) -> Option<Vec<IVec2>> {
    let explored = explore(map, rule, start, |_| false);
    grow_target(&explored, cell, get_world_from_zone(cell)).map(|target| explored.path_to(target))
}

/// The reachable navigation cell standing in `cell` whose centre is nearest
/// `aim`, ties by lower row and then lower column.
fn grow_target(explored: &Explored, cell: IVec2, aim: Vec2) -> Option<IVec2> {
    explored
        .cost
        .keys()
        .copied()
        .filter(|&nav| stands_in(nav) == cell)
        .min_by(|a, b| {
            nav_cell_center(*a)
                .distance_squared(aim)
                .total_cmp(&nav_cell_center(*b).distance_squared(aim))
                .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
        })
}

/// The navigation cells that stand in Claim Grid `cell`, by row then column.
fn nav_cells_in(cell: IVec2) -> impl Iterator<Item = IVec2> {
    let low = (cell.as_vec2() * ZONE_BLOCK_SIZE / CELL_WIDTH)
        .floor()
        .as_ivec2()
        - IVec2::ONE;
    let high = ((cell + IVec2::ONE).as_vec2() * ZONE_BLOCK_SIZE / CELL_WIDTH)
        .ceil()
        .as_ivec2();
    (low.y..=high.y)
        .flat_map(move |y| (low.x..=high.x).map(move |x| IVec2::new(x, y)))
        .filter(move |nav| stands_in(*nav) == cell)
}

/// The navigation cell in which `swarm`'s Grow path into `cell` ends while it
/// is free and reachable: one of the cell's navigation cells at least one
/// navigation cell inside its edge, picked by a fixed hash of the cell and
/// the swarm, so each cell's wire ends somewhere of its own.
pub fn growth_point(cell: IVec2, swarm: SwarmId) -> IVec2 {
    let inside = nav_cells_in(cell).collect::<Vec<_>>();
    let inner = inside
        .iter()
        .copied()
        .filter(|nav| {
            EDGE_NEIGHBOURS
                .iter()
                .all(|step| stands_in(*nav + *step) == cell)
        })
        .collect::<Vec<_>>();
    let choices = if inner.is_empty() { inside } else { inner };
    let key = (u64::from(cell.x as u32) | (u64::from(cell.y as u32) << 32))
        ^ u64::from(swarm.0).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    choices[(mix(key) % choices.len() as u64) as usize]
}

/// The SplitMix64 finaliser: a fixed, well-spread hash of `key`.
fn mix(key: u64) -> u64 {
    let mut z = key.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The navigation cells of the Filaments a swarm starts with, laid by the
/// cheapest paths from the footprint `origin` into the centre of `link`,
/// then from there into the centre of `deposit`, around `occupied` cells and
/// `terrain`. `None` when either step finds no path.
pub(crate) fn starting_filaments(
    occupied: &std::collections::HashSet<IVec2>,
    terrain: &[Obstacle],
    origin: &[IVec2],
    [home, link, deposit]: [IVec2; 3],
) -> Option<Vec<IVec2>> {
    let occupied = occupied.iter().copied().collect::<HashSet<_>>();
    let mut map = CellMap {
        occupied: &occupied,
        planned: HashSet::new(),
        own_lines: HashSet::new(),
        terrain,
        terrain_clear: &default(),
    };
    let into_link = |cell| cell == home || cell == link;
    let rule = PathRule {
        new: &into_link,
        reuse: &into_link,
    };
    let mut filaments = centre_path(&map, &rule, origin, link)?;
    map.own_lines.extend(filaments.iter().copied());
    let into_deposit = |cell| into_link(cell) || cell == deposit;
    let rule = PathRule {
        new: &into_deposit,
        reuse: &into_deposit,
    };
    let start = origin.iter().chain(&filaments).copied().collect::<Vec<_>>();
    let onward = centre_path(&map, &rule, &start, deposit)?;
    filaments.extend(
        onward
            .into_iter()
            .filter(|cell| !map.own_lines.contains(cell)),
    );
    Some(filaments)
}

/// The Claim Grid cells in which the swarm's own built or planned Filaments
/// joined to `start` stand.
fn reached_cells(map: &CellMap, start: &[IVec2]) -> HashSet<IVec2> {
    let mut seen = start.iter().copied().collect::<HashSet<_>>();
    let mut queue = start.iter().copied().collect::<VecDeque<_>>();
    let mut reached = HashSet::new();
    while let Some(cell) = queue.pop_front() {
        for step in EDGE_NEIGHBOURS {
            let next = cell + step;
            if map.own_lines.contains(&next) && seen.insert(next) {
                reached.insert(stands_in(next));
                queue.push_back(next);
            }
        }
    }
    reached
}

/// The groups of built wire that no live wire or plan reaches, each as its
/// navigation cells with its planned wire, and the navigation cells of every
/// piece of wire that holds built wire outside the live network, planned
/// wire joining it to live wire included. `own_lines` is all built and
/// planned wire, `built` the built part, `live` the live part.
fn unjoined_groups(
    own_lines: &HashSet<IVec2>,
    built: &HashSet<IVec2>,
    live: &HashSet<IVec2>,
) -> (Vec<Vec<IVec2>>, HashSet<IVec2>) {
    if built.iter().all(|cell| live.contains(cell)) {
        return default();
    }
    let mut sorted = own_lines.iter().copied().collect::<Vec<_>>();
    sorted.sort_unstable_by_key(|cell| (cell.y, cell.x));
    let mut seen = HashSet::new();
    let mut groups = Vec::new();
    let mut needing = HashSet::new();
    for seed in sorted {
        if !seen.insert(seed) {
            continue;
        }
        let mut group = vec![seed];
        let mut next = 0;
        while let Some(&cell) = group.get(next) {
            next += 1;
            for step in EDGE_NEIGHBOURS {
                let neighbour = cell + step;
                if own_lines.contains(&neighbour) && seen.insert(neighbour) {
                    group.push(neighbour);
                }
            }
        }
        if group
            .iter()
            .any(|cell| built.contains(cell) && !live.contains(cell))
        {
            needing.extend(group.iter().copied());
        }
        if !group.iter().any(|cell| live.contains(cell))
            && group.iter().any(|cell| built.contains(cell))
        {
            groups.push(group);
        }
    }
    (groups, needing)
}

fn beside_live_ground(cell: IVec2, live_ground: &dyn Fn(IVec2) -> bool) -> bool {
    EDGE_NEIGHBOURS.iter().any(|step| live_ground(cell + *step))
}

/// Pending cells beside `live_ground` that the Grow rule could reach from
/// `start` if they were clear, by row then column, and the tree of
/// navigation cells explored from `start` when there was any such cell.
fn candidates(
    map: &CellMap,
    held: &PathRule,
    start: &[IVec2],
    pending: &[IVec2],
    live_ground: &dyn Fn(IVec2) -> bool,
) -> (Vec<IVec2>, Option<Explored>) {
    let wanted = pending
        .iter()
        .copied()
        .filter(|&cell| beside_live_ground(cell, live_ground))
        .collect::<HashSet<_>>();
    if wanted.is_empty() {
        return (Vec::new(), None);
    }
    let explored = explore(map, held, start, |_| false);
    let found = reachable_claims(map, &explored, start, &wanted);
    (found, Some(explored))
}

/// The cells of `wanted` that a free navigation cell in `explored`, or in
/// `start`, is beside and that a Filament could enter if they were clear, by
/// row then column.
fn reachable_claims(
    map: &CellMap,
    explored: &Explored,
    start: &[IVec2],
    wanted: &HashSet<IVec2>,
) -> Vec<IVec2> {
    let mut found = HashSet::new();
    for &cell in explored.cost.keys().chain(start) {
        for step in EDGE_NEIGHBOURS {
            let entry = cell + step;
            let claim = stands_in(entry);
            let into_claim = |inside: IVec2| inside == claim;
            if wanted.contains(&claim)
                && !found.contains(&claim)
                && map
                    .step_cost(
                        &PathRule {
                            new: &into_claim,
                            reuse: &into_claim,
                        },
                        entry,
                    )
                    .is_some()
            {
                found.insert(claim);
            }
        }
    }
    let mut found = found.into_iter().collect::<Vec<_>>();
    found.sort_unstable_by_key(|cell| (cell.y, cell.x));
    found
}

pub fn filament_planning_system(
    mut commands: Commands,
    inputs: FilamentPlanningInputs,
    (grid, time, tuning): (Res<ClaimGrid>, Res<Time<Fixed>>, Res<Tuning>),
    (reachability, mut automatic): (Option<Res<SwarmReachabilityMap>>, ResMut<AutomaticClaims>),
    ground: Option<Res<HeldGround>>,
    (mut growing_cells, mut pending_claims): (ResMut<GrowingCells>, ResMut<PendingClaims>),
    mut planning: SessionLocal<FilamentPlanning>,
) {
    let planning = planning.of_session();
    let now = time.elapsed();
    if planning
        .last_review
        .is_some_and(|last_review| now - last_review < REVIEW_PERIOD)
    {
        return;
    }
    planning.last_review = Some(now);
    let empty_ground = HeldGround::default();
    let ground = ground.as_deref().unwrap_or(&empty_ground);

    let swarm_of = |owner: Option<&OwnerSwarm>| {
        owner
            .and_then(|owner| inputs.swarms.get(owner.0).ok())
            .map(|(_, &id)| id)
    };
    let mut occupied = HashSet::new();
    let mut lines = HashMap::<SwarmId, Vec<Line>>::new();
    let mut ordered = inputs.structures.iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|(entity, ..)| inputs.ids.key(*entity));
    for (entity, transform, owner, plan, condition, filament) in ordered {
        let cells = footprint_cells(transform).collect::<Vec<_>>();
        occupied.extend(cells.iter().copied());
        let Some(swarm) = swarm_of(owner) else {
            continue;
        };
        match plan.map(|plan| plan.kind) {
            Some(PlannedKind::Filament) => {}
            Some(_) => continue,
            None if filament && condition.is_some_and(SupportCondition::is_operational) => {}
            None => continue,
        }
        let rejoin = plan.is_some_and(PlannedStructure::is_rejoin);
        lines.entry(swarm).or_default().push(Line {
            entity,
            rejoin,
            idle_rejoin: rejoin
                && plan.is_some_and(|plan| {
                    plan.active_worker().is_none() && !plan.construction_started()
                }),
            built: plan.is_none(),
            cells,
        });
    }
    let terrain = inputs
        .deposits
        .iter()
        .map(|(deposit, transform)| {
            Obstacle::deposit(transform.translation.truncate(), deposit.radius)
        })
        .chain(
            inputs
                .rocks
                .iter()
                .map(|(rock, transform)| rock.obstacle(transform)),
        )
        .collect::<Vec<_>>();
    if planning.terrain != terrain {
        planning.terrain.clone_from(&terrain);
        planning.terrain_clear.borrow_mut().clear();
    }
    // Counted at the first swarm that needs it.
    let idle_workers = OnceCell::new();
    // A cell another swarm holds is no longer refused to a swarm's Automatic
    // Claims: it has been held since.
    let lifted = grid
        .refusals()
        .filter(|&(swarm, cell)| ground.holder(cell).is_some_and(|holder| holder != swarm))
        .collect::<Vec<_>>();
    if !lifted.is_empty() {
        commands.queue(move |world: &mut World| {
            let mut grid = world.resource_mut::<ClaimGrid>();
            for (swarm, cell) in lifted {
                grid.lift_refusal(cell, swarm);
            }
        });
    }
    let mut swarms = inputs.swarms.iter().collect::<Vec<_>>();
    swarms.sort_unstable_by_key(|(_, id)| **id);
    // Plans made earlier in this review, of every swarm planned so far.
    let mut planned = HashSet::new();
    for (owner, &swarm) in swarms {
        // Idle Workers are counted for a swarm with no Growing Cell only.
        automatic.record_idle_workers(swarm, 0);
        let Some(lines) = lines.get(&swarm) else {
            GrowingCells::publish(&mut growing_cells, swarm, Vec::new());
            PendingClaims::publish(&mut pending_claims, swarm, UngrownClaims::default());
            continue;
        };
        // The Automatic Claims this review has made, which the grid takes at
        // the end of the tick's systems: they count as claims below, so that a
        // cell claimed in a review is planned for in that review.
        let automatic_claims = RefCell::new(Vec::<IVec2>::new());
        let claimed = |cell: IVec2| {
            automatic_claims.borrow().contains(&cell)
                || grid
                    .cell(cell)
                    .is_some_and(|claims| claims.is_claimed_by(swarm))
        };
        // The claims this review makes come after every claim on the grid,
        // in the order they were chosen.
        let claim_order = |cell: IVec2| {
            let made = automatic_claims.borrow();
            let chosen = made.iter().position(|&made| made == cell);
            (
                grid.claim_order(swarm, cell)
                    .or_else(|| chosen.map(|index| u64::MAX - (made.len() - index) as u64))
                    .unwrap_or(u64::MAX),
                cell.y,
                cell.x,
            )
        };
        let held_by_other = |cell| ground.holder(cell).is_some_and(|holder| holder != swarm);
        let claimed_and_held = |cell| claimed(cell) && ground.is_held_by(cell, swarm);
        let reusable = |cell| claimed(cell) && !held_by_other(cell);
        let mut map = CellMap {
            occupied: &occupied,
            planned: std::mem::take(&mut planned),
            own_lines: lines
                .iter()
                .flat_map(|line| line.cells.iter().copied())
                .collect(),
            terrain: &terrain,
            terrain_clear: &planning.terrain_clear,
        };
        let live_start = lines
            .iter()
            .filter(|line| line.built && ground.is_live(line.entity))
            .flat_map(|line| line.cells.iter().copied())
            .collect::<Vec<_>>();
        let held_rule = PathRule {
            new: &claimed_and_held,
            reuse: &claimed_and_held,
        };

        let live_ground = |cell| ground.is_live_ground(cell, swarm);
        let pending = super::claims::pending_cells(&grid, ground, swarm);
        let (mut candidates, explored) =
            candidates(&map, &held_rule, &live_start, &pending, &live_ground);
        let explored = explored.map_or_else(OnceCell::new, OnceCell::from);
        let held_tree =
            || explored.get_or_init(|| explore(&map, &held_rule, &live_start, |_| false));
        let live_cells = ground
            .held_cells(swarm)
            .into_iter()
            .filter_map(|(cell, cut_off)| (!cut_off).then_some(cell))
            .collect::<Vec<_>>();
        let live_wire = live_start.iter().copied().collect::<HashSet<_>>();
        // The controller's other pending claims wait if wire can come to them
        // through the swarm's own cells, and are blocked if not. The search
        // goes on from the tree already explored, through the pending claims
        // that own cells join to live ground, and is spared where those are
        // none of the ones in question. A swarm without live ground has nothing
        // to reach a claim from.
        let ungrown = pending
            .iter()
            .copied()
            .filter(|cell| {
                !live_cells.is_empty()
                    && grid.claim_class(swarm, *cell) == Some(ClaimClass::Controller)
                    && !held_by_other(*cell)
                    && !candidates.contains(cell)
            })
            .collect::<Vec<_>>();
        let joined = if ungrown.is_empty() {
            HashSet::new()
        } else {
            joined_cells(&live_cells, &reusable)
        };
        let wire_reach = || {
            let mut reach = Reach::new(held_tree(), &live_wire);
            let on_the_way = pending.iter().copied().filter(|cell| joined.contains(cell));
            reach.extend(&map, &reusable, on_the_way);
            reach
        };
        let reach = ungrown
            .iter()
            .any(|cell| joined.contains(cell))
            .then(wire_reach);
        let (waiting, blocked) = ungrown
            .into_iter()
            .partition::<Vec<_>, _>(|&cell| reach.as_ref().is_some_and(|reach| reach.enters(cell)));
        if blocked.is_empty() {
            planning.way_searches.remove(&swarm);
        }
        // With no Growing Cell, an Automatic Claim for each idle Worker. A
        // claim that a free navigation cell reaches is a candidate, which
        // the tree already explored shows.
        if candidates.iter().all(|&cell| held_by_other(cell)) {
            let idle = idle_workers
                .get_or_init(|| inputs.idle_workers())
                .get(&swarm)
                .copied()
                .unwrap_or_default();
            automatic.record_idle_workers(swarm, idle);
            let reaches = |cell: IVec2| {
                reachability
                    .as_deref()
                    .is_none_or(|map| map.contains(swarm, cell, &grid))
            };
            let clear = |cell: IVec2| {
                grid.in_bounds(cell)
                    && ground.holder(cell).is_none()
                    && !claimed(cell)
                    && reaches(cell)
            };
            let released_and_held =
                |cell| grid.is_refused(cell, swarm) && ground.is_held_by(cell, swarm);
            let claimable = |cell: IVec2| !grid.is_refused(cell, swarm) && clear(cell);
            // First the next cell on the way to each of the controller's
            // blocked claims, nearest claim first, then the cells the swarm
            // chooses for itself. Each claim counts for the next.
            let search_is_due = idle > 0
                && !blocked.is_empty()
                && planning.way_searches.get(&swarm).is_none_or(|search| {
                    !search.still_holds(now, grid.revision_of(swarm), &blocked)
                });
            if search_is_due {
                let ways = open_ways(
                    &map,
                    reach.unwrap_or_else(wire_reach),
                    &blocked,
                    WayGround {
                        own: &reusable,
                        free: &claimable,
                        free_or_released: &|cell| clear(cell) || released_and_held(cell),
                    },
                    &|cell| beside_live_ground(cell, &live_ground),
                    idle as usize,
                );
                *automatic_claims.borrow_mut() = ways.claims;
                let search = WaySearch {
                    at: now,
                    revision: grid.revision_of(swarm),
                    blocked: blocked.clone(),
                    closed: ways.closed,
                };
                planning.way_searches.insert(swarm, search);
            }
            let for_itself = choose_claims(
                idle - automatic_claims.borrow().len() as u32,
                &live_cells,
                |cell| claimed(cell) || !grid.in_bounds(cell) || !reaches(cell),
                claimable,
            );
            automatic_claims.borrow_mut().extend(for_itself);
            let chosen = automatic_claims.borrow().clone();
            if !chosen.is_empty() {
                let wanted = chosen
                    .iter()
                    .copied()
                    .filter(|&cell| beside_live_ground(cell, &live_ground))
                    .collect::<HashSet<_>>();
                if !wanted.is_empty() {
                    candidates.extend(reachable_claims(&map, held_tree(), &live_start, &wanted));
                    candidates.sort_unstable_by_key(|cell| (cell.y, cell.x));
                }
            }
        }
        let search = planning.way_searches.get(&swarm);
        PendingClaims::publish(
            &mut pending_claims,
            swarm,
            UngrownClaims {
                waiting,
                blocked: blocked
                    .into_iter()
                    .map(|cell| BlockedClaim {
                        cell,
                        reason: search
                            .and_then(|search| search.closed.get(&cell).copied())
                            .unwrap_or(BlockedReason::NoWay),
                    })
                    .collect(),
            },
        );
        // Every candidate no other swarm holds grows at once.
        let growing = candidates
            .iter()
            .copied()
            .filter(|&cell| !held_by_other(cell))
            .collect::<Vec<_>>();
        GrowingCells::publish(&mut growing_cells, swarm, growing.clone());

        // Rejoin: wire cut off from the live network that stands in or beside
        // live ground is joined to it.
        let built_cells = lines
            .iter()
            .filter(|line| line.built)
            .flat_map(|line| line.cells.iter().copied())
            .collect::<HashSet<_>>();
        // A Rejoin plan whose group no longer needs it, because it joined by
        // another route or its wire is gone, is cancelled unless Workers have
        // begun it.
        let (_, needing) = unjoined_groups(&map.own_lines, &built_cells, &live_wire);
        for line in lines.iter().filter(|line| line.idle_rejoin) {
            if !line.cells.iter().any(|cell| needing.contains(cell)) {
                commands.entity(line.entity).despawn();
                for cell in &line.cells {
                    map.own_lines.remove(cell);
                }
            }
        }
        let (groups, _) = unjoined_groups(&map.own_lines, &built_cells, &live_wire);
        // Rejoin paths end at live wire, or at the Rejoin paths planned to
        // join it.
        let mut joined = live_wire;
        joined.extend(
            lines
                .iter()
                .filter(|line| line.rejoin)
                .flat_map(|line| line.cells.iter().copied())
                .filter(|cell| map.own_lines.contains(cell)),
        );
        for group in groups {
            let near_live_ground =
                group
                    .iter()
                    .filter(|cell| built_cells.contains(*cell))
                    .any(|&cell| {
                        let claim = stands_in(cell);
                        live_ground(claim)
                            || EDGE_NEIGHBOURS
                                .iter()
                                .any(|step| live_ground(claim + *step))
                    });
            if !near_live_ground {
                continue;
            }
            let Some(path) = line_path(&map, &held_rule, &group, &joined) else {
                continue;
            };
            joined.extend(group);
            for cell in path {
                joined.insert(cell);
                if map.plan_line(cell) {
                    spawn_line_plan(&mut commands, owner, cell, true, &tuning);
                }
            }
        }

        if !growing.is_empty() {
            let growing_set = growing.iter().copied().collect::<HashSet<_>>();
            let grow = |cell| {
                claimed(cell) && (ground.is_held_by(cell, swarm) || growing_set.contains(&cell))
            };
            let rule = PathRule {
                new: &grow,
                reuse: &reusable,
            };
            let mut reached = reached_cells(&map, &live_start);
            let mut order = growing;
            // A growing cell the swarm's own lines already reach needs nothing.
            order.retain(|cell| !reached.contains(cell));
            order.sort_unstable_by_key(|&cell| claim_order(cell));
            // One shortest-path tree serves every growing cell, so their paths
            // share its branches and no navigation cell is planned twice.
            let explored =
                (!order.is_empty()).then(|| explore(&map, &rule, &live_start, |_| false));
            for cell in order {
                if reached.contains(&cell) {
                    continue;
                }
                let aim = nav_cell_center(growth_point(cell, swarm));
                let Some(target) = explored
                    .as_ref()
                    .and_then(|tree| grow_target(tree, cell, aim))
                else {
                    continue;
                };
                for line in explored.as_ref().unwrap().path_to(target) {
                    reached.insert(stands_in(line));
                    if map.plan_line(line) {
                        spawn_line_plan(&mut commands, owner, line, false, &tuning);
                    }
                }
            }
        }

        planned = map.planned;
        let automatic_claims = automatic_claims.into_inner();
        if !automatic_claims.is_empty() {
            automatic.record_made(swarm, automatic_claims.len() as u32);
            commands.queue(move |world: &mut World| {
                let mut grid = world.resource_mut::<ClaimGrid>();
                for cell in automatic_claims {
                    grid.claim_as(cell, swarm, ClaimClass::Automatic);
                }
            });
        }
    }
}

fn spawn_line_plan(
    commands: &mut Commands,
    owner: Entity,
    cell: IVec2,
    rejoin: bool,
    tuning: &Tuning,
) {
    let transform =
        PlannedKind::Filament.footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z));
    let plan = PlannedStructure::with_tuning(
        PlannedKind::Filament,
        world_to_cell(nav_cell_center(cell)),
        tuning,
    );
    commands.spawn((
        if rejoin { plan.for_rejoin() } else { plan },
        OwnerSwarm(owner),
        transform,
        Visibility::default(),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_with<'a>(occupied: &'a HashSet<IVec2>, lines: &[IVec2]) -> CellMap<'a> {
        CellMap {
            occupied,
            planned: HashSet::new(),
            own_lines: lines.iter().copied().collect(),
            terrain: &[],
            terrain_clear: Box::leak(Box::default()),
        }
    }

    fn home(cell: IVec2) -> bool {
        cell == IVec2::ZERO
    }

    const HOME: PathRule = PathRule {
        new: &home,
        reuse: &home,
    };

    #[test]
    fn a_line_path_reuses_existing_lines_for_free() {
        let occupied = [IVec2::new(0, 0), IVec2::new(6, 0), IVec2::new(2, 0)]
            .into_iter()
            .collect::<HashSet<_>>();
        let map = map_with(&occupied, &[IVec2::new(2, 0)]);
        let goal = [IVec2::new(6, 0)].into_iter().collect();
        let path = line_path(&map, &HOME, &[IVec2::new(0, 0)], &goal).unwrap();
        assert_eq!(path.first(), Some(&IVec2::new(1, 0)));
        assert_eq!(path.last(), Some(&IVec2::new(5, 0)));
        assert!(
            path.contains(&IVec2::new(2, 0)),
            "the existing line is on the way"
        );
        assert_eq!(path.len(), 5);
    }

    #[test]
    fn a_path_may_reuse_planned_wire_only_in_cells_its_rule_allows() {
        // Planned wire fills the claim cell east of ZERO, which the swarm
        // does not hold: a rule that asks held ground for reused steps as for
        // new ones finds no way across, one that only asks for a claim does.
        let occupied = HashSet::new();
        let across = (7..=9).map(|x| IVec2::new(x, 0)).collect::<Vec<_>>();
        let map = map_with(&occupied, &across);
        let goal = [IVec2::new(10, 0)].into_iter().collect();
        let start = [IVec2::new(6, 0)];
        assert!(line_path(&map, &HOME, &start, &goal).is_none());
        let claimed = |cell: IVec2| cell.x <= 1;
        let loose = PathRule {
            new: &home,
            reuse: &claimed,
        };
        assert!(line_path(&map, &loose, &start, &goal).is_some());
    }

    #[test]
    fn no_line_path_leaves_the_cells_its_rule_allows() {
        let occupied = HashSet::new();
        let map = map_with(&occupied, &[]);
        let goal = [IVec2::new(9, 0)].into_iter().collect();
        assert!(line_path(&map, &HOME, &[IVec2::new(0, 0)], &goal).is_none());
    }

    #[test]
    fn a_filament_needs_only_the_cell_it_stands_in() {
        // Navigation cell (7, 2) straddles claim cells (0, 0) and (1, 0) and
        // stands in (1, 0).
        let cell = IVec2::new(7, 2);
        let occupied = HashSet::new();
        let map = map_with(&occupied, &[]);
        assert_eq!(map.step_cost(&HOME, cell), None);
        let east = |cell: IVec2| cell == IVec2::X;
        let rule = PathRule {
            new: &east,
            reuse: &east,
        };
        assert_eq!(map.step_cost(&rule, cell), Some(1));
    }

    #[test]
    fn growth_points_lie_inside_their_cells_edge_and_vary_from_cell_to_cell() {
        let mut offsets = HashSet::new();
        let mut centred = 0;
        let mut by_swarm = 0;
        for y in -10..10 {
            for x in -10..10 {
                let cell = IVec2::new(x, y);
                let point = growth_point(cell, SwarmId::PLAYER);
                assert_eq!(point, growth_point(cell, SwarmId::PLAYER));
                assert_eq!(stands_in(point), cell);
                assert!(
                    EDGE_NEIGHBOURS
                        .iter()
                        .all(|step| stands_in(point + *step) == cell),
                    "{cell}: {point} is one navigation cell inside the edge"
                );
                let first =
                    (get_world_from_zone(cell) - Vec2::splat(ZONE_BLOCK_SIZE / 2.0)) / CELL_WIDTH;
                offsets.insert(point - first.ceil().as_ivec2());
                if nav_cell_center(point).distance(get_world_from_zone(cell)) < CELL_WIDTH {
                    centred += 1;
                }
                if growth_point(cell, SwarmId(1)) != point {
                    by_swarm += 1;
                }
            }
        }
        assert!(offsets.len() >= 20, "{} places in a cell", offsets.len());
        assert!(centred < 100, "{centred} of 400 at the centre");
        assert!(by_swarm > 300, "{by_swarm} of 400 differ by swarm");
    }

    #[test]
    fn a_growth_point_on_rock_falls_back_to_the_nearest_free_reachable_navigation_cell() {
        let cell = IVec2::X;
        let point = growth_point(cell, SwarmId::PLAYER);
        let into = |intent: IVec2| intent == IVec2::ZERO || intent == cell;
        let rule = PathRule {
            new: &into,
            reuse: &into,
        };
        let occupied = HashSet::new();
        let rock = [Obstacle::Rectangle {
            center: nav_cell_center(point),
            half: Vec2::splat(CELL_WIDTH / 4.0),
        }];
        let mut map = map_with(&occupied, &[]);
        map.terrain = &rock;
        let explored = explore(&map, &rule, &[IVec2::new(5, 3)], |_| false);
        assert!(
            !explored.cost.contains_key(&point),
            "rock is not open ground"
        );
        assert_eq!(
            grow_target(&explored, cell, nav_cell_center(point)),
            Some(point + IVec2::NEG_Y),
            "the nearest free navigation cell, ties by lower row"
        );
    }

    #[test]
    fn a_path_to_a_cells_centre_ends_on_the_free_cell_nearest_it() {
        let objective = IVec2::X;
        let into = |cell: IVec2| cell == IVec2::ZERO || cell == objective;
        let rule = PathRule {
            new: &into,
            reuse: &into,
        };
        // The cell nearest the centre (768, 256) is (10, 3); block it. The
        // next nearest is (11, 3).
        let occupied = [IVec2::new(10, 3)].into_iter().collect();
        let map = map_with(&occupied, &[]);
        let path = centre_path(&map, &rule, &[IVec2::new(5, 3)], objective).unwrap();
        assert_eq!(path.last(), Some(&IVec2::new(11, 3)), "{path:?}");
        assert_eq!(path.len(), 8, "the cheapest path around the blocked cell");
        assert!(path.iter().all(|cell| into(stands_in(*cell))));
    }
}
