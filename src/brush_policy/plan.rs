//! Scripted plans: claim rules that play in place of a trained policy.
//!
//! A plan reads the observation a trained model reads and answers with the
//! same claims a player makes. `training/plans.py` plays the same rules for the
//! tools that drive a swarm from outside the game.

use std::{cmp::Reverse, collections::BinaryHeap};

use bevy::prelude::IVec2;

use super::{Board, BrushAction, CELLS, PLANES, SIDE, StrongholdState};
pub use crate::nanobot::ATTACK_ODDS_MARGIN;
use crate::{
    nanobot::{HostileDefender, defender_strength_multiplier, hostile_defenders_near},
    tuning::Tuning,
};

/// A cell of the board as (row, column).
type Position = (usize, usize);

/// A player claims at a finite pace: a plan makes at most this many edits per
/// decision.
pub const EDITS_PER_DECISION: usize = 4;

/// A plan orders its Attack once the Defenders standing in the Stronghold
/// reach this fraction of its share, or the odds ([`ArmyRules::odds`]) times
/// the hostile Defenders near the target, whichever is more, except against a
/// target few Defenders stand near ([`FEW_HOSTILE_DEFENDERS`]).
/// `training/plans.py` plays the same odds.
pub const ATTACK_READY_FRACTION: f64 = 0.75;
/// Hostile Defenders near a target at or below which the plan attacks as soon
/// as [`FINISHING_WAVE`] stand in its Stronghold, without waiting for its
/// share: it finishes undefended ground.
pub const FEW_HOSTILE_DEFENDERS: u32 = 4;
/// The Wave a plan sends against a target few Defenders defend.
pub const FINISHING_WAVE: u32 = 8;
/// A target one cell further in than the enemy cells that touch the plan's
/// ground is chosen only when its loss cuts off more than this many enemy
/// cells and no more than [`FEW_HOSTILE_DEFENDERS`] stand near it.
pub const NECK_MIN_CUT: u32 = 3;
/// Defenders a cut-off enemy cell is worth against the hostile Defenders near
/// a target: the plans' own rule of Defenders for a held cell.
pub const CUT_VALUE: f64 = DEFENDERS_PER_HELD_CLAIM as f64;
/// What a cell that stands between the swarm's cut-off ground and the rest is
/// worth to attack, for each of its cut-off cells: the ground it would win
/// back, at the value of ground the enemy loses.
pub const REJOIN_VALUE: f64 = CUT_VALUE;
/// A front of this many of the plan's own cells touching the enemy's is long:
/// its Stronghold takes at most [`LONG_FRONT_MAX_SHARE`] percent, so the rest
/// of the Defenders can keep every Front Cell manned.
pub const LONG_FRONT_CELLS: usize = 6;
pub const LONG_FRONT_MAX_SHARE: u32 = 20;
/// A plan cancels an Attack when fewer than this fraction of the Defenders
/// that set out are alive.
pub const CANCEL_BELOW_FRACTION: f64 = 0.5;
/// Percent of its Defenders a plan gives a Stronghold for each enemy cell it
/// wants, to the largest share.
pub const SHARE_PER_WANTED_CELL: u32 = 10;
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
    /// Those of them that are cut off from the swarm's live ground.
    pub own_cut_off: Vec<bool>,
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
    /// The Defenders of other swarms as the Threat response sees them: the
    /// game's own list, not the observation's count planes, which stop at 64 a
    /// cell. Empty until [`View::with_exact_counts`] gives it.
    pub hostile: Vec<HostileDefender>,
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
    /// the game's own, from the swarm's `own` Strongholds, and the Defenders of
    /// other swarms given. `board` places their cells.
    pub fn with_exact_counts(
        mut self,
        own: &[StrongholdState],
        hostile: &[HostileDefender],
        board: Board,
    ) -> Self {
        self.hostile = hostile.to_vec();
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
            hostile: Vec::new(),
            reachable: flags("Reachable")?,
            open_ground: plane("OpenGround")?
                .iter()
                .map(|&it| f64::from(it) / 255.0)
                .collect(),
            claimed: flags("OwnClaim")?,
            home,
            home_cells: starting_cells(home, first("OwnDeposit"), &own_ground),
            own_cut_off: flags("OwnCutOff")?,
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

/// What the attack decisions read from the game's tuning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmyRules {
    /// Attackers wanted for each hostile Defender near the target: what the
    /// Held Ground buff makes a Defender on its own live ground worth in a
    /// fight (its attack times what its defence adds), times
    /// [`ATTACK_ODDS_MARGIN`].
    pub odds: f64,
}

impl ArmyRules {
    pub fn from_tuning(tuning: &Tuning) -> Self {
        Self {
            odds: f64::from(defender_strength_multiplier(true, tuning)) * ATTACK_ODDS_MARGIN,
        }
    }
}

impl Default for ArmyRules {
    fn default() -> Self {
        Self::from_tuning(&Tuning::default())
    }
}

/// What it takes for the swarm's cut-off ground to rejoin the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rejoin {
    /// Unheld cells to claim, nearest the live ground first.
    claims: Vec<Position>,
    /// The enemy cell on the way that holds the grounds apart.
    blocker: Option<Position>,
    /// The swarm's cut-off cells.
    cut_off: usize,
}

/// The enemy cell a plan attacks and what it knows of it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TargetChoice {
    target: Position,
    /// The plan's own cell the Stronghold stands on.
    from: Position,
    /// Hostile Defenders within the reach of the target.
    hostile_near: u32,
    /// Enemy cells the plan could take from its ground.
    takeable: usize,
}

impl View {
    /// Whether the cell is the swarm's live ground: held and not cut off. A
    /// Stronghold and an Attack are launched only from live ground.
    fn is_live(&self, cell: Position) -> bool {
        self.own_ground[index(cell)] && !self.own_cut_off[index(cell)]
    }

    /// Enemy cells edge-adjacent to a cell of the swarm's live ground.
    fn touching_enemy(&self) -> Vec<Position> {
        (0..CELLS)
            .map(position)
            .filter(|&cell| {
                self.hostile_ground[index(cell)]
                    && edge_neighbours(cell).any(|next| self.is_live(next))
            })
            .collect()
    }

    /// The swarm's live cells that touch an enemy cell: its front.
    fn front_cells(&self) -> usize {
        (0..CELLS)
            .map(position)
            .filter(|&cell| {
                self.is_live(cell)
                    && edge_neighbours(cell).any(|next| self.hostile_ground[index(next)])
            })
            .count()
    }

    /// The hostile Defenders an Attack at the game cell `target` would meet:
    /// the count the player's targeting line shows.
    fn hostile_within(&self, target: IVec2) -> u32 {
        hostile_defenders_near(target, &self.hostile)
    }

    /// Enemy cells cut off from the part of its ground that is live once
    /// `removed` is taken, counting cells by edge adjacency. The live part is
    /// the largest, as the game keeps the network standing in the most cells;
    /// of equal parts the one holding the lowest cell, as the game does when
    /// neither is the incumbent and none has more structures.
    fn cut_off_without(&self, removed: Option<Position>) -> usize {
        let enemy = |cell: Position| self.hostile_ground[index(cell)] && Some(cell) != removed;
        let total = (0..CELLS).map(position).filter(|&cell| enemy(cell)).count();
        let mut seen = vec![false; CELLS];
        let mut best = 0;
        for start in (0..CELLS).map(position).filter(|&cell| enemy(cell)) {
            if seen[index(start)] {
                continue;
            }
            let mut part = vec![start];
            seen[index(start)] = true;
            let mut next = 0;
            while next < part.len() {
                let cell = part[next];
                next += 1;
                for step in edge_neighbours(cell) {
                    if enemy(step) && !seen[index(step)] {
                        seen[index(step)] = true;
                        part.push(step);
                    }
                }
            }
            best = best.max(part.len());
        }
        total - best
    }

    /// How the swarm's cut-off ground rejoins the rest: the cheapest line over
    /// cells nobody holds, or through an enemy cell at a high price, from its
    /// live ground to a cut-off cell. `claims` are the unheld cells before the
    /// first enemy cell on the line, the whole line when it has none; that
    /// first enemy cell, if any, is what holds the ground apart.
    fn rejoin(&self) -> Rejoin {
        let cut_off = (0..CELLS).filter(|&cell| self.own_cut_off[cell]).count();
        let none = Rejoin {
            claims: Vec::new(),
            blocker: None,
            cut_off,
        };
        if cut_off == 0 {
            return none;
        }
        const ENEMY_STEP: u32 = 100;
        let live = |cell: usize| self.own_ground[cell] && !self.own_cut_off[cell];
        let mut cost = vec![u32::MAX; CELLS];
        let mut previous = vec![None; CELLS];
        let mut heap = BinaryHeap::new();
        for cell in (0..CELLS).filter(|&cell| live(cell)) {
            cost[cell] = 0;
            heap.push(Reverse((0u32, cell)));
        }
        let mut reached = None;
        while let Some(Reverse((spent, cell))) = heap.pop() {
            if spent > cost[cell] {
                continue;
            }
            if self.own_cut_off[cell] {
                reached = Some(cell);
                break;
            }
            for step in edge_neighbours(position(cell)).map(index) {
                if !self.reachable[step] && !self.own_ground[step] {
                    continue;
                }
                let price = if self.own_ground[step] {
                    0
                } else if self.hostile_ground[step] {
                    ENEMY_STEP
                } else {
                    1
                };
                if spent + price < cost[step] {
                    cost[step] = spent + price;
                    previous[step] = Some(cell);
                    heap.push(Reverse((spent + price, step)));
                }
            }
        }
        let Some(mut at) = reached else {
            return none;
        };
        let mut line = vec![at];
        while let Some(before) = previous[at] {
            line.push(before);
            at = before;
        }
        line.reverse();
        let blocker = line
            .iter()
            .copied()
            .find(|&cell| self.hostile_ground[cell])
            .map(position);
        let claims = line
            .into_iter()
            .take_while(|&cell| !self.hostile_ground[cell])
            .filter(|&cell| !self.own_ground[cell] && !self.claimed[cell])
            .map(position)
            .collect();
        Rejoin {
            claims,
            blocker,
            cut_off,
        }
    }

    /// The enemy cell to attack. The candidates are the enemy cells that touch
    /// the plan's own ground, and a cell one further in whose loss cuts off
    /// more than [`NECK_MIN_CUT`] enemy cells while few Defenders stand near
    /// it. Each scores the enemy cells its loss cuts off, at [`CUT_VALUE`]
    /// Defenders each, less the hostile Defenders near it: a lightly held neck
    /// comes before a strongly held one and before a cell that cuts nothing.
    /// Ties go to the lowest board index. The Stronghold stands on the plan's
    /// cell beside the target, the one that is already a Stronghold first.
    fn choose_target(&self, cell_of: &impl Fn(Position) -> IVec2) -> Option<TargetChoice> {
        let touching = self.touching_enemy();
        if touching.is_empty() {
            return None;
        }
        let baseline = self.cut_off_without(None);
        let rejoin = self.rejoin();
        let deeper = (0..CELLS)
            .map(position)
            .filter(|&cell| {
                self.hostile_ground[index(cell)]
                    && !touching.contains(&cell)
                    && edge_neighbours(cell).any(|next| touching.contains(&next))
            })
            .collect::<Vec<_>>();
        let mut best: Option<(f64, Position, u32)> = None;
        for (cell, is_deep) in touching
            .iter()
            .map(|&cell| (cell, false))
            .chain(deeper.into_iter().map(|cell| (cell, true)))
        {
            let hostile_near = self.hostile_within(cell_of(cell));
            let gain = self.cut_off_without(Some(cell)).saturating_sub(baseline) as u32;
            if is_deep
                && Some(cell) != rejoin.blocker
                && (gain <= NECK_MIN_CUT || hostile_near > FEW_HOSTILE_DEFENDERS)
            {
                continue;
            }
            let rejoins = if Some(cell) == rejoin.blocker {
                REJOIN_VALUE * rejoin.cut_off as f64
            } else {
                0.0
            };
            let score = CUT_VALUE * f64::from(gain) + rejoins - f64::from(hostile_near);
            let better = best.is_none_or(|(top, other, _)| {
                score > top || (score == top && index(cell) < index(other))
            });
            if better {
                best = Some((score, cell, hostile_near));
            }
        }
        let (_, target, hostile_near) = best?;
        let beside = (0..CELLS)
            .map(position)
            .filter(|&cell| self.is_live(cell))
            .min_by_key(|&cell| {
                (
                    cell.0.abs_diff(target.0) + cell.1.abs_diff(target.1),
                    self.stronghold[index(cell)] == 0,
                    index(cell),
                )
            })?;
        Some(TargetChoice {
            target,
            from: beside,
            hostile_near,
            takeable: touching.len(),
        })
    }
}

/// The scripted plans written in Rust.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Plan {
    /// Claims a line to the nearest neutral deposit, then to the next, then
    /// toward the enemy home.
    #[default]
    Expand,
}

impl Plan {
    /// The claims the plan wants, most urgent first: the cells the swarm
    /// starts with, those that join its cut-off ground to the rest, then its
    /// own.
    fn wanted(self, view: &View) -> Vec<Position> {
        let own = match self {
            Self::Expand => expand_claims(view),
        };
        let mut wanted = Vec::new();
        let rejoin = view.rejoin().claims;
        for cell in view.home_cells.iter().copied().chain(rejoin).chain(own) {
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
    /// `own` is the swarm's Strongholds and `hostile` the Defenders of the
    /// other swarms: the plan reads their counts from them, not from the
    /// planes, which stop at 64.
    pub fn orders(
        self,
        input: &[u8],
        board: Board,
        own: &[StrongholdState],
        hostile: &[HostileDefender],
        tuning: &Tuning,
    ) -> Vec<ArmyOrder> {
        let rules = ArmyRules::from_tuning(tuning);
        View::decode(input).map_or_else(Vec::new, |view| {
            let view = view.with_exact_counts(own, hostile, board);
            self.army(&view, &rules, |cell| board.cell(index(cell)))
        })
    }

    /// The orders that take the enemy cells the plan can take: it pushes
    /// cell by cell, because a Wave that walks deep into enemy ground dies
    /// strung out. The target is chosen by [`View::choose_target`]; the plan
    /// makes the held cell beside it a Stronghold with the smallest share that
    /// is at least a tenth for each target it could take and, against many
    /// hostile Defenders, enough for the odds, orders the Attack once the
    /// Defenders standing there are enough, cancels one that has lost half its
    /// Wave, and takes the share from a Stronghold it no longer needs. After a
    /// win the next decision picks the next target and moves the Stronghold
    /// with the ground.
    fn army(
        self,
        view: &View,
        rules: &ArmyRules,
        cell_of: impl Fn(Position) -> IVec2,
    ) -> Vec<ArmyOrder> {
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
        // A Stronghold whose Attack is out stays where it is.
        let attacking = (0..CELLS)
            .find(|&cell| view.attack_from[cell])
            .map(position);
        let choice = view.choose_target(&cell_of);
        let from = attacking.or_else(|| choice.as_ref().map(|choice| choice.from));
        for cell in (0..CELLS).filter(|&cell| {
            view.stronghold[cell] > 0 && !view.attack_from[cell] && Some(position(cell)) != from
        }) {
            orders.push(ArmyOrder::Clear {
                cell: cell_of(position(cell)),
            });
        }
        if attacking.is_some() {
            return orders;
        }
        let (Some(from), Some(choice)) = (from, choice) else {
            return orders;
        };
        let target = choice.target;
        let stronghold = index(from);
        let needed = SHARE_PER_WANTED_CELL * choice.takeable as u32;
        // With a Stronghold to read its Defenders from, the share must also
        // ask for the odds against the Defenders that will come.
        let living = (view.stronghold[stronghold] > 0).then(|| {
            f64::from(view.share_size[stronghold]) * 100.0 / f64::from(view.stronghold[stronghold])
        });
        let for_odds = living.map_or(0, |living| {
            (100.0 * rules.odds * f64::from(choice.hostile_near) / living).ceil() as u32
        });
        let cap = if view.front_cells() >= LONG_FRONT_CELLS {
            LONG_FRONT_MAX_SHARE
        } else {
            STRONGHOLD_SHARES[STRONGHOLD_SHARES.len() - 1]
        };
        let share = STRONGHOLD_SHARES
            .into_iter()
            .find(|&share| share >= needed.max(for_odds))
            .unwrap_or(STRONGHOLD_SHARES[STRONGHOLD_SHARES.len() - 1])
            .min(cap);
        if view.stronghold[stronghold] != share {
            orders.push(ArmyOrder::Stronghold {
                cell: cell_of(from),
                share,
            });
            return orders;
        }
        let size = view.share_size[stronghold];
        let ready = if choice.hostile_near <= FEW_HOSTILE_DEFENDERS {
            // A finishing Wave still has the odds against the few that stand.
            f64::from(FINISHING_WAVE.min(size)).max(rules.odds * f64::from(choice.hostile_near))
        } else {
            (ATTACK_READY_FRACTION * f64::from(size))
                .max(rules.odds * f64::from(choice.hostile_near))
        };
        let standing = view.standing[stronghold];
        if !view.attacked[index(target)] && standing > 0 && f64::from(standing) >= ready {
            orders.push(ArmyOrder::Attack {
                from: cell_of(from),
                target: cell_of(target),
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
    use crate::nanobot::ResponsePost;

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
            own_cut_off: vec![false; CELLS],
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
            hostile: Vec::new(),
        }
    }

    fn cells(actions: Vec<BrushAction>) -> Vec<Position> {
        actions
            .into_iter()
            .map(|action| position(action.index()))
            .collect()
    }

    #[test]
    fn the_plan_counts_hostiles_within_the_reach_as_the_targeting_line_does() {
        let mut view = open_view((14, 14));
        for (cell, count) in [
            ((14, 11), 4),
            ((11, 14), 3),
            ((17, 17), 1),
            ((14, 10), 9),
            ((18, 14), 5),
        ] {
            set_hostile(&mut view, cell, count);
        }
        assert_eq!(view.hostile_within(at((14, 14))), 8);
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

    /// `count` Defenders of the other swarm in the board cell `cell`, posted
    /// there as they stand, replacing those already there.
    fn set_hostile(view: &mut View, cell: Position, count: u32) {
        view.hostile.retain(|hostile| hostile.cell != at(cell));
        view.hostile.extend((0..count).map(|_| HostileDefender {
            cell: at(cell),
            post: ResponsePost::at(at(cell), Some(3)),
            available: true,
        }));
    }

    fn army(view: &View) -> Vec<ArmyOrder> {
        Plan::Expand.army(view, &ArmyRules::default(), at)
    }

    /// The swarm holds a row, which the enemy holds `enemy_cells` more cells
    /// beside, so only the first touches its ground.
    fn front(enemy_cells: usize) -> View {
        let mut view = open_view((14, 8));
        for column in 8..=10 {
            view.own_ground[index((14, column))] = true;
        }
        for column in 11..11 + enemy_cells {
            view.hostile_ground[index((14, column))] = true;
        }
        view
    }

    /// The swarm holds a column that the enemy holds a column beside, `width`
    /// cells long: every enemy cell touches its ground.
    fn wide_front(width: usize) -> View {
        let mut view = open_view((14, 8));
        for row in 14..14 + width {
            view.own_ground[index((row, 10))] = true;
            view.hostile_ground[index((row, 11))] = true;
        }
        view
    }

    #[test]
    fn without_an_enemy_cell_touching_its_ground_a_plan_gives_no_order() {
        let mut view = front(1);
        view.hostile_ground = vec![false; CELLS];
        view.hostile_ground[index((14, 13))] = true;
        assert_eq!(army(&view), []);
    }

    #[test]
    fn a_plan_makes_the_held_cell_beside_the_enemy_cell_a_stronghold() {
        assert_eq!(
            army(&front(1)),
            [ArmyOrder::Stronghold {
                cell: IVec2::new(10, 14),
                share: 10
            }]
        );
    }

    #[test]
    fn the_share_is_a_tenth_for_each_enemy_cell_it_can_take_at_most_half_and_a_fifth_on_a_long_front()
     {
        for (touching, share) in [(1, 10), (2, 20), (3, 50), (5, 50), (6, 20), (9, 20)] {
            let orders = army(&wide_front(touching));
            assert!(
                orders
                    .iter()
                    .any(|order| matches!(order, ArmyOrder::Stronghold { share: given, .. } if *given == share)),
                "{touching} cells: {orders:?}"
            );
        }
    }

    /// `front(1)`'s Stronghold of `share` percent with `size` Defenders asked
    /// for, `standing` of them in it and `hostile_near` hostile Defenders in
    /// the target.
    fn stronghold_ready(share: u32, size: u32, standing: u32, hostile_near: u32) -> View {
        let mut view = front(1);
        let cell = index((14, 10));
        view.stronghold[cell] = share;
        view.share_size[cell] = size;
        view.standing[cell] = standing;
        set_hostile(&mut view, (14, 11), hostile_near);
        view
    }

    fn attack() -> ArmyOrder {
        ArmyOrder::Attack {
            from: IVec2::new(10, 14),
            target: IVec2::new(11, 14),
        }
    }

    #[test]
    fn the_odds_are_what_the_held_ground_buff_makes_a_defender_worth_plus_a_margin() {
        use crate::tuning::Tuning;
        // +50 percent attack and defence: 1.5 times 2.5 / 2, times 1.25.
        assert!((ArmyRules::default().odds - 1.875 * 1.25).abs() < 1e-6);
        let mut tuning = Tuning::default();
        tuning.held_ground.held_attack_bonus = 0.25;
        tuning.held_ground.held_defense_bonus = 0.25;
        // 1.25 times 2.25 / 2, times 1.25.
        assert!((ArmyRules::from_tuning(&tuning).odds - 1.40625 * 1.25).abs() < 1e-6);
        tuning.held_ground.held_attack_bonus = 0.0;
        tuning.held_ground.held_defense_bonus = 0.0;
        assert!((ArmyRules::from_tuning(&tuning).odds - 1.25).abs() < 1e-6);
    }

    #[test]
    fn it_waits_for_the_odds_against_the_hostile_defenders_near_the_target_or_three_quarters_of_the_share_whichever_is_more()
     {
        // 10 hostile Defenders: 23.4 attackers by the odds, 30 by the share.
        assert_eq!(army(&stronghold_ready(20, 40, 29, 10)), []);
        assert_eq!(army(&stronghold_ready(20, 40, 30, 10)), [attack()]);
        // 20 hostile: 46.9 attackers, more than three quarters of 40, and
        // more than the share asks for: a bigger share first.
        assert_eq!(
            army(&stronghold_ready(20, 40, 40, 20)),
            [ArmyOrder::Stronghold {
                cell: IVec2::new(10, 14),
                share: 50
            }]
        );
        assert_eq!(army(&stronghold_ready(50, 100, 46, 20)), []);
        assert_eq!(army(&stronghold_ready(50, 100, 75, 20)), [attack()]);
        assert_eq!(army(&stronghold_ready(50, 100, 75, 40)), []);
    }

    #[test]
    fn hostile_defenders_within_the_threat_reach_of_the_target_count_and_those_beyond_do_not() {
        let mut view = stronghold_ready(20, 40, 30, 0);
        set_hostile(&mut view, (14, 14), 10);
        assert_eq!(army(&view), [attack()], "three cells away: 10 count");
        set_hostile(&mut view, (14, 14), 40);
        assert_ne!(army(&view), [attack()], "three cells away: 40 count");
        // Four cells away they do not: the Wave the target asks for is the
        // finishing one.
        let mut view = stronghold_ready(10, 20, 8, 0);
        set_hostile(&mut view, (14, 15), 40);
        assert_eq!(army(&view), [attack()], "four cells away: none counts");
    }

    #[test]
    fn against_a_target_few_defenders_stand_near_it_attacks_without_waiting_for_three_quarters() {
        // 7 of 20 stand: below the finishing Wave of 8.
        assert_eq!(army(&stronghold_ready(10, 20, 7, 0)), []);
        assert_eq!(army(&stronghold_ready(10, 20, 8, 0)), [attack()]);
        // Four hostile Defenders: the finishing Wave still has the odds, 2.34
        // times four, 9.4.
        assert_eq!(army(&stronghold_ready(10, 20, 8, 4)), []);
        assert_eq!(army(&stronghold_ready(10, 20, 9, 4)), []);
        assert_eq!(army(&stronghold_ready(10, 20, 10, 4)), [attack()]);
        // Five hostile Defenders: the odds and the share apply again.
        assert_eq!(army(&stronghold_ready(10, 20, 8, 5)), []);
        // A Stronghold smaller than the Wave sends what it has.
        assert_eq!(army(&stronghold_ready(10, 5, 5, 0)), [attack()]);
    }

    /// The enemy holds a column beside two of the swarm's cells: `neck`
    /// at (14, 11) with a dead end of three cells behind it and `base` at
    /// (18, 11), on the long column below, the largest part of its ground.
    fn two_targets() -> View {
        let mut view = open_view((14, 8));
        for cell in [(14, 10), (18, 10)] {
            view.own_ground[index(cell)] = true;
        }
        for cell in [(14, 11), (14, 12), (14, 13), (14, 14)]
            .into_iter()
            .chain((15..=26).map(|row| (row, 11)))
        {
            view.hostile_ground[index(cell)] = true;
        }
        view.enemy_home = Some((26, 11));
        view
    }

    fn stronghold_of(orders: &[ArmyOrder]) -> Option<IVec2> {
        orders.iter().find_map(|order| match order {
            ArmyOrder::Stronghold { cell, .. } | ArmyOrder::Attack { from: cell, .. } => {
                Some(*cell)
            }
            _ => None,
        })
    }

    #[test]
    fn of_two_targets_with_equal_defenders_the_one_whose_loss_cuts_more_is_chosen() {
        // Taking (18, 11) leaves the seven cells above it apart from the
        // eight below, the largest part; taking (14, 11) cuts only the three
        // of its dead end.
        let view = two_targets();
        assert_eq!(view.choose_target(&at).unwrap().target, (18, 11));
        assert_eq!(stronghold_of(&army(&view)), Some(IVec2::new(10, 18)));
    }

    #[test]
    fn a_strongly_held_neck_loses_to_a_lightly_held_one_when_the_weighing_says_so() {
        // Each cut cell is worth 4 Defenders: 7 cells score 28 and 3 cells 12,
        // less the hostile Defenders within three cells of the target. Five
        // Defenders stand near the lighter neck (7), and cells one further in
        // are held by more than a few.
        let mut view = two_targets();
        set_hostile(&mut view, (14, 13), 5);
        set_hostile(&mut view, (19, 11), 20);
        assert_eq!(view.choose_target(&at).unwrap().target, (18, 11));
        assert_eq!(
            stronghold_of(&army(&view)),
            Some(IVec2::new(10, 18)),
            "28 - 20 > 12 - 5"
        );
        set_hostile(&mut view, (19, 11), 21);
        assert_eq!(view.choose_target(&at).unwrap().target, (14, 11));
        assert_eq!(
            stronghold_of(&army(&view)),
            Some(IVec2::new(10, 14)),
            "28 - 21 = 12 - 5: a tie goes to the lowest cell"
        );
    }

    #[test]
    fn when_no_cell_cuts_anything_the_lightest_held_cell_that_touches_is_the_target() {
        // Three enemy cells four rows apart, none beside another.
        let mut view = open_view((14, 8));
        for row in [14, 18, 22] {
            view.own_ground[index((row, 10))] = true;
            view.hostile_ground[index((row, 11))] = true;
        }
        set_hostile(&mut view, (14, 11), 9);
        set_hostile(&mut view, (18, 11), 2);
        set_hostile(&mut view, (22, 11), 5);
        assert_eq!(stronghold_of(&army(&view)), Some(IVec2::new(10, 18)));
    }

    /// A deeper cell: (14, 12) behind the touching (14, 11), whose loss cuts
    /// off the five cells of a dead end and (14, 11) from home at (20, 12).
    fn deep_neck() -> View {
        let mut view = open_view((14, 8));
        view.own_ground[index((14, 10))] = true;
        for cell in [(14, 11), (14, 12)]
            .into_iter()
            .chain((13..=17).map(|column| (14, column)))
            .chain((15..=20).map(|row| (row, 12)))
        {
            view.hostile_ground[index(cell)] = true;
        }
        view.enemy_home = Some((20, 12));
        view
    }

    #[test]
    fn a_cell_one_further_in_is_chosen_only_when_it_cuts_more_than_a_few_cells_and_is_lightly_held()
    {
        let mut view = deep_neck();
        let target = |orders: &[ArmyOrder]| {
            orders.iter().find_map(|order| match order {
                ArmyOrder::Attack { target, .. } => Some(*target),
                _ => None,
            })
        };
        view.stronghold[index((14, 10))] = 10;
        view.share_size[index((14, 10))] = 20;
        view.standing[index((14, 10))] = 20;
        assert_eq!(
            target(&army(&view)),
            Some(IVec2::new(12, 14)),
            "6 cells cut"
        );
        set_hostile(&mut view, (14, 12), 5);
        assert_eq!(
            target(&army(&view)),
            Some(IVec2::new(11, 14)),
            "five Defenders hold it: the touching cell is the target"
        );
    }

    #[test]
    fn after_a_won_attack_the_next_decision_moves_the_stronghold_and_picks_the_next_target() {
        // The swarm now holds (14, 11) too; the enemy holds (14, 12).
        let mut view = front(2);
        view.own_ground[index((14, 11))] = true;
        view.hostile_ground[index((14, 11))] = false;
        let old = index((14, 10));
        view.stronghold[old] = 10;
        view.share_size[old] = 20;
        view.standing[old] = 20;
        assert_eq!(
            army(&view),
            [
                ArmyOrder::Clear {
                    cell: IVec2::new(10, 14)
                },
                ArmyOrder::Stronghold {
                    cell: IVec2::new(11, 14),
                    share: 10
                }
            ]
        );
        // And once it stands there, with nobody near, it attacks.
        view.stronghold[old] = 0;
        let new = index((14, 11));
        view.stronghold[new] = 10;
        view.share_size[new] = 20;
        view.standing[new] = 8;
        assert_eq!(
            army(&view),
            [ArmyOrder::Attack {
                from: IVec2::new(11, 14),
                target: IVec2::new(12, 14)
            }]
        );
    }

    #[test]
    fn it_orders_no_second_attack_while_one_is_out() {
        let mut view = stronghold_ready(10, 20, 20, 0);
        view.attack_from[index((14, 10))] = true;
        view.attack_alive[index((14, 11))] = 20;
        view.set_out[index((14, 11))] = 20;
        view.attacked[index((14, 11))] = true;
        assert_eq!(army(&view), []);
    }

    #[test]
    fn it_cancels_when_fewer_than_half_of_those_that_set_out_are_alive() {
        let mut view = stronghold_ready(10, 20, 0, 0);
        view.attack_from[index((14, 10))] = true;
        view.set_out[index((14, 11))] = 10;
        view.attack_alive[index((14, 11))] = 5;
        assert_eq!(army(&view), [], "half are alive");
        view.attack_alive[index((14, 11))] = 4;
        assert_eq!(
            army(&view),
            [ArmyOrder::Cancel {
                target: IVec2::new(11, 14)
            }]
        );
    }

    #[test]
    fn a_stronghold_the_plan_no_longer_needs_is_cleared_unless_its_attack_is_out() {
        let mut view = stronghold_ready(10, 20, 0, 0);
        let (idle, busy) = (index((14, 8)), index((14, 9)));
        view.stronghold[idle] = 5;
        view.attack_from[busy] = true;
        view.stronghold[busy] = 10;
        view.set_out[index((14, 30))] = 4;
        view.attack_alive[index((14, 30))] = 4;
        assert_eq!(
            army(&view),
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
    fn a_ready_stronghold_orders_no_attack_at_a_target_already_attacked() {
        let mut view = stronghold_ready(10, 20, 20, 0);
        view.attacked[index((14, 11))] = true;
        assert_eq!(army(&view), []);
    }

    /// `front(1)`'s Stronghold with counts above those the planes show.
    fn exact(size: u32, standing: u32, attack: Option<(u32, u32)>) -> View {
        let board = Board::for_home(bevy::prelude::Vec2::ZERO);
        let cell = board.cell(index((14, 10)));
        let target = board.cell(index((14, 11)));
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
        let beside = board.cell(index((14, 11)));
        let hostile = [HostileDefender {
            cell: beside,
            post: ResponsePost::at(beside, Some(3)),
            available: true,
        }; 5];
        view.with_exact_counts(&[state], &hostile, board)
    }

    #[test]
    fn the_plan_reads_counts_above_the_planes_limit_exactly() {
        let board = Board::for_home(bevy::prelude::Vec2::ZERO);
        let at = |cell: Position| board.cell(index(cell));
        let army = |view: &View| Plan::Expand.army(view, &ArmyRules::default(), at);
        // 150 Defenders at a share that asks for 75, 5 hostile Defenders:
        // ready at 56.25.
        assert_eq!(army(&exact(75, 56, None)), []);
        assert_eq!(
            army(&exact(75, 57, None)),
            [ArmyOrder::Attack {
                from: at((14, 10)),
                target: at((14, 11)),
            }]
        );
        // A Wave of 75 is cancelled below 37.5 alive.
        let cancel = [ArmyOrder::Cancel {
            target: at((14, 11)),
        }];
        assert_eq!(army(&exact(75, 0, Some((37, 75)))), cancel);
        assert_eq!(army(&exact(75, 0, Some((38, 75)))), []);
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
        let view = front(1).with_exact_counts(
            &[state((14, 8), 30, 40), state((14, 9), 50, 60)],
            &[],
            board,
        );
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

    /// Live ground at row 14, columns 10 to 12 and cut-off ground at columns 16
    /// and 17, with the cells between them a one-cell corridor in the rock.
    fn cut_apart() -> View {
        let mut view = open_view((14, 10));
        for (row, column) in (0..CELLS).map(position) {
            if (13..=15).contains(&column) && row != 14 {
                view.reachable[index((row, column))] = false;
            }
        }
        for column in [10, 11, 12] {
            view.own_ground[index((14, column))] = true;
            view.claimed[index((14, column))] = true;
        }
        for column in [16, 17] {
            view.own_ground[index((14, column))] = true;
            view.own_cut_off[index((14, column))] = true;
            view.claimed[index((14, column))] = true;
        }
        view
    }

    #[test]
    fn a_plan_with_cut_off_ground_claims_the_cells_that_rejoin_it_before_its_outward_claims() {
        let mut view = cut_apart();
        view.neutral_deposits = vec![(8, 10)];
        assert_eq!(
            cells(Plan::Expand.claim(&view).into_iter().take(3).collect()),
            [(14, 13), (14, 14), (14, 15)]
        );
        // The outward line is wanted once nothing is cut off.
        view.own_cut_off.fill(false);
        assert!(!cells(Plan::Expand.claim(&view)).contains(&(14, 13)));
    }

    #[test]
    fn an_enemy_cell_that_holds_the_grounds_apart_is_attacked_before_a_better_held_one() {
        let mut view = cut_apart();
        view.own_ground[index((9, 10))] = true;
        // The gap's first cell is the enemy's, with five Defenders near it; a
        // second enemy cell touches the swarm's ground elsewhere, unguarded.
        view.hostile_ground[index((14, 13))] = true;
        set_hostile(&mut view, (14, 13), 5);
        view.hostile_ground[index((8, 10))] = true;
        assert_eq!(
            view.rejoin(),
            Rejoin {
                claims: Vec::new(),
                blocker: Some((14, 13)),
                cut_off: 2,
            }
        );
        assert_eq!(view.choose_target(&at).unwrap().target, (14, 13));
        // Without the cut-off ground the unguarded cell comes first.
        view.own_cut_off.fill(false);
        assert_eq!(view.choose_target(&at).unwrap().target, (8, 10));
    }

    #[test]
    fn the_claims_stop_at_the_enemy_cell_on_the_way_and_none_are_made_when_no_way_exists() {
        let mut view = cut_apart();
        view.hostile_ground[index((14, 14))] = true;
        assert_eq!(
            view.rejoin(),
            Rejoin {
                claims: vec![(14, 13)],
                blocker: Some((14, 14)),
                cut_off: 2,
            }
        );
        // The corridor is blocked by rock: nothing joins them.
        let mut view = cut_apart();
        view.reachable[index((14, 14))] = false;
        assert_eq!(
            view.rejoin(),
            Rejoin {
                claims: Vec::new(),
                blocker: None,
                cut_off: 2,
            }
        );
    }

    #[test]
    fn enemy_ground_is_cut_off_from_its_largest_part_and_not_from_the_part_holding_its_home() {
        // A part of five cells holds the enemy's home; a part of eight does not.
        let mut view = open_view((14, 8));
        for column in 11..16 {
            view.hostile_ground[index((14, column))] = true;
        }
        for column in 11..19 {
            view.hostile_ground[index((20, column))] = true;
        }
        view.enemy_home = Some((14, 11));
        assert_eq!(view.cut_off_without(None), 5);
        // Taking a cell off the middle of the larger part leaves parts of
        // four and three beside the five: the five are then the largest and
        // the seven others are cut off.
        assert_eq!(view.cut_off_without(Some((20, 15))), 7);
    }

    #[test]
    fn a_stronghold_and_a_target_come_only_from_live_ground() {
        let mut view = open_view((14, 8));
        view.own_ground[index((14, 10))] = true;
        // Cut-off ground touching an enemy cell: nothing to attack from it.
        view.own_ground[index((18, 10))] = true;
        view.own_cut_off[index((18, 10))] = true;
        view.hostile_ground[index((18, 11))] = true;
        assert!(view.choose_target(&at).is_none());
        assert_eq!(army(&view), []);
        // With an enemy cell beside the live cell too, the target is that one
        // and the Stronghold stands on the live cell, though a cut-off cell
        // lies as near the target and ahead of it by the board index.
        view.hostile_ground[index((14, 11))] = true;
        view.own_ground[index((13, 11))] = true;
        view.own_cut_off[index((13, 11))] = true;
        let choice = view.choose_target(&at).unwrap();
        assert_eq!((choice.target, choice.from), ((14, 11), (14, 10)));
        assert_eq!(choice.takeable, 1);
        assert_eq!(view.front_cells(), 1);
        assert_eq!(stronghold_of(&army(&view)), Some(IVec2::new(10, 14)));
    }

    #[test]
    fn a_cell_of_a_hundred_hostile_defenders_counts_a_hundred() {
        let board = Board::for_home(bevy::prelude::Vec2::ZERO);
        let beside = board.cell(index((14, 11)));
        let hostile = [HostileDefender {
            cell: beside,
            post: ResponsePost::at(beside, Some(3)),
            available: true,
        }; 100];
        let mut view = front(1);
        view.stronghold[index((14, 10))] = 50;
        view = view.with_exact_counts(&[], &hostile, board);
        assert_eq!(view.hostile_within(beside), 100);
        let choice = view.choose_target(&|cell| board.cell(index(cell))).unwrap();
        assert_eq!(choice.hostile_near, 100);
    }
}
