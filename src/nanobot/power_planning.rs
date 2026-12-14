//! Plan Filaments and Power Stations so every Charger and Production
//! Facility can be powered.
//!
//! Planning sees built and planned structures together, so a member whose
//! planned line path or station is under construction is not planned for
//! again. Each review, per swarm:
//!
//! - a Charger or Production Facility whose component has no built or planned
//!   station gets the cheapest four-connected path of Build-painted free cells
//!   to such a component, with the swarm's own lines free to reuse, planned as
//!   Filaments all at once;
//! - when no path exists, it gets a Power Station on the free Build cell beside
//!   it nearest its center;
//! - a network that reached station capacity and then could not pay for a
//!   member within the last Charge cycle gets another Power Station on the
//!   free Build cell beside it nearest the swarm's Stockpiles.
//!
//! A swarm has at most one unfinished Power Station plan.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    GAMEPLAY_SPRITE_Z,
    intent::{IntentGrid, IntentKind},
    navigation::{AccessStatus, CELL_WIDTH, Obstacle},
    resources::{ResourceDeposit, Stockpile},
    structure_sprites::StructureSprites,
    terrain::RockFormation,
    tuning::Tuning,
};

use super::{
    Charger, Filament, HeldGroundRules, OwnerSwarm, PlannedKind, PlannedStructure, PowerNetworks,
    PowerShortfalls, PowerStation, ProductionFacility, Structure, SupportCondition, Swarm, SwarmId,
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
                Has<Charger>,
                Has<ProductionFacility>,
                Has<PowerStation>,
                Has<Filament>,
            ),
        ),
        Or<(
            With<PlannedStructure>,
            With<Structure>,
            With<Stockpile>,
            With<ProductionFacility>,
            With<Charger>,
            With<PowerStation>,
            With<Filament>,
        )>,
    >,
    stockpiles: Query<'w, 's, (&'static Transform, &'static OwnerSwarm), With<Stockpile>>,
    deposits: Query<'w, 's, (&'static ResourceDeposit, &'static Transform)>,
    rocks: Query<'w, 's, (&'static RockFormation, &'static Transform)>,
}

#[derive(Default)]
pub struct PowerPlanning {
    last_review: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeRole {
    /// A Charger or Production Facility.
    Consumer,
    Station,
    Line,
}

struct Node {
    entity: Entity,
    role: NodeRole,
    cells: Vec<IVec2>,
    center: Vec2,
}

/// What occupies navigation cells, for one swarm's planning.
struct CellMap<'a> {
    grid: &'a IntentGrid,
    swarm: SwarmId,
    /// Footprint cells of every structure and plan, of any swarm.
    occupied: &'a HashSet<IVec2>,
    /// This swarm's built and planned Filament cells.
    own_lines: HashSet<IVec2>,
    terrain: &'a [Obstacle],
}

impl CellMap<'_> {
    fn painted(&self, cell: IVec2) -> bool {
        footprint_covered_by(
            nav_cell_center(cell),
            Vec2::splat(CELL_WIDTH / 2.0),
            |zone| {
                self.grid
                    .cell(zone)
                    .is_some_and(|paint| paint.has_owned(IntentKind::Build, self.swarm))
            },
        )
    }

    /// Open ground in the swarm's Build paint that no structure or plan holds.
    fn free(&self, cell: IVec2) -> bool {
        self.painted(cell)
            && !self.occupied.contains(&cell)
            && !self.own_lines.contains(&cell)
            && self.terrain.iter().all(|obstacle| {
                !obstacle.overlaps_rectangle(
                    nav_cell_center(cell),
                    Vec2::splat(CELL_WIDTH / 2.0),
                    0.0,
                )
            })
    }

    /// Cost of a line through `cell`, or `None` when no line can use it.
    fn step_cost(&self, cell: IVec2) -> Option<u32> {
        if self.own_lines.contains(&cell) && self.painted(cell) {
            Some(0)
        } else if self.free(cell) {
            Some(1)
        } else {
            None
        }
    }
}

/// Cheapest four-connected path of line cells from beside `start` to a cell
/// beside any of `goal_cells`. Existing own lines cost nothing; new cells cost
/// one. Ties prefer cells in stable (y, x) order.
fn line_path(map: &CellMap, start: &[IVec2], goal_cells: &HashSet<IVec2>) -> Option<Vec<IVec2>> {
    let beside_goal = |cell: IVec2| {
        EDGE_NEIGHBOURS
            .iter()
            .any(|step| goal_cells.contains(&(cell + *step)))
    };
    let own: HashSet<IVec2> = start.iter().copied().collect();
    let mut seeds = start
        .iter()
        .flat_map(|cell| EDGE_NEIGHBOURS.iter().map(move |step| *cell + *step))
        .filter(|cell| !own.contains(cell))
        .collect::<Vec<_>>();
    seeds.sort_unstable_by_key(|cell| (cell.y, cell.x));
    seeds.dedup();
    let mut cost = HashMap::<IVec2, u32>::new();
    let mut previous = HashMap::<IVec2, IVec2>::new();
    let mut queue = VecDeque::new();
    for cell in seeds {
        if let Some(step) = map.step_cost(cell)
            && cost.get(&cell).is_none_or(|known| step < *known)
        {
            cost.insert(cell, step);
            if step == 0 {
                queue.push_front(cell);
            } else {
                queue.push_back(cell);
            }
        }
    }
    let mut best: Option<(u32, IVec2)> = None;
    while let Some(cell) = queue.pop_front() {
        let here = cost[&cell];
        if best.is_some_and(|(found, _)| here >= found) {
            continue;
        }
        if beside_goal(cell) {
            best = Some((here, cell));
            continue;
        }
        for step in EDGE_NEIGHBOURS {
            let next = cell + step;
            if own.contains(&next) {
                continue;
            }
            let Some(extra) = map.step_cost(next) else {
                continue;
            };
            let total = here + extra;
            if cost.get(&next).is_none_or(|known| total < *known) {
                cost.insert(next, total);
                previous.insert(next, cell);
                if extra == 0 {
                    queue.push_front(next);
                } else {
                    queue.push_back(next);
                }
            }
        }
    }
    let (_, mut cell) = best?;
    let mut path = vec![cell];
    while let Some(&before) = previous.get(&cell) {
        path.push(before);
        cell = before;
    }
    path.reverse();
    Some(path)
}

/// Free Build cells edge-adjacent to `cells`, nearest `target` first, then in
/// stable (y, x) order.
fn station_sites(map: &CellMap, cells: &[IVec2], target: Vec2) -> Vec<IVec2> {
    let own: HashSet<IVec2> = cells.iter().copied().collect();
    let mut sites = cells
        .iter()
        .flat_map(|cell| EDGE_NEIGHBOURS.iter().map(move |step| *cell + *step))
        .filter(|cell| !own.contains(cell) && map.free(*cell))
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
    held: HeldGroundRules,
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
    for (entity, transform, owner, plan, condition, (charger, facility, station, line)) in ordered {
        let cells = footprint_cells(transform).collect::<Vec<_>>();
        occupied.extend(cells.iter().copied());
        let Some(swarm) = swarm_of(owner) else {
            continue;
        };
        let role = match plan.map(|plan| plan.kind) {
            Some(PlannedKind::Charger | PlannedKind::ProductionFacility) => NodeRole::Consumer,
            Some(PlannedKind::PowerStation) => {
                station_plans.insert(swarm);
                NodeRole::Station
            }
            Some(PlannedKind::Filament) => NodeRole::Line,
            Some(_) => continue,
            None if !condition.is_some_and(SupportCondition::is_operational) => continue,
            None if station => NodeRole::Station,
            None if line => NodeRole::Line,
            None if charger || facility => NodeRole::Consumer,
            None => continue,
        };
        nodes.entry(swarm).or_default().push(Node {
            entity,
            role,
            cells,
            center: transform.translation.truncate(),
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

    let mut swarms = inputs.swarms.iter().collect::<Vec<_>>();
    swarms.sort_unstable_by_key(|(_, id)| **id);
    let mut layout = None;
    for (owner, &swarm) in swarms {
        let Some(nodes) = nodes.get(&swarm) else {
            continue;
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
        let station_cells = groups
            .iter()
            .filter(|group| group.iter().any(|node| node.role == NodeRole::Station))
            .flatten()
            .flat_map(|node| node.cells.iter().copied())
            .collect::<HashSet<_>>();
        let mut map = CellMap {
            grid: &grid,
            swarm,
            occupied: &occupied,
            own_lines: nodes
                .iter()
                .filter(|node| node.role == NodeRole::Line)
                .flat_map(|node| node.cells.iter().copied())
                .collect(),
            terrain: &terrain,
        };
        let mut station_planned = station_plans.contains(&swarm);
        for group in groups {
            let Some(consumer) = group.iter().find(|node| node.role == NodeRole::Consumer) else {
                continue;
            };
            if group.iter().any(|node| node.role == NodeRole::Station) {
                continue;
            }
            let cells = group
                .iter()
                .flat_map(|node| node.cells.iter().copied())
                .collect::<Vec<_>>();
            if !station_cells.is_empty()
                && let Some(path) = line_path(&map, &cells, &station_cells)
            {
                for cell in path {
                    if map.own_lines.insert(cell) {
                        spawn_line_plan(&mut commands, owner, cell, &tuning);
                    }
                }
                continue;
            }
            if station_planned {
                continue;
            }
            let mut sites = station_sites(&map, &cells, consumer.center);
            sites.retain(|&cell| station_on_live_ground(&held, swarm, cell));
            let layout = layout.get_or_insert_with(|| access.snapshot());
            match first_accepted(&access, layout, &grid, swarm, &sites) {
                SiteChoice::Accepted(cell) => {
                    station_planned = true;
                    spawn_station_plan(&mut commands, &inputs, owner, cell, &tuning, layout, swarm);
                }
                // The best site is still being checked; later members wait.
                SiteChoice::Pending => station_planned = true,
                SiteChoice::None => {}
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
                let mut sites = station_sites(&map, &cells, fallback);
                sites.retain(|&cell| station_on_live_ground(&held, swarm, cell));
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
    }
}

/// Whether a Power Station on navigation `cell` stands only on `swarm`'s live
/// ground.
fn station_on_live_ground(held: &HeldGroundRules, swarm: SwarmId, cell: IVec2) -> bool {
    held.footprint_is_live_ground(
        &PlannedKind::PowerStation.footprint_transform(nav_cell_center(cell).extend(0.0)),
        swarm,
    )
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

fn spawn_station_plan(
    commands: &mut Commands,
    inputs: &PowerPlanningInputs,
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
    layout.reserve(
        swarm,
        PlannedKind::PowerStation.footprint_transform(position.extend(0.0)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_with<'a>(
        grid: &'a IntentGrid,
        occupied: &'a HashSet<IVec2>,
        lines: &[IVec2],
    ) -> CellMap<'a> {
        CellMap {
            grid,
            swarm: SwarmId::PLAYER,
            occupied,
            own_lines: lines.iter().copied().collect(),
            terrain: &[],
        }
    }

    fn painted_grid() -> IntentGrid {
        let mut grid = IntentGrid::new(4, 4);
        assert!(grid.paint(IVec2::ZERO, IntentKind::Build, SwarmId::PLAYER));
        grid
    }

    #[test]
    fn a_line_path_reuses_existing_lines_for_free() {
        let grid = painted_grid();
        let occupied = [IVec2::new(0, 0), IVec2::new(6, 0), IVec2::new(2, 0)]
            .into_iter()
            .collect::<HashSet<_>>();
        let map = map_with(&grid, &occupied, &[IVec2::new(2, 0)]);
        let goal = [IVec2::new(6, 0)].into_iter().collect();
        let path = line_path(&map, &[IVec2::new(0, 0)], &goal).unwrap();
        assert_eq!(path.first(), Some(&IVec2::new(1, 0)));
        assert_eq!(path.last(), Some(&IVec2::new(5, 0)));
        assert!(
            path.contains(&IVec2::new(2, 0)),
            "the existing line is on the way"
        );
        assert_eq!(path.len(), 5);
    }

    #[test]
    fn no_line_path_leaves_build_paint() {
        let grid = painted_grid();
        let occupied = HashSet::new();
        let map = map_with(&grid, &occupied, &[]);
        let goal = [IVec2::new(9, 0)].into_iter().collect();
        assert!(line_path(&map, &[IVec2::new(0, 0)], &goal).is_none());
    }

    #[test]
    fn station_sites_are_free_neighbours_nearest_the_target() {
        let grid = painted_grid();
        let occupied = [IVec2::new(1, 1), IVec2::new(2, 1)].into_iter().collect();
        let map = map_with(&grid, &occupied, &[]);
        let sites = station_sites(&map, &[IVec2::new(1, 1)], nav_cell_center(IVec2::new(1, 3)));
        assert_eq!(sites[0], IVec2::new(1, 2));
        assert!(!sites.contains(&IVec2::new(2, 1)));
        assert_eq!(sites.len(), 3);
    }

    #[test]
    fn a_line_cell_straddling_zones_requires_build_paint_on_both_sides() {
        let cell = IVec2::new(7, 2);
        let mut grid = IntentGrid::new(4, 4);
        let occupied = HashSet::new();
        assert!(grid.paint(IVec2::X, IntentKind::Build, SwarmId::PLAYER));
        assert_eq!(map_with(&grid, &occupied, &[]).step_cost(cell), None);
        assert!(grid.paint(IVec2::ZERO, IntentKind::Build, SwarmId::PLAYER));
        assert_eq!(map_with(&grid, &occupied, &[]).step_cost(cell), Some(1));
    }
}
