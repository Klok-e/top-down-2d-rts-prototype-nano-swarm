//! Ways for wire to a swarm's pending claims: which claims wire can come to
//! through the swarm's own cells, and which cells the swarm must claim so that
//! it can come to the others.

use std::{cell::RefCell, cmp::Reverse, collections::BinaryHeap};

use super::{
    BlockedReason, CellMap, EDGE_NEIGHBOURS, Explored, HashMap, HashSet, IVec2, PathRule, default,
    nav_cells_in, stands_in,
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

/// Every navigation cell wire could come to from the live wire through the
/// swarm's own cells.
pub(super) struct Reach<'r> {
    /// The tree explored through the cells the swarm holds.
    held: &'r Explored,
    live_wire: &'r HashSet<IVec2>,
    /// The cells past it, which a way through claims not yet held leads to.
    beyond: HashSet<IVec2>,
}

impl<'r> Reach<'r> {
    pub(super) fn new(held: &'r Explored, live_wire: &'r HashSet<IVec2>) -> Self {
        Self {
            held,
            live_wire,
            beyond: HashSet::new(),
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

    /// Go on through `claims`, the swarm's own cells it does not hold, and
    /// whatever `own` cells lie past them.
    pub(super) fn extend(
        &mut self,
        map: &CellMap,
        own: &dyn Fn(IVec2) -> bool,
        claims: impl IntoIterator<Item = IVec2>,
    ) {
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
            queue.extend(EDGE_NEIGHBOURS.iter().map(|step| nav + *step));
        }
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
/// The search sets out from the blocked claims, so claims closed off end it
/// within their pocket.
fn line_to_nearest(
    map: &CellMap,
    reach: &Reach,
    blocked: &[IVec2],
    ground: WayGround,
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
        if reach.is_beside(nav) {
            let path = std::iter::successors(Some(nav), |nav| onward.get(nav).copied());
            let mut cells = path.map(stands_in).collect::<Vec<_>>();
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
/// `count` cells to claim or every claim is seen to. A way gives its first cell,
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
    while !left.is_empty() && claims.len() < count {
        let Some(line) = line_to_nearest(map, &reach, &left, ground) else {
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
        reach.extend(map, &own, line.cells);
        left.retain(|&claim| claim != line.claim && !reach.enters(claim));
    }
    Ways {
        claims,
        closed: default(),
    }
}

/// Why no line of free cells leads to each of `blocked`: whether one would if
/// the released cells were free too.
fn closed_reasons(
    map: &CellMap,
    reach: &Reach,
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
    while let Some(line) = line_to_nearest(map, reach, &left, with_released) {
        // Claims the same own cells join share the way.
        let group = joined_cells(&[line.claim], ground.own);
        for claim in left.extract_if(.., |claim| group.contains(claim)) {
            reasons.insert(claim, BlockedReason::WayReleased);
        }
    }
    reasons
}
