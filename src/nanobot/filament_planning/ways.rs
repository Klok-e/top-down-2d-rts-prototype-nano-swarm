//! Ways for wire to a swarm's pending claims: which claims wire can come to
//! through the swarm's own cells, and which cells the swarm must claim so that
//! it can come to the others.

use std::{cell::RefCell, cmp::Reverse, collections::BinaryHeap};

use super::{
    BlockedReason, CellMap, EDGE_NEIGHBOURS, HashMap, HashSet, IVec2, PathRule, nav_cells_in,
    stands_in,
};

pub(super) type BlockedReasons = HashMap<IVec2, BlockedReason>;

/// What the Claim Grid cells are to a swarm whose claims need a way.
#[derive(Clone, Copy)]
pub(super) struct WayGround<'g> {
    /// Cells the swarm has claimed, held or not, and no other swarm holds.
    pub own: &'g dyn Fn(IVec2) -> bool,
    /// Cells the swarm may claim for itself.
    pub free: &'g dyn Fn(IVec2) -> bool,
    /// Those, and the ones it may not because its controller released them.
    pub free_or_released: &'g dyn Fn(IVec2) -> bool,
}

/// A line of cells to claim, and the blocked claim it leads to.
struct Line {
    claim: IVec2,
    cells: Vec<IVec2>,
}

/// Every navigation cell wire could come to from `reached` through the cells
/// `rule` allows, those of `reached` included.
pub(super) fn spread(
    map: &CellMap,
    rule: &PathRule,
    mut reached: HashSet<IVec2>,
) -> HashSet<IVec2> {
    let mut queue = reached.iter().copied().collect::<Vec<_>>();
    while let Some(cell) = queue.pop() {
        for step in EDGE_NEIGHBOURS {
            let next = cell + step;
            if !reached.contains(&next) && map.step_cost(rule, next).is_some() {
                reached.insert(next);
                queue.push(next);
            }
        }
    }
    reached
}

/// The cells `own` allows that a chain of such cells, each sharing an edge with
/// the next, joins to a cell of `from`, those of `from` included.
pub(super) fn joined_cells(from: &[IVec2], own: &dyn Fn(IVec2) -> bool) -> HashSet<IVec2> {
    let mut joined = from.iter().copied().collect::<HashSet<_>>();
    let mut queue = from.to_vec();
    while let Some(cell) = queue.pop() {
        for step in EDGE_NEIGHBOURS {
            let next = cell + step;
            if !joined.contains(&next) && own(next) {
                joined.insert(next);
                queue.push(next);
            }
        }
    }
    joined
}

/// The cells to claim so that wire comes from `reached` to the nearest of
/// `blocked`, from the one beside the swarm's own cells outward: the line of
/// `free` cells with the fewest cells, then the fewest new Filaments, then by
/// row and column. `None` when no line leads to any of them.
///
/// `reached` is every navigation cell wire can come to through `own` cells, so
/// the search sets out from the blocked claims: closed-off claims end it
/// within their pocket.
fn line_to_nearest(
    map: &CellMap,
    reached: &HashSet<IVec2>,
    blocked: &[IVec2],
    WayGround { own, free, .. }: WayGround,
) -> Option<Line> {
    let allowed = |cell| own(cell) || free(cell);
    let rule = PathRule {
        new: &allowed,
        reuse: &allowed,
    };
    let mut cost = HashMap::<IVec2, (u32, u32)>::new();
    let mut onward = HashMap::<IVec2, IVec2>::new();
    let mut queue = BinaryHeap::new();
    for nav in blocked.iter().flat_map(|&claim| nav_cells_in(claim)) {
        if let Some(wire) = map.step_cost(&rule, nav) {
            cost.insert(nav, (0, wire));
            queue.push(Reverse(((0, wire), (nav.y, nav.x))));
        }
    }
    while let Some(Reverse((here, (y, x)))) = queue.pop() {
        let nav = IVec2::new(x, y);
        if here > cost[&nav] {
            continue;
        }
        if EDGE_NEIGHBOURS
            .iter()
            .any(|step| reached.contains(&(nav + *step)))
        {
            let path = std::iter::successors(Some(nav), |nav| onward.get(nav).copied());
            let mut cells = path.map(stands_in).collect::<Vec<_>>();
            let claim = *cells.last().expect("the path holds the cell it starts on");
            let mut seen = HashSet::new();
            cells.retain(|&cell| !own(cell) && seen.insert(cell));
            return Some(Line { claim, cells });
        }
        for step in EDGE_NEIGHBOURS {
            let next = nav + step;
            let Some(wire) = map.step_cost(&rule, next) else {
                continue;
            };
            let into = stands_in(next);
            let claims = u32::from(into != stands_in(nav) && !own(into));
            let total = (here.0 + claims, here.1 + wire);
            if cost.get(&next).is_none_or(|known| total < *known) {
                cost.insert(next, total);
                onward.insert(next, nav);
                queue.push(Reverse((total, (next.y, next.x))));
            }
        }
    }
    None
}

/// Add to `claims`, up to `count` of them, the cells that open a way for wire
/// from `reached` to `blocked`, the nearest claim first. `ground.own` reports
/// the cells of `claims` too, so each counts for the next. Returns why each
/// claim is left without a way, when any is.
pub(super) fn open_ways(
    map: &CellMap,
    mut reached: HashSet<IVec2>,
    blocked: &[IVec2],
    ground: WayGround,
    claims: &RefCell<Vec<IVec2>>,
    count: usize,
) -> Option<BlockedReasons> {
    let rule = PathRule {
        new: ground.own,
        reuse: ground.own,
    };
    let mut left = blocked.to_vec();
    while !left.is_empty() && claims.borrow().len() < count {
        let Some(line) = line_to_nearest(map, &reached, &left, ground) else {
            return Some(closed_reasons(map, &reached, &left, ground));
        };
        let room = count - claims.borrow().len();
        claims
            .borrow_mut()
            .extend(line.cells.into_iter().take(room));
        reached = spread(map, &rule, reached);
        let opened = claim_cells(&reached);
        left.retain(|claim| !opened.contains(claim));
    }
    None
}

/// The Claim Grid cells in which navigation cells `reached` stand.
pub(super) fn claim_cells(reached: &HashSet<IVec2>) -> HashSet<IVec2> {
    reached.iter().map(|&cell| stands_in(cell)).collect()
}

/// Why no line of free cells leads to each of `blocked`: whether one would if
/// the released cells were free too.
fn closed_reasons(
    map: &CellMap,
    reached: &HashSet<IVec2>,
    blocked: &[IVec2],
    ground: WayGround,
) -> BlockedReasons {
    let with_released = WayGround {
        free: ground.free_or_released,
        ..ground
    };
    let mut reasons = blocked
        .iter()
        .map(|&claim| (claim, BlockedReason::WalledIn))
        .collect::<BlockedReasons>();
    let mut left = blocked.to_vec();
    while let Some(line) = line_to_nearest(map, reached, &left, with_released) {
        // Claims the same own cells join share the way.
        let group = joined_cells(&[line.claim], ground.own);
        for claim in left.extract_if(.., |claim| group.contains(claim)) {
            reasons.insert(claim, BlockedReason::WayReleased);
        }
    }
    reasons
}
