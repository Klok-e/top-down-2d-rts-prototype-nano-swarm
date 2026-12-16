//! Verification-only flat A*: shares physical clearance, never production connectivity or search.
use super::*;
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap},
};
use top_down_2d_rts_prototype_nano_swarm::{
    nanobot::SwarmId,
    navigation::{RouteGoal, RoutePriority, RouteStatus},
};
#[derive(Clone, Copy, PartialEq)]
struct Node {
    score: f32,
    cost: f32,
    cell: IVec2,
}
impl Eq for Node {}
impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| other.cost.total_cmp(&self.cost))
            .then_with(|| (self.cell.y, self.cell.x).cmp(&(other.cell.y, other.cell.x)))
    }
}
impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
fn center(cell: IVec2) -> Vec2 {
    (cell.as_vec2() + Vec2::splat(0.5)) * CELL_WIDTH
}
fn direct_cost(navigation: &Navigation, a: Vec2, b: Vec2) -> f32 {
    if navigation.segment_clear(a, b) {
        a.distance(b)
    } else {
        f32::INFINITY
    }
}
fn flat(navigation: &Navigation, start: IVec2, end: IVec2) -> (f32, usize) {
    let direct = direct_cost(navigation, center(start), center(end));
    let mut queue = BinaryHeap::from([Node {
        score: center(start).distance(center(end)),
        cost: 0.0,
        cell: start,
    }]);
    let mut costs = HashMap::from([(start, 0.0)]);
    let mut expansions = 0;
    while let Some(Node { cost, cell, score }) = queue.pop() {
        if score >= direct {
            return (direct, expansions);
        }
        if cost > costs[&cell] {
            continue;
        }
        expansions += 1;
        if cell == end {
            return (cost, expansions);
        }
        for y in -1..=1 {
            for x in -1..=1 {
                if x == 0 && y == 0 {
                    continue;
                }
                let next = cell + IVec2::new(x, y);
                if !navigation.segment_clear(center(cell), center(next)) {
                    continue;
                }
                let candidate = cost + center(cell).distance(center(next));
                if candidate < *costs.get(&next).unwrap_or(&f32::INFINITY) {
                    costs.insert(next, candidate);
                    queue.push(Node {
                        score: candidate + center(next).distance(center(end)),
                        cost: candidate,
                        cell: next,
                    });
                }
            }
        }
    }
    panic!("reference fixture must be connected")
}
fn check_literal_oracles() {
    let grid = ClaimGrid::new(4, 4);
    let navigation = Navigation::new(
        &grid,
        vec![Obstacle::Rectangle {
            center: Vec2::splat(36.0),
            half: Vec2::splat(36.0),
        }],
    );
    let (cost, _) = flat(&navigation, IVec2::new(-2, 0), IVec2::new(2, 0));
    assert!(
        (cost - 347.64676).abs() < 0.01,
        "literal one-cell obstacle detour: {cost}"
    );
    let open = Navigation::new(&grid, vec![]);
    assert!((flat(&open, IVec2::ONE, IVec2::new(3, 1)).0 - 144.0).abs() < 0.01);
}
pub fn run() -> serde_json::Value {
    check_literal_oracles();
    let mut results = vec![];
    for name in [
        "open",
        "obstacle_dense",
        "bottleneck",
        "simultaneous_replanning",
    ] {
        {
            let hauler = false;
            let grid = ClaimGrid::new(MAP, MAP);
            let navigation = Navigation::new(&grid, obstacles(name));
            let start = IVec2::new(-90, -20);
            let end = IVec2::new(120, 20);
            let now = Instant::now();
            let (flat_cost, flat_expansions) = flat(&navigation, start, end);
            let flat_ms = now.elapsed().as_secs_f64() * 1000.0;
            for cache in ["cold", "warm"] {
                let id = navigation.request(
                    center(start),
                    RouteGoal::Point(center(end)),
                    SwarmId::PLAYER,
                    hauler,
                    RoutePriority::Routine,
                );
                let mut work_units = 0;
                let mut hierarchy_cells = 0;
                let mut hierarchy_chunks = 0;
                let mut coarse = 0;
                let mut fine = 0;
                let now = Instant::now();
                let mut found = None;
                for _ in 0..10_000 {
                    let work = navigation.advance(&grid, 32768);
                    work_units += work.work;
                    hierarchy_cells += work.hierarchy_cells;
                    hierarchy_chunks += work.hierarchy_chunks;
                    coarse += work.coarse_expansions;
                    fine += work.fine_expansions;
                    match navigation.poll(id) {
                        RouteStatus::Found(route) => {
                            found = Some(route);
                            break;
                        }
                        RouteStatus::Unreachable => {
                            panic!("hierarchy lost reference connectivity for {name}")
                        }
                        RouteStatus::Pending => {}
                    }
                }
                let route = found.unwrap_or_else(|| {
                    panic!("route did not finish after 10000 advances: {name}, hauler={hauler}, cache={cache}")
                });
                let elapsed = now.elapsed().as_secs_f64() * 1000.0;
                navigation.cancel(id);
                let mut previous = center(start);
                for &point in &route.waypoints {
                    assert!(navigation.segment_clear(previous, point));
                    previous = point;
                }
                assert_eq!(previous, center(end));
                let result = json!({"scenario":name,"hauler":hauler,"cache":cache,"start_cell":[start.x,start.y],"end_cell":[end.x,end.y],"flat_expansions":flat_expansions,"flat_cost":flat_cost,"flat_ms":flat_ms,"hierarchy_cells":hierarchy_cells,"hierarchy_chunks":hierarchy_chunks,"coarse_expansions":coarse,"fine_expansions":fine,"search_expansions":coarse+fine,"cooperative_work":work_units,"hierarchical_cost":route.cost,"cost_ratio":route.cost/flat_cost,"hierarchical_ms":elapsed});
                println!("{result}");
                results.push(result);
            }
        }
    }
    json!(results)
}
