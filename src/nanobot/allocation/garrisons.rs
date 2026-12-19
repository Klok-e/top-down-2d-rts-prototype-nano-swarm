//! Garrisons on the border, and the Strongholds' calls.
//!
//! Every Defender that no Stronghold has called and that is not out in a Wave
//! holds a post on a Border Cell: `front_share` of them is divided evenly among
//! the Front Cells, the rest evenly among the other Border Cells. Each
//! Stronghold calls its share of the swarm's Defenders to stand in its cell,
//! the nearest posts giving first. Posts and the Strongholds' calls change only
//! at a review, every `garrison_review_ticks`, which moves the fewest Defenders
//! that restores these rules. A posted Defender keeps its post through Threat
//! responses and Routs.
//!
//! The same review picks the Skirmish Party of each Front Cell: `skirmish_share`
//! of the Defenders belonging to it, whether posted or called, rounded up and
//! always leaving one in the cell. A party member is marked out and goes on
//! belonging to its Front Cell, and the review sees it standing there.

use std::collections::{BTreeMap, HashMap, HashSet};

use bevy::{math::FloatOrd, prelude::*};

use crate::{
    ai::get_world_from_zone,
    claim::ClaimGrid,
    nanobot::{
        Health, HeldGround, Nanobot, NanobotType, SimId, SwarmId, SwarmMember, claimed_cells,
        sim_key, world_to_cell,
    },
    reachability::SwarmReachabilityMap,
    tuning::{Tuning, elapsed_fixed_ticks},
};

/// The Border Cell a Defender is posted to.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GarrisonPost {
    pub cell: IVec2,
}

/// What a Defender is doing, read off its components: the one query that every
/// count of Defender roles builds its [`DefenderStanding`] from.
#[derive(bevy::ecs::query::QueryData)]
pub struct DefenderPosture {
    stronghold: Has<super::StrongholdMember>,
    out: Option<&'static super::WaveMember>,
    party: Has<super::SkirmishMember>,
    routing: Has<crate::nanobot::DefenderRout>,
    transform: &'static Transform,
}

impl DefenderPostureItem<'_, '_> {
    pub fn standing(&self) -> DefenderStanding {
        DefenderStanding {
            stronghold: self.stronghold,
            out: self.out.is_some(),
            returning: self.out.is_some_and(|out| out.returning_to.is_some()),
            party: self.party,
            routing: self.routing,
            position: self.transform.translation.truncate(),
        }
    }
}

/// A living Defender as the counts of what Defenders are doing see it.
#[derive(Debug, Clone, Copy)]
pub struct DefenderStanding {
    /// Called by a Stronghold.
    pub stronghold: bool,
    /// Out in a Wave, returning ones included.
    pub out: bool,
    /// Out in a Wave and on its way back, its Attack having ended.
    pub returning: bool,
    /// Out in a Skirmish Party.
    pub party: bool,
    /// In a Rout.
    pub routing: bool,
    pub position: Vec2,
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

/// A swarm's living Defenders by what they are doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefenderRoles {
    /// Posted to a Garrison, or awaiting a post.
    pub garrison: u32,
    /// Called by a Stronghold, not out in its Wave.
    pub stronghold: u32,
    /// Out in the Wave of an Attack that is under way.
    pub wave: u32,
    /// Members of a Wave whose Attack has ended, on their way back.
    pub returning: u32,
    /// Out in a Skirmish Party. A party member is counted in its other role
    /// too, so this is no part of their sum.
    pub party: u32,
}

impl DefenderRoles {
    /// The living Defenders: every role but the overlapping party.
    pub fn living(&self) -> u32 {
        self.garrison + self.stronghold + self.wave + self.returning
    }

    /// Count a living Defender.
    pub fn count(&mut self, defender: DefenderStanding) {
        if defender.party {
            self.party += 1;
        }
        if defender.returning {
            self.returning += 1;
        } else if defender.out {
            self.wave += 1;
        } else if defender.stronghold {
            self.stronghold += 1;
        } else {
            self.garrison += 1;
        }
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

/// Living Defenders by the cell they stand in.
#[derive(Default)]
struct CellCounts {
    total: HashMap<IVec2, usize>,
    by_swarm: HashMap<(IVec2, SwarmId), usize>,
}

impl CellCounts {
    /// The Defenders in `cell` that do not belong to `swarm`.
    fn hostile(&self, cell: IVec2, swarm: SwarmId) -> usize {
        self.total.get(&cell).copied().unwrap_or_default()
            - self
                .by_swarm
                .get(&(cell, swarm))
                .copied()
                .unwrap_or_default()
    }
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
    pub sim_key: u64,
    pub position: Vec2,
    pub post: Option<IVec2>,
    /// The Stronghold that has called it.
    pub stronghold: Option<IVec2>,
    /// The Skirmish Party it is out in.
    pub party: Option<super::SkirmishMember>,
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
            self.sim_key,
        )
    }

    /// The post nearest the Stronghold in `cell` gives first: by the distance
    /// of the post, or of the cell the Defender stands in without one, then
    /// the same ties.
    fn call_key(&self, cell: IVec2) -> (FloatOrd, i32, i32, FloatOrd, u64) {
        let from = self.post.unwrap_or_else(|| world_to_cell(self.position));
        let centre = get_world_from_zone(cell);
        (
            FloatOrd(get_world_from_zone(from).distance_squared(centre)),
            from.y,
            from.x,
            FloatOrd(self.position.distance_squared(centre)),
            self.sim_key,
        )
    }
}

/// What a review makes of a Defender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Posting {
    /// Posted to a Border Cell.
    Post(IVec2),
    /// Called by the Stronghold in a cell.
    Stronghold(IVec2),
    /// Neither: the swarm has no Border Cell.
    None,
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
/// Each Stronghold is filled to its size, keeping the Defenders it has called,
/// the nearest first, and then taking the posts nearest its cell; the surplus
/// of an over-full Stronghold, farthest from its cell, returns to the pool, as
/// do the Defenders of a Stronghold that is gone. The pool is then divided over the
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
    strongholds: &[StrongholdCall],
) -> Vec<Posting> {
    let mut postings = candidates
        .iter()
        .map(|candidate| match candidate.post {
            Some(cell) if border.iter().any(|border| border.cell == cell) => Posting::Post(cell),
            _ => Posting::None,
        })
        .collect::<Vec<_>>();

    let mut taken = HashSet::new();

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
        own.sort_by_key(|&index| candidates[index].call_key(call.cell));
        own.truncate(call.size);
        taken.extend(own.iter().copied());
        kept.push(own);
    }
    for (call, mut called) in strongholds.iter().zip(kept) {
        if called.len() < call.size {
            let mut others = (0..candidates.len())
                .filter(|index| !taken.contains(index))
                .collect::<Vec<_>>();
            others.sort_by_key(|&index| candidates[index].call_key(call.cell));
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
    let mut held_cells = held.keys().copied().collect::<Vec<_>>();
    held_cells.sort_by_key(|cell| (cell.y, cell.x));
    for cell in held_cells {
        let members = held.get_mut(&cell).expect("the cell is held");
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

/// Review the posts and the Strongholds of every swarm's Defenders once every
/// `garrison_review_ticks`, so claim edits and changes of held ground reach
/// them only at a review.
#[allow(clippy::type_complexity)]
pub(super) fn review_garrison_posts_system(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    tuning: Res<Tuning>,
    grid: Res<ClaimGrid>,
    (ground, reachability, strongholds): (
        Option<Res<HeldGround>>,
        Option<Res<SwarmReachabilityMap>>,
        Option<Res<super::Strongholds>>,
    ),
    (mut review, mut parties): (ResMut<GarrisonReview>, ResMut<super::SkirmishParties>),
    defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&GarrisonPost>,
            Option<&SimId>,
            (
                Option<&super::WaveMember>,
                Option<&super::StrongholdMember>,
                Option<&super::SkirmishMember>,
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

    let mut by_swarm = BTreeMap::<SwarmId, Vec<PostCandidate>>::new();
    // Living Defenders out in a Wave, by swarm and by the Stronghold whose
    // Attack they set out in.
    let mut out_in_waves = BTreeMap::<SwarmId, u32>::new();
    let mut out_of = BTreeMap::<(SwarmId, (i32, i32)), u32>::new();
    for (entity, transform, kind, member, health, post, identity, (out, called, party)) in
        &defenders
    {
        if *kind != NanobotType::Defender || health.is_some_and(|health| health.current == 0) {
            continue;
        }
        // A Defender out in a Wave is neither posted nor called.
        if let Some(out) = out {
            *out_in_waves.entry(member.0).or_default() += 1;
            *out_of
                .entry((member.0, (out.stronghold.y, out.stronghold.x)))
                .or_default() += 1;
            continue;
        }
        by_swarm.entry(member.0).or_default().push(PostCandidate {
            entity,
            sim_key: sim_key(entity, identity),
            position: transform.translation.truncate(),
            post: post.map(|post| post.cell),
            stronghold: called.map(|called| called.cell),
            party: party.copied(),
        });
    }
    let empty_ground = HeldGround::default();
    let ground = ground.as_deref().unwrap_or(&empty_ground);
    // Living Defenders by cell, counted when a party first needs a target.
    let mut cell_counts = None::<CellCounts>;
    for (swarm, mut candidates) in by_swarm {
        candidates.sort_unstable_by_key(|candidate| candidate.sim_key);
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
        // A Stronghold's share counts all the swarm's living Defenders, those
        // out in a Wave too, and its Wave counts toward the share while it is
        // out.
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
                        size: super::share_of(living, stronghold.share).saturating_sub(
                            out_of
                                .get(&(swarm, (cell.y, cell.x)))
                                .copied()
                                .unwrap_or_default(),
                        ) as usize,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // The review sees a party member standing in its Front Cell.
        let out = candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                candidate
                    .party
                    .map(|party| (index, candidate.position, party.front))
            })
            .collect::<Vec<_>>();
        for &(index, _, front) in &out {
            candidates[index].position = get_world_from_zone(front);
        }
        let postings = review_posts(&border, &candidates, tuning.combat.front_share, &calls);
        for &(index, position, _) in &out {
            candidates[index].position = position;
        }
        let mut belonging = Vec::with_capacity(candidates.len());
        for (candidate, posting) in candidates.iter().zip(postings) {
            let post = match posting {
                Posting::Post(cell) => Some(cell),
                _ => None,
            };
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
            belonging.push(match posting {
                Posting::Post(cell) | Posting::Stronghold(cell) => Some(cell),
                Posting::None => None,
            });
        }
        // The Skirmish Parties.
        let mut fronts = border
            .iter()
            .filter(|border| border.front && ground.is_live_ground(border.cell, swarm))
            .map(|border| border.cell)
            .collect::<Vec<_>>();
        // A party goes on while its Front Cell is live ground, though the cell
        // it is in is no longer hostile-held and so its cell no longer a front.
        for (front, _) in parties.of(swarm).collect::<Vec<_>>() {
            if !ground.is_live_ground(front, swarm) {
                parties.remove(swarm, front);
            } else if !fronts.contains(&front) {
                fronts.push(front);
            }
        }
        let mut party_of = vec![None; candidates.len()];
        let mut belongs_to = HashMap::<IVec2, Vec<usize>>::new();
        for (index, cell) in belonging.iter().enumerate() {
            if let Some(cell) = cell {
                belongs_to.entry(*cell).or_default().push(index);
            }
        }
        for front in fronts {
            // Only Defenders standing in the cell count and can be sent, with the
            // members already out: one away answering a Threat does neither.
            let own = belongs_to
                .get(&front)
                .map(|belonging| {
                    belonging
                        .iter()
                        .copied()
                        .filter(|&index| {
                            candidates[index]
                                .party
                                .is_some_and(|party| party.front == front)
                                || super::strongholds::is_standing_in(
                                    candidates[index].position,
                                    front,
                                )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let own = own.as_slice();
            let size = super::party_size(own.len(), tuning.combat.skirmish_share);
            let max_odds = tuning.combat.skirmish_max_odds;
            if size == 0 {
                parties.remove(swarm, front);
                continue;
            }
            let counts = cell_counts.get_or_insert_with(|| {
                let mut counts = CellCounts::default();
                for (_, transform, kind, member, health, _, _, (out, _, party)) in &defenders {
                    // Defenders out in a Wave or a party are not standing
                    // guard: a stack is what holds its cell.
                    if *kind != NanobotType::Defender
                        || health.is_some_and(|health| health.current == 0)
                        || out.is_some()
                        || party.is_some()
                    {
                        continue;
                    }
                    let cell = world_to_cell(transform.translation.truncate());
                    *counts.total.entry(cell).or_default() += 1;
                    *counts.by_swarm.entry((cell, member.0)).or_default() += 1;
                }
                counts
            });
            // A party does not walk into a stack: it sets out into an enemy
            // cell only against `skirmish_max_odds` Defenders for each of its
            // members, and is called home once they pass that number by more
            // than a quarter. A cell no swarm holds is not an enemy cell.
            let held_by_another =
                |cell: IVec2| ground.holder(cell).is_some_and(|holder| holder != swarm);
            let target = match parties.target_of(swarm, front) {
                Some(target)
                    if held_by_another(target)
                        && super::skirmish::must_recall(
                            size,
                            counts.hostile(target, swarm),
                            max_odds,
                        ) =>
                {
                    None
                }
                Some(target) => Some(target),
                None => super::skirmish::choose_target(
                    front,
                    swarm,
                    ground,
                    |cell| counts.hostile(cell, swarm),
                    |cell| parties.is_unreachable(swarm, cell),
                )
                .filter(|&cell| {
                    super::skirmish::may_set_out(size, counts.hostile(cell, swarm), max_odds)
                }),
            };
            let Some(target) = target else {
                parties.remove(swarm, front);
                continue;
            };
            parties.set(swarm, front, target);
            let picks = own
                .iter()
                .map(|&index| super::skirmish::PartyPick {
                    sim_key: candidates[index].sim_key,
                    position: candidates[index].position,
                    out: candidates[index]
                        .party
                        .is_some_and(|party| party.front == front),
                })
                .collect::<Vec<_>>();
            for picked in super::skirmish::pick_party(&picks, size, target) {
                party_of[own[picked]] = Some(super::SkirmishMember { front, target });
            }
        }
        for (candidate, wanted) in candidates.iter().zip(party_of) {
            if candidate.party != wanted {
                match wanted {
                    Some(member) => commands.entity(candidate.entity).insert(member),
                    None => commands
                        .entity(candidate.entity)
                        .remove::<super::SkirmishMember>(),
                };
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
            sim_key: id,
            position,
            post,
            stronghold: None,
            party: None,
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

    #[test]
    fn half_the_posted_go_to_the_front_cells_and_the_rest_to_the_other_border_cells() {
        let cells = [IVec2::ZERO, IVec2::X, IVec2::new(2, 0)];
        let layout = border(&[(cells[0], true), (cells[1], false), (cells[2], false)]);
        let defenders = (1..=12)
            .map(|id| defender(id, at(IVec2::new(5, 5)), None))
            .collect::<Vec<_>>();
        let postings = review_posts(&layout, &defenders, 0.5, &[]);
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
        let postings = review_posts(&none, &defenders, 0.5, &[]);
        let mut split = counts(&cells, &postings);
        split.sort();
        assert_eq!(split, [3, 4]);
        let fronts = border(&[(cells[0], true), (cells[1], true)]);
        let postings = review_posts(&fronts, &defenders, 0.1, &[]);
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
        let postings = review_posts(&layout, &defenders, 0.5, &[]);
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
        let postings = review_posts(&layout, &defenders, 0.5, &[]);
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
        let postings = review_posts(&layout, &defenders, 0.5, &[]);
        assert_eq!(postings, [Posting::Post(kept), Posting::Post(kept)]);
        assert_eq!(
            review_posts(&[], &defenders, 0.5, &[]),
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
        let postings = review_posts(&layout, &defenders[2..], 0.5, &[]);
        assert_eq!(postings, [Posting::Post(vacancy)]);
        // Two cells at the same distance from the vacancy.
        let both = border(&[(vacancy, false), (IVec2::new(1, 3), false)]);
        let defenders = [
            defender(7, at(IVec2::new(0, 1)), None),
            defender(6, at(IVec2::new(0, 1)), None),
        ];
        let postings = review_posts(&both, &defenders, 0.5, &[]);
        assert_eq!(
            postings,
            [Posting::Post(IVec2::new(1, 3)), Posting::Post(vacancy)],
            "the lower identity takes the nearer cell"
        );
    }
}
