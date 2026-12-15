//! Waves: a swarm takes a contested Objective by sending its gathered Reserve
//! in together.
//!
//! While the Objective is contested, the Reserve gathered in the Muster Cell
//! sets out as a Wave once it reaches `wave_ready_fraction` of the Wave
//! target, and later groups of the same size join it. A Wave that has set out
//! is committed: it stays in the Objective until the Objective ends, and it
//! is broken, which ends the Objective, once fewer than half of the Defenders
//! that set out in it are alive and not in a Rout. When the swarm comes to
//! hold the Objective, the Wave members nearest its centre become its
//! Garrison. Every other member returns to the Muster Cell it set out from
//! and stays out in the Wave, for every rule, until it arrives.

use std::collections::{BTreeMap, HashMap};

use bevy::{math::FloatOrd, prelude::*};

use crate::{
    ai::get_world_from_zone,
    intent::IntentGrid,
    nanobot::{
        CombatIdentity, DefenderRout, DefenderStanding, GarrisonPost, Health, HeldGround, Nanobot,
        NanobotType, Objective, Objectives, SwarmId, SwarmMember, claims::DefendersByCell,
        combat_key, pending_cells, world_to_cell,
    },
    tuning::{Tuning, elapsed_fixed_ticks},
};

/// A Defender out in a Wave: the Muster Cell it set out from and, once its
/// Wave has ended, the cell it is returning to.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaveMember {
    pub muster: IVec2,
    pub returning_to: Option<IVec2>,
}

/// A swarm's Wave that is out: its Objective, the gathered count that sets
/// each group out, and how many Defenders have set out in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wave {
    pub objective: IVec2,
    pub ready: u32,
    pub set_out: u32,
}

/// How many Waves a swarm has sent out, and how many of them were broken or
/// took their Objective.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WaveCounts {
    pub set_out: u32,
    pub broken: u32,
    pub completed: u32,
}

/// Each swarm's Wave that is out, the cells it may not take as an Objective
/// again yet, and its Wave counts.
#[derive(Resource, Debug, Default)]
pub struct Waves {
    out: BTreeMap<SwarmId, Wave>,
    /// The fixed tick at which each barred cell may be an Objective again.
    barred: HashMap<(SwarmId, IVec2), u64>,
    counts: HashMap<SwarmId, WaveCounts>,
    /// Living Defenders out in a Wave, returning ones included.
    members: HashMap<SwarmId, u32>,
}

impl Waves {
    pub fn out(&self, swarm: SwarmId) -> Option<Wave> {
        self.out.get(&swarm).copied()
    }

    pub fn counts(&self, swarm: SwarmId) -> WaveCounts {
        self.counts.get(&swarm).copied().unwrap_or_default()
    }

    /// Living Defenders out in `swarm`'s Waves, returning ones included.
    pub fn living_members(&self, swarm: SwarmId) -> u32 {
        self.members.get(&swarm).copied().unwrap_or_default()
    }

    /// `swarm`'s Waves with `wave` out and `members` living members.
    #[cfg(test)]
    pub(crate) fn with_out(swarm: SwarmId, wave: Wave, members: u32) -> Self {
        Self {
            out: BTreeMap::from([(swarm, wave)]),
            members: HashMap::from([(swarm, members)]),
            ..default()
        }
    }

    /// Whether `cell` may not be `swarm`'s Objective on fixed tick `tick`.
    pub fn is_barred(&self, swarm: SwarmId, cell: IVec2, tick: u64) -> bool {
        self.barred
            .get(&(swarm, cell))
            .is_some_and(|&until| tick < until)
    }
}

/// The Wave target: `garrison_size` for each of the swarm's pending cells
/// that another swarm holds, but at least `wave_min` and at most `wave_cap`.
pub fn wave_target(grid: &IntentGrid, ground: &HeldGround, swarm: SwarmId, tuning: &Tuning) -> u32 {
    let enemy_held = pending_cells(grid, ground, swarm)
        .into_iter()
        .filter(|&cell| ground.holder(cell).is_some_and(|holder| holder != swarm))
        .count() as u32;
    let combat = &tuning.combat;
    combat
        .garrison_size
        .saturating_mul(enemy_held)
        .max(combat.wave_min)
        .min(combat.wave_cap)
}

/// The gathered count that sets a Wave out for `target`: its
/// `ready_fraction`, rounded up, and at least one Defender.
pub fn ready_count(target: u32, ready_fraction: f32) -> u32 {
    ceil_product(target, ready_fraction).max(1)
}

/// `count` times `factor`, rounded up as their decimal product would be: a
/// tuning factor such as 0.6 is not exact in `f32`, so 25 times it lands just
/// past 15. The factor is read to four decimal places.
fn ceil_product(count: u32, factor: f32) -> u32 {
    let decimal = |value: f64| (value * 1e4).round() / 1e4;
    (f64::from(count) * decimal(f64::from(factor)))
        .ceil()
        .max(0.0) as u32
}

/// What a Wave for a contested Objective asks of the Reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaveNeeds {
    /// The Reserve target: the Wave target, or the odds if greater, however
    /// far past `wave_cap`.
    pub reserve: u32,
    /// The gathered count that sets a new Wave out: the ready count of the
    /// Wave target, or the odds if greater.
    pub ready: u32,
}

impl WaveNeeds {
    /// The needs of a Wave with `wave_target`, against `hostile_defenders`
    /// standing in its Objective: the odds are `wave_odds` times them,
    /// rounded up.
    pub fn of(wave_target: u32, hostile_defenders: u32, tuning: &Tuning) -> Self {
        let combat = &tuning.combat;
        let odds = ceil_product(hostile_defenders, combat.wave_odds);
        Self {
            reserve: wave_target.max(odds),
            ready: ready_count(wave_target, combat.wave_ready_fraction).max(odds),
        }
    }

    /// The needs of `swarm`'s Wave for `objective`.
    pub fn for_objective(
        grid: &IntentGrid,
        ground: &HeldGround,
        swarm: SwarmId,
        objective: Objective,
        tuning: &Tuning,
    ) -> Self {
        Self::of(
            wave_target(grid, ground, swarm, tuning),
            objective.hostile_defenders,
            tuning,
        )
    }
}

/// A Wave is broken once fewer than half of the Defenders that have set out
/// in it are alive and not in a Rout.
pub fn is_broken(set_out: u32, fighting: u32) -> bool {
    fighting.saturating_mul(2) < set_out
}

/// The `size` members nearest `cell`'s centre, ties by simulation identity.
fn garrison_from(members: &[(Entity, u64, Vec2)], cell: IVec2, size: usize) -> Vec<Entity> {
    let centre = get_world_from_zone(cell);
    let mut ordered = members.to_vec();
    ordered.sort_by_key(|&(_, key, position)| (FloatOrd(position.distance_squared(centre)), key));
    ordered
        .into_iter()
        .take(size)
        .map(|(entity, ..)| entity)
        .collect()
}

/// Where a member whose Wave has ended returns: the Muster Cell it set out
/// from while its swarm still holds it, otherwise the nearest cell of live
/// ground, or nowhere without live ground.
fn return_cell(
    ground: &HeldGround,
    swarm: SwarmId,
    muster: IVec2,
    position: Vec2,
) -> Option<IVec2> {
    if ground.is_held_by(muster, swarm) {
        return Some(muster);
    }
    ground
        .held_cells(swarm)
        .into_iter()
        .filter(|&(_, cut_off)| !cut_off)
        .map(|(cell, _)| cell)
        .min_by_key(|&cell| {
            (
                FloatOrd(get_world_from_zone(cell).distance_squared(position)),
                cell.y,
                cell.x,
            )
        })
}

/// Weigh every Objective as it stands now, whether contested and its hostile
/// Defenders, before Defender demand, the review of posts and the Wave rule
/// read it.
pub(super) fn weigh_objectives_system(
    objectives: Option<ResMut<Objectives>>,
    ground: Option<Res<HeldGround>>,
    defenders: Query<(&Transform, &NanobotType, &SwarmMember, Option<&Health>), With<Nanobot>>,
) {
    let Some(mut objectives) = objectives else {
        return;
    };
    let mut standing = DefendersByCell::new();
    for (transform, kind, member, health) in &defenders {
        if *kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0) {
            *standing
                .entry((world_to_cell(transform.translation.truncate()), member.0))
                .or_default() += 1;
        }
    }
    objectives.weigh(
        &standing,
        ground.as_deref().unwrap_or(&HeldGround::default()),
    );
}

/// A living Defender out in a Wave.
#[derive(Clone, Copy)]
struct OutDefender {
    entity: Entity,
    combat_key: u64,
    position: Vec2,
    member: WaveMember,
    routing: bool,
}

#[derive(Default)]
struct SwarmDefenders {
    gathered: Vec<Entity>,
    wave: Vec<OutDefender>,
    returning: Vec<OutDefender>,
}

/// Set Waves out, join later groups to them, break, end and complete them,
/// and bring members home once their Wave has ended.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn wave_system(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    tuning: Res<Tuning>,
    grid: Res<IntentGrid>,
    ground: Option<Res<HeldGround>>,
    mut objectives: Option<ResMut<Objectives>>,
    mut waves: ResMut<Waves>,
    defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&CombatIdentity>,
            Has<GarrisonPost>,
            Option<&WaveMember>,
            Has<DefenderRout>,
        ),
        With<Nanobot>,
    >,
) {
    let tick = elapsed_fixed_ticks(&time);
    let empty_ground = HeldGround::default();
    let ground = ground.as_deref().unwrap_or(&empty_ground);
    let waves = &mut *waves;
    waves.barred.retain(|_, until| tick < *until);

    let mut by_swarm = BTreeMap::<SwarmId, SwarmDefenders>::new();
    for (entity, transform, kind, member, health, identity, posted, wave_member, routing) in
        &defenders
    {
        if *kind != NanobotType::Defender || health.is_some_and(|health| health.current == 0) {
            continue;
        }
        let swarm = member.0;
        let position = transform.translation.truncate();
        let defenders = by_swarm.entry(swarm).or_default();
        match wave_member {
            Some(&member) => {
                let out = OutDefender {
                    entity,
                    combat_key: combat_key(entity, identity),
                    position,
                    member,
                    routing,
                };
                if member.returning_to.is_some() {
                    defenders.returning.push(out);
                } else {
                    defenders.wave.push(out);
                }
            }
            None => {
                let standing = DefenderStanding {
                    posted,
                    out: false,
                    routing,
                    position,
                };
                if standing.is_gathered(
                    objectives
                        .as_deref()
                        .and_then(|objectives| objectives.get(swarm)),
                ) {
                    defenders.gathered.push(entity);
                }
            }
        }
    }
    for wave in waves.out.keys() {
        by_swarm.entry(*wave).or_default();
    }

    waves.members.clear();
    for (&swarm, defenders) in &mut by_swarm {
        let objective = objectives
            .as_deref()
            .and_then(|objectives| objectives.get(swarm));

        if let Some(wave) = waves.out.get(&swarm).copied() {
            let ended = if ground.is_held_by(wave.objective, swarm) {
                let members = defenders
                    .wave
                    .iter()
                    .map(|out| (out.entity, out.combat_key, out.position))
                    .collect::<Vec<_>>();
                let size = tuning.combat.garrison_size as usize;
                let garrison = garrison_from(&members, wave.objective, size);
                for &entity in &garrison {
                    commands
                        .entity(entity)
                        .remove::<WaveMember>()
                        .insert(GarrisonPost {
                            cell: wave.objective,
                        });
                }
                defenders.wave.retain(|out| !garrison.contains(&out.entity));
                waves.counts.entry(swarm).or_default().completed += 1;
                true
            } else {
                let fighting = defenders.wave.iter().filter(|out| !out.routing).count() as u32;
                let broken = is_broken(wave.set_out, fighting);
                if broken {
                    waves.counts.entry(swarm).or_default().broken += 1;
                    if let Some(objectives) = objectives.as_deref_mut() {
                        objectives.set(swarm, None);
                    }
                }
                let ended =
                    broken || objective.is_none_or(|objective| objective.cell != wave.objective);
                if ended {
                    let until = tick + u64::from(tuning.combat.objective_retry_ticks);
                    waves.barred.insert((swarm, wave.objective), until);
                }
                ended
            };
            if ended {
                waves.out.remove(&swarm);
                defenders.returning.append(&mut defenders.wave);
            }
        }

        defenders.returning.retain(|out| {
            match return_cell(ground, swarm, out.member.muster, out.position) {
                Some(cell) if world_to_cell(out.position) != cell => {
                    if out.member.returning_to != Some(cell) {
                        commands.entity(out.entity).insert(WaveMember {
                            returning_to: Some(cell),
                            ..out.member
                        });
                    }
                    true
                }
                _ => {
                    commands.entity(out.entity).remove::<WaveMember>();
                    false
                }
            }
        });

        let gathered = defenders.gathered.len() as u32;
        let ready = objective.and_then(|objective| match waves.out.get(&swarm) {
            Some(wave) if wave.objective == objective.cell => Some(wave.ready),
            Some(_) => None,
            None if objective.contested
                && !waves.is_barred(swarm, objective.cell, tick)
                && !ground.is_held_by(objective.cell, swarm) =>
            {
                Some(WaveNeeds::for_objective(&grid, ground, swarm, objective, &tuning).ready)
            }
            None => None,
        });
        let wave_out = waves.out.contains_key(&swarm);
        // Returning members stay out in the Wave for every rule.
        let capped =
            (defenders.wave.len() + defenders.returning.len()) as u32 >= tuning.combat.wave_cap;
        if let (Some(objective), Some(ready)) = (objective, ready)
            && gathered >= ready
            && !(wave_out && capped)
        {
            let member = WaveMember {
                muster: objective.muster,
                returning_to: None,
            };
            for &entity in &defenders.gathered {
                commands.entity(entity).insert(member);
            }
            let wave = waves.out.entry(swarm).or_insert(Wave {
                objective: objective.cell,
                ready,
                set_out: 0,
            });
            if wave.set_out == 0 {
                waves.counts.entry(swarm).or_default().set_out += 1;
            }
            wave.set_out += gathered;
            defenders
                .wave
                .extend(defenders.gathered.iter().map(|&entity| OutDefender {
                    entity,
                    combat_key: 0,
                    position: Vec2::ZERO,
                    member,
                    routing: false,
                }));
        }

        let living = defenders.wave.len() + defenders.returning.len();
        if living > 0 {
            waves.members.insert(swarm, living as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_sets_out_at_the_ready_fraction_of_its_target_rounded_up() {
        assert_eq!(ready_count(12, 0.75), 9);
        assert_eq!(ready_count(20, 0.75), 15);
        assert_eq!(ready_count(10, 0.75), 8);
        assert_eq!(ready_count(12, 0.0), 1, "at least one Defender");
        assert_eq!(
            ready_count(50, 0.3),
            15,
            "fifteen in decimal, past it in f32"
        );
    }

    #[test]
    fn the_odds_round_up_from_their_decimal_product() {
        let mut tuning = Tuning::default();
        tuning.combat.wave_odds = 1.5;
        let ready = |tuning: &Tuning, hostiles| WaveNeeds::of(1, hostiles, tuning).ready;
        assert_eq!(ready(&tuning, 3), 5, "4.5 rounds up");
        tuning.combat.wave_odds = 1.2;
        assert_eq!(ready(&tuning, 5), 6);
        tuning.combat.wave_odds = 0.6;
        assert_eq!(
            ready(&tuning, 25),
            15,
            "exactly fifteen, though f32 makes it more"
        );
    }

    #[test]
    fn a_wave_is_broken_below_half_its_defenders_fighting() {
        assert!(!is_broken(8, 4));
        assert!(is_broken(8, 3));
        assert!(!is_broken(9, 5));
        assert!(is_broken(9, 4));
    }

    #[test]
    fn the_garrison_is_the_members_nearest_the_centre_ties_by_identity() {
        let centre = get_world_from_zone(IVec2::ZERO);
        let member = |id: u64, offset: f32| (Entity::from_bits(id), id, centre + Vec2::X * offset);
        let members = [
            member(1, 50.0),
            member(2, 10.0),
            member(3, -10.0),
            member(4, 90.0),
        ];
        assert_eq!(
            garrison_from(&members, IVec2::ZERO, 2),
            vec![Entity::from_bits(2), Entity::from_bits(3)]
        );
        assert_eq!(garrison_from(&members[..1], IVec2::ZERO, 4).len(), 1);
    }
}
