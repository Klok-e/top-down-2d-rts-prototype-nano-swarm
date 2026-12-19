//! Ways for wire to a swarm's pending claims: which claims wire can come to
//! through the swarm's own cells, and which cells the swarm must claim so that
//! it can come to the others.

use std::{cell::RefCell, cmp::Reverse, collections::BinaryHeap};

use super::{
    BlockedReason, CellMap, EDGE_NEIGHBOURS, Explored, HashMap, HashSet, IVec2, PathRule, default,
    nav_cells_in, stands_in,
};

/// Lines searched for in one review. A search may cross the whole map, so their
/// number bounds the review's cost however many claims are blocked; four serve
/// as many separate ways at once as a swarm commonly has idle Workers for. The
/// first line found always gives a cell to claim, because a line that starts
/// where wire cannot come yet, at cut-off ground or behind a waiting claim, does
/// not count ([`line_to_nearest`]): a review that finds a line makes progress.
const SEARCHES_A_REVIEW: usize = 4;

pub(super) type BlockedReasons = HashMap<IVec2, BlockedReason>;

/// What the Claim Grid cells are to a swarm whose claims need a way.
#[derive(Clone, Copy)]
pub(super) struct WayGround<'g> {
    /// Cells the swarm has claimed, held or not, and no other swarm holds.
    pub own: &'g dyn Fn(IVec2) -> bool,
    /// Cells the swarm may claim for itself.
    pub free: &'g dyn Fn(IVec2) -> bool,
    /// Those, and the ones it may not because its controller released them, held
    /// by its withering wire or not.
    pub free_or_released: &'g dyn Fn(IVec2) -> bool,
}

/// A line of cells to claim, and the blocked claim it leads to.
struct Line {
    claim: IVec2,
    cells: Vec<IVec2>,
}

/// Every navigation cell wire could come to from the live wire through the
/// swarm's own cells.
pub(super) struct Reach<'r> {
    /// The tree explored through the cells the swarm holds.
    held: &'r Explored,
    live_wire: &'r HashSet<IVec2>,
    /// The cells past it, which a way through claims not yet held leads to.
    beyond: HashSet<IVec2>,
    /// Those of `beyond` that the ways opened in this review lead to.
    opened: HashSet<IVec2>,
}

impl<'r> Reach<'r> {
    pub(super) fn new(held: &'r Explored, live_wire: &'r HashSet<IVec2>) -> Self {
        Self {
            held,
            live_wire,
            beyond: HashSet::new(),
            opened: HashSet::new(),
        }
    }

    fn contains(&self, nav: IVec2) -> bool {
        self.held.cost.contains_key(&nav)
            || self.beyond.contains(&nav)
            || self.live_wire.contains(&nav)
    }

    fn is_beside(&self, nav: IVec2) -> bool {
        EDGE_NEIGHBOURS
            .iter()
            .any(|step| self.contains(nav + *step))
    }

    /// Whether wire could come to a navigation cell of `claim`, which the swarm
    /// does not hold.
    pub(super) fn enters(&self, claim: IVec2) -> bool {
        nav_cells_in(claim).any(|nav| self.beyond.contains(&nav))
    }

    fn is_beside_opened(&self, nav: IVec2) -> bool {
        EDGE_NEIGHBOURS
            .iter()
            .any(|step| self.opened.contains(&(nav + *step)))
    }

    /// Go on through `claims`, the swarm's own cells it does not hold, and
    /// whatever `own` cells lie past them.
    pub(super) fn extend(
        &mut self,
        map: &CellMap,
        own: &dyn Fn(IVec2) -> bool,
        claims: impl IntoIterator<Item = IVec2>,
    ) {
        self.enter(map, own, claims);
    }

    /// Go on as [`Self::extend`] does through `cells`, a way opened in this review.
    fn open(&mut self, map: &CellMap, own: &dyn Fn(IVec2) -> bool, cells: Vec<IVec2>) {
        let entered = self.enter(map, own, cells);
        self.opened.extend(entered);
    }

    /// The navigation cells that were not in reach before.
    fn enter(
        &mut self,
        map: &CellMap,
        own: &dyn Fn(IVec2) -> bool,
        claims: impl IntoIterator<Item = IVec2>,
    ) -> Vec<IVec2> {
        let mut entered = Vec::new();
        let rule = PathRule {
            new: own,
            reuse: own,
        };
        let mut queue = claims
            .into_iter()
            .flat_map(nav_cells_in)
            .filter(|&nav| self.is_beside(nav))
            .collect::<Vec<_>>();
        while let Some(nav) = queue.pop() {
            if self.contains(nav) || map.step_cost(&rule, nav).is_none() {
                continue;
            }
            self.beyond.insert(nav);
            entered.push(nav);
            queue.extend(EDGE_NEIGHBOURS.iter().map(|step| nav + *step));
        }
        entered
    }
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

/// The cells to claim so that wire comes within `reach` of the nearest of
/// `blocked`, from the one beside the swarm's own cells outward: the line of
/// free cells with the fewest cells, then the fewest new Filaments, then by row
/// and column. `None` when no line leads to any of them.
///
/// A line starts beside live ground, or beside a way opened in this review. One that
/// starts at cut-off ground or behind a waiting claim has no cell to claim until wire
/// comes there, so the search passes it by.
///
/// The search sets out from the blocked claims, so claims closed off end it
/// within their pocket.
fn line_to_nearest(
    map: &CellMap,
    reach: &Reach,
    blocked: &[IVec2],
    ground: WayGround,
    beside_live_ground: &dyn Fn(IVec2) -> bool,
) -> Option<Line> {
    // Whether each Claim Grid cell asked about is one to claim, or `None` when
    // wire may not stand in it.
    let mut to_claim = HashMap::<IVec2, Option<bool>>::new();
    let mut to_claim = |cell: IVec2| {
        *to_claim.entry(cell).or_insert_with(|| {
            let own = (ground.own)(cell);
            (own || (ground.free)(cell)).then_some(!own)
        })
    };
    let mut cost = HashMap::<IVec2, (u32, u32)>::new();
    let mut onward = HashMap::<IVec2, IVec2>::new();
    let mut queue = BinaryHeap::new();
    for nav in blocked.iter().flat_map(|&claim| nav_cells_in(claim)) {
        if let Some(wire) = map.wire_cost(nav) {
            cost.insert(nav, (0, wire));
            queue.push(Reverse(((0, wire), (nav.y, nav.x))));
        }
    }
    while let Some(Reverse((here, (y, x)))) = queue.pop() {
        let nav = IVec2::new(x, y);
        if here > cost[&nav] {
            continue;
        }
        let path = || std::iter::successors(Some(nav), |nav| onward.get(nav).copied());
        let mut starts_at_live_ground = || {
            path()
                .map(stands_in)
                .find(|&cell| to_claim(cell) == Some(true))
                .is_some_and(beside_live_ground)
        };
        if reach.is_beside_opened(nav) || reach.is_beside(nav) && starts_at_live_ground() {
            let mut cells = path().map(stands_in).collect::<Vec<_>>();
            let claim = *cells.last().expect("the path holds the cell it starts on");
            let mut seen = HashSet::new();
            cells.retain(|&cell| to_claim(cell) == Some(true) && seen.insert(cell));
            return Some(Line { claim, cells });
        }
        let from = stands_in(nav);
        for step in EDGE_NEIGHBOURS {
            let next = nav + step;
            let into = stands_in(next);
            let (Some(claims), Some(wire)) = (to_claim(into), map.wire_cost(next)) else {
                continue;
            };
            let total = (here.0 + u32::from(claims && into != from), here.1 + wire);
            if cost.get(&next).is_none_or(|known| total < *known) {
                cost.insert(next, total);
                onward.insert(next, nav);
                queue.push(Reverse((total, (next.y, next.x))));
            }
        }
    }
    None
}

/// What a search for ways to blocked claims came to.
pub(super) struct Ways {
    /// The next cell to claim on each way, nearest claim first.
    pub claims: Vec<IVec2>,
    /// Why each claim no way leads to is left without one, when the search got
    /// that far.
    pub closed: BlockedReasons,
}

/// Find ways for wire to `blocked`, the nearest claim first, until they give
/// `count` cells to claim, every claim is seen to or the review's searches are
/// used up; later reviews see to the rest. A way gives its first cell,
/// when that cell is beside live ground; the way counts as open for the claims
/// after it, so claims that can share it do.
pub(super) fn open_ways(
    map: &CellMap,
    mut reach: Reach,
    blocked: &[IVec2],
    ground: WayGround,
    beside_live_ground: &dyn Fn(IVec2) -> bool,
    count: usize,
) -> Ways {
    let on_a_way = RefCell::new(HashSet::<IVec2>::new());
    let own = |cell| (ground.own)(cell) || on_a_way.borrow().contains(&cell);
    let ground = WayGround {
        own: &own,
        ..ground
    };
    let mut claims = Vec::new();
    let mut left = blocked.to_vec();
    for _ in 0..SEARCHES_A_REVIEW {
        if left.is_empty() || claims.len() == count {
            break;
        }
        let Some(line) = line_to_nearest(map, &reach, &left, ground, beside_live_ground) else {
            let closed = closed_reasons(map, &reach, &left, ground);
            return Ways { claims, closed };
        };
        claims.extend(
            line.cells
                .first()
                .copied()
                .filter(|&cell| beside_live_ground(cell)),
        );
        on_a_way.borrow_mut().extend(&line.cells);
        reach.open(map, &own, line.cells);
        left.retain(|&claim| claim != line.claim && !reach.enters(claim));
    }
    Ways {
        claims,
        closed: default(),
    }
}

/// Why no line of free cells leads to each of `blocked`: whether one would if
/// the released cells were free too. A claim that free cells join to ground
/// wire cannot come to yet has no reason. One flood out of the claims answers
/// for all of them, so the cost does not grow with their number.
fn closed_reasons(
    map: &CellMap,
    reach: &Reach,
    blocked: &[IVec2],
    ground: WayGround,
) -> BlockedReasons {
    let joined = joined_to_reach(map, reach, blocked, &|cell| {
        (ground.own)(cell) || (ground.free)(cell)
    });
    let joined_if_free = joined_to_reach(map, reach, blocked, &|cell| {
        (ground.own)(cell) || (ground.free_or_released)(cell)
    });
    blocked
        .iter()
        .filter(|claim| !joined.contains(*claim))
        .map(|&claim| {
            let reason = if joined_if_free.contains(&claim) {
                BlockedReason::WayReleased
            } else {
                BlockedReason::WalledIn
            };
            (claim, reason)
        })
        .collect()
}

/// The cells of `blocked` from which `passable` cells lead to the reach.
fn joined_to_reach(
    map: &CellMap,
    reach: &Reach,
    blocked: &[IVec2],
    passable: &dyn Fn(IVec2) -> bool,
) -> HashSet<IVec2> {
    let rule = PathRule {
        new: passable,
        reuse: passable,
    };
    let mut joined = HashSet::new();
    let mut seen = HashSet::<IVec2>::new();
    for seed in blocked.iter().flat_map(|&claim| nav_cells_in(claim)) {
        let mut queue = vec![seed];
        let mut entered = HashSet::<IVec2>::new();
        let mut open = false;
        while let Some(nav) = queue.pop() {
            if seen.contains(&nav) || map.step_cost(&rule, nav).is_none() {
                continue;
            }
            seen.insert(nav);
            entered.insert(stands_in(nav));
            open |= reach.is_beside(nav);
            queue.extend(EDGE_NEIGHBOURS.iter().map(|step| nav + *step));
        }
        if open {
            joined.extend(entered);
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn open_map(occupied: &HashSet<IVec2>) -> CellMap<'_> {
        CellMap {
            occupied,
            planned: default(),
            own_lines: default(),
            terrain: &[],
            terrain_clear: Box::leak(Box::default()),
        }
    }

    /// Live wire in cell (0, 0), and cut-off ground the swarm holds north of it. Five
    /// claims lie a free cell from the cut-off ground, one three free cells from the live
    /// cell.
    #[test]
    fn claims_past_cut_off_ground_leave_the_searches_to_those_a_way_can_open_for() {
        let occupied = HashSet::default();
        let map = open_map(&occupied);
        let cut_off = (1..8).map(|y| IVec2::new(0, y)).collect::<Vec<_>>();
        let held = Explored {
            cost: cut_off
                .iter()
                .flat_map(|&cell| nav_cells_in(cell))
                .map(|nav| (nav, 1))
                .collect(),
            previous: default(),
            best: None,
        };
        let live_wire = HashSet::from_iter(nav_cells_in(IVec2::ZERO));
        let past_cut_off = [(2, 1), (-2, 1), (2, 3), (-2, 3), (2, 5)].map(IVec2::from);
        let openable = IVec2::new(0, -4);
        let blocked = [&past_cut_off[..], &[openable]].concat();
        let own = |cell| cell == IVec2::ZERO || cut_off.contains(&cell) || blocked.contains(&cell);
        let free = |cell: IVec2| {
            if cell.y > 0 {
                cell.x.abs() == 1
            } else {
                cell.x == 0
            }
        };
        let ways = open_ways(
            &map,
            Reach::new(&held, &live_wire),
            &blocked,
            WayGround {
                own: &own,
                free: &free,
                free_or_released: &free,
            },
            &|cell| cell.abs().element_sum() == 1,
            4,
        );
        assert_eq!(ways.claims, [IVec2::new(0, -1)]);
        assert!(
            ways.closed.is_empty(),
            "a way leads to the others once the ground is live: {:?}",
            ways.closed
        );
    }

    /// Open ground with live wire in cell (0, 0), which is all the swarm holds,
    /// and forty claims no two of which share an edge.
    #[test]
    fn many_scattered_claims_cost_a_bounded_number_of_searches_a_review() {
        let occupied = HashSet::default();
        let map = open_map(&occupied);
        let blocked = (3..8)
            .flat_map(|y| (0..8).map(move |x| IVec2::new(2 * x + y % 2, y)))
            .collect::<Vec<_>>();
        assert_eq!(blocked.len(), 40);
        let held = Explored {
            cost: default(),
            previous: default(),
            best: None,
        };
        let live_wire = HashSet::from_iter(nav_cells_in(IVec2::ZERO));
        let own = |cell| cell == IVec2::ZERO || blocked.contains(&cell);
        // A search asks once whether a cell is free.
        let probe = IVec2::new(0, 1);
        let searches = Cell::new(0);
        let free = |cell: IVec2| {
            searches.set(searches.get() + u32::from(cell == probe));
            (cell - IVec2::new(8, 4)).abs().max_element() < 16
        };
        let ways = open_ways(
            &map,
            Reach::new(&held, &live_wire),
            &blocked,
            WayGround {
                own: &own,
                free: &free,
                free_or_released: &free,
            },
            &|cell| cell.abs().element_sum() == 1,
            40,
        );
        assert!(!ways.claims.is_empty());
        assert!(
            (1..=SEARCHES_A_REVIEW as u32).contains(&searches.get()),
            "{} searches",
            searches.get()
        );
    }
}
