//! Scripted plans: claim rules that play in place of a trained policy.
//!
//! A plan reads the observation a trained model reads and answers with the
//! same claims a player makes. `training/plans.py` plays the same rules for the
//! tools that drive a swarm from outside the game.

use std::{cmp::Reverse, collections::BinaryHeap};

use super::{BrushAction, CELLS, PLANES, SIDE};

/// A cell of the board as (row, column).
type Position = (usize, usize);

/// A player claims at a finite pace: a plan makes at most this many edits per
/// decision.
pub const EDITS_PER_DECISION: usize = 4;

const EDGES: [(isize, isize); 4] = [(-1, 0), (0, -1), (0, 1), (1, 0)];

/// Defenders a scripted plan sets as its swarm's Defender Target for each cell
/// it claims and holds, at each decision. This is the plans' own rule, not a
/// setting of the game: `training/plans.py` plays the same one.
pub const DEFENDERS_PER_HELD_CLAIM: u32 = 4;

/// The Defender Target a scripted plan sets for a swarm that claims and holds
/// `held_claims` cells.
pub fn defender_target(held_claims: usize) -> u32 {
    DEFENDERS_PER_HELD_CLAIM.saturating_mul(held_claims as u32)
}

/// What a plan knows of the board.
#[derive(Debug, Clone)]
pub struct View {
    /// Cells the write rules let the swarm claim.
    pub reachable: Vec<bool>,
    /// Share of each cell free of rock.
    pub open_ground: Vec<f64>,
    /// The swarm's own claims.
    pub claimed: Vec<bool>,
    /// The swarm's Held Cells.
    pub own_ground: Vec<bool>,
    /// The Held Cells of another swarm, which a claim may not be made on.
    pub hostile_ground: Vec<bool>,
    pub home: Position,
    /// The cells the swarm starts with claimed: its home cell, its home
    /// deposit's cell and the link cell between them.
    pub home_cells: Vec<Position>,
    pub enemy_home: Option<Position>,
    /// The cells of Resource Deposits that no swarm has exclusive rights to.
    pub neutral_deposits: Vec<Position>,
}

fn position(index: usize) -> Position {
    (index / SIDE, index % SIDE)
}

fn index(cell: Position) -> usize {
    cell.0 * SIDE + cell.1
}

fn inside(row: isize, column: isize) -> Option<Position> {
    let side = SIDE as isize;
    ((0..side).contains(&row) && (0..side).contains(&column))
        .then_some((row as usize, column as usize))
}

fn edge_neighbours(cell: Position) -> impl Iterator<Item = Position> {
    EDGES
        .into_iter()
        .filter_map(move |(dr, dc)| inside(cell.0 as isize + dr, cell.1 as isize + dc))
}

impl View {
    /// The view of one encoded observation.
    pub fn decode(input: &[u8]) -> Option<Self> {
        let plane = |name: &str| {
            let plane = PLANES.iter().position(|&plane| plane == name)?;
            input.get(plane * CELLS..(plane + 1) * CELLS)
        };
        let flags = |name: &str| Some(plane(name)?.iter().map(|&it| it > 0).collect::<Vec<_>>());
        let first = |name: &str| Some(position(plane(name)?.iter().position(|&it| it > 0)?));
        let own_ground = flags("OwnHeld")?;
        let (own_deposit, hostile_deposit, deposit) = (
            flags("OwnDeposit")?,
            flags("HostileDeposit")?,
            flags("Deposit")?,
        );
        let home = first("OwnHome")?;
        Some(Self {
            reachable: flags("Reachable")?,
            open_ground: plane("OpenGround")?
                .iter()
                .map(|&it| f64::from(it) / 255.0)
                .collect(),
            claimed: flags("OwnClaim")?,
            home,
            home_cells: starting_cells(home, first("OwnDeposit"), &own_ground),
            own_ground,
            hostile_ground: flags("HostileHeld")?,
            enemy_home: first("HostileHome"),
            neutral_deposits: (0..CELLS)
                .filter(|&cell| deposit[cell] && !own_deposit[cell] && !hostile_deposit[cell])
                .map(position)
                .collect(),
        })
    }
}

/// The cells a swarm holds at the start: its home cell, its home deposit's cell
/// and the link cell between them.
///
/// The two cells touch at a corner. Of the two cells that share an edge with
/// both, the link cell is the one the swarm held at the start; a plan sees
/// only the present, so it takes those of the two it holds, or both if it
/// holds neither.
fn starting_cells(
    home: Position,
    home_deposit: Option<Position>,
    own_ground: &[bool],
) -> Vec<Position> {
    let Some(deposit) = home_deposit else {
        return vec![home];
    };
    let corners = [(home.0, deposit.1), (deposit.0, home.1)];
    let mut links: Vec<_> = corners
        .into_iter()
        .filter(|&cell| own_ground[index(cell)])
        .collect();
    if links.is_empty() {
        links = corners.to_vec();
    }
    links.sort_unstable();
    [home].into_iter().chain(links).chain([deposit]).collect()
}

/// Cheapest four-connected paths over claimable cells.
struct Paths {
    cost: Vec<Option<f64>>,
    previous: Vec<Option<Position>>,
}

impl Paths {
    fn from(view: &View, sources: &[Position]) -> Self {
        let mut cost = vec![None; CELLS];
        let mut previous = vec![None; CELLS];
        let mut heap = BinaryHeap::new();
        // Costs are not negative, so their bits order as the costs do.
        for &source in sources.iter().filter(|&&it| view.reachable[index(it)]) {
            heap.push(Reverse((0.0f64.to_bits(), source, None)));
        }
        while let Some(Reverse((spent, cell, before))) = heap.pop() {
            if cost[index(cell)].is_some() {
                continue;
            }
            let spent = f64::from_bits(spent);
            cost[index(cell)] = Some(spent);
            previous[index(cell)] = before;
            for step in edge_neighbours(cell) {
                if view.reachable[index(step)] && cost[index(step)].is_none() {
                    // Rocky cells cost more, so lines keep to open ground.
                    let next = spent + 1.5 - 0.5 * view.open_ground[index(step)];
                    heap.push(Reverse((next.to_bits(), step, Some(cell))));
                }
            }
        }
        Self { cost, previous }
    }

    /// The one-cell-wide line from the nearest of the sources to `target`,
    /// source first; empty when none exists.
    fn line(&self, target: Position) -> Vec<Position> {
        if self.cost[index(target)].is_none() {
            return Vec::new();
        }
        let mut line = vec![target];
        while let Some(before) = self.previous[index(*line.last().unwrap())] {
            line.push(before);
        }
        line.reverse();
        line
    }

    /// `cells` that a path reaches, nearest to the sources first.
    fn nearest(&self, cells: &[Position]) -> Vec<Position> {
        let mut reached: Vec<_> = cells
            .iter()
            .filter_map(|&cell| Some((self.cost[index(cell)]?.to_bits(), cell)))
            .collect();
        reached.sort_unstable();
        reached.into_iter().map(|(_, cell)| cell).collect()
    }
}

/// The cells Expand claims beside those the swarm starts with: a line to the
/// nearest neutral deposit, then to the next once it holds the first, and
/// toward the enemy home only once it holds both.
fn expand_claims(view: &View) -> Vec<Position> {
    let from_home = Paths::from(view, &[view.home]);
    let deposits: Vec<_> = from_home
        .nearest(&view.neutral_deposits)
        .into_iter()
        .take(2)
        .collect();
    let (mut claims, mut sources) = (Vec::new(), vec![view.home]);
    for deposit in deposits {
        let from_source = Paths::from(view, &sources[sources.len() - 1..]);
        claims.extend(from_source.line(deposit));
        if !view.own_ground[index(deposit)] {
            return claims;
        }
        sources.push(deposit);
    }
    if let Some(enemy_home) = view.enemy_home {
        let from_enemy = Paths::from(view, &[enemy_home]);
        if let Some(&start) = from_enemy.nearest(&sources).first() {
            claims.extend(Paths::from(view, &[start]).line(enemy_home));
        }
    }
    claims
}

/// The scripted plans written in Rust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Plan {
    /// Claims a line to the nearest neutral deposit, then to the next, then
    /// toward the enemy home.
    #[default]
    Expand,
}

impl Plan {
    /// The claims the plan wants, most urgent first: the cells the swarm
    /// starts with, then its own.
    fn wanted(self, view: &View) -> Vec<Position> {
        let own = match self {
            Self::Expand => expand_claims(view),
        };
        let mut wanted = Vec::new();
        for cell in view.home_cells.iter().copied().chain(own) {
            if !wanted.contains(&cell) {
                wanted.push(cell);
            }
        }
        wanted
    }

    /// The first wanted cells not yet claimed, as the actions that claim them,
    /// for an encoded observation.
    pub fn choose(self, input: &[u8]) -> Vec<BrushAction> {
        View::decode(input).map_or_else(Vec::new, |view| self.claim(&view))
    }

    fn claim(self, view: &View) -> Vec<BrushAction> {
        self.wanted(view)
            .into_iter()
            .filter(|&cell| {
                view.reachable[index(cell)]
                    && !view.claimed[index(cell)]
                    && !view.hostile_ground[index(cell)]
            })
            .take(EDITS_PER_DECISION)
            .map(|cell| BrushAction::new(index(cell)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_view(home: Position) -> View {
        View {
            reachable: vec![true; CELLS],
            open_ground: vec![1.0; CELLS],
            claimed: vec![false; CELLS],
            own_ground: vec![false; CELLS],
            hostile_ground: vec![false; CELLS],
            home,
            home_cells: vec![home],
            enemy_home: None,
            neutral_deposits: Vec::new(),
        }
    }

    fn cells(actions: Vec<BrushAction>) -> Vec<Position> {
        actions
            .into_iter()
            .map(|action| position(action.index()))
            .collect()
    }

    #[test]
    fn expand_claims_a_one_cell_wide_line_to_the_nearest_neutral_deposit_first() {
        let mut view = open_view((14, 14));
        view.neutral_deposits = vec![(14, 20), (14, 17)];
        let wanted = Plan::Expand.wanted(&view);
        assert_eq!(
            wanted,
            [(14, 14), (14, 15), (14, 16), (14, 17)],
            "the nearer deposit, and nothing beyond it before it is held"
        );
    }

    #[test]
    fn expand_goes_on_to_the_next_deposit_once_the_first_is_held_then_toward_the_enemy() {
        let mut view = open_view((14, 14));
        view.neutral_deposits = vec![(14, 17), (14, 20)];
        view.own_ground[index((14, 17))] = true;
        let wanted = Plan::Expand.wanted(&view);
        assert_eq!(
            wanted,
            [
                (14, 14),
                (14, 15),
                (14, 16),
                (14, 17),
                (14, 18),
                (14, 19),
                (14, 20)
            ]
        );
        view.own_ground[index((14, 20))] = true;
        view.enemy_home = Some((2, 20));
        let wanted = Plan::Expand.wanted(&view);
        assert_eq!(wanted.last(), Some(&(2, 20)));
        assert!(
            wanted.contains(&(14, 20)) && wanted.len() > 7,
            "the line to the enemy starts from the held deposit nearest it"
        );
    }

    #[test]
    fn a_plan_claims_the_first_cells_it_has_not_claimed_and_no_more_than_its_pace() {
        let mut view = open_view((14, 14));
        view.neutral_deposits = vec![(14, 22)];
        view.claimed[index((14, 14))] = true;
        view.claimed[index((14, 15))] = true;
        let chosen = cells(Plan::Expand.claim(&view));
        assert_eq!(chosen, [(14, 16), (14, 17), (14, 18), (14, 19)]);
    }

    #[test]
    fn a_plan_does_not_claim_a_cell_another_swarm_holds() {
        let mut view = open_view((14, 14));
        view.neutral_deposits = vec![(14, 18)];
        view.hostile_ground[index((14, 16))] = true;
        let chosen = cells(Plan::Expand.claim(&view));
        assert_eq!(chosen, [(14, 14), (14, 15), (14, 17), (14, 18)]);
    }

    #[test]
    fn the_line_goes_around_cells_that_cannot_be_claimed() {
        let mut view = open_view((14, 14));
        view.neutral_deposits = vec![(14, 18)];
        for cell in [(14, 16), (13, 16), (12, 16)] {
            view.reachable[index(cell)] = false;
        }
        let line = Plan::Expand.wanted(&view);
        assert!(!line.contains(&(14, 16)), "{line:?} crosses the rock");
        assert_eq!(line.last(), Some(&(14, 18)));
        assert!(
            line.windows(2)
                .all(|pair| pair[0].0.abs_diff(pair[1].0) + pair[0].1.abs_diff(pair[1].1) == 1),
            "{line:?} is four-connected"
        );
    }
}
