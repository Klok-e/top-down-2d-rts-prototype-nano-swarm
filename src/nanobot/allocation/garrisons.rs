//! Garrisons and the Reserve.
//!
//! Every cell a swarm both claims and holds is owed a Garrison of
//! `garrison_size` Defenders. Posts change only at a review, every
//! `garrison_review_ticks`, which moves the fewest Defenders that fill the
//! Garrisons before the Reserve and evenly. A posted Defender keeps its post
//! through Threat responses and Routs. The swarm's other Defenders are its
//! Reserve.

use std::collections::{BTreeMap, HashMap};

use bevy::prelude::*;

use super::waves::{WaveNeeds, Waves};
use crate::{
    ai::get_world_from_zone,
    claim::ClaimGrid,
    nanobot::{
        CombatIdentity, Health, HeldGround, Nanobot, NanobotType, Objective, SwarmId, SwarmMember,
        claimed_cells, combat_key, world_to_cell,
    },
    tuning::{Tuning, elapsed_fixed_ticks},
};

/// The claimed and held cell a Defender is posted to.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GarrisonPost {
    pub cell: IVec2,
}

/// A living Defender as the counts of what Defenders are doing see it.
#[derive(Debug, Clone, Copy)]
pub struct DefenderStanding {
    /// Posted to a Garrison.
    pub posted: bool,
    /// Out in a Wave, returning ones included.
    pub out: bool,
    /// In a Rout.
    pub routing: bool,
    pub position: Vec2,
}

/// How far beyond the Muster Cell's edge, outside the Objective, a Reserve
/// Defender still counts as gathered: rock and a crowd can keep it from
/// standing in a cramped Muster Cell.
pub const GATHER_MARGIN: f32 = crate::ZONE_BLOCK_SIZE / 4.0;

impl DefenderStanding {
    /// Whether it is gathered: a Defender of the Reserve, neither posted, out
    /// in a Wave nor in a Rout, standing in the Muster Cell of its swarm's
    /// `objective` or within [`GATHER_MARGIN`] of it outside the Objective,
    /// so that it counts toward setting a Wave out.
    pub fn is_gathered(self, objective: Option<Objective>) -> bool {
        !self.posted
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

/// What a swarm asks of its Defenders.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefenderTargets {
    /// Defenders owed to the Garrisons of its claimed and held cells.
    pub garrisons: u32,
    /// The Reserve target: a Garrison's worth for each pending cell, or what
    /// the Wave needs if greater while the Objective is contested.
    pub reserve: u32,
    /// While the Objective is contested, the gathered count that sets the
    /// next group of its Wave out; otherwise zero.
    pub wave_ready: u32,
    /// Living Defenders out in a Wave, returning ones included.
    pub wave_members: u32,
}

impl DefenderTargets {
    pub fn of(
        grid: &ClaimGrid,
        ground: Option<&HeldGround>,
        objective: Option<Objective>,
        waves: Option<&Waves>,
        swarm: SwarmId,
        tuning: &Tuning,
    ) -> Self {
        let claimed = claimed_cells(grid, swarm).len() as u32;
        // Without simulated held ground a swarm holds the cells it claims.
        let held = ground.map_or(claimed, |ground| {
            garrisoned_cells(grid, ground, swarm).len() as u32
        });
        let garrison_size = tuning.combat.garrison_size;
        let wave = waves.and_then(|waves| waves.out(swarm));
        let contested = objective.filter(|objective| objective.contested);
        let needs = contested.zip(ground).map(|(objective, ground)| {
            WaveNeeds::for_objective(grid, ground, swarm, objective, tuning)
        });
        let wave_ready = match (contested, wave, needs) {
            (Some(objective), Some(wave), _) if wave.objective == objective.cell => wave.ready,
            (Some(_), _, Some(needs)) => needs.ready,
            _ => 0,
        };
        Self {
            garrisons: garrison_size.saturating_mul(held),
            reserve: garrison_size
                .saturating_mul(claimed - held)
                .max(needs.map_or(0, |needs| needs.reserve)),
            wave_ready,
            wave_members: waves.map_or(0, |waves| waves.living_members(swarm)),
        }
    }

    /// Defender Population Demand: the Garrisons owed, or the active Threats
    /// if they are more. A pending cell asks for none, and nothing is added
    /// for an attack: Wave members count among the swarm's Defenders.
    pub fn demand(self, threat_count: u32) -> u32 {
        self.garrisons.max(threat_count)
    }
}

/// A swarm's living Defenders by what they are doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefenderRoles {
    /// Posted to a Garrison.
    pub garrison: u32,
    /// Out in a Wave, returning ones included.
    pub wave: u32,
    /// In the Reserve.
    pub reserve: u32,
    /// Of the Reserve, gathered in the Muster Cell.
    pub gathered: u32,
}

impl DefenderRoles {
    /// Count a living Defender for its swarm's `objective`.
    pub fn count(&mut self, objective: Option<Objective>, defender: DefenderStanding) {
        if defender.posted {
            self.garrison += 1;
        } else if defender.out {
            self.wave += 1;
        } else {
            self.reserve += 1;
        }
        self.gathered += u32::from(defender.is_gathered(objective));
    }
}

/// `swarm`'s claimed cells that it holds and so owes a Garrison, by row then
/// column.
pub fn garrisoned_cells(grid: &ClaimGrid, ground: &HeldGround, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = claimed_cells(grid, swarm);
    cells.retain(|&cell| ground.is_held_by(cell, swarm));
    cells
}

/// The fixed tick of the latest review of posts.
#[derive(Debug, Default, Resource)]
pub(super) struct GarrisonReview {
    last_tick: Option<u64>,
    /// The Objective cell each swarm's Reserve has been drawn for, kept until
    /// that Objective ends.
    drawn_for: HashMap<SwarmId, IVec2>,
}

/// A living Defender as a review of posts sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PostCandidate {
    pub entity: Entity,
    pub combat_key: u64,
    pub position: Vec2,
    pub post: Option<IVec2>,
}

impl PostCandidate {
    /// Nearest `cell`'s centre first, ties by lower row and then lower column
    /// of the cell the Defender is posted to or stands in, then by
    /// simulation identity.
    fn vacancy_key(&self, cell: IVec2) -> (bevy::math::FloatOrd, i32, i32, u64) {
        let from = self.post.unwrap_or_else(|| world_to_cell(self.position));
        (
            bevy::math::FloatOrd(self.position.distance_squared(get_world_from_zone(cell))),
            from.y,
            from.x,
            self.combat_key,
        )
    }
}

/// From the time its Objective is contested until that Objective ends, a
/// swarm's Reserve comes first, up to `target`, what the Wave can still take.
/// While the Objective is contested (`draw`), no vacancy takes a Reserve
/// Defender below the target and Garrisons above `floor` give Defenders to
/// it, nearest the Muster Cell `muster` first; while it is clear, no vacancy
/// takes a Reserve Defender at all.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReserveFirst {
    pub target: usize,
    pub floor: usize,
    pub muster: IVec2,
    pub draw: bool,
}

/// The posts after a review: each candidate's Garrison cell, or `None` for the
/// Reserve, in candidate order.
///
/// A post to a cell no longer `owed` is released, and so are a Garrison's
/// Defenders beyond `garrison_size`, farthest from its centre first. With
/// `reserve_first` and its `draw`, while the Reserve is short of its target, the fullest
/// Garrison above the floor, among equally full ones the cell nearest the
/// Muster Cell and then the lower row and column, gives its Defender nearest
/// the Muster Cell to the Reserve. Then each vacancy, in the emptiest
/// Garrison first with ties by lower row and then lower column, takes the
/// nearest Reserve Defender the Reserve can spare. With none to spare, an
/// empty Garrison takes the nearest Defender of the fullest Garrisons, as
/// long as those hold at least two.
pub(crate) fn review_posts(
    owed: &[IVec2],
    candidates: &[PostCandidate],
    garrison_size: u32,
    reserve_first: Option<ReserveFirst>,
) -> Vec<Option<IVec2>> {
    let size = garrison_size as usize;
    let mut posts = candidates
        .iter()
        .map(|candidate| candidate.post.filter(|cell| owed.contains(cell)))
        .collect::<Vec<_>>();
    let mut garrisons = owed
        .iter()
        .map(|&cell| (cell, Vec::new()))
        .collect::<HashMap<_, Vec<usize>>>();
    for (index, post) in posts.iter().enumerate() {
        if let Some(cell) = post {
            garrisons.get_mut(cell).expect("posts are owed").push(index);
        }
    }
    for (&cell, members) in &mut garrisons {
        if members.len() > size {
            members.sort_by_key(|&index| candidates[index].vacancy_key(cell));
            for index in members.drain(size..) {
                posts[index] = None;
            }
        }
    }
    let mut reserve = posts.iter().filter(|post| post.is_none()).count();
    if let Some(first) = reserve_first.filter(|first| first.draw) {
        let muster = get_world_from_zone(first.muster);
        while reserve < first.target {
            let Some(cell) = owed
                .iter()
                .copied()
                .filter(|cell| garrisons[cell].len() > first.floor)
                // The nearest Garrisons give first, so the Reserve gathers
                // in moments rather than walking in from far along a line.
                .min_by_key(|cell| {
                    (
                        bevy::math::FloatOrd(get_world_from_zone(*cell).distance_squared(muster)),
                        std::cmp::Reverse(garrisons[cell].len()),
                        cell.y,
                        cell.x,
                    )
                })
            else {
                break;
            };
            let members = garrisons.get_mut(&cell).expect("posts are owed");
            let (position, &index) = members
                .iter()
                .enumerate()
                .min_by_key(|(_, index)| candidates[**index].vacancy_key(first.muster))
                .expect("a Garrison above the floor has members");
            members.remove(position);
            posts[index] = None;
            reserve += 1;
        }
    }
    // The Reserve Defenders a vacancy may take: while the Objective is
    // clear, none, so the Reserve keeps what it has until the Objective ends.
    let mut spare = match reserve_first {
        Some(first) if !first.draw => 0,
        Some(first) => reserve.saturating_sub(first.target),
        None => reserve,
    };
    let emptiest = |garrisons: &HashMap<IVec2, Vec<usize>>| {
        owed.iter()
            .copied()
            .filter(|cell| garrisons[cell].len() < size)
            .min_by_key(|cell| (garrisons[cell].len(), cell.y, cell.x))
    };
    while let Some(cell) = emptiest(&garrisons) {
        let reserve = (0..candidates.len())
            .filter(|&index| posts[index].is_none())
            .filter(|_| spare > 0);
        let nearest =
            if let Some(index) = reserve.min_by_key(|&index| candidates[index].vacancy_key(cell)) {
                spare -= 1;
                index
            } else {
                let fullest = garrisons.values().map(Vec::len).max().unwrap_or_default();
                if !garrisons[&cell].is_empty() || fullest < 2 {
                    break;
                }
                let index = garrisons
                    .values()
                    .filter(|members| members.len() == fullest)
                    .flatten()
                    .copied()
                    .min_by_key(|&index| candidates[index].vacancy_key(cell))
                    .expect("the fullest Garrison has members");
                let from = posts[index].expect("a Garrison member is posted");
                garrisons
                    .get_mut(&from)
                    .expect("posts are owed")
                    .retain(|&member| member != index);
                index
            };
        posts[nearest] = Some(cell);
        garrisons
            .get_mut(&cell)
            .expect("vacancies are owed")
            .push(nearest);
    }
    posts
}

/// Review the posts of every swarm's Defenders once every
/// `garrison_review_ticks`, so paint edits and changes of held ground reach
/// posts only at a review.
#[allow(clippy::type_complexity)]
pub(super) fn review_garrison_posts_system(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    tuning: Res<Tuning>,
    grid: Res<ClaimGrid>,
    (ground, objectives): (
        Option<Res<HeldGround>>,
        Option<Res<super::super::Objectives>>,
    ),
    mut review: ResMut<GarrisonReview>,
    defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&GarrisonPost>,
            Option<&CombatIdentity>,
            Has<super::WaveMember>,
        ),
        With<Nanobot>,
    >,
) {
    let review = &mut *review;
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
    // Each swarm's living Defenders out in a Wave, returning ones included.
    let mut away = HashMap::<SwarmId, usize>::new();
    for (entity, transform, kind, member, health, post, identity, out) in &defenders {
        if *kind != NanobotType::Defender || health.is_some_and(|health| health.current == 0) {
            continue;
        }
        // A Defender out in a Wave is neither posted nor a candidate for the
        // Reserve, but it counts against what the Wave can still take.
        if out {
            *away.entry(member.0).or_default() += 1;
            continue;
        }
        by_swarm.entry(member.0).or_default().push(PostCandidate {
            entity,
            combat_key: combat_key(entity, identity),
            position: transform.translation.truncate(),
            post: post.map(|post| post.cell),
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
    review
        .drawn_for
        .retain(|&swarm, cell| objective(swarm).is_some_and(|objective| objective.cell == *cell));
    for (swarm, mut candidates) in by_swarm {
        candidates.sort_unstable_by_key(|candidate| candidate.combat_key);
        let owed = garrisoned_cells(&grid, ground, swarm);
        if let Some(objective) = objective(swarm).filter(|objective| objective.contested) {
            review.drawn_for.insert(swarm, objective.cell);
        }
        let reserve_first = objective(swarm)
            .filter(|objective| review.drawn_for.get(&swarm) == Some(&objective.cell))
            .map(|objective| ReserveFirst {
                target: (WaveNeeds::for_objective(&grid, ground, swarm, objective, &tuning).reserve
                    as usize)
                    .saturating_sub(away.get(&swarm).copied().unwrap_or_default()),
                floor: tuning.combat.garrison_floor as usize,
                muster: objective.muster,
                draw: objective.contested,
            });
        let posts = review_posts(
            &owed,
            &candidates,
            tuning.combat.garrison_size,
            reserve_first,
        );
        for (candidate, post) in candidates.iter().zip(posts) {
            if candidate.post == post {
                continue;
            }
            match post {
                Some(cell) => commands
                    .entity(candidate.entity)
                    .insert(GarrisonPost { cell }),
                None => commands.entity(candidate.entity).remove::<GarrisonPost>(),
            };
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
        }
    }

    fn at(cell: IVec2) -> Vec2 {
        get_world_from_zone(cell)
    }

    fn counts(owed: &[IVec2], posts: &[Option<IVec2>]) -> Vec<usize> {
        owed.iter()
            .map(|cell| posts.iter().filter(|post| **post == Some(*cell)).count())
            .collect()
    }

    #[test]
    fn demand_is_a_garrison_per_claimed_cell_or_the_threats_if_more() {
        let targets = |garrisons, reserve, wave_members| DefenderTargets {
            garrisons,
            reserve,
            wave_members,
            wave_ready: 0,
        };
        assert_eq!(targets(12, 4, 0).demand(0), 12, "no Reserve on top");
        assert_eq!(targets(12, 12, 9).demand(0), 12, "nor Wave members");
        assert_eq!(targets(0, 0, 0).demand(0), 0);
        assert_eq!(targets(4, 0, 0).demand(9), 9);
    }

    #[test]
    fn targets_owe_garrisons_to_held_claims_and_the_reserve_to_pending_ones() {
        let enemy = SwarmId(1);
        let held = [IVec2::new(0, 0), IVec2::new(1, 0)];
        let taken = [0, 1, 2, 3].map(|x| IVec2::new(x, 3));
        let mut grid = ClaimGrid::new(16, 16);
        for cell in held.into_iter().chain([IVec2::new(2, 0)]).chain(taken) {
            grid.claim(cell, SwarmId::PLAYER);
        }
        let objective = |contested| Objective {
            cell: taken[0],
            contested,
            hostile_defenders: 0,
            muster: IVec2::new(1, 0),
        };
        let targets = |taken_by_enemy: usize, garrison_size, contested| {
            let ground = HeldGround::from_holders(
                held.map(|cell| (cell, SwarmId::PLAYER)).into_iter().chain(
                    taken
                        .into_iter()
                        .take(taken_by_enemy)
                        .map(|cell| (cell, enemy)),
                ),
            );
            let mut tuning = Tuning::default();
            tuning.combat.garrison_size = garrison_size;
            DefenderTargets::of(
                &grid,
                Some(&ground),
                Some(objective(contested)),
                None,
                SwarmId::PLAYER,
                &tuning,
            )
        };

        let clear = targets(0, 4, false);
        assert_eq!(
            (clear.garrisons, clear.reserve, clear.wave_ready),
            (8, 20, 0)
        );
        let contested = targets(1, 2, true);
        assert_eq!(
            (contested.reserve, contested.wave_ready),
            (12, 9),
            "the Wave target, at least twelve, outweighs five pending cells of two"
        );
        assert_eq!(
            targets(4, 4, true).wave_ready,
            12,
            "four cells taken ask for sixteen"
        );
        assert_eq!(
            targets(4, 20, true).wave_ready,
            36,
            "the Wave target stops at forty-eight"
        );
        assert_eq!(
            DefenderTargets::of(&grid, None, None, None, SwarmId::PLAYER, &{
                let mut tuning = Tuning::default();
                tuning.combat.garrison_size = 4;
                tuning
            }),
            DefenderTargets {
                garrisons: 28,
                reserve: 0,
                wave_ready: 0,
                wave_members: 0,
            },
            "without simulated held ground every claim is held"
        );
    }

    #[test]
    fn roles_count_garrisons_the_wave_the_reserve_and_who_has_gathered() {
        let objective = Objective {
            cell: IVec2::new(2, 0),
            contested: true,
            hostile_defenders: 0,
            muster: IVec2::new(1, 0),
        };
        let mut roles = DefenderRoles::default();
        let standing = |posted, out, routing, cell| DefenderStanding {
            posted,
            out,
            routing,
            position: at(cell),
        };
        let muster = IVec2::new(1, 0);
        roles.count(Some(objective), standing(true, false, false, muster));
        roles.count(Some(objective), standing(false, false, false, muster));
        roles.count(Some(objective), standing(false, true, false, muster));
        roles.count(Some(objective), standing(false, false, true, muster));
        roles.count(Some(objective), standing(false, false, false, IVec2::ZERO));
        roles.count(None, standing(false, false, false, muster));
        assert_eq!(
            roles,
            DefenderRoles {
                garrison: 1,
                wave: 1,
                reserve: 4,
                gathered: 1
            }
        );
    }

    #[test]
    fn garrisons_fill_evenly_before_the_reserve() {
        let owed = [IVec2::ZERO, IVec2::X, IVec2::Y];
        let defenders = (1..=5)
            .map(|id| defender(id, at(IVec2::ZERO), None))
            .collect::<Vec<_>>();
        assert_eq!(
            counts(&owed, &review_posts(&owed, &defenders, 4, None)),
            [2, 2, 1]
        );

        let defenders = (1..=14)
            .map(|id| defender(id, at(IVec2::ZERO), None))
            .collect::<Vec<_>>();
        let posts = review_posts(&owed, &defenders, 4, None);
        assert_eq!(counts(&owed, &posts), [4, 4, 4]);
        assert_eq!(posts.iter().filter(|post| post.is_none()).count(), 2);
    }

    #[test]
    fn a_vacancy_takes_the_nearest_reserve_defender() {
        let owed = [IVec2::ZERO, IVec2::new(3, 0)];
        let defenders = [
            defender(1, at(IVec2::ZERO), Some(IVec2::ZERO)),
            defender(2, at(IVec2::new(1, 0)), None),
            defender(3, at(IVec2::new(4, 0)), None),
        ];
        let posts = review_posts(&owed, &defenders, 1, None);
        assert_eq!(posts, [Some(IVec2::ZERO), None, Some(IVec2::new(3, 0))]);
    }

    #[test]
    fn with_no_reserve_an_empty_garrison_takes_the_nearest_defender_of_the_fullest() {
        let west = IVec2::ZERO;
        let middle = IVec2::new(2, 0);
        let east = IVec2::new(4, 0);
        let owed = [west, middle, east];
        let mut defenders = vec![
            defender(1, at(west), Some(west)),
            defender(2, at(west), Some(west)),
            defender(3, at(west) + Vec2::X * 100.0, Some(west)),
            defender(4, at(middle), Some(middle)),
            defender(5, at(middle), Some(middle)),
        ];
        let posts = review_posts(&owed, &defenders, 4, None);
        assert_eq!(counts(&owed, &posts), [2, 2, 1]);
        assert_eq!(posts[2], Some(east), "the westerner nearest the east moves");

        defenders[3].post = None;
        defenders[4].post = None;
        defenders.truncate(4);
        let posts = review_posts(&[west, east], &defenders, 4, None);
        assert_eq!(
            counts(&[west, east], &posts),
            [3, 1],
            "the Reserve fills a vacancy before any Garrison gives up a Defender"
        );
    }

    #[test]
    fn a_review_keeps_every_post_that_breaks_no_rule() {
        let owed = [IVec2::ZERO, IVec2::X];
        let defenders = [
            defender(1, at(IVec2::X), Some(IVec2::ZERO)),
            defender(2, at(IVec2::X), Some(IVec2::ZERO)),
            defender(3, at(IVec2::ZERO), Some(IVec2::X)),
        ];
        let posts = review_posts(&owed, &defenders, 4, None);
        assert_eq!(
            posts,
            defenders.map(|defender| defender.post),
            "two and one break no rule, wherever the Defenders stand"
        );
    }

    #[test]
    fn posts_to_cells_no_longer_owed_and_beyond_the_garrison_size_are_released() {
        let kept = IVec2::ZERO;
        let dropped = IVec2::X;
        let defenders = [
            defender(1, at(kept), Some(kept)),
            defender(2, at(kept) + Vec2::X * 200.0, Some(kept)),
            defender(3, at(dropped), Some(dropped)),
        ];
        let posts = review_posts(&[kept], &defenders, 1, None);
        assert_eq!(posts, [Some(kept), None, None]);
    }

    #[test]
    fn equal_distances_break_by_row_then_column_then_identity() {
        let vacancy = IVec2::new(1, 1);
        let defenders = [
            defender(5, at(IVec2::new(1, 2)), None),
            defender(4, at(IVec2::new(2, 1)), None),
            defender(3, at(IVec2::new(0, 1)), None),
        ];
        let posts = review_posts(&[vacancy], &defenders, 1, None);
        assert_eq!(
            posts,
            [None, None, Some(vacancy)],
            "(0, 1) has the lowest row and column"
        );

        let defenders = [
            defender(7, at(IVec2::new(0, 1)), None),
            defender(6, at(IVec2::new(0, 1)), None),
        ];
        let posts = review_posts(&[vacancy], &defenders, 1, None);
        assert_eq!(
            posts,
            [None, Some(vacancy)],
            "then the lower simulation identity"
        );
    }

    fn posted(owed: &[IVec2], counts: &[usize]) -> Vec<PostCandidate> {
        let mut id = 0;
        let mut defenders = Vec::new();
        for (&cell, &count) in owed.iter().zip(counts) {
            for _ in 0..count {
                id += 1;
                defenders.push(defender(id, at(cell), Some(cell)));
            }
        }
        defenders
    }

    #[test]
    fn a_short_reserve_takes_from_the_garrisons_nearest_the_muster_cell_down_to_the_floor() {
        let owed = [IVec2::new(0, 1), IVec2::new(1, 1), IVec2::new(2, 1)];
        let muster = IVec2::new(2, 1);
        let defenders = posted(&owed, &[4, 2, 3]);
        let first = |floor| ReserveFirst {
            target: 4,
            floor,
            muster,
            draw: true,
        };
        let posts = review_posts(&owed, &defenders, 4, Some(first(1)));
        // The Muster Cell's own Garrison down to the floor, 4,2,3 -> 4,2,1,
        // then the next nearest, 4,1,1, then the farthest, 3,1,1.
        assert_eq!(counts(&owed, &posts), [3, 1, 1]);
        assert_eq!(posts.iter().filter(|post| post.is_none()).count(), 4);
        let posts = review_posts(&owed, &defenders, 4, Some(first(2)));
        assert_eq!(
            counts(&owed, &posts),
            [2, 2, 2],
            "no Garrison gives a Defender below the floor"
        );
        assert_eq!(posts.iter().filter(|post| post.is_none()).count(), 3);
    }

    #[test]
    fn a_vacancy_takes_only_the_reserve_beyond_its_target() {
        let owed = [IVec2::new(0, 1)];
        let first = ReserveFirst {
            target: 2,
            floor: 4,
            muster: IVec2::new(1, 1),
            draw: true,
        };
        let mut defenders = posted(&owed, &[3]);
        defenders.push(defender(10, at(IVec2::new(1, 1)), None));
        defenders.push(defender(11, at(IVec2::new(1, 1)), None));
        let posts = review_posts(&owed, &defenders, 4, Some(first));
        assert_eq!(
            counts(&owed, &posts),
            [3],
            "the Reserve is not above its target"
        );
        defenders.push(defender(12, at(IVec2::new(1, 1)), None));
        let posts = review_posts(&owed, &defenders, 4, Some(first));
        assert_eq!(counts(&owed, &posts), [4]);
        assert_eq!(posts.iter().filter(|post| post.is_none()).count(), 2);
        let clear = ReserveFirst {
            draw: false,
            ..first
        };
        let posts = review_posts(&owed, &defenders, 4, Some(clear));
        assert_eq!(
            counts(&owed, &posts),
            [3],
            "a clear Objective keeps them all"
        );
    }
}
