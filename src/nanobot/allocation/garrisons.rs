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

use crate::{
    ai::get_world_from_zone,
    intent::IntentGrid,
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

/// Whether a Defender of the Reserve, not posted to a Garrison, stands in the
/// Muster Cell of its swarm's `objective` and so counts as gathered.
pub fn is_gathered(
    objective: Option<Objective>,
    post: Option<&GarrisonPost>,
    position: Vec2,
) -> bool {
    post.is_none() && objective.is_some_and(|objective| world_to_cell(position) == objective.muster)
}

/// Fewest and most Defenders a Wave is asked for, and the part of its target
/// that must have gathered before it sets out.
const WAVE_MIN: u32 = 12;
const WAVE_CAP: u32 = 48;
const WAVE_READY_FRACTION: f32 = 0.75;

/// What a swarm asks of its Defenders.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefenderTargets {
    /// Defenders owed to the Garrisons of its claimed and held cells.
    pub garrisons: u32,
    /// Defenders its Reserve should hold: a Garrison's worth for each pending
    /// cell.
    pub reserve: u32,
    /// Gathered Defenders the next Wave needs before it sets out against a
    /// contested Objective: `WAVE_READY_FRACTION` of the Wave target, which
    /// is a Garrison's worth for each pending cell another swarm holds, kept
    /// between `WAVE_MIN` and `WAVE_CAP`.
    pub next_wave: u32,
}

impl DefenderTargets {
    pub fn of(
        grid: &IntentGrid,
        ground: Option<&HeldGround>,
        swarm: SwarmId,
        garrison_size: u32,
    ) -> Self {
        let claimed = claimed_cells(grid, swarm);
        let holder = |cell| ground.and_then(|ground| ground.holder(cell));
        let held = claimed
            .iter()
            .filter(|&&cell| holder(cell) == Some(swarm))
            .count() as u32;
        let taken = claimed
            .iter()
            .filter(|&&cell| holder(cell).is_some_and(|holder| holder != swarm))
            .count() as u32;
        let wave_target = garrison_size
            .saturating_mul(taken)
            .clamp(WAVE_MIN, WAVE_CAP);
        Self {
            garrisons: garrison_size.saturating_mul(held),
            reserve: garrison_size.saturating_mul(claimed.len() as u32 - held),
            next_wave: (wave_target as f32 * WAVE_READY_FRACTION).ceil() as u32,
        }
    }

    /// Defender Population Demand: the Garrisons owed plus the Reserve
    /// target, or the active Threats if they are more.
    pub fn demand(self, threat_count: u32) -> u32 {
        self.garrisons
            .saturating_add(self.reserve)
            .max(threat_count)
    }
}

/// A swarm's living Defenders by what they are doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefenderRoles {
    /// Posted to a Garrison.
    pub garrison: u32,
    /// In the Reserve.
    pub reserve: u32,
    /// Of the Reserve, gathered in the Muster Cell.
    pub gathered: u32,
}

impl DefenderRoles {
    /// Count a living Defender with `post` standing at `position`, for its
    /// swarm's `objective`.
    pub fn count(
        &mut self,
        objective: Option<Objective>,
        post: Option<&GarrisonPost>,
        position: Vec2,
    ) {
        if post.is_some() {
            self.garrison += 1;
        } else {
            self.reserve += 1;
        }
        self.gathered += u32::from(is_gathered(objective, post, position));
    }
}

/// `swarm`'s claimed cells that it holds and so owes a Garrison, by row then
/// column.
pub fn garrisoned_cells(grid: &IntentGrid, ground: &HeldGround, swarm: SwarmId) -> Vec<IVec2> {
    let mut cells = claimed_cells(grid, swarm);
    cells.retain(|&cell| ground.is_held_by(cell, swarm));
    cells
}

/// The fixed tick of the latest review of posts.
#[derive(Debug, Default, Resource)]
pub(super) struct GarrisonReview {
    last_tick: Option<u64>,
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

/// The posts after a review: each candidate's Garrison cell, or `None` for the
/// Reserve, in candidate order.
///
/// A post to a cell no longer `owed` is released, and so are a Garrison's
/// Defenders beyond `garrison_size`, farthest from its centre first. Then
/// each vacancy, in the emptiest Garrison first with ties by lower row and
/// then lower column, takes the nearest Reserve Defender. With no Reserve
/// left, an empty Garrison takes the nearest Defender of the fullest
/// Garrisons, as long as those hold at least two.
pub(crate) fn review_posts(
    owed: &[IVec2],
    candidates: &[PostCandidate],
    garrison_size: u32,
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
    let emptiest = |garrisons: &HashMap<IVec2, Vec<usize>>| {
        owed.iter()
            .copied()
            .filter(|cell| garrisons[cell].len() < size)
            .min_by_key(|cell| (garrisons[cell].len(), cell.y, cell.x))
    };
    while let Some(cell) = emptiest(&garrisons) {
        let reserve = (0..candidates.len()).filter(|&index| posts[index].is_none());
        let nearest =
            if let Some(index) = reserve.min_by_key(|&index| candidates[index].vacancy_key(cell)) {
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
    grid: Res<IntentGrid>,
    ground: Option<Res<HeldGround>>,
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
    for (entity, transform, kind, member, health, post, identity) in &defenders {
        if *kind != NanobotType::Defender || health.is_some_and(|health| health.current == 0) {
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
    for (swarm, mut candidates) in by_swarm {
        candidates.sort_unstable_by_key(|candidate| candidate.combat_key);
        let owed = garrisoned_cells(&grid, ground, swarm);
        let posts = review_posts(&owed, &candidates, tuning.combat.garrison_size);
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
        let targets = |garrisons, reserve| DefenderTargets {
            garrisons,
            reserve,
            next_wave: 0,
        };
        assert_eq!(targets(12, 4).demand(0), 16);
        assert_eq!(targets(0, 0).demand(0), 0);
        assert_eq!(targets(4, 0).demand(9), 9);
    }

    #[test]
    fn targets_owe_garrisons_to_held_claims_and_the_reserve_to_pending_ones() {
        let enemy = SwarmId(1);
        let held = [IVec2::new(0, 0), IVec2::new(1, 0)];
        let taken = [0, 1, 2, 3].map(|x| IVec2::new(x, 3));
        let mut grid = IntentGrid::new(16, 16);
        for cell in held.into_iter().chain([IVec2::new(2, 0)]).chain(taken) {
            grid.paint(cell, crate::intent::IntentKind::Defend, SwarmId::PLAYER);
        }
        let targets = |taken_by_enemy: usize, garrison_size| {
            let ground = HeldGround::from_holders(
                held.map(|cell| (cell, SwarmId::PLAYER)).into_iter().chain(
                    taken
                        .into_iter()
                        .take(taken_by_enemy)
                        .map(|cell| (cell, enemy)),
                ),
            );
            DefenderTargets::of(&grid, Some(&ground), SwarmId::PLAYER, garrison_size)
        };

        let clear = targets(0, 4);
        assert_eq!((clear.garrisons, clear.reserve), (8, 20));
        assert_eq!(clear.next_wave, 9, "a Wave is asked for at least twelve");
        assert_eq!(
            targets(4, 4).next_wave,
            12,
            "four cells taken ask for sixteen"
        );
        assert_eq!(
            targets(4, 20).next_wave,
            36,
            "the target stops at forty-eight"
        );
        assert_eq!(
            DefenderTargets::of(&grid, None, SwarmId::PLAYER, 4),
            DefenderTargets {
                garrisons: 0,
                reserve: 28,
                next_wave: 9
            },
            "without held ground every claim is pending"
        );
    }

    #[test]
    fn roles_count_garrisons_the_reserve_and_who_has_gathered() {
        let objective = Objective {
            cell: IVec2::new(2, 0),
            contested: true,
            muster: IVec2::new(1, 0),
        };
        let mut roles = DefenderRoles::default();
        let post = GarrisonPost { cell: IVec2::ZERO };
        roles.count(Some(objective), Some(&post), at(IVec2::new(1, 0)));
        roles.count(Some(objective), None, at(IVec2::new(1, 0)));
        roles.count(Some(objective), None, at(IVec2::ZERO));
        roles.count(None, None, at(IVec2::new(1, 0)));
        assert_eq!(
            roles,
            DefenderRoles {
                garrison: 1,
                reserve: 3,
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
            counts(&owed, &review_posts(&owed, &defenders, 4)),
            [2, 2, 1]
        );

        let defenders = (1..=14)
            .map(|id| defender(id, at(IVec2::ZERO), None))
            .collect::<Vec<_>>();
        let posts = review_posts(&owed, &defenders, 4);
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
        let posts = review_posts(&owed, &defenders, 1);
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
        let posts = review_posts(&owed, &defenders, 4);
        assert_eq!(counts(&owed, &posts), [2, 2, 1]);
        assert_eq!(posts[2], Some(east), "the westerner nearest the east moves");

        defenders[3].post = None;
        defenders[4].post = None;
        defenders.truncate(4);
        let posts = review_posts(&[west, east], &defenders, 4);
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
        let posts = review_posts(&owed, &defenders, 4);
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
        let posts = review_posts(&[kept], &defenders, 1);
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
        let posts = review_posts(&[vacancy], &defenders, 1);
        assert_eq!(
            posts,
            [None, None, Some(vacancy)],
            "(0, 1) has the lowest row and column"
        );

        let defenders = [
            defender(7, at(IVec2::new(0, 1)), None),
            defender(6, at(IVec2::new(0, 1)), None),
        ];
        let posts = review_posts(&[vacancy], &defenders, 1);
        assert_eq!(
            posts,
            [None, Some(vacancy)],
            "then the lower simulation identity"
        );
    }
}
