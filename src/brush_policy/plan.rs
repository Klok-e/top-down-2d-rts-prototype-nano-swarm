//! Scripted plans: claim rules that play in place of a trained policy.
//!
//! A plan reads the observation a trained model reads and answers with the
//! same claims a player makes. `training/plans.py` plays the same rules for the
//! tools that drive a swarm from outside the game.

use std::{cmp::Reverse, collections::BinaryHeap};

use bevy::prelude::IVec2;

use super::{Board, BrushAction, CELLS, PLANES, SIDE, StrongholdState};

/// A cell of the board as (row, column).
type Position = (usize, usize);

/// A player claims at a finite pace: a plan makes at most this many edits per
/// decision.
pub const EDITS_PER_DECISION: usize = 4;

/// A plan orders its Attack once the Defenders standing in the Stronghold
/// reach this fraction of its share, or [`ATTACK_HOSTILE_ODDS`] times the
/// hostile Defenders near the target, whichever is more. `training/plans.py`
/// plays the same rule.
pub const ATTACK_READY_FRACTION: f64 = 0.75;
pub const ATTACK_HOSTILE_ODDS: f64 = 2.0;
/// A plan cancels an Attack when fewer than this fraction of the Defenders
/// that set out are alive.
pub const CANCEL_BELOW_FRACTION: f64 = 0.5;
/// Percent of its Defenders a plan gives a Stronghold for each enemy cell it
/// wants, to the largest share.
pub const SHARE_PER_WANTED_CELL: u32 = 10;
/// Cells from the target within which hostile Defenders count against an
/// Attack.
pub const NEAR_TARGET_CELLS: usize = 2;
/// The shares a Stronghold can have, in percent.
const STRONGHOLD_SHARES: [u32; 4] = [5, 10, 20, 50];

const EDGES: [(isize, isize); 4] = [(-1, 0), (0, -1), (0, 1), (1, 0)];

/// Defenders a scripted plan sets as its swarm's Defender Target for each cell
/// it claims and holds, at each decision. This is the plans' own rule, not a
/// setting of the game: `training/plans.py` plays the same one.
pub const DEFENDERS_PER_HELD_CLAIM: u32 = 4;

/// Percent of its income capacity a plan lets its Defenders' upkeep take.
pub const UPKEEP_SHARE_OF_INCOME_PERCENT: f32 = 60.0;
/// The fewest Defenders a plan asks for while the game charges upkeep.
pub const DEFENDER_TARGET_FLOOR: u32 = 16;

/// The Defender Target a scripted plan sets for a swarm that claims and holds
/// `held_claims` cells and whose ground can yield `capacity` minerals a second
/// (`income_capacity`: what its deposits give, not what it now gathers, which
/// follows its spending and so falls with its army), where each Defender costs
/// `upkeep_per_minute`: the smaller of four for each cell and the Defenders
/// whose upkeep is at most 60 percent of the capacity, never below 16. Without
/// upkeep the Defenders cost nothing to keep and four for each cell stands.
/// `training/plans.py` plays the same rule.
pub fn defender_target(held_claims: usize, capacity: f32, upkeep_per_minute: f32) -> u32 {
    let wanted = DEFENDERS_PER_HELD_CLAIM.saturating_mul(held_claims as u32);
    if upkeep_per_minute <= 0.0 {
        return wanted;
    }
    let affordable = (UPKEEP_SHARE_OF_INCOME_PERCENT * capacity.max(0.0) * 60.0
        / (100.0 * upkeep_per_minute))
        .floor() as u32;
    wanted.min(affordable).max(DEFENDER_TARGET_FLOOR)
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
    /// The share of each cell that is a Stronghold of the swarm, in percent, or zero.
    pub stronghold: Vec<u32>,
    /// Defenders each Stronghold's share asks for.
    pub share_size: Vec<u32>,
    /// Called Defenders standing in each Stronghold.
    pub standing: Vec<u32>,
    /// Strongholds with an Attack out.
    pub attack_from: Vec<bool>,
    /// At each cell the swarm attacks: living members of the Wave and those
    /// that set out.
    ///
    /// Several Attacks at one target count together.
    pub attack_alive: Vec<u32>,
    pub set_out: Vec<u32>,
    /// Cells the swarm attacks.
    pub attacked: Vec<bool>,
    /// Hostile Defenders in each cell.
    pub hostile_count: Vec<u32>,
}

/// A Stronghold or Attack order a plan gives, as the player gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmyOrder {
    /// Give the cell's Stronghold this share, making it one if it is not.
    Stronghold {
        cell: IVec2,
        share: u32,
    },
    /// Take the cell's share away.
    Clear {
        cell: IVec2,
    },
    Attack {
        from: IVec2,
        target: IVec2,
    },
    Cancel {
        target: IVec2,
    },
}

/// A count a plane shows on the square-root scale of `encoding`.
fn count(value: u8) -> u32 {
    let share = f64::from(value) / 255.0;
    (share * share * 64.0).round() as u32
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
    /// The view with the counts the observation's planes saturate replaced by
    /// the game's own, from the swarm's `own` Strongholds. `board` places
    /// their cells.
    pub fn with_exact_counts(mut self, own: &[StrongholdState], board: Board) -> Self {
        for counts in [
            &mut self.share_size,
            &mut self.standing,
            &mut self.attack_alive,
            &mut self.set_out,
        ] {
            counts.fill(0);
        }
        self.attacked.fill(false);
        for stronghold in own {
            if let Some(at) = board.index(stronghold.cell) {
                self.share_size[at] = stronghold.size;
                self.standing[at] = stronghold.standing;
            }
            if let Some(attack) = stronghold.attack
                && let Some(at) = board.index(attack.target)
            {
                self.attack_alive[at] += attack.alive;
                self.set_out[at] += attack.set_out;
                self.attacked[at] = true;
            }
        }
        self
    }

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
        let counts =
            |name: &str| Some(plane(name)?.iter().map(|&it| count(it)).collect::<Vec<_>>());
        Some(Self {
            stronghold: plane("OwnStronghold")?
                .iter()
                .map(|&it| (f64::from(it) * 100.0 / 255.0).round() as u32)
                .collect(),
            share_size: counts("OwnShareSize")?,
            standing: counts("OwnStanding")?,
            attack_from: flags("OwnAttackFrom")?,
            attack_alive: counts("OwnAttack")?,
            set_out: counts("OwnSetOut")?,
            attacked: counts("OwnAttack")?
                .into_iter()
                .zip(counts("OwnSetOut")?)
                .map(|(alive, set_out)| alive > 0 || set_out > 0)
                .collect(),
            hostile_count: counts("HostileCount")?,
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

    /// The Stronghold and Attack orders the plan gives for an encoded
    /// observation of `board`.
    ///
    /// `own` is the swarm's Strongholds: the plan reads their counts from
    /// them, not from the planes, which stop at 64.
    pub fn orders(self, input: &[u8], board: Board, own: &[StrongholdState]) -> Vec<ArmyOrder> {
        View::decode(input).map_or_else(Vec::new, |view| {
            let view = view.with_exact_counts(own, board);
            self.army(&view, |cell| board.cell(index(cell)))
        })
    }

    /// The orders that take the enemy cells the plan wants: it makes the held
    /// cell nearest the first of them a Stronghold with the smallest share
    /// that is at least a tenth for each, orders the Attack once the Defenders
    /// standing there are enough, cancels one that has lost half its Wave, and
    /// takes the share from a Stronghold it no longer needs.
    fn army(self, view: &View, cell_of: impl Fn(Position) -> IVec2) -> Vec<ArmyOrder> {
        let mut orders = Vec::new();
        for cell in (0..CELLS).filter(|&cell| {
            view.set_out[cell] > 0
                && (f64::from(view.attack_alive[cell]))
                    < CANCEL_BELOW_FRACTION * f64::from(view.set_out[cell])
        }) {
            orders.push(ArmyOrder::Cancel {
                target: cell_of(position(cell)),
            });
        }
        let wanted: Vec<_> = self
            .wanted(view)
            .into_iter()
            .filter(|&cell| view.hostile_ground[index(cell)])
            .collect();
        // A Stronghold whose Attack is out stays where it is.
        let attacking = (0..CELLS)
            .find(|&cell| view.attack_from[cell])
            .map(position);
        let from = attacking.or_else(|| {
            let first = *wanted.first()?;
            (0..CELLS)
                .filter(|&cell| view.own_ground[cell])
                .map(position)
                .min_by_key(|&cell| {
                    (
                        cell.0.abs_diff(first.0) + cell.1.abs_diff(first.1),
                        index(cell),
                    )
                })
        });
        for cell in (0..CELLS).filter(|&cell| {
            view.stronghold[cell] > 0 && !view.attack_from[cell] && Some(position(cell)) != from
        }) {
            orders.push(ArmyOrder::Clear {
                cell: cell_of(position(cell)),
            });
        }
        let (Some(from), Some(&first)) = (from, wanted.first()) else {
            return orders;
        };
        let needed = SHARE_PER_WANTED_CELL * wanted.len() as u32;
        let share = STRONGHOLD_SHARES
            .into_iter()
            .find(|&share| share >= needed)
            .unwrap_or(STRONGHOLD_SHARES[STRONGHOLD_SHARES.len() - 1]);
        if view.stronghold[index(from)] != share {
            orders.push(ArmyOrder::Stronghold {
                cell: cell_of(from),
                share,
            });
            return orders;
        }
        let hostile_near: u32 = (0..CELLS)
            .map(position)
            .filter(|cell| {
                cell.0.abs_diff(first.0) <= NEAR_TARGET_CELLS
                    && cell.1.abs_diff(first.1) <= NEAR_TARGET_CELLS
            })
            .map(|cell| view.hostile_count[index(cell)])
            .sum();
        let ready = (ATTACK_READY_FRACTION * f64::from(view.share_size[index(from)]))
            .max(ATTACK_HOSTILE_ODDS * f64::from(hostile_near));
        let standing = view.standing[index(from)];
        if !view.attack_from[index(from)]
            && !view.attacked[index(first)]
            && standing > 0
            && f64::from(standing) >= ready
        {
            orders.push(ArmyOrder::Attack {
                from: cell_of(from),
                target: cell_of(first),
            });
        }
        orders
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

    #[test]
    fn the_target_is_four_for_each_held_cell_unless_upkeep_makes_that_unaffordable() {
        // Without upkeep four for each cell stands, whatever the income.
        assert_eq!(defender_target(12, 0.0, 0.0), 48);
        assert_eq!(defender_target(3, 9.0, 0.0), 12);
        // 4 minerals a second at 3 a minute each: 60 percent keeps 48.
        assert_eq!(defender_target(100, 4.0, 3.0), 48);
        assert_eq!(defender_target(10, 4.0, 3.0), 40, "four a cell is smaller");
        // Capacity, not income, sets the limit: a swarm that has lost its army
        // and so gathers nothing keeps what its deposits can pay for.
        assert_eq!(defender_target(100, 7.5, 3.0), 90);
        assert_eq!(defender_target(10, 7.5, 3.0), 40);
        // Never below 16.
        assert_eq!(defender_target(100, 0.0, 3.0), 16);
        assert_eq!(defender_target(2, 4.0, 3.0), 16);
        assert_eq!(defender_target(100, 0.5, 3.0), 16);
    }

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
            stronghold: vec![0; CELLS],
            share_size: vec![0; CELLS],
            standing: vec![0; CELLS],
            attack_from: vec![false; CELLS],
            attack_alive: vec![0; CELLS],
            set_out: vec![0; CELLS],
            attacked: vec![false; CELLS],
            hostile_count: vec![0; CELLS],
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

    fn at(cell: Position) -> IVec2 {
        IVec2::new(cell.1 as i32, cell.0 as i32)
    }

    /// The swarm holds a row west of the enemy home, which the enemy holds
    /// with `enemy_cells` more cells beside it, all on the Expand line.
    fn front(enemy_cells: usize) -> View {
        let mut view = open_view((14, 8));
        view.enemy_home = Some((14, 20));
        for column in 8..=10 {
            view.own_ground[index((14, column))] = true;
        }
        for column in (20 - enemy_cells + 1)..=20 {
            view.hostile_ground[index((14, column))] = true;
        }
        view
    }

    #[test]
    fn without_a_wanted_enemy_cell_a_plan_gives_no_order() {
        let mut view = front(1);
        view.hostile_ground = vec![false; CELLS];
        assert_eq!(Plan::Expand.army(&view, at), []);
    }

    #[test]
    fn a_plan_makes_the_held_cell_nearest_the_first_wanted_enemy_cell_a_stronghold() {
        let view = front(1);
        assert_eq!(
            Plan::Expand.army(&view, at),
            [ArmyOrder::Stronghold {
                cell: IVec2::new(10, 14),
                share: 10
            }]
        );
    }

    #[test]
    fn the_share_is_the_smallest_that_is_a_tenth_for_each_wanted_cell_and_at_most_half() {
        for (wanted, share) in [(1, 10), (2, 20), (3, 50), (4, 50), (9, 50)] {
            let view = front(wanted);
            let orders = Plan::Expand.army(&view, at);
            assert!(
                orders.contains(&ArmyOrder::Stronghold {
                    cell: IVec2::new(10, 14),
                    share
                }),
                "{wanted} wanted cells: {orders:?}"
            );
        }
    }

    /// `front(1)` with its Stronghold made: 10 percent of 20 Defenders.
    fn stronghold_ready(standing: u32, hostile_near: u32) -> View {
        let mut view = front(1);
        let cell = index((14, 10));
        view.stronghold[cell] = 10;
        view.share_size[cell] = 20;
        view.standing[cell] = standing;
        view.hostile_count[index((14, 19))] = hostile_near;
        view
    }

    #[test]
    fn a_plan_orders_the_attack_when_the_defenders_standing_reach_three_quarters_of_the_share() {
        let attack = ArmyOrder::Attack {
            from: IVec2::new(10, 14),
            target: IVec2::new(20, 14),
        };
        assert_eq!(Plan::Expand.army(&stronghold_ready(14, 0), at), []);
        assert_eq!(Plan::Expand.army(&stronghold_ready(15, 0), at), [attack]);
    }

    #[test]
    fn it_waits_for_twice_the_hostile_defenders_near_the_target_when_that_is_more() {
        let attack = ArmyOrder::Attack {
            from: IVec2::new(10, 14),
            target: IVec2::new(20, 14),
        };
        assert_eq!(Plan::Expand.army(&stronghold_ready(19, 10), at), []);
        assert_eq!(Plan::Expand.army(&stronghold_ready(20, 10), at), [attack]);
        // Hostile Defenders three cells away do not count.
        let mut far = stronghold_ready(15, 0);
        far.hostile_count[index((14, 23))] = 30;
        assert_eq!(Plan::Expand.army(&far, at), [attack]);
    }

    #[test]
    fn it_orders_no_second_attack_while_one_is_out() {
        let mut view = stronghold_ready(20, 0);
        view.attack_from[index((14, 10))] = true;
        view.attack_alive[index((14, 20))] = 20;
        view.set_out[index((14, 20))] = 20;
        assert_eq!(Plan::Expand.army(&view, at), []);
    }

    #[test]
    fn it_cancels_when_fewer_than_half_of_those_that_set_out_are_alive() {
        let mut view = stronghold_ready(0, 0);
        view.attack_from[index((14, 10))] = true;
        view.set_out[index((14, 20))] = 10;
        view.attack_alive[index((14, 20))] = 5;
        assert_eq!(Plan::Expand.army(&view, at), [], "half are alive");
        view.attack_alive[index((14, 20))] = 4;
        assert_eq!(
            Plan::Expand.army(&view, at),
            [ArmyOrder::Cancel {
                target: IVec2::new(20, 14)
            }]
        );
    }

    #[test]
    fn a_stronghold_the_plan_no_longer_needs_is_cleared_unless_its_attack_is_out() {
        let mut view = stronghold_ready(0, 0);
        let (idle, busy) = (index((14, 8)), index((14, 9)));
        view.stronghold[idle] = 5;
        view.stronghold[busy] = 5;
        view.attack_from[busy] = true;
        view.stronghold[busy] = 10;
        view.set_out[index((14, 30))] = 4;
        view.attack_alive[index((14, 30))] = 4;
        assert_eq!(
            Plan::Expand.army(&view, at),
            [
                ArmyOrder::Clear {
                    cell: IVec2::new(8, 14)
                },
                ArmyOrder::Clear {
                    cell: IVec2::new(10, 14)
                }
            ],
            "the Stronghold with the Attack out stays and the others go"
        );
    }

    #[test]
    fn a_stronghold_whose_attack_is_out_is_not_moved_and_no_second_attack_is_ordered_at_its_target()
    {
        // The Attack is out from a cell farther from the first wanted enemy
        // cell than the nearest held one.
        let mut view = stronghold_ready(20, 0);
        let (busy, nearest, target) = (index((14, 8)), index((14, 10)), index((14, 20)));
        view.stronghold[busy] = 10;
        view.attack_from[busy] = true;
        view.attacked[target] = true;
        view.attack_alive[target] = 20;
        view.set_out[target] = 20;
        view.stronghold[nearest] = 0;
        assert_eq!(Plan::Expand.army(&view, at), []);
        // Nor does a Stronghold that is ready order at a target already attacked.
        let mut view = stronghold_ready(20, 0);
        view.attacked[target] = true;
        assert_eq!(Plan::Expand.army(&view, at), []);
    }

    /// `front(1)`'s Stronghold with counts above those the planes show.
    fn exact(size: u32, standing: u32, attack: Option<(u32, u32)>) -> View {
        let board = Board::for_home(bevy::prelude::Vec2::ZERO);
        let cell = board.cell(index((14, 10)));
        let target = board.cell(index((14, 20)));
        let state = StrongholdState {
            owner: crate::nanobot::SwarmId::PLAYER,
            cell,
            share: 10,
            size,
            standing,
            attack: attack.map(|(alive, set_out)| crate::brush_policy::AttackState {
                target,
                alive,
                set_out,
            }),
        };
        let mut view = front(1);
        view.stronghold[index((14, 10))] = 10;
        view.with_exact_counts(&[state], board)
    }

    #[test]
    fn the_plan_reads_counts_above_the_planes_limit_exactly() {
        let board = Board::for_home(bevy::prelude::Vec2::ZERO);
        let at = |cell: Position| board.cell(index(cell));
        // 150 Defenders at a share that asks for 75: ready at 56.25.
        assert_eq!(Plan::Expand.army(&exact(75, 56, None), at), []);
        assert_eq!(
            Plan::Expand.army(&exact(75, 57, None), at),
            [ArmyOrder::Attack {
                from: at((14, 10)),
                target: at((14, 20)),
            }]
        );
        // A Wave of 75 is cancelled below 37.5 alive.
        let cancel = [ArmyOrder::Cancel {
            target: at((14, 20)),
        }];
        assert_eq!(Plan::Expand.army(&exact(75, 0, Some((37, 75))), at), cancel);
        assert_eq!(Plan::Expand.army(&exact(75, 0, Some((38, 75))), at), []);
    }

    #[test]
    fn attacks_at_one_target_count_together() {
        let board = Board::for_home(bevy::prelude::Vec2::ZERO);
        let target = board.cell(index((14, 20)));
        let state = |cell: Position, alive, set_out| StrongholdState {
            owner: crate::nanobot::SwarmId::PLAYER,
            cell: board.cell(index(cell)),
            share: 50,
            size: 80,
            standing: 0,
            attack: Some(crate::brush_policy::AttackState {
                target,
                alive,
                set_out,
            }),
        };
        let view =
            front(1).with_exact_counts(&[state((14, 8), 30, 40), state((14, 9), 50, 60)], board);
        let at = index((14, 20));
        assert_eq!((view.attack_alive[at], view.set_out[at]), (80, 100));
        assert!(view.attacked[at]);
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
