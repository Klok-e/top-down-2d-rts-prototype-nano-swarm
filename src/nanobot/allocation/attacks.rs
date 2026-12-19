//! Attacks: a Stronghold's called Defenders walk into a cell another swarm
//! holds.
//!
//! An Attack is ordered from a Stronghold at a cell another swarm holds,
//! however deep. The Stronghold's called Defenders standing in its cell at the
//! next tick set out as the Attack's Wave, and its ordinary posts stay;
//! Defenders arriving later wait in the Stronghold until a second order from it
//! sends them to join. A Stronghold has one Attack at a time, and a swarm as
//! many Attacks as Strongholds.
//!
//! A member of a Wave stays out, for every rule, until it has arrived back in
//! the Stronghold it set out from, or on live ground if that Stronghold is gone.

use std::collections::{BTreeMap, HashMap, HashSet};

use bevy::{math::FloatOrd, prelude::*};

use super::strongholds::{Strongholds, is_standing_in, sets_out_from};
use crate::{
    ai::get_world_from_zone,
    claim::{ClaimClass, ClaimGrid},
    nanobot::{
        DefenderRout, Health, HeldGround, Nanobot, NanobotType, StrongholdMember, SwarmId,
        SwarmMember, world_to_cell,
    },
    reachability::{SwarmReachabilityMap, apply_reachable_claim_as},
};

/// A Defender out in a Wave: the Stronghold whose Attack it set out in and,
/// once the Attack has ended, the cell it is returning to.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaveMember {
    pub stronghold: IVec2,
    pub returning_to: Option<IVec2>,
}

/// Why an order to attack was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackRefusal {
    /// The cell is not a Stronghold of the swarm.
    NotAStronghold,
    /// No other swarm holds the target.
    TargetNotHostile,
    /// No called Defender stands in the Stronghold.
    NobodyStanding,
    /// The Stronghold's Attack is at another cell: it has one Attack at a time.
    AttackUnderWay,
    /// The swarm has no Attack at the cell.
    NoAttack,
}

impl AttackRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotAStronghold => "not_a_stronghold",
            Self::TargetNotHostile => "target_not_hostile",
            Self::NobodyStanding => "nobody_standing",
            Self::AttackUnderWay => "attack_under_way",
            Self::NoAttack => "no_attack",
        }
    }

    /// What a player is told.
    pub fn message(self) -> &'static str {
        match self {
            Self::NotAStronghold => "That cell is not a Stronghold",
            Self::TargetNotHostile => {
                "No other swarm holds that cell (if you took it, its Attack is over)"
            }
            Self::NobodyStanding => {
                "No Defender stands in the Stronghold yet: wait for the called ones to walk in"
            }
            Self::AttackUnderWay => {
                "This Stronghold has an Attack out at another cell: cancel it or wait"
            }
            Self::NoAttack => {
                "No Attack is out at that cell: it may have been won, lost or cancelled"
            }
        }
    }
}

/// What a Wave is doing at its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackStage {
    /// No member has reached the target cell.
    Walking,
    /// Members stand in the target cell, which another swarm holds.
    Fighting,
    /// Members stand in a target cell nobody holds, until the swarm does.
    Holding,
}

impl AttackStage {
    /// The stage of a Wave with `in_target` living members in the target cell.
    pub fn of(in_target: u32, held_by_another: bool) -> Self {
        match (in_target, held_by_another) {
            (0, _) => Self::Walking,
            (_, true) => Self::Fighting,
            (_, false) => Self::Holding,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Walking => "walking",
            Self::Fighting => "fighting",
            Self::Holding => "holding",
        }
    }
}

/// An Attack that is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attack {
    /// The cell another swarm holds that it attacks.
    pub target: IVec2,
    /// Defenders that have set out in its Wave, those that joined later too.
    pub set_out: u32,
    /// Living members of the Wave that have not been sent back.
    pub alive: u32,
    /// An order whose Defenders set out at the next fixed tick.
    ordered: bool,
}

/// How many Attacks a swarm has ordered, cancelled, won (the target held) and
/// lost (all members dead).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AttackCounts {
    pub ordered: u32,
    pub cancelled: u32,
    pub won: u32,
    pub lost: u32,
}

type Key = (SwarmId, (i32, i32));

fn key(swarm: SwarmId, stronghold: IVec2) -> Key {
    (swarm, (stronghold.y, stronghold.x))
}

fn cell_of(key: (i32, i32)) -> IVec2 {
    IVec2::new(key.1, key.0)
}

/// Each swarm's Attacks, by Stronghold, and its Attack counts.
#[derive(Resource, Debug, Default)]
pub struct Attacks {
    by_stronghold: BTreeMap<Key, Attack>,
    counts: HashMap<SwarmId, AttackCounts>,
    /// Attacks to cancel at the next fixed tick, by swarm and target.
    cancelling: Vec<(SwarmId, (i32, i32))>,
}

impl Attacks {
    /// An Attack out from `swarm`'s Stronghold in `from`, with its counts, for
    /// tests of what reads Attacks.
    #[cfg(test)]
    pub(crate) fn with_attack(
        swarm: SwarmId,
        from: IVec2,
        target: IVec2,
        set_out: u32,
        alive: u32,
    ) -> Self {
        Self {
            by_stronghold: BTreeMap::from([(
                key(swarm, from),
                Attack {
                    target,
                    set_out,
                    alive,
                    ordered: false,
                },
            )]),
            counts: HashMap::new(),
            cancelling: Vec::new(),
        }
    }

    /// The Attack out from `swarm`'s Stronghold in `stronghold`.
    pub fn get(&self, swarm: SwarmId, stronghold: IVec2) -> Option<Attack> {
        self.by_stronghold.get(&key(swarm, stronghold)).copied()
    }

    /// The cell `swarm`'s Attack from `stronghold` is at, while it is out.
    pub fn target_of(&self, swarm: SwarmId, stronghold: IVec2) -> Option<IVec2> {
        self.get(swarm, stronghold).map(|attack| attack.target)
    }

    /// `swarm`'s Attacks by Stronghold, row then column.
    pub fn of(&self, swarm: SwarmId) -> impl Iterator<Item = (IVec2, Attack)> + '_ {
        self.by_stronghold
            .range(key(swarm, IVec2::splat(i32::MIN))..=key(swarm, IVec2::splat(i32::MAX)))
            .map(|(&(_, stronghold), &attack)| (cell_of(stronghold), attack))
    }

    /// Every swarm's Attacks, by swarm, then Stronghold.
    pub fn iter(&self) -> impl Iterator<Item = (SwarmId, IVec2, Attack)> + '_ {
        self.by_stronghold
            .iter()
            .map(|(&(swarm, stronghold), &attack)| (swarm, cell_of(stronghold), attack))
    }

    /// Cancel `swarm`'s Attacks at `target`: the write path of the player's
    /// button, agent control and the scripted plans. Their Waves go back to
    /// their Strongholds at the next fixed tick and wait there.
    pub fn cancel(&mut self, swarm: SwarmId, target: IVec2) -> Result<(), AttackRefusal> {
        if !self.of(swarm).any(|(_, attack)| attack.target == target) {
            return Err(AttackRefusal::NoAttack);
        }
        self.cancelling.push((swarm, (target.y, target.x)));
        Ok(())
    }

    pub fn counts(&self, swarm: SwarmId) -> AttackCounts {
        self.counts.get(&swarm).copied().unwrap_or_default()
    }

    /// Order an Attack from `swarm`'s Stronghold `from` at `target`, a cell
    /// another swarm holds: the write path of the player's menu, agent control
    /// and the scripted plans. The called Defenders standing in the Stronghold
    /// set out at the next fixed tick; from a Stronghold whose Attack is under
    /// way, the ones standing there then join it, whoever holds the target.
    pub fn order(
        &mut self,
        strongholds: &Strongholds,
        ground: &HeldGround,
        swarm: SwarmId,
        from: IVec2,
        target: IVec2,
    ) -> Result<(), AttackRefusal> {
        self.check(strongholds, ground, swarm, from, target)?;
        self.by_stronghold
            .entry(key(swarm, from))
            .and_modify(|attack| attack.ordered = true)
            .or_insert(Attack {
                target,
                set_out: 0,
                alive: 0,
                ordered: true,
            });
        Ok(())
    }

    /// Whether [`Attacks::order`] would accept the order now, without giving it.
    pub fn check(
        &self,
        strongholds: &Strongholds,
        ground: &HeldGround,
        swarm: SwarmId,
        from: IVec2,
        target: IVec2,
    ) -> Result<(), AttackRefusal> {
        let Some(stronghold) = strongholds.get(swarm, from) else {
            return Err(AttackRefusal::NotAStronghold);
        };
        match self.by_stronghold.get(&key(swarm, from)) {
            // Reinforcing works whoever holds the target at that moment.
            Some(attack) if attack.target == target => {}
            Some(_) => return Err(AttackRefusal::AttackUnderWay),
            None if !ground.holder(target).is_some_and(|holder| holder != swarm) => {
                return Err(AttackRefusal::TargetNotHostile);
            }
            None => {}
        }
        if stronghold.standing == 0 {
            return Err(AttackRefusal::NobodyStanding);
        }
        Ok(())
    }
}

/// A living Defender out in a Wave.
#[derive(Clone, Copy)]
struct OutDefender {
    entity: Entity,
    position: Vec2,
    member: WaveMember,
}

/// Where a member whose Attack has ended returns: the Stronghold it set out
/// from while its swarm still has it, otherwise the nearest cell of live
/// ground, or nowhere without live ground. A member already on its way to a
/// cell of live ground keeps it, and `live` holds the swarm's live ground
/// once it is first needed in a tick.
fn return_cell(
    ground: &HeldGround,
    strongholds: &Strongholds,
    swarm: SwarmId,
    member: &WaveMember,
    position: Vec2,
    live: &mut Option<Vec<IVec2>>,
) -> Option<IVec2> {
    let stronghold = member.stronghold;
    if strongholds.get(swarm, stronghold).is_some() && ground.is_held_by(stronghold, swarm) {
        return Some(stronghold);
    }
    if let Some(cell) = member
        .returning_to
        .filter(|&cell| cell != stronghold && ground.is_live_ground(cell, swarm))
    {
        return Some(cell);
    }
    live.get_or_insert_with(|| {
        ground
            .held_cells(swarm)
            .into_iter()
            .filter(|&(_, cut_off)| !cut_off)
            .map(|(cell, _)| cell)
            .collect()
    })
    .iter()
    .copied()
    .min_by_key(|&cell| {
        (
            FloatOrd(get_world_from_zone(cell).distance_squared(position)),
            cell.y,
            cell.x,
        )
    })
}

/// Set out the Defenders of ordered Attacks, count each Attack's living
/// members, and bring members home once their Attack has ended.
#[allow(clippy::type_complexity)]
pub(super) fn attack_system(
    mut commands: Commands,
    ground: Option<Res<HeldGround>>,
    strongholds: Res<Strongholds>,
    mut attacks: ResMut<Attacks>,
    mut grid: ResMut<ClaimGrid>,
    reachability: Option<Res<SwarmReachabilityMap>>,
    defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&WaveMember>,
            Option<&StrongholdMember>,
            Has<DefenderRout>,
            Has<super::SkirmishMember>,
        ),
        With<Nanobot>,
    >,
) {
    let empty_ground = HeldGround::default();
    let ground = ground.as_deref().unwrap_or(&empty_ground);
    let attacks = &mut *attacks;

    // Called Defenders standing in their Stronghold, and the Wave's members.
    let mut standing = HashMap::<Key, Vec<Entity>>::new();
    let mut out = BTreeMap::<SwarmId, Vec<OutDefender>>::new();
    for (entity, transform, kind, member, health, wave_member, called, routing, skirmishing) in
        &defenders
    {
        if *kind != NanobotType::Defender || health.is_some_and(|health| health.current == 0) {
            continue;
        }
        let position = transform.translation.truncate();
        if let Some(&wave_member) = wave_member {
            out.entry(member.0).or_default().push(OutDefender {
                entity,
                position,
                member: wave_member,
            });
        } else if let Some(cell) = sets_out_from(called, position, routing, skirmishing) {
            standing
                .entry(key(member.0, cell))
                .or_default()
                .push(entity);
        }
    }

    // Ordered Attacks: the called Defenders standing in the Stronghold now set
    // out, the others stay.
    for (&attack_key, attack) in &mut attacks.by_stronghold {
        if !std::mem::take(&mut attack.ordered) {
            continue;
        }
        let (swarm, stronghold) = (attack_key.0, cell_of(attack_key.1));
        let setting_out = standing.remove(&attack_key).unwrap_or_default();
        let first = attack.set_out == 0;
        attack.set_out += setting_out.len() as u32;
        if first && !setting_out.is_empty() {
            attacks.counts.entry(swarm).or_default().ordered += 1;
        }
        let member = WaveMember {
            stronghold,
            returning_to: None,
        };
        for entity in setting_out {
            commands
                .entity(entity)
                .remove::<StrongholdMember>()
                .insert(member);
            // Counted as out from now on.
            out.entry(swarm).or_default().push(OutDefender {
                entity,
                position: Vec2::ZERO,
                member,
            });
        }
    }
    // An order that set nobody out ordered nothing.
    attacks.by_stronghold.retain(|_, attack| attack.set_out > 0);

    for attack in attacks.by_stronghold.values_mut() {
        attack.alive = 0;
    }
    for (&swarm, members) in &out {
        for out in members {
            if out.member.returning_to.is_none()
                && let Some(attack) = attacks
                    .by_stronghold
                    .get_mut(&key(swarm, out.member.stronghold))
            {
                attack.alive += 1;
            }
        }
    }

    // An Attack never gives up by itself. It ends when its swarm cancels it
    // or clears or loses its Stronghold (cancelled), when its swarm holds the
    // target (won) or when all its members are dead (lost). When no other
    // swarm holds the target any more, the swarm claims it, and the Wave
    // stays in it until the swarm holds it: a target its wire cannot reach is
    // held by the Wave until the Attack is cancelled.
    let mut ended = HashSet::<Key>::new();
    // Attacks that ended without the swarm holding their target.
    let mut unwon = Vec::<(SwarmId, IVec2)>::new();
    for (&attack_key, attack) in &attacks.by_stronghold {
        let swarm = attack_key.0;
        let cancelled = attacks
            .cancelling
            .contains(&(swarm, (attack.target.y, attack.target.x)))
            || strongholds.get(swarm, cell_of(attack_key.1)).is_none();
        if cancelled {
            attacks.counts.entry(swarm).or_default().cancelled += 1;
            ended.insert(attack_key);
            unwon.push((swarm, attack.target));
        } else if ground.is_held_by(attack.target, swarm) {
            attacks.counts.entry(swarm).or_default().won += 1;
            ended.insert(attack_key);
        } else if attack.alive == 0 {
            attacks.counts.entry(swarm).or_default().lost += 1;
            ended.insert(attack_key);
            unwon.push((swarm, attack.target));
        } else if ground.holder(attack.target).is_none()
            && !matches!(
                grid.claim_class(swarm, attack.target),
                Some(ClaimClass::Attack | ClaimClass::Controller)
            )
        {
            let _ = match reachability.as_deref() {
                Some(reachability) => apply_reachable_claim_as(
                    &mut grid,
                    reachability,
                    swarm,
                    attack.target,
                    ClaimClass::Attack,
                )
                .map(|_| ()),
                None => {
                    grid.claim_as(attack.target, swarm, ClaimClass::Attack);
                    Ok(())
                }
            };
        }
    }
    attacks
        .by_stronghold
        .retain(|attack_key, _| !ended.contains(attack_key));
    attacks.cancelling.clear();
    // The claim an Attack made ends with it, unless another Attack of the swarm
    // is still at the target or the controller has claimed the cell itself.
    for (swarm, target) in unwon {
        if !ground.is_held_by(target, swarm)
            && !attacks
                .by_stronghold
                .iter()
                .any(|(key, attack)| key.0 == swarm && attack.target == target)
        {
            grid.release_claim_of_class(target, swarm, ClaimClass::Attack);
        }
    }

    for (&swarm, members) in &out {
        let mut live = None;
        for out in members {
            // Members of an Attack that has ended return; so do the ones
            // already on their way.
            let ending = ended.contains(&key(swarm, out.member.stronghold));
            if out.member.returning_to.is_none() && !ending {
                continue;
            }
            let returning_to = out.member.returning_to;
            // Its Attack has ended: it returns to the Stronghold it set out
            // from, or to the nearest live ground when that is gone.
            let Some(cell) = return_cell(
                ground,
                &strongholds,
                swarm,
                &out.member,
                out.position,
                &mut live,
            ) else {
                commands.entity(out.entity).remove::<WaveMember>();
                continue;
            };
            let to_stronghold = cell == out.member.stronghold;
            let arrived = if to_stronghold {
                is_standing_in(out.position, cell)
            } else {
                world_to_cell(out.position) == cell
            };
            if arrived {
                commands.entity(out.entity).remove::<WaveMember>();
                if to_stronghold {
                    commands
                        .entity(out.entity)
                        .insert(StrongholdMember { cell });
                }
            } else if returning_to != Some(cell) {
                commands.entity(out.entity).insert(WaveMember {
                    returning_to: Some(cell),
                    ..out.member
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_walks_until_a_member_stands_in_the_target_then_fights_or_holds_it() {
        use AttackStage::*;
        assert_eq!(AttackStage::of(0, true), Walking);
        assert_eq!(AttackStage::of(0, false), Walking);
        assert_eq!(AttackStage::of(3, true), Fighting);
        assert_eq!(AttackStage::of(3, false), Holding);
        assert_eq!(
            [Walking, Fighting, Holding].map(AttackStage::word),
            ["walking", "fighting", "holding"]
        );
    }
}
