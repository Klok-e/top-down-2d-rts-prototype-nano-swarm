//! Strongholds: cells a swarm's controller has given a share of its Defenders.
//!
//! A Stronghold is a Held Cell with a share of 5, 10, 20 or 50 percent of the
//! swarm's living Defenders, rounded up. The Defenders it calls stand in its
//! cell, the nearest posts giving first; a review of posts fills them. A
//! swarm's shares sum to at most 100 percent. A Stronghold whose cell its swarm
//! no longer holds loses its share, and its Defenders return to the ordinary
//! division.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::nanobot::{
    DefenderRout, Health, HeldGround, Nanobot, NanobotType, SwarmId, SwarmMember,
};

/// The shares a Stronghold may have, in percent.
pub const SHARES: [u32; 4] = [5, 10, 20, 50];

/// What a swarm's shares may sum to, in percent.
pub const SHARE_BUDGET: u32 = 100;

/// How far beyond a Stronghold's cell edge a called Defender still counts as
/// standing in it: rock and a crowd can keep it from standing inside a cramped
/// cell.
pub const STANDING_MARGIN: f32 = crate::ZONE_BLOCK_SIZE / 4.0;

/// Whether a Defender at `position` stands in `cell`: inside it, or within
/// [`STANDING_MARGIN`] of its edge.
pub fn is_standing_in(position: Vec2, cell: IVec2) -> bool {
    let lower = cell.as_vec2() * crate::ZONE_BLOCK_SIZE;
    let upper = lower + Vec2::splat(crate::ZONE_BLOCK_SIZE);
    position.distance(position.clamp(lower, upper)) <= STANDING_MARGIN
}

/// The Stronghold cell a called Defender would set out from if the Stronghold
/// ordered an Attack now: the one it is called to, when it stands in it and is
/// free of a Rout and of a Skirmish Party. The count of those standing and
/// the order's pick both read it.
pub fn sets_out_from(
    called: Option<&StrongholdMember>,
    position: Vec2,
    routing: bool,
    skirmishing: bool,
) -> Option<IVec2> {
    let called = called?;
    (!routing && !skirmishing && is_standing_in(position, called.cell)).then_some(called.cell)
}

/// `share` percent of `defenders`, rounded up.
pub fn share_of(defenders: u32, share: u32) -> u32 {
    (u64::from(defenders) * u64::from(share)).div_ceil(100) as u32
}

/// A Defender called by the Stronghold in `cell`, until it sets out in the
/// Stronghold's Wave or a review posts it.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrongholdMember {
    pub cell: IVec2,
}

/// A Stronghold: its share, and what its Defenders are doing as of the latest
/// fixed tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stronghold {
    /// Percent of the swarm's living Defenders it calls.
    pub share: u32,
    /// Living Defenders it has called, those out in its Wave included, which
    /// count toward its share while they are out.
    pub called: u32,
    /// Called Defenders standing in its cell, not in a Rout.
    pub standing: u32,
}

/// Why an order about Strongholds was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrongholdRefusal {
    /// The share is not 5, 10, 20 or 50.
    InvalidShare,
    /// The swarm does not hold the cell.
    NotHeld,
    /// The shares would sum to more than 100 percent.
    OverCommitted,
    /// The cell is not a Stronghold of the swarm.
    NotAStronghold,
}

impl StrongholdRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidShare => "invalid_share",
            Self::NotHeld => "cell_not_held",
            Self::OverCommitted => "shares_over_100",
            Self::NotAStronghold => "not_a_stronghold",
        }
    }

    /// What a player is told.
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidShare => "A share is 5, 10, 20 or 50 percent",
            Self::NotHeld => "A Stronghold stands on a cell you hold",
            Self::OverCommitted => "Shares are at most 100 percent in all",
            Self::NotAStronghold => "That cell is not a Stronghold",
        }
    }
}

/// Each swarm's Strongholds, by row then column.
#[derive(Resource, Debug, Default, Clone)]
pub struct Strongholds {
    by_swarm: BTreeMap<SwarmId, BTreeMap<(i32, i32), Stronghold>>,
}

fn key(cell: IVec2) -> (i32, i32) {
    (cell.y, cell.x)
}

fn cell_of(key: (i32, i32)) -> IVec2 {
    IVec2::new(key.1, key.0)
}

impl Strongholds {
    pub fn get(&self, swarm: SwarmId, cell: IVec2) -> Option<Stronghold> {
        self.by_swarm.get(&swarm)?.get(&key(cell)).copied()
    }

    /// `swarm`'s Strongholds by row then column.
    pub fn of(&self, swarm: SwarmId) -> impl Iterator<Item = (IVec2, Stronghold)> + '_ {
        self.by_swarm
            .get(&swarm)
            .into_iter()
            .flatten()
            .map(|(&key, &stronghold)| (cell_of(key), stronghold))
    }

    /// Every swarm's Strongholds, by swarm, then row, then column.
    pub fn iter(&self) -> impl Iterator<Item = (SwarmId, IVec2, Stronghold)> + '_ {
        self.by_swarm.iter().flat_map(|(&swarm, strongholds)| {
            strongholds
                .iter()
                .map(move |(&key, &stronghold)| (swarm, cell_of(key), stronghold))
        })
    }

    /// The sum of `swarm`'s shares, in percent.
    pub fn committed(&self, swarm: SwarmId) -> u32 {
        self.of(swarm).map(|(_, stronghold)| stronghold.share).sum()
    }

    /// Give `cell`, a Held Cell of `swarm`, a `share` percent of its
    /// Defenders: the write path of the player's menu, agent control and the
    /// scripted plans. A cell that is a Stronghold already takes the new share.
    pub fn set(
        &mut self,
        ground: &HeldGround,
        swarm: SwarmId,
        cell: IVec2,
        share: u32,
    ) -> Result<(), StrongholdRefusal> {
        if !SHARES.contains(&share) {
            return Err(StrongholdRefusal::InvalidShare);
        }
        if !ground.is_held_by(cell, swarm) {
            return Err(StrongholdRefusal::NotHeld);
        }
        let others = self.committed(swarm) - self.get(swarm, cell).map_or(0, |sh| sh.share);
        if others + share > SHARE_BUDGET {
            return Err(StrongholdRefusal::OverCommitted);
        }
        let strongholds = self.by_swarm.entry(swarm).or_default();
        strongholds
            .entry(key(cell))
            .and_modify(|stronghold| stronghold.share = share)
            .or_insert(Stronghold {
                share,
                called: 0,
                standing: 0,
            });
        Ok(())
    }

    /// Take `cell`'s share from it.
    pub fn clear(&mut self, swarm: SwarmId, cell: IVec2) -> Result<(), StrongholdRefusal> {
        let removed = self
            .by_swarm
            .get_mut(&swarm)
            .and_then(|strongholds| strongholds.remove(&key(cell)));
        if self
            .by_swarm
            .get(&swarm)
            .is_some_and(std::collections::BTreeMap::is_empty)
        {
            self.by_swarm.remove(&swarm);
        }
        removed.map(|_| ()).ok_or(StrongholdRefusal::NotAStronghold)
    }

    /// Set what `swarm`'s Stronghold in `cell` has called and has standing, as
    /// the system that counts them would, for tests of what reads them.
    #[cfg(test)]
    pub(crate) fn with_counts(
        mut self,
        swarm: SwarmId,
        cell: IVec2,
        called: u32,
        standing: u32,
    ) -> Self {
        let stronghold = self.counts_mut(swarm, cell).unwrap();
        stronghold.called = called;
        stronghold.standing = standing;
        self
    }

    fn counts_mut(&mut self, swarm: SwarmId, cell: IVec2) -> Option<&mut Stronghold> {
        self.by_swarm.get_mut(&swarm)?.get_mut(&key(cell))
    }
}

/// Take the share from every Stronghold whose cell its swarm no longer holds,
/// release the Defenders of a Stronghold that is gone, and publish how many
/// Defenders each Stronghold has called and how many stand in it, ready to set
/// out.
#[allow(clippy::type_complexity)]
pub(super) fn strongholds_system(
    mut commands: Commands,
    mut strongholds: ResMut<Strongholds>,
    ground: Option<Res<HeldGround>>,
    members: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            (Option<&StrongholdMember>, Option<&super::WaveMember>),
            Option<&Health>,
            (Has<DefenderRout>, Has<super::SkirmishMember>),
        ),
        (
            With<Nanobot>,
            Or<(With<StrongholdMember>, With<super::WaveMember>)>,
        ),
    >,
) {
    if let Some(ground) = ground.as_deref() {
        let lost = strongholds
            .iter()
            .filter(|&(swarm, cell, _)| !ground.is_held_by(cell, swarm))
            .map(|(swarm, cell, _)| (swarm, cell))
            .collect::<Vec<_>>();
        for (swarm, cell) in lost {
            let _ = strongholds.clear(swarm, cell);
        }
    }
    for by_swarm in strongholds.by_swarm.values_mut() {
        for stronghold in by_swarm.values_mut() {
            stronghold.called = 0;
            stronghold.standing = 0;
        }
    }
    for (entity, transform, kind, swarm, (called, out), health, (routing, skirmishing)) in &members
    {
        let living =
            *kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0);
        if let Some(out) = out {
            if living && let Some(stronghold) = strongholds.counts_mut(swarm.0, out.stronghold) {
                stronghold.called += 1;
            }
            continue;
        }
        let Some(member) = called else { continue };
        let Some(stronghold) = strongholds.counts_mut(swarm.0, member.cell) else {
            commands.entity(entity).remove::<StrongholdMember>();
            continue;
        };
        if !living {
            continue;
        }
        stronghold.called += 1;
        if sets_out_from(
            Some(member),
            transform.translation.truncate(),
            routing,
            skirmishing,
        )
        .is_some()
        {
            stronghold.standing += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_a_percent_of_the_living_defenders_rounded_up() {
        assert_eq!(share_of(100, 20), 20);
        assert_eq!(share_of(7, 5), 1);
        assert_eq!(share_of(21, 10), 3);
        assert_eq!(share_of(0, 50), 0);
    }

    #[test]
    fn a_called_defender_sets_out_only_when_it_stands_in_its_cell_free_of_a_rout_and_a_party() {
        let cell = IVec2::new(2, 3);
        let called = StrongholdMember { cell };
        let inside = (cell.as_vec2() + Vec2::splat(0.5)) * crate::ZONE_BLOCK_SIZE;
        let outside = inside + Vec2::X * (crate::ZONE_BLOCK_SIZE * 2.0);
        assert_eq!(
            sets_out_from(Some(&called), inside, false, false),
            Some(cell)
        );
        assert_eq!(sets_out_from(Some(&called), outside, false, false), None);
        assert_eq!(sets_out_from(Some(&called), inside, true, false), None);
        assert_eq!(sets_out_from(Some(&called), inside, false, true), None);
        assert_eq!(sets_out_from(None, inside, false, false), None);
    }

    #[test]
    fn the_standing_count_leaves_out_a_party_member_that_stands_in_the_cell() {
        use crate::nanobot::{Health, Nanobot, NanobotType, SkirmishMember, SwarmId, SwarmMember};
        let cell = IVec2::new(2, 3);
        let mut app = App::new();
        let ground = HeldGround::from_holders([(cell, SwarmId(0))]);
        let mut strongholds = Strongholds::default();
        strongholds.set(&ground, SwarmId(0), cell, 50).unwrap();
        app.insert_resource(strongholds)
            .insert_resource(ground)
            .add_systems(Update, strongholds_system);
        let inside = (cell.as_vec2() + Vec2::splat(0.5)) * crate::ZONE_BLOCK_SIZE;
        let defender = |app: &mut App| {
            app.world_mut()
                .spawn((
                    Nanobot {},
                    NanobotType::Defender,
                    SwarmMember(SwarmId(0)),
                    Health { current: 5, max: 5 },
                    StrongholdMember { cell },
                    Transform::from_translation(inside.extend(0.0)),
                ))
                .id()
        };
        defender(&mut app);
        let party = defender(&mut app);
        app.world_mut().entity_mut(party).insert(SkirmishMember {
            front: cell,
            target: cell,
        });
        app.update();
        let stronghold = app.world().resource::<Strongholds>().get(SwarmId(0), cell);
        assert_eq!(
            stronghold.map(|stronghold| (stronghold.called, stronghold.standing)),
            Some((2, 1))
        );
    }

    #[test]
    fn standing_in_a_cell_allows_a_quarter_cell_of_margin() {
        let cell = IVec2::new(2, 3);
        let side = crate::ZONE_BLOCK_SIZE;
        let centre = (cell.as_vec2() + Vec2::splat(0.5)) * side;
        assert!(is_standing_in(centre, cell));
        assert!(is_standing_in(
            centre + Vec2::X * (side / 2.0 + 100.0),
            cell
        ));
        assert!(!is_standing_in(
            centre + Vec2::X * (side / 2.0 + 200.0),
            cell
        ));
    }
}
