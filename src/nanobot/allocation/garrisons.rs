//! Garrisons on the border, the Muster and the Strongholds.
//!
//! Every Defender that no Stronghold has called, is not in the Muster and is not
//! out in a Wave holds a post on a Border Cell: `front_share` of them is divided evenly among the
//! Front Cells, the rest evenly among the other Border Cells. While the swarm
//! has an Objective, each cell it claims that another swarm holds calls
//! `muster_share_per_claim` of its Defenders to the Muster, the posts nearest
//! the Muster Cell giving first. Each Stronghold calls its share of the
//! swarm's Defenders to stand in its cell, the nearest posts giving first.
//! Posts, the Muster and the Strongholds' calls change only at a review,
//! every `garrison_review_ticks`, which moves the fewest Defenders that
//! restores these rules. A posted Defender keeps its post through Threat
//! responses and Routs.

use std::collections::{BTreeMap, HashMap, HashSet};

use bevy::{math::FloatOrd, prelude::*};

use crate::{
    ai::get_world_from_zone,
    claim::ClaimGrid,
    nanobot::{
        CombatIdentity, Health, HeldGround, Nanobot, NanobotType, Objective, SwarmId, SwarmMember,
        claimed_cells, combat_key, world_to_cell,
    },
    reachability::SwarmReachabilityMap,
    tuning::{Tuning, elapsed_fixed_ticks},
};

/// The Border Cell a Defender is posted to.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GarrisonPost {
    pub cell: IVec2,
}

/// A Defender called from its post to the Muster of its swarm's Objective,
/// until it sets out in a Wave or returns to a post.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusterMember;

/// A living Defender as the counts of what Defenders are doing see it.
#[derive(Debug, Clone, Copy)]
pub struct DefenderStanding {
    /// In the Muster.
    pub mustering: bool,
    /// Called by a Stronghold.
    pub stronghold: bool,
    /// Out in a Wave, returning ones included.
    pub out: bool,
    /// In a Rout.
    pub routing: bool,
    pub position: Vec2,
}

/// What a Defender is doing, read off its components: the one query that every
/// count of Defender roles builds its [`DefenderStanding`] from.
#[derive(bevy::ecs::query::QueryData)]
pub struct DefenderPosture {
    mustering: Has<MusterMember>,
    stronghold: Has<super::StrongholdMember>,
    out: Has<super::WaveMember>,
    routing: Has<crate::nanobot::DefenderRout>,
    transform: &'static Transform,
}

impl DefenderPostureItem<'_, '_> {
    pub fn standing(&self) -> DefenderStanding {
        DefenderStanding {
            mustering: self.mustering,
            stronghold: self.stronghold,
            out: self.out,
            routing: self.routing,
            position: self.transform.translation.truncate(),
        }
    }
}

/// How far beyond the Muster Cell's edge, outside the Objective, a Defender
/// of the Muster still counts as gathered: rock and a crowd can keep it from
/// standing in a cramped Muster Cell.
pub const GATHER_MARGIN: f32 = crate::ZONE_BLOCK_SIZE / 4.0;

impl DefenderStanding {
    /// Whether it is gathered: a Defender of the Muster, neither out in a
    /// Wave nor in a Rout, standing in the Muster Cell of its swarm's
    /// `objective` or within [`GATHER_MARGIN`] of it outside the Objective,
    /// so that it counts toward setting a Wave out.
    pub fn is_gathered(self, objective: Option<Objective>) -> bool {
        self.mustering
            && !self.out
            && !self.routing
            && objective.is_some_and(|objective| {
                let cell = world_to_cell(self.position);
                let lower = objective.muster.as_vec2() * crate::ZONE_BLOCK_SIZE;
                let upper = lower + Vec2::splat(crate::ZONE_BLOCK_SIZE);
                cell == objective.muster
                    || cell != objective.cell
                        && self.position.distance(self.position.clamp(lower, upper))
                            <= GATHER_MARGIN
            })
    }
}

/// `count` times `factor`, rounded up as their decimal product would be: a
/// tuning factor such as 0.6 is not exact in `f32`, so 25 times it lands just
/// past 15. The factor is read to four decimal places.
pub(crate) fn ceil_product(count: u32, factor: f32) -> u32 {
    let decimal = |value: f64| (value * 1e4).round() / 1e4;
    (f64::from(count) * decimal(f64::from(factor)))
        .ceil()
        .max(0.0) as u32
}

/// The gathered count that sets a Wave out: `wave_ready_fraction` of the
/// Muster's full size or `wave_odds` times the hostile Defenders it weighs,
/// whichever is greater, each rounded up, and at least one Defender.
pub fn wave_ready(muster_size: u32, hostile_defenders: u32, tuning: &Tuning) -> u32 {
    let combat = &tuning.combat;
    ceil_product(muster_size, combat.wave_ready_fraction)
        .max(ceil_product(hostile_defenders, combat.wave_odds))
        .max(1)
}

/// The gathered count that sets the next group of a swarm's Wave out for its
/// contested `objective` now, as reports and the status panel show it, given
/// the `called` size of its Muster; zero while no Objective is contested.
pub fn reported_wave_ready(objective: Option<Objective>, called: u32, tuning: &Tuning) -> u32 {
    objective
        .filter(|objective| objective.contested)
        .map_or(0, |objective| {
            wave_ready(called, objective.hostile_defenders, tuning)
        })
}

/// How many of `defenders` the claims on enemy-held cells call to the
/// Muster: `muster_share_per_claim` of them for each such claim, rounded up,
/// up to all of them.
pub fn muster_call(enemy_held_claims: u32, defenders: u32, tuning: &Tuning) -> u32 {
    ceil_product(
        defenders.saturating_mul(enemy_held_claims),
        tuning.combat.muster_share_per_claim,
    )
    .min(defenders)
}

/// The size of the Muster the claims call: the share counts all of a swarm's
/// living Defenders, `idle` ones and those `out` in a Wave, and what is filled
/// is capped at those not out.
pub fn called_muster(enemy_held_claims: u32, idle: u32, out: u32, tuning: &Tuning) -> u32 {
    muster_call(enemy_held_claims, idle.saturating_add(out), tuning).min(idle)
}

/// The size of each swarm's Muster as its latest review of posts called it:
/// the full size that the ready count is a fraction of, however many of the
/// Muster have died since.
#[derive(Resource, Debug, Default)]
pub struct MusterCalls(BTreeMap<SwarmId, u32>);

impl MusterCalls {
    /// The Muster `swarm`'s latest review called; zero without an Objective.
    pub fn get(&self, swarm: SwarmId) -> u32 {
        self.0.get(&swarm).copied().unwrap_or_default()
    }

    pub fn set(&mut self, swarm: SwarmId, size: u32) {
        self.0.insert(swarm, size);
    }
}

/// The cells of `swarm` that another swarm holds and that it claims, by row
/// then column.
pub fn enemy_held_claims(grid: &ClaimGrid, ground: &HeldGround, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = claimed_cells(grid, swarm);
    cells.retain(|&cell| ground.holder(cell).is_some_and(|holder| holder != swarm));
    cells
}

/// A swarm's living Defenders by what they are doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefenderRoles {
    /// Posted to a Garrison, or awaiting a post.
    pub garrison: u32,
    /// In the Muster.
    pub muster: u32,
    /// Of the Muster, gathered in the Muster Cell.
    pub gathered: u32,
    /// Called by a Stronghold, not out in its Wave.
    pub stronghold: u32,
    /// Out in a Wave, returning ones included.
    pub wave: u32,
}

impl DefenderRoles {
    /// Count a living Defender for its swarm's `objective`.
    pub fn count(&mut self, objective: Option<Objective>, defender: DefenderStanding) {
        if defender.out {
            self.wave += 1;
        } else if defender.mustering {
            self.muster += 1;
        } else if defender.stronghold {
            self.stronghold += 1;
        } else {
            self.garrison += 1;
        }
        self.gathered += u32::from(defender.is_gathered(objective));
    }
}

/// `swarm`'s claimed cells that it holds and so is owed a Garrison, by row
/// then column.
pub fn garrisoned_cells(grid: &ClaimGrid, ground: &HeldGround, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = claimed_cells(grid, swarm);
    cells.retain(|&cell| ground.is_held_by(cell, swarm));
    cells
}

/// A Held Cell with an edge-neighbour in its holder's Swarm-Reachable Map
/// that the holder does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorderCell {
    pub cell: IVec2,
    /// An edge-neighbour of the cell is held by a hostile swarm.
    pub front: bool,
}

const EDGE_NEIGHBOURS: [IVec2; 4] = [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y];

/// The Border Cells of `swarm`, by row then column. Rock and the map's edge
/// make no border, and a diagonal neighbour does not count. Without a
/// Swarm-Reachable Map every cell of the Claim Grid counts as reachable.
pub fn border_cells(
    grid: &ClaimGrid,
    ground: &HeldGround,
    reachability: Option<&SwarmReachabilityMap>,
    swarm: SwarmId,
) -> Vec<BorderCell> {
    ground
        .held_cells(swarm)
        .into_iter()
        .filter_map(|(cell, _)| {
            let mut border = false;
            let mut front = false;
            for step in EDGE_NEIGHBOURS {
                let neighbour = cell + step;
                match ground.holder(neighbour) {
                    Some(holder) if holder == swarm => continue,
                    holder => {
                        if !grid.in_bounds(neighbour)
                            || reachability.is_some_and(|map| !map.contains(swarm, neighbour, grid))
                        {
                            continue;
                        }
                        border = true;
                        front |= holder.is_some();
                    }
                }
            }
            border.then_some(BorderCell { cell, front })
        })
        .collect()
}

/// The fixed tick of the latest review of posts.
#[derive(Debug, Default, Resource)]
pub(super) struct GarrisonReview {
    last_tick: Option<u64>,
}

/// A living Defender, not out in a Wave, as a review of posts sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PostCandidate {
    pub entity: Entity,
    pub combat_key: u64,
    pub position: Vec2,
    pub post: Option<IVec2>,
    pub mustering: bool,
    /// The Stronghold that has called it.
    pub stronghold: Option<IVec2>,
}

impl PostCandidate {
    /// Nearest `cell`'s centre first, ties by lower row and then lower column
    /// of the cell the Defender is posted to or stands in, then by
    /// simulation identity.
    fn vacancy_key(&self, cell: IVec2) -> (FloatOrd, i32, i32, u64) {
        let from = self.post.unwrap_or_else(|| world_to_cell(self.position));
        (
            FloatOrd(self.position.distance_squared(get_world_from_zone(cell))),
            from.y,
            from.x,
            self.combat_key,
        )
    }

    /// The post nearest the Muster Cell `cell` gives first: by the distance
    /// of the post, or of the cell the Defender stands in without one, then
    /// the same ties.
    fn muster_key(&self, cell: IVec2) -> (FloatOrd, i32, i32, FloatOrd, u64) {
        let from = self.post.unwrap_or_else(|| world_to_cell(self.position));
        let centre = get_world_from_zone(cell);
        (
            FloatOrd(get_world_from_zone(from).distance_squared(centre)),
            from.y,
            from.x,
            FloatOrd(self.position.distance_squared(centre)),
            self.combat_key,
        )
    }
}

/// What a review makes of a Defender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Posting {
    /// Posted to a Border Cell.
    Post(IVec2),
    /// Called to the Muster.
    Muster,
    /// Called by the Stronghold in a cell.
    Stronghold(IVec2),
    /// Neither: the swarm has no Border Cell.
    None,
}

/// The Muster a review fills: its Muster Cell and its full size.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MusterCall {
    pub cell: IVec2,
    pub size: usize,
}

/// A Stronghold a review fills: its cell and the Defenders it calls.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StrongholdCall {
    pub cell: IVec2,
    pub size: usize,
}

/// Divide `total` evenly over `cells`, the extra Defenders going to the cells
/// that already hold the most, ties by lower row and then lower column.
fn even_targets(cells: &[IVec2], total: usize, current: &HashMap<IVec2, usize>) -> Vec<usize> {
    if cells.is_empty() {
        return Vec::new();
    }
    let base = total / cells.len();
    let mut order = (0..cells.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| {
        let cell = cells[index];
        (
            std::cmp::Reverse(current.get(&cell).copied().unwrap_or_default()),
            cell.y,
            cell.x,
        )
    });
    let mut targets = vec![base; cells.len()];
    for &index in order.iter().take(total % cells.len()) {
        targets[index] += 1;
    }
    targets
}

/// The postings after a review, in candidate order.
///
/// The Muster is filled to `muster.size` from the posts nearest its cell, or
/// emptied when there is none; the surplus of an over-full Muster, farthest
/// from its cell, returns to the pool. The pool is then divided over the
/// Border Cells: `front_share` of it, rounded up, evenly over the Front Cells
/// and the rest evenly over the others, all over whichever kind there is when
/// there is only one. The fewest Defenders move: a cell above its share gives
/// the Defenders farthest from its centre, and each empty-handed cell, the
/// emptiest first with ties by lower row and then lower column, takes the
/// nearest of the Defenders that are free to move.
pub(crate) fn review_posts(
    border: &[BorderCell],
    candidates: &[PostCandidate],
    front_share: f32,
    muster: Option<MusterCall>,
    strongholds: &[StrongholdCall],
) -> Vec<Posting> {
    let mut postings = candidates
        .iter()
        .map(|candidate| match candidate.post {
            Some(cell) if border.iter().any(|border| border.cell == cell) => Posting::Post(cell),
            _ => Posting::None,
        })
        .collect::<Vec<_>>();

    // The Muster.
    let mut members = (0..candidates.len()).collect::<Vec<_>>();
    if let Some(call) = muster {
        members.sort_by_key(|&index| candidates[index].muster_key(call.cell));
        members.truncate(call.size);
    } else {
        members.clear();
    }
    let mut taken = members.iter().copied().collect::<HashSet<_>>();
    for &index in &members {
        postings[index] = Posting::Muster;
    }

    // The Strongholds. Each keeps the Defenders it has called, the nearest
    // first, up to its size; then each short Stronghold takes the nearest
    // posts among the Defenders left.
    let mut kept = Vec::with_capacity(strongholds.len());
    for call in strongholds {
        let mut own = (0..candidates.len())
            .filter(|index| {
                !taken.contains(index) && candidates[*index].stronghold == Some(call.cell)
            })
            .collect::<Vec<_>>();
        own.sort_by_key(|&index| candidates[index].muster_key(call.cell));
        own.truncate(call.size);
        taken.extend(own.iter().copied());
        kept.push(own);
    }
    for (call, mut called) in strongholds.iter().zip(kept) {
        if called.len() < call.size {
            let mut others = (0..candidates.len())
                .filter(|index| !taken.contains(index))
                .collect::<Vec<_>>();
            others.sort_by_key(|&index| candidates[index].muster_key(call.cell));
            others.truncate(call.size - called.len());
            taken.extend(others.iter().copied());
            called.extend(others);
        }
        for index in called {
            postings[index] = Posting::Stronghold(call.cell);
        }
    }
    let pool = (0..candidates.len())
        .filter(|index| !taken.contains(index))
        .collect::<Vec<_>>();

    // The posts.
    let fronts = border
        .iter()
        .filter(|border| border.front)
        .map(|border| border.cell)
        .collect::<Vec<_>>();
    let others = border
        .iter()
        .filter(|border| !border.front)
        .map(|border| border.cell)
        .collect::<Vec<_>>();
    let mut held = HashMap::<IVec2, Vec<usize>>::new();
    let mut movable = Vec::new();
    for &index in &pool {
        match candidates[index].post {
            Some(cell) if border.iter().any(|border| border.cell == cell) => {
                held.entry(cell).or_default().push(index);
            }
            _ => movable.push(index),
        }
    }
    let counts = held
        .iter()
        .map(|(&cell, members)| (cell, members.len()))
        .collect::<HashMap<_, _>>();
    let front_total = match (fronts.is_empty(), others.is_empty()) {
        (true, _) => 0,
        (false, true) => pool.len(),
        (false, false) => (ceil_product(pool.len() as u32, front_share) as usize).min(pool.len()),
    };
    let mut targets = HashMap::new();
    for (cells, total) in [(&fronts, front_total), (&others, pool.len() - front_total)] {
        for (&cell, target) in cells.iter().zip(even_targets(cells, total, &counts)) {
            targets.insert(cell, target);
        }
    }
    if border.is_empty() {
        return postings;
    }

    // A cell above its share gives the Defenders farthest from its centre.
    for (&cell, members) in &mut held {
        let target = targets[&cell];
        if members.len() > target {
            members.sort_by_key(|&index| std::cmp::Reverse(candidates[index].vacancy_key(cell)));
            movable.extend(members.drain(..members.len() - target));
        }
    }
    let mut cells = border.iter().map(|border| border.cell).collect::<Vec<_>>();
    cells.sort_by_key(|cell| (cell.y, cell.x));
    let have = cells
        .iter()
        .map(|cell| held.get(cell).map_or(0, Vec::len))
        .collect::<Vec<_>>();
    // Each cell short of its share, the emptiest first, takes the nearest of
    // the Defenders that are free to move.
    let mut short = (0..cells.len())
        .filter(|&slot| have[slot] < targets[&cells[slot]])
        .collect::<Vec<_>>();
    short.sort_by_key(|&slot| (have[slot], cells[slot].y, cells[slot].x));
    for slot in short {
        let cell = cells[slot];
        let need = (targets[&cell] - have[slot]).min(movable.len());
        if need == 0 {
            continue;
        }
        if need < movable.len() {
            movable
                .select_nth_unstable_by_key(need - 1, |&index| candidates[index].vacancy_key(cell));
        }
        for index in movable.drain(..need) {
            postings[index] = Posting::Post(cell);
        }
    }
    // What the targets keep in place keeps its post.
    for (&cell, members) in &held {
        for &index in members {
            postings[index] = Posting::Post(cell);
        }
    }
    for index in movable {
        postings[index] = Posting::None;
    }
    postings
}

/// Review the posts and the Muster of every swarm's Defenders once every
/// `garrison_review_ticks`, so claim edits and changes of held ground reach
/// them only at a review.
#[allow(clippy::type_complexity)]
pub(super) fn review_garrison_posts_system(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    tuning: Res<Tuning>,
    grid: Res<ClaimGrid>,
    (ground, objectives, reachability, strongholds): (
        Option<Res<HeldGround>>,
        Option<Res<super::super::Objectives>>,
        Option<Res<SwarmReachabilityMap>>,
        Option<Res<super::Strongholds>>,
    ),
    (mut review, mut calls): (ResMut<GarrisonReview>, ResMut<MusterCalls>),
    defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&GarrisonPost>,
            Option<&CombatIdentity>,
            (
                Has<super::WaveMember>,
                Has<MusterMember>,
                Option<&super::StrongholdMember>,
            ),
        ),
        With<Nanobot>,
    >,
) {
    let tick = elapsed_fixed_ticks(&time);
    let interval = u64::from(tuning.combat.garrison_review_ticks.max(1));
    if review
        .last_tick
        .is_some_and(|last| tick >= last && tick - last < interval)
    {
        return;
    }
    review.last_tick = Some(tick);
    calls.0.clear();

    let mut by_swarm = BTreeMap::<SwarmId, Vec<PostCandidate>>::new();
    let mut out_in_waves = BTreeMap::<SwarmId, u32>::new();
    for (entity, transform, kind, member, health, post, identity, (out, mustering, called)) in
        &defenders
    {
        if *kind != NanobotType::Defender || health.is_some_and(|health| health.current == 0) {
            continue;
        }
        // A Defender out in a Wave is neither posted nor mustering.
        if out {
            *out_in_waves.entry(member.0).or_default() += 1;
            continue;
        }
        by_swarm.entry(member.0).or_default().push(PostCandidate {
            entity,
            combat_key: combat_key(entity, identity),
            position: transform.translation.truncate(),
            post: post.map(|post| post.cell),
            mustering,
            stronghold: called.map(|called| called.cell),
        });
    }
    let empty_ground = HeldGround::default();
    let ground = ground.as_deref().unwrap_or(&empty_ground);
    // An Objective the swarm has come to hold has ended, though it is
    // published until the next Filament planning review.
    let objective = |swarm| {
        objectives
            .as_deref()
            .and_then(|objectives| objectives.get(swarm))
            .filter(|objective| !ground.is_held_by(objective.cell, swarm))
    };
    for (swarm, mut candidates) in by_swarm {
        candidates.sort_unstable_by_key(|candidate| candidate.combat_key);
        let border = border_cells(&grid, ground, reachability.as_deref(), swarm);
        // With no Border Cell, say every cell is walled in by rock, the
        // Defenders keep to the Held Cells.
        let border = if border.is_empty() {
            ground
                .held_cells(swarm)
                .into_iter()
                .map(|(cell, _)| BorderCell { cell, front: false })
                .collect()
        } else {
            border
        };
        let muster = objective(swarm).map(|objective| MusterCall {
            cell: objective.muster,
            size: called_muster(
                enemy_held_claims(&grid, ground, swarm).len() as u32,
                candidates.len() as u32,
                out_in_waves.get(&swarm).copied().unwrap_or_default(),
                &tuning,
            ) as usize,
        });
        if let Some(call) = muster {
            calls.set(swarm, call.size as u32);
        }
        // A Stronghold's share counts all the swarm's living Defenders, those
        // out in a Wave too.
        let living =
            candidates.len() as u32 + out_in_waves.get(&swarm).copied().unwrap_or_default();
        let calls = strongholds
            .as_deref()
            .map(|strongholds| {
                strongholds
                    .of(swarm)
                    .filter(|&(cell, _)| ground.is_held_by(cell, swarm))
                    .map(|(cell, stronghold)| StrongholdCall {
                        cell,
                        size: super::share_of(living, stronghold.share) as usize,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let postings = review_posts(
            &border,
            &candidates,
            tuning.combat.front_share,
            muster,
            &calls,
        );
        for (candidate, posting) in candidates.iter().zip(postings) {
            let post = match posting {
                Posting::Post(cell) => Some(cell),
                _ => None,
            };
            let mustering = posting == Posting::Muster;
            let stronghold = match posting {
                Posting::Stronghold(cell) => Some(cell),
                _ => None,
            };
            if candidate.post != post {
                match post {
                    Some(cell) => commands
                        .entity(candidate.entity)
                        .insert(GarrisonPost { cell }),
                    None => commands.entity(candidate.entity).remove::<GarrisonPost>(),
                };
            }
            if candidate.stronghold != stronghold {
                match stronghold {
                    Some(cell) => commands
                        .entity(candidate.entity)
                        .insert(super::StrongholdMember { cell }),
                    None => commands
                        .entity(candidate.entity)
                        .remove::<super::StrongholdMember>(),
                };
            }
            if candidate.mustering != mustering {
                if mustering {
                    commands.entity(candidate.entity).insert(MusterMember);
                } else {
                    commands.entity(candidate.entity).remove::<MusterMember>();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defender(id: u64, position: Vec2, post: Option<IVec2>) -> PostCandidate {
        PostCandidate {
            entity: Entity::from_bits(id),
            combat_key: id,
            position,
            post,
            mustering: false,
            stronghold: None,
        }
    }

    fn at(cell: IVec2) -> Vec2 {
        get_world_from_zone(cell)
    }

    fn border(cells: &[(IVec2, bool)]) -> Vec<BorderCell> {
        cells
            .iter()
            .map(|&(cell, front)| BorderCell { cell, front })
            .collect()
    }

    fn counts(cells: &[IVec2], postings: &[Posting]) -> Vec<usize> {
        cells
            .iter()
            .map(|cell| {
                postings
                    .iter()
                    .filter(|posting| **posting == Posting::Post(*cell))
                    .count()
            })
            .collect()
    }

    fn posted(cells: &[IVec2], counts: &[usize]) -> Vec<PostCandidate> {
        let mut id = 0;
        let mut defenders = Vec::new();
        for (&cell, &count) in cells.iter().zip(counts) {
            for _ in 0..count {
                id += 1;
                defenders.push(defender(id, at(cell), Some(cell)));
            }
        }
        defenders
    }

    #[test]
    fn the_share_counts_the_defenders_out_in_a_wave_and_fills_only_those_that_are_not() {
        let mut tuning = Tuning::default();
        tuning.combat.muster_share_per_claim = 0.1;
        // 100 living, 60 of them out: five claims call 50, of which the 40
        // that are not out fill; two claims call 20.
        assert_eq!(called_muster(5, 40, 60, &tuning), 40);
        assert_eq!(called_muster(2, 40, 60, &tuning), 20);
        assert_eq!(called_muster(2, 40, 0, &tuning), 8);
    }

    #[test]
    fn a_review_picks_the_nearest_posts_for_a_new_muster_cell_among_all_candidates() {
        let near = IVec2::new(4, 0);
        let far = IVec2::new(0, 0);
        let mut old_member = defender(1, at(far), None);
        old_member.mustering = true;
        let posted = defender(2, at(near), Some(near));
        let postings = review_posts(
            &border(&[(far, false), (near, false)]),
            &[old_member, posted],
            0.5,
            Some(MusterCall {
                cell: IVec2::new(5, 0),
                size: 1,
            }),
            &[],
        );
        assert_eq!(postings[1], Posting::Muster, "the nearest post gives");
        assert_eq!(
            postings[0],
            Posting::Post(far),
            "the old member, far from the new Muster Cell, returns to a post"
        );
    }

    #[test]
    fn the_muster_share_of_each_enemy_held_claim_rounds_up_to_all_defenders() {
        let tuning = Tuning::default();
        assert_eq!(muster_call(0, 120, &tuning), 0);
        assert_eq!(muster_call(1, 120, &tuning), 12);
        assert_eq!(muster_call(5, 120, &tuning), 60);
        assert_eq!(muster_call(10, 120, &tuning), 120);
        assert_eq!(muster_call(30, 120, &tuning), 120, "up to all of them");
        assert_eq!(muster_call(1, 5, &tuning), 1, "rounded up");
    }

    #[test]
    fn a_wave_is_ready_at_the_fraction_of_the_muster_or_the_odds() {
        let tuning = Tuning::default();
        assert_eq!(wave_ready(12, 0, &tuning), 9);
        assert_eq!(wave_ready(12, 2, &tuning), 9);
        assert_eq!(
            wave_ready(12, 10, &tuning),
            20,
            "twice the hostile Defenders"
        );
        assert_eq!(wave_ready(0, 0, &tuning), 1, "at least one Defender");
    }

    #[test]
    fn the_roles_count_garrisons_the_muster_the_wave_and_who_has_gathered() {
        let objective = Objective {
            cell: IVec2::new(2, 0),
            contested: true,
            hostile_defenders: 0,
            muster: IVec2::new(1, 0),
        };
        let mut roles = DefenderRoles::default();
        let standing = |mustering, out, routing, cell| DefenderStanding {
            mustering,
            stronghold: false,
            out,
            routing,
            position: at(cell),
        };
        let muster = IVec2::new(1, 0);
        roles.count(Some(objective), standing(false, false, false, muster));
        roles.count(Some(objective), standing(true, false, false, muster));
        roles.count(Some(objective), standing(true, false, true, muster));
        roles.count(Some(objective), standing(true, false, false, IVec2::ZERO));
        roles.count(Some(objective), standing(false, true, false, muster));
        roles.count(None, standing(true, false, false, muster));
        assert_eq!(
            roles,
            DefenderRoles {
                garrison: 1,
                muster: 4,
                gathered: 1,
                wave: 1,
                stronghold: 0,
            }
        );
    }

    #[test]
    fn half_the_posted_go_to_the_front_cells_and_the_rest_to_the_other_border_cells() {
        let cells = [IVec2::ZERO, IVec2::X, IVec2::new(2, 0)];
        let layout = border(&[(cells[0], true), (cells[1], false), (cells[2], false)]);
        let defenders = (1..=12)
            .map(|id| defender(id, at(IVec2::new(5, 5)), None))
            .collect::<Vec<_>>();
        let postings = review_posts(&layout, &defenders, 0.5, None, &[]);
        assert_eq!(counts(&cells, &postings), [6, 3, 3]);
    }

    #[test]
    fn with_no_front_cell_all_are_divided_over_the_border_cells_and_with_only_front_cells_over_those()
     {
        let cells = [IVec2::ZERO, IVec2::X];
        let defenders = (1..=7)
            .map(|id| defender(id, at(IVec2::new(5, 5)), None))
            .collect::<Vec<_>>();
        let none = border(&[(cells[0], false), (cells[1], false)]);
        let postings = review_posts(&none, &defenders, 0.5, None, &[]);
        let mut split = counts(&cells, &postings);
        split.sort();
        assert_eq!(split, [3, 4]);
        let fronts = border(&[(cells[0], true), (cells[1], true)]);
        let postings = review_posts(&fronts, &defenders, 0.1, None, &[]);
        let mut split = counts(&cells, &postings);
        split.sort();
        assert_eq!(split, [3, 4], "all of them, whatever the share");
    }

    #[test]
    fn a_review_moves_the_fewest_defenders_and_keeps_every_post_that_breaks_no_rule() {
        let cells = [IVec2::ZERO, IVec2::X];
        let layout = border(&[(cells[0], false), (cells[1], false)]);
        let defenders = [
            defender(1, at(IVec2::X), Some(cells[0])),
            defender(2, at(IVec2::X), Some(cells[0])),
            defender(3, at(IVec2::ZERO), Some(cells[1])),
        ];
        let postings = review_posts(&layout, &defenders, 0.5, None, &[]);
        assert_eq!(
            postings,
            [
                Posting::Post(cells[0]),
                Posting::Post(cells[0]),
                Posting::Post(cells[1])
            ],
            "two and one break no rule, wherever the Defenders stand"
        );

        let defenders = [
            defender(1, at(cells[0]), Some(cells[0])),
            defender(2, at(cells[0]), Some(cells[0])),
            defender(3, at(cells[0]), Some(cells[0])),
            defender(4, at(cells[0]), Some(cells[0])),
        ];
        let postings = review_posts(&layout, &defenders, 0.5, None, &[]);
        assert_eq!(counts(&cells, &postings), [2, 2]);
        assert_eq!(
            postings[0],
            Posting::Post(cells[0]),
            "the Defenders that stay are those nearest the centre, then the lower identity"
        );
    }

    #[test]
    fn a_post_to_a_cell_that_is_no_border_cell_is_released_and_filled_again() {
        let kept = IVec2::ZERO;
        let gone = IVec2::X;
        let layout = border(&[(kept, false)]);
        let defenders = [
            defender(1, at(kept), Some(kept)),
            defender(2, at(gone), Some(gone)),
        ];
        let postings = review_posts(&layout, &defenders, 0.5, None, &[]);
        assert_eq!(postings, [Posting::Post(kept), Posting::Post(kept)]);
        assert_eq!(
            review_posts(&[], &defenders, 0.5, None, &[]),
            [Posting::None, Posting::None],
            "with no Border Cell nobody is posted"
        );
    }

    #[test]
    fn equal_distances_break_by_row_then_column_then_identity() {
        let vacancy = IVec2::new(1, 1);
        let layout = border(&[(vacancy, false)]);
        let defenders = [
            defender(5, at(IVec2::new(1, 2)), Some(IVec2::new(1, 2))),
            defender(4, at(IVec2::new(2, 1)), Some(IVec2::new(2, 1))),
            defender(3, at(IVec2::new(0, 1)), Some(IVec2::new(0, 1))),
        ];
        let postings = review_posts(&layout, &defenders[2..], 0.5, None, &[]);
        assert_eq!(postings, [Posting::Post(vacancy)]);
        // Two cells at the same distance from the vacancy.
        let both = border(&[(vacancy, false), (IVec2::new(1, 3), false)]);
        let defenders = [
            defender(7, at(IVec2::new(0, 1)), None),
            defender(6, at(IVec2::new(0, 1)), None),
        ];
        let postings = review_posts(&both, &defenders, 0.5, None, &[]);
        assert_eq!(
            postings,
            [Posting::Post(IVec2::new(1, 3)), Posting::Post(vacancy)],
            "the lower identity takes the nearer cell"
        );
    }

    #[test]
    fn the_muster_takes_the_posts_nearest_its_cell_and_gives_them_back_when_it_shrinks() {
        let cells = [IVec2::new(0, 1), IVec2::new(1, 1), IVec2::new(2, 1)];
        let layout = border(&[(cells[0], false), (cells[1], false), (cells[2], false)]);
        let muster = MusterCall {
            cell: IVec2::new(2, 2),
            size: 5,
        };
        let defenders = posted(&cells, &[4, 4, 4]);
        let postings = review_posts(&layout, &defenders, 0.5, Some(muster), &[]);
        assert_eq!(
            postings.iter().filter(|p| **p == Posting::Muster).count(),
            5
        );
        // The nearest post, the cell below the Muster Cell, gives all four,
        // then the next gives one.
        assert!(postings[8..].iter().all(|p| *p == Posting::Muster));
        assert_eq!(
            postings[..8]
                .iter()
                .filter(|p| **p == Posting::Muster)
                .count(),
            1
        );

        // A smaller call keeps the members nearest and sends the rest back.
        let mut again = defenders.clone();
        for (candidate, posting) in again.iter_mut().zip(&postings) {
            candidate.mustering = *posting == Posting::Muster;
            candidate.post = match posting {
                Posting::Post(cell) => Some(*cell),
                _ => None,
            };
        }
        let smaller = MusterCall { size: 2, ..muster };
        let postings = review_posts(&layout, &again, 0.5, Some(smaller), &[]);
        assert_eq!(
            postings.iter().filter(|p| **p == Posting::Muster).count(),
            2
        );
        assert!(
            postings.iter().all(|p| *p != Posting::None),
            "the others hold posts again"
        );
        let released = review_posts(&layout, &again, 0.5, None, &[]);
        assert!(released.iter().all(|p| matches!(p, Posting::Post(_))));
    }
}
