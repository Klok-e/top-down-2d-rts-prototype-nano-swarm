//! Plan Filaments and Power Stations: grow each swarm's ground into its
//! growing cells, keep its Filaments joined to its Root, and power its
//! Production Facilities.
//!
//! Planning sees built and planned structures together, so a member whose
//! planned path or station is under construction is not planned for again.
//! Paths are the cheapest four-connected paths of free navigation cells, with
//! the swarm's own Filaments free to reuse; a path's new Filaments are planned
//! all at once. Each review, per swarm:
//!
//! - the Objective is kept while it is a candidate, or chosen among the
//!   swarm's contested candidates; every candidate no other swarm holds is a
//!   growing cell;
//! - **Rejoin:** every connected group of its Filaments, Power Stations and
//!   Production Facilities outside its Root's Power Network gets a path to it,
//!   with new Filaments only in cells the swarm claims and holds;
//! - a group with a Production Facility on live ground and no station, that no
//!   path can join, gets a Power Station on the free Build cell beside it
//!   nearest its center;
//! - **Grow:** into each growing cell, nearest the Root first, the swarm plans
//!   the path from its live Filaments or its Root to the cell's growth point,
//!   or failing that the reachable navigation cell in it nearest that point,
//!   with new Filaments only in claimed cells it holds or is growing into.
//!   All paths come from one shortest-path tree, so they share its branches,
//!   and a growing cell its own Filaments already reach costs nothing;
//! - a network that reached station capacity and then could not pay for a
//!   member within `power_shortfall_ticks` gets another Power Station on the
//!   free Build cell beside it nearest the swarm's Stockpiles.
//!
//! A swarm plans no Filament in a cell another swarm holds, and has at most
//! one unfinished Power Station plan. Swarms are planned in id order and each
//! plan of the review, Power Station or Filament, is occupied ground for every
//! plan made after it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    ai::get_world_from_zone,
    intent::{IntentGrid, IntentKind},
    navigation::{AccessStatus, CELL_WIDTH, Obstacle},
    resources::{ResourceDeposit, Stockpile},
    structure_sprites::StructureSprites,
    terrain::RockFormation,
    tuning::{Tuning, elapsed_fixed_ticks},
};

use super::{
    Filament, HeldGround, Nanobot, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure,
    PowerNetworks, PowerShortfalls, PowerStation, ProductionFacility, Root, Structure,
    SupportCondition, Swarm, SwarmId, SwarmMember, Waves,
    claims::{
        DefendersByCell, GrowingCells, Objective, Objectives, choose_objective, is_contested,
        muster_cell, nearest_root, weighed_defenders,
    },
    components::Health,
    construction_access::ConstructionAccess,
    gather::world_to_cell,
    placement::footprint_covered_by,
    planned_visual_components,
    power::{EDGE_NEIGHBOURS, connect, footprint_cells, nav_cell_center, shortfall_window},
};

const REVIEW_PERIOD: Duration = Duration::from_millis(100);

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct PowerPlanningInputs<'w, 's> {
    structure_sprites: Res<'w, StructureSprites>,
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
            (
                Has<ProductionFacility>,
                Has<PowerStation>,
                Has<Filament>,
                Has<Root>,
            ),
        ),
        Or<(
            With<PlannedStructure>,
            With<Structure>,
            With<Stockpile>,
            With<ProductionFacility>,
            With<PowerStation>,
            With<Filament>,
        )>,
    >,
    stockpiles: Query<'w, 's, (&'static Transform, &'static OwnerSwarm), With<Stockpile>>,
    deposits: Query<'w, 's, (&'static ResourceDeposit, &'static Transform)>,
    rocks: Query<'w, 's, (&'static RockFormation, &'static Transform)>,
    defenders: Query<
        'w,
        's,
        (
            &'static Transform,
            &'static SwarmMember,
            &'static NanobotType,
            &'static Health,
        ),
        With<Nanobot>,
    >,
}

#[derive(Default)]
pub struct PowerPlanning {
    last_review: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeRole {
    /// A Production Facility.
    Consumer,
    Station,
    Line,
}

struct Node {
    entity: Entity,
    role: NodeRole,
    /// Built, not planned.
    built: bool,
    root: bool,
    cells: Vec<IVec2>,
    center: Vec2,
    half: Vec2,
}

/// The Intent Grid cell a navigation cell stands in.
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
}

/// The Intent Grid cells a path of Filaments may use.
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
        self.terrain.iter().all(|obstacle| {
            !obstacle.overlaps_rectangle(nav_cell_center(cell), Vec2::splat(CELL_WIDTH / 2.0), 0.0)
        })
    }

    /// The share of Intent Grid cell `cell`'s navigation cells clear of
    /// terrain: the room a Reserve has to gather in it.
    fn room(&self, cell: IVec2) -> f32 {
        let lower = (cell.as_vec2() * ZONE_BLOCK_SIZE / CELL_WIDTH)
            .floor()
            .as_ivec2();
        let upper = ((cell + IVec2::ONE).as_vec2() * ZONE_BLOCK_SIZE / CELL_WIDTH)
            .ceil()
            .as_ivec2();
        let (mut clear, mut all) = (0_u32, 0_u32);
        for y in lower.y..upper.y {
            for x in lower.x..upper.x {
                let nav = IVec2::new(x, y);
                if stands_in(nav) == cell {
                    all += 1;
                    clear += u32::from(self.clear_of_terrain(nav));
                }
            }
        }
        clear as f32 / all.max(1) as f32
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
        if self.own_lines.contains(&cell) {
            (rule.reuse)(intent_cell).then_some(0)
        } else if (rule.new)(intent_cell) && self.open(cell) {
            Some(1)
        } else {
            None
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

/// The navigation cell in which `swarm`'s Grow path into `cell` ends while it
/// is free and reachable: one of the cell's navigation cells at least one
/// navigation cell inside its edge, picked by a fixed hash of the cell and
/// the swarm, so each cell's wire ends somewhere of its own.
pub fn growth_point(cell: IVec2, swarm: SwarmId) -> IVec2 {
    let low = (cell.as_vec2() * ZONE_BLOCK_SIZE / CELL_WIDTH)
        .floor()
        .as_ivec2()
        - IVec2::ONE;
    let high = ((cell + IVec2::ONE).as_vec2() * ZONE_BLOCK_SIZE / CELL_WIDTH)
        .ceil()
        .as_ivec2();
    let inside = (low.y..=high.y)
        .flat_map(|y| (low.x..=high.x).map(move |x| IVec2::new(x, y)))
        .filter(|nav| stands_in(*nav) == cell)
        .collect::<Vec<_>>();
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
/// cheapest paths from the Root's footprint `root` into the centre of `link`,
/// then from there into the centre of `deposit`, around `occupied` cells and
/// `terrain`. `None` when either step finds no path.
pub(crate) fn starting_filaments(
    occupied: &HashSet<IVec2>,
    terrain: &[Obstacle],
    root: &[IVec2],
    [home, link, deposit]: [IVec2; 3],
) -> Option<Vec<IVec2>> {
    let mut map = CellMap {
        occupied,
        planned: HashSet::new(),
        own_lines: HashSet::new(),
        terrain,
    };
    let into_link = |cell| cell == home || cell == link;
    let rule = PathRule {
        new: &into_link,
        reuse: &into_link,
    };
    let mut filaments = centre_path(&map, &rule, root, link)?;
    map.own_lines.extend(filaments.iter().copied());
    let into_deposit = |cell| into_link(cell) || cell == deposit;
    let rule = PathRule {
        new: &into_deposit,
        reuse: &into_deposit,
    };
    let start = root.iter().chain(&filaments).copied().collect::<Vec<_>>();
    let onward = centre_path(&map, &rule, &start, deposit)?;
    filaments.extend(
        onward
            .into_iter()
            .filter(|cell| !map.own_lines.contains(cell)),
    );
    Some(filaments)
}

/// The Intent Grid cells in which the swarm's own built or planned Filaments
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

/// Pending cells beside `live_ground` that the Grow rule could reach from
/// `start` if they were clear, by row then column.
fn candidates(
    map: &CellMap,
    held: &PathRule,
    start: &[IVec2],
    pending: &[IVec2],
    live_ground: &dyn Fn(IVec2) -> bool,
) -> Vec<IVec2> {
    let beside_live_ground = pending
        .iter()
        .copied()
        .filter(|cell| {
            EDGE_NEIGHBOURS
                .iter()
                .any(|step| live_ground(*cell + *step))
        })
        .collect::<HashSet<_>>();
    if beside_live_ground.is_empty() {
        return Vec::new();
    }
    let explored = explore(map, held, start, |_| false);
    let mut found = HashSet::new();
    for &cell in explored.cost.keys().chain(start) {
        for step in EDGE_NEIGHBOURS {
            let entry = cell + step;
            let claim = stands_in(entry);
            let into_claim = |inside: IVec2| inside == claim;
            if beside_live_ground.contains(&claim)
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

/// Free Build cells edge-adjacent to `cells`, nearest `target` first, then in
/// stable (y, x) order.
fn station_sites(
    map: &CellMap,
    build: &dyn Fn(IVec2) -> bool,
    cells: &[IVec2],
    target: Vec2,
) -> Vec<IVec2> {
    let own: HashSet<IVec2> = cells.iter().copied().collect();
    let mut sites = cells
        .iter()
        .flat_map(|cell| EDGE_NEIGHBOURS.iter().map(move |step| *cell + *step))
        .filter(|cell| !own.contains(cell) && map.open(*cell) && build(*cell))
        .collect::<Vec<_>>();
    sites.sort_unstable_by(|a, b| {
        nav_cell_center(*a)
            .distance_squared(target)
            .total_cmp(&nav_cell_center(*b).distance_squared(target))
            .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
    });
    sites.dedup();
    sites
}

#[allow(clippy::too_many_arguments)]
pub fn power_auto_creation_system(
    mut commands: Commands,
    access: ConstructionAccess,
    inputs: PowerPlanningInputs,
    (grid, time, tuning): (Res<IntentGrid>, Res<Time<Fixed>>, Res<Tuning>),
    (ground, waves): (Option<Res<HeldGround>>, Option<Res<Waves>>),
    (mut objectives, mut growing_cells): (Option<ResMut<Objectives>>, Option<ResMut<GrowingCells>>),
    networks: Option<Res<PowerNetworks>>,
    mut shortfalls: Option<ResMut<PowerShortfalls>>,
    mut planning: Local<PowerPlanning>,
) {
    let now = time.elapsed();
    if let Some(last_review) = planning.last_review {
        if now < last_review {
            *planning = PowerPlanning::default();
        } else if now - last_review < REVIEW_PERIOD {
            return;
        }
    }
    planning.last_review = Some(now);
    // Without held ground a site is admitted, as in every other rule of it.
    let simulated = ground.is_some();
    let empty_ground = HeldGround::default();
    let ground = ground.as_deref().unwrap_or(&empty_ground);

    let swarm_of = |owner: Option<&OwnerSwarm>| {
        owner
            .and_then(|owner| inputs.swarms.get(owner.0).ok())
            .map(|(_, &id)| id)
    };
    let mut occupied = HashSet::new();
    let mut nodes = HashMap::<SwarmId, Vec<Node>>::new();
    let mut station_plans = HashSet::<SwarmId>::new();
    let mut ordered = inputs.structures.iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    for (entity, transform, owner, plan, condition, (facility, station, line, root)) in ordered {
        let cells = footprint_cells(transform).collect::<Vec<_>>();
        occupied.extend(cells.iter().copied());
        let Some(swarm) = swarm_of(owner) else {
            continue;
        };
        let role = match plan.map(|plan| plan.kind) {
            Some(PlannedKind::ProductionFacility) => NodeRole::Consumer,
            Some(PlannedKind::PowerStation) => {
                station_plans.insert(swarm);
                NodeRole::Station
            }
            Some(PlannedKind::Filament) => NodeRole::Line,
            Some(_) => continue,
            None if !condition.is_some_and(SupportCondition::is_operational) => continue,
            None if station => NodeRole::Station,
            None if line => NodeRole::Line,
            None if facility => NodeRole::Consumer,
            None => continue,
        };
        let Obstacle::Rectangle { center, half } = Obstacle::structure(transform) else {
            unreachable!("structures are rectangles")
        };
        nodes.entry(swarm).or_default().push(Node {
            entity,
            role,
            built: plan.is_none(),
            root,
            cells,
            center,
            half,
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
    let recent_shortfalls = shortfalls
        .as_deref()
        .zip(networks.as_deref())
        .map(|(shortfalls, networks)| shortfalls.recent(networks, now, shortfall_window(&tuning)))
        .unwrap_or_default();
    // Living Defenders by the cell they stand in and their swarm.
    let mut defended = DefendersByCell::new();
    for (transform, member, ..) in inputs
        .defenders
        .iter()
        .filter(|(_, _, kind, health)| **kind == NanobotType::Defender && health.current > 0)
    {
        *defended
            .entry((world_to_cell(transform.translation.truncate()), member.0))
            .or_default() += 1;
    }

    let mut swarms = inputs.swarms.iter().collect::<Vec<_>>();
    swarms.sort_unstable_by_key(|(_, id)| **id);
    let mut layout = None;
    // Plans made earlier in this review, of every swarm planned so far.
    let mut planned = HashSet::new();
    for (owner, &swarm) in swarms {
        let Some(nodes) = nodes.get(&swarm) else {
            if let Some(objectives) = objectives.as_deref_mut() {
                objectives.set(swarm, None);
            }
            if let Some(growing_cells) = growing_cells.as_deref_mut() {
                growing_cells.set(swarm, Vec::new());
            }
            continue;
        };
        let owned = |cell: IVec2, kind| {
            grid.cell(cell)
                .is_some_and(|paint| paint.has_owned(kind, swarm))
        };
        let claimed = |cell| owned(cell, IntentKind::Defend);
        let held_by_other = |cell| ground.holder(cell).is_some_and(|holder| holder != swarm);
        let claimed_and_held = |cell| claimed(cell) && ground.is_held_by(cell, swarm);
        let reusable = |cell| claimed(cell) && !held_by_other(cell);
        let build = |cell: IVec2| {
            footprint_covered_by(
                nav_cell_center(cell),
                Vec2::splat(CELL_WIDTH / 2.0),
                |zone| owned(zone, IntentKind::Build),
            )
        };
        let shapes = nodes
            .iter()
            .map(|node| (swarm, node.cells.clone()))
            .collect::<Vec<_>>();
        let (components, count) = connect(&shapes);
        let mut groups = vec![Vec::new(); count];
        for (node, &component) in nodes.iter().zip(&components) {
            groups[component].push(node);
        }
        let root = nodes
            .iter()
            .zip(&components)
            .find(|(node, _)| node.root && node.built);
        let root_group = root.map(|(_, &component)| component);
        let root_cells = root_group
            .map(|component| {
                groups[component]
                    .iter()
                    .flat_map(|node| node.cells.iter().copied())
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();
        let mut map = CellMap {
            occupied: &occupied,
            planned: std::mem::take(&mut planned),
            own_lines: nodes
                .iter()
                .filter(|node| node.role == NodeRole::Line)
                .flat_map(|node| node.cells.iter().copied())
                .collect(),
            terrain: &terrain,
        };
        // Grow starts from the Root and the live Filaments.
        let live_start = nodes
            .iter()
            .filter(|node| {
                node.built
                    && (node.root || node.role == NodeRole::Line && ground.is_live(node.entity))
            })
            .flat_map(|node| node.cells.iter().copied())
            .collect::<Vec<_>>();
        let held_rule = PathRule {
            new: &claimed_and_held,
            reuse: &reusable,
        };

        let live_ground = |cell| ground.is_live_ground(cell, swarm);
        let contested = |cell| is_contested(&defended, ground, swarm, cell);
        let tick = elapsed_fixed_ticks(&time);
        let barred = |cell| {
            waves
                .as_deref()
                .is_some_and(|waves| waves.is_barred(swarm, cell, tick))
        };
        let candidates = if root.is_some() {
            let pending = super::claims::pending_cells(&grid, ground, swarm);
            candidates(&map, &held_rule, &live_start, &pending, &live_ground)
        } else {
            Vec::new()
        };
        let objective = root.and_then(|(root, _)| {
            let current = objectives
                .as_deref()
                .and_then(|objectives| objectives.get(swarm));
            // A new Objective is a contested candidate; one already chosen
            // stays while it is a candidate, contested or clear. A cell a
            // broken Wave left is barred from being the Objective only.
            let eligible = candidates
                .iter()
                .copied()
                .filter(|&cell| {
                    !barred(cell)
                        && (contested(cell) || current.is_some_and(|current| current.cell == cell))
                })
                .collect::<Vec<_>>();
            // A Wave that has set out commits the swarm to its Objective.
            let committed = current.filter(|current| {
                waves
                    .as_deref()
                    .and_then(|waves| waves.out(swarm))
                    .is_some_and(|wave| wave.objective == current.cell)
            });
            let cell = match committed {
                // Erasing the claim under a Wave keeps the cell the Objective
                // until it is clear.
                Some(current) if !claimed(current.cell) && contested(current.cell) => current.cell,
                _ => choose_objective(
                    current.map(|current| current.cell),
                    &eligible,
                    |cell| ground.was_lost_by(cell, swarm),
                    root.center,
                    committed.is_some(),
                )?,
            };
            let muster =
                muster_cell(cell, live_ground, |cell| map.room(cell), root.center).or(committed
                    .filter(|current| current.cell == cell)
                    .map(|current| current.muster))?;
            Some((cell, muster))
        });
        if let Some(objectives) = objectives.as_deref_mut() {
            objectives.set(
                swarm,
                objective.map(|(cell, muster)| Objective {
                    cell,
                    contested: contested(cell),
                    hostile_defenders: weighed_defenders(&defended, swarm, cell),
                    muster,
                }),
            );
        }
        // Every candidate no other swarm holds grows at once.
        let growing = candidates
            .iter()
            .copied()
            .filter(|&cell| !held_by_other(cell))
            .collect::<Vec<_>>();
        if let Some(growing_cells) = growing_cells.as_deref_mut() {
            growing_cells.set(swarm, growing.clone());
        }

        let mut station_planned = station_plans.contains(&swarm);
        for (component, group) in groups.iter().enumerate() {
            if Some(component) == root_group {
                continue;
            }
            let cells = group
                .iter()
                .flat_map(|node| node.cells.iter().copied())
                .collect::<Vec<_>>();
            if !root_cells.is_empty()
                && let Some(path) = line_path(&map, &held_rule, &cells, &root_cells)
            {
                for cell in path {
                    if map.plan_line(cell) {
                        spawn_line_plan(&mut commands, owner, cell, &tuning);
                    }
                }
                continue;
            }
            if station_planned || group.iter().any(|node| node.role == NodeRole::Station) {
                continue;
            }
            let Some(consumer) = group.iter().find(|node| {
                node.role == NodeRole::Consumer
                    && footprint_covered_by(node.center, node.half, |cell| {
                        ground.is_live_ground(cell, swarm)
                    })
            }) else {
                continue;
            };
            let mut sites = station_sites(&map, &build, &cells, consumer.center);
            sites.retain(|&cell| station_on_live_ground(ground, simulated, swarm, cell));
            let layout = layout.get_or_insert_with(|| access.snapshot());
            match first_accepted(&access, layout, &grid, swarm, &sites) {
                SiteChoice::Accepted(cell) => {
                    station_planned = true;
                    spawn_station_plan(
                        &mut commands,
                        &inputs,
                        &mut map,
                        owner,
                        cell,
                        &tuning,
                        layout,
                        swarm,
                    );
                }
                // The best site is still being checked; later members wait.
                SiteChoice::Pending => station_planned = true,
                SiteChoice::None => {}
            }
        }

        if let Some((root, _)) = root {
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
            order.sort_by(nearest_root(root.center));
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
                        spawn_line_plan(&mut commands, owner, line, &tuning);
                    }
                }
            }
        }

        // Only a shortfall after reaching capacity calls for another station.
        if let (false, Some(networks)) = (station_planned, networks.as_deref()) {
            let mut tried = HashSet::new();
            let stockpiles = inputs
                .stockpiles
                .iter()
                .filter(|(_, stockpile_owner)| stockpile_owner.0 == owner)
                .map(|(transform, _)| transform.translation.truncate())
                .collect::<Vec<_>>();
            for network in recent_shortfalls
                .iter()
                .filter_map(|member| networks.network_of(*member))
            {
                if network.swarm != swarm || !tried.insert(network.members[0]) {
                    continue;
                }
                let fallback = nodes
                    .iter()
                    .find(|node| network.members.contains(&node.entity))
                    .map_or(Vec2::ZERO, |node| node.center);
                let cells = nodes
                    .iter()
                    .filter(|node| network.members.contains(&node.entity))
                    .flat_map(|node| node.cells.iter().copied())
                    .collect::<Vec<_>>();
                let mut sites = station_sites(&map, &build, &cells, fallback);
                sites.retain(|&cell| station_on_live_ground(ground, simulated, swarm, cell));
                if !stockpiles.is_empty() {
                    let nearest = |cell: &IVec2| {
                        stockpiles
                            .iter()
                            .map(|stockpile| stockpile.distance_squared(nav_cell_center(*cell)))
                            .fold(f32::INFINITY, f32::min)
                    };
                    sites.sort_by(|a, b| {
                        nearest(a)
                            .total_cmp(&nearest(b))
                            .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
                    });
                }
                let layout = layout.get_or_insert_with(|| access.snapshot());
                match first_accepted(&access, layout, &grid, swarm, &sites) {
                    SiteChoice::Accepted(cell) => {
                        spawn_station_plan(
                            &mut commands,
                            &inputs,
                            &mut map,
                            owner,
                            cell,
                            &tuning,
                            layout,
                            swarm,
                        );
                        if let Some(shortfalls) = shortfalls.as_deref_mut() {
                            shortfalls.forget_network(network);
                        }
                        break;
                    }
                    SiteChoice::Pending => break,
                    SiteChoice::None => {}
                }
            }
        }
        planned = map.planned;
    }
}

/// Whether a Power Station on navigation `cell` stands only on `swarm`'s live
/// ground.
fn station_on_live_ground(
    ground: &HeldGround,
    simulated: bool,
    swarm: SwarmId,
    cell: IVec2,
) -> bool {
    if !simulated {
        return true;
    }
    let footprint =
        PlannedKind::PowerStation.footprint_transform(nav_cell_center(cell).extend(0.0));
    let Obstacle::Rectangle { center, half } = Obstacle::structure(&footprint) else {
        unreachable!("a structure footprint is a rectangle");
    };
    footprint_covered_by(center, half, |zone| ground.is_live_ground(zone, swarm))
}

enum SiteChoice {
    Accepted(IVec2),
    /// A better site's construction access is still being checked.
    Pending,
    None,
}

/// The first site whose construction access is accepted. A site still being
/// checked stops the search so a later, worse site cannot win meanwhile.
fn first_accepted(
    access: &ConstructionAccess,
    layout: &super::construction_access::AccessLayout,
    grid: &IntentGrid,
    swarm: SwarmId,
    sites: &[IVec2],
) -> SiteChoice {
    for &cell in sites {
        match access.placement_status(
            layout,
            grid,
            swarm,
            PlannedKind::PowerStation,
            nav_cell_center(cell),
        ) {
            AccessStatus::Accepted => return SiteChoice::Accepted(cell),
            AccessStatus::Rejected => {}
            AccessStatus::Pending => return SiteChoice::Pending,
        }
    }
    SiteChoice::None
}

fn spawn_line_plan(commands: &mut Commands, owner: Entity, cell: IVec2, tuning: &Tuning) {
    let transform =
        PlannedKind::Filament.footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z));
    commands.spawn((
        PlannedStructure::with_tuning(
            PlannedKind::Filament,
            world_to_cell(nav_cell_center(cell)),
            tuning,
        ),
        OwnerSwarm(owner),
        transform,
        Visibility::default(),
    ));
}

#[allow(clippy::too_many_arguments)]
fn spawn_station_plan(
    commands: &mut Commands,
    inputs: &PowerPlanningInputs,
    map: &mut CellMap,
    owner: Entity,
    cell: IVec2,
    tuning: &Tuning,
    layout: &mut super::construction_access::AccessLayout,
    swarm: SwarmId,
) {
    let position = nav_cell_center(cell);
    commands.spawn((
        PlannedStructure::with_tuning(PlannedKind::PowerStation, world_to_cell(position), tuning),
        OwnerSwarm(owner),
        planned_visual_components(
            PlannedKind::PowerStation,
            &inputs.structure_sprites,
            position,
        ),
    ));
    let footprint = PlannedKind::PowerStation.footprint_transform(position.extend(0.0));
    map.planned.extend(footprint_cells(&footprint));
    layout.reserve(swarm, footprint);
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
    fn no_line_path_leaves_the_cells_its_rule_allows() {
        let occupied = HashSet::new();
        let map = map_with(&occupied, &[]);
        let goal = [IVec2::new(9, 0)].into_iter().collect();
        assert!(line_path(&map, &HOME, &[IVec2::new(0, 0)], &goal).is_none());
    }

    #[test]
    fn a_filament_needs_only_the_cell_it_stands_in() {
        // Navigation cell (7, 2) straddles intent cells (0, 0) and (1, 0) and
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
    fn station_sites_are_free_build_neighbours_nearest_the_target() {
        let occupied = [IVec2::new(1, 1), IVec2::new(2, 1)].into_iter().collect();
        let map = map_with(&occupied, &[]);
        let build = |cell: IVec2| cell.y < 7;
        let sites = station_sites(
            &map,
            &build,
            &[IVec2::new(1, 1)],
            nav_cell_center(IVec2::new(1, 3)),
        );
        assert_eq!(sites[0], IVec2::new(1, 2));
        assert!(!sites.contains(&IVec2::new(2, 1)));
        assert_eq!(sites.len(), 3);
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
