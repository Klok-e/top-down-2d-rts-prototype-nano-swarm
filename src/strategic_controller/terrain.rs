//! Permanent-terrain analysis, computed once per scenario.
//!
//! Rock Formations never change, so the controller rasterizes them once into
//! a walkability grid, floods it from home, and condenses the result into an
//! intent-cell graph. Every strategic distance is then a Dijkstra pass over a
//! few hundred cells instead of a budgeted route search.

use std::{cmp::Ordering, collections::BinaryHeap};

use bevy::prelude::{IVec2, Vec2};

use crate::{
    ZONE_BLOCK_SIZE,
    intent::IntentGrid,
    navigation::{BODY_RADIUS, Obstacle},
};

/// Walkability samples per intent-cell side.
const SAMPLES_PER_CELL: i32 = 8;
const SAMPLE_SPACING: f32 = ZONE_BLOCK_SIZE / SAMPLES_PER_CELL as f32;
/// Margin around authored geometry, in cells, when choosing the analysed area.
const BOUNDS_MARGIN: i32 = 2;
/// Analysed area when no terrain bounds the map.
const OPEN_MAP_RADIUS: i32 = 16;
/// Guard against a stray giant obstacle making analysis expensive.
const MAX_SIDE: i32 = 96;

pub(super) const UNREACHED: f32 = f32::INFINITY;

const NEIGHBORS: [IVec2; 8] = [
    IVec2::new(1, 0),
    IVec2::new(-1, 0),
    IVec2::new(0, 1),
    IVec2::new(0, -1),
    IVec2::new(1, 1),
    IVec2::new(1, -1),
    IVec2::new(-1, 1),
    IVec2::new(-1, -1),
];

/// Intent cells a swarm's Nanobots can walk to from home, with their adjacency.
#[derive(Debug, Clone)]
pub(super) struct TerrainGraph {
    min: IVec2,
    size: IVec2,
    open: Vec<bool>,
    edges: Vec<Vec<(usize, f32)>>,
}

impl TerrainGraph {
    pub(super) fn build(
        home: Vec2,
        terrain: &[Obstacle],
        anchors: impl IntoIterator<Item = Vec2>,
        grid: &IntentGrid,
    ) -> Self {
        let (min, size) = analysed_area(home, terrain, anchors, grid);
        let fine = FineGrid::rasterize(min, size, terrain);
        let reached = fine.flood(home);
        let cells = (size.x * size.y) as usize;
        let mut open = vec![false; cells];
        let mut edges = vec![Vec::new(); cells];
        let cell_of = |node: IVec2| node.div_euclid(IVec2::splat(SAMPLES_PER_CELL));
        let local = |cell: IVec2| (cell.y * size.x + cell.x) as usize;
        for y in 0..fine.size.y {
            for x in 0..fine.size.x {
                let node = IVec2::new(x, y);
                if !reached[fine.index(node)] {
                    continue;
                }
                let cell = cell_of(node);
                open[local(cell)] = true;
                for offset in NEIGHBORS {
                    let next = node + offset;
                    if !fine.contains(next)
                        || !reached[fine.index(next)]
                        || !fine.step_clear(node, offset)
                    {
                        continue;
                    }
                    let other = cell_of(next);
                    if other == cell {
                        continue;
                    }
                    let (from, to) = (local(cell), local(other));
                    if !edges[from].iter().any(|&(index, _)| index == to) {
                        let cost = (other - cell).as_vec2().length() * ZONE_BLOCK_SIZE;
                        edges[from].push((to, cost));
                    }
                }
            }
        }
        for list in &mut edges {
            list.sort_by_key(|&(index, _)| index);
        }
        Self {
            min,
            size,
            open,
            edges,
        }
    }

    pub(super) fn index(&self, cell: IVec2) -> Option<usize> {
        let local = cell - self.min;
        (local.x >= 0 && local.y >= 0 && local.x < self.size.x && local.y < self.size.y)
            .then(|| (local.y * self.size.x + local.x) as usize)
    }

    pub(super) fn cell(&self, index: usize) -> IVec2 {
        self.min + IVec2::new(index as i32 % self.size.x, index as i32 / self.size.x)
    }

    pub(super) fn is_open(&self, cell: IVec2) -> bool {
        self.index(cell).is_some_and(|index| self.open[index])
    }

    pub(super) fn open_cells(&self) -> impl Iterator<Item = IVec2> + '_ {
        (0..self.open.len())
            .filter(|&index| self.open[index])
            .map(|index| self.cell(index))
    }

    pub(super) fn neighbors(&self, cell: IVec2) -> impl Iterator<Item = (IVec2, f32)> + '_ {
        self.index(cell)
            .into_iter()
            .flat_map(|index| self.edges[index].iter())
            .map(|&(next, cost)| (self.cell(next), cost))
    }

    /// Path distance from the nearest source, plus that source's starting cost.
    pub(super) fn field(&self, sources: impl IntoIterator<Item = (IVec2, f32)>) -> Field {
        let mut dist = vec![UNREACHED; self.open.len()];
        let mut queue = BinaryHeap::new();
        for (cell, start) in sources {
            if let Some(index) = self.index(cell).filter(|&index| self.open[index])
                && start < dist[index]
            {
                dist[index] = start;
                queue.push(Visit { cost: start, index });
            }
        }
        while let Some(Visit { cost, index }) = queue.pop() {
            if cost > dist[index] {
                continue;
            }
            for &(next, step) in &self.edges[index] {
                let candidate = cost + step;
                if candidate < dist[next] {
                    dist[next] = candidate;
                    queue.push(Visit {
                        cost: candidate,
                        index: next,
                    });
                }
            }
        }
        Field { dist }
    }
}

/// Distances over a [`TerrainGraph`], in world units.
#[derive(Debug, Clone)]
pub(super) struct Field {
    dist: Vec<f32>,
}

impl Field {
    pub(super) fn get(&self, terrain: &TerrainGraph, cell: IVec2) -> f32 {
        terrain
            .index(cell)
            .map_or(UNREACHED, |index| self.dist[index])
    }

    pub(super) fn reached(&self, terrain: &TerrainGraph, cell: IVec2) -> bool {
        self.get(terrain, cell).is_finite()
    }

    /// The neighbor one step closer to the field's sources, if any.
    pub(super) fn downhill(&self, terrain: &TerrainGraph, cell: IVec2) -> Option<IVec2> {
        let here = self.get(terrain, cell);
        terrain
            .neighbors(cell)
            .map(|(next, _)| (next, self.get(terrain, next)))
            .filter(|&(_, dist)| dist < here)
            .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| cell_order(a.0, b.0)))
            .map(|(next, _)| next)
    }

    /// Cells from `cell` down to a source, excluding `cell` itself.
    pub(super) fn path_from(&self, terrain: &TerrainGraph, cell: IVec2) -> Vec<IVec2> {
        let mut path = Vec::new();
        let mut current = cell;
        while let Some(next) = self.downhill(terrain, current) {
            path.push(next);
            current = next;
        }
        path
    }
}

pub(super) fn cell_order(a: IVec2, b: IVec2) -> Ordering {
    (a.y, a.x).cmp(&(b.y, b.x))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Visit {
    cost: f32,
    index: usize,
}

impl Eq for Visit {}

impl Ord for Visit {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| other.index.cmp(&self.index))
    }
}

impl PartialOrd for Visit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn analysed_area(
    home: Vec2,
    terrain: &[Obstacle],
    anchors: impl IntoIterator<Item = Vec2>,
    grid: &IntentGrid,
) -> (IVec2, IVec2) {
    let home_cell = to_cell(home);
    let (mut low, mut high) = (home_cell, home_cell);
    for point in anchors {
        let cell = to_cell(point);
        low = low.min(cell);
        high = high.max(cell);
    }
    if terrain.is_empty() {
        low -= IVec2::splat(OPEN_MAP_RADIUS);
        high += IVec2::splat(OPEN_MAP_RADIUS);
    } else {
        for obstacle in terrain {
            let (center, half) = obstacle.bounds();
            low = low.min(to_cell(center - half));
            high = high.max(to_cell(center + half));
        }
        low -= IVec2::splat(BOUNDS_MARGIN);
        high += IVec2::splat(BOUNDS_MARGIN);
    }
    let grid_min = IVec2::new(-(grid.width() / 2), -(grid.height() / 2));
    let grid_max = grid_min + IVec2::new(grid.width(), grid.height()) - IVec2::ONE;
    low = low
        .max(grid_min)
        .max(home_cell - IVec2::splat(MAX_SIDE / 2));
    high = high.min(grid_max).min(low + IVec2::splat(MAX_SIDE - 1));
    (low, (high - low + IVec2::ONE).max(IVec2::ONE))
}

fn to_cell(point: Vec2) -> IVec2 {
    (point / ZONE_BLOCK_SIZE).floor().as_ivec2()
}

struct FineGrid {
    origin: Vec2,
    size: IVec2,
    walkable: Vec<bool>,
}

impl FineGrid {
    fn rasterize(min_cell: IVec2, cells: IVec2, terrain: &[Obstacle]) -> Self {
        let size = cells * SAMPLES_PER_CELL;
        let origin = min_cell.as_vec2() * ZONE_BLOCK_SIZE;
        let mut walkable = vec![true; (size.x * size.y) as usize];
        for obstacle in terrain {
            let (center, half) = obstacle.bounds();
            let reach = half + Vec2::splat(BODY_RADIUS);
            let low = ((center - reach - origin) / SAMPLE_SPACING - 0.5)
                .floor()
                .as_ivec2()
                .max(IVec2::ZERO);
            let high = ((center + reach - origin) / SAMPLE_SPACING - 0.5)
                .ceil()
                .as_ivec2()
                .min(size - IVec2::ONE);
            for y in low.y..=high.y {
                for x in low.x..=high.x {
                    let node = IVec2::new(x, y);
                    let index = (y * size.x + x) as usize;
                    if walkable[index] && !obstacle.admits_body(sample_position(origin, node)) {
                        walkable[index] = false;
                    }
                }
            }
        }
        Self {
            origin,
            size,
            walkable,
        }
    }

    fn contains(&self, node: IVec2) -> bool {
        node.x >= 0 && node.y >= 0 && node.x < self.size.x && node.y < self.size.y
    }

    fn index(&self, node: IVec2) -> usize {
        (node.y * self.size.x + node.x) as usize
    }

    fn walkable(&self, node: IVec2) -> bool {
        self.contains(node) && self.walkable[self.index(node)]
    }

    /// Diagonal steps need both orthogonal neighbors, so bodies cannot cut rock corners.
    fn step_clear(&self, node: IVec2, offset: IVec2) -> bool {
        offset.x == 0
            || offset.y == 0
            || self.walkable(node + IVec2::new(offset.x, 0))
                && self.walkable(node + IVec2::new(0, offset.y))
    }

    fn flood(&self, home: Vec2) -> Vec<bool> {
        let mut reached = vec![false; self.walkable.len()];
        let Some(start) = self.nearest_walkable(home) else {
            return reached;
        };
        let mut stack = vec![start];
        reached[self.index(start)] = true;
        while let Some(node) = stack.pop() {
            for offset in NEIGHBORS {
                let next = node + offset;
                if self.walkable(next)
                    && !reached[self.index(next)]
                    && self.step_clear(node, offset)
                {
                    reached[self.index(next)] = true;
                    stack.push(next);
                }
            }
        }
        reached
    }

    fn nearest_walkable(&self, point: Vec2) -> Option<IVec2> {
        let center = ((point - self.origin) / SAMPLE_SPACING - 0.5)
            .round()
            .as_ivec2();
        (0..SAMPLES_PER_CELL).find_map(|radius| {
            let mut best: Option<(f32, IVec2)> = None;
            for y in -radius..=radius {
                for x in -radius..=radius {
                    let node = center + IVec2::new(x, y);
                    if self.walkable(node) {
                        let distance = sample_position(self.origin, node).distance_squared(point);
                        if best.is_none_or(|(current, _)| distance < current) {
                            best = Some((distance, node));
                        }
                    }
                }
            }
            best.map(|(_, node)| node)
        })
    }
}

fn sample_position(origin: Vec2, node: IVec2) -> Vec2 {
    origin + (node.as_vec2() + Vec2::splat(0.5)) * SAMPLE_SPACING
}

#[cfg(test)]
mod tests {
    use super::*;

    fn center(cell: IVec2) -> Vec2 {
        (cell.as_vec2() + Vec2::splat(0.5)) * ZONE_BLOCK_SIZE
    }

    /// A wall along x = 3 across the full height of a 32 x 32 grid, open only
    /// at `gap_row`.
    fn wall_with_gap(gap_row: i32) -> Vec<Obstacle> {
        let mut rocks = Vec::new();
        for row in -16..16 {
            if row != gap_row {
                rocks.push(Obstacle::Rectangle {
                    center: center(IVec2::new(3, row)),
                    half: Vec2::splat(ZONE_BLOCK_SIZE / 2.0),
                });
            }
        }
        rocks
    }

    #[test]
    fn distances_detour_through_the_only_gap() {
        let grid = IntentGrid::new(32, 32);
        let terrain = wall_with_gap(4);
        let graph = TerrainGraph::build(center(IVec2::ZERO), &terrain, [], &grid);
        assert!(graph.is_open(IVec2::new(6, 0)));
        assert!(!graph.is_open(IVec2::new(3, 0)));
        assert!(graph.is_open(IVec2::new(3, 4)));
        let field = graph.field([(IVec2::ZERO, 0.0)]);
        let straight = 6.0 * ZONE_BLOCK_SIZE;
        assert!(field.get(&graph, IVec2::new(6, 0)) > straight + 2.0 * ZONE_BLOCK_SIZE);
        let path = field.path_from(&graph, IVec2::new(6, 0));
        assert!(path.contains(&IVec2::new(3, 4)), "{path:?}");
        assert_eq!(path.last(), Some(&IVec2::ZERO));
    }

    #[test]
    fn sealed_cells_are_closed() {
        let grid = IntentGrid::new(32, 32);
        let terrain = wall_with_gap(100);
        let graph = TerrainGraph::build(center(IVec2::ZERO), &terrain, [], &grid);
        assert!(graph.is_open(IVec2::new(2, 0)));
        assert!(!graph.is_open(IVec2::new(4, 0)));
        let field = graph.field([(IVec2::ZERO, 0.0)]);
        assert!(!field.reached(&graph, IVec2::new(6, 0)));
    }

    #[test]
    fn default_map_connects_both_homes() {
        let grid = IntentGrid::new(1024, 1024);
        let terrain: Vec<_> = crate::scenario::default_rock_geometry()
            .iter()
            .map(|(rock, transform)| rock.obstacle(transform))
            .collect();
        let home = center(crate::scenario::PLAYER_CELL);
        let graph = TerrainGraph::build(home, &terrain, [], &grid);
        let field = graph.field([(crate::scenario::PLAYER_CELL, 0.0)]);
        let enemy = crate::scenario::OPPONENT_CELL;
        assert!(field.reached(&graph, enemy));
        let open = graph.open_cells().count();
        assert!((300..900).contains(&open), "{open} open cells");
        for deposit in crate::scenario::NEUTRAL_DEPOSIT_CELLS {
            assert!(field.reached(&graph, deposit), "deposit {deposit}");
        }
    }
}
