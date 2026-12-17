//! Waves: a swarm takes a contested Objective by sending its gathered Muster
//! in together.
//!
//! While the Objective is contested, the Muster gathered in the Muster Cell
//! sets out as a Wave once it reaches the ready count, and later groups that
//! reach it join. A Wave that has set out is committed: it stays in the
//! Objective until the Objective ends, and it is broken, which ends the
//! Objective, once fewer than half of the Defenders that set out in it are
//! alive and not in a Rout. When the Objective ends, every member returns to
//! the Muster Cell it set out from, or the nearest live ground, and stays out
//! in the Wave, for every rule, until it arrives; the next review posts it.

use std::collections::{BTreeMap, HashMap};

use bevy::{math::FloatOrd, prelude::*};

use super::garrisons::{MusterCalls, wave_ready};
use crate::{
    ai::get_world_from_zone,
    nanobot::{
        DefenderRout, DefenderStanding, Health, HeldGround, MusterMember, Nanobot, NanobotType,
        Objectives, SwarmId, SwarmMember, claims::DefendersByCell, world_to_cell,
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

/// A swarm's Wave that is out: its Objective and how many Defenders have set
/// out in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wave {
    pub objective: IVec2,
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

/// A Wave is broken once fewer than half of the Defenders that have set out
/// in it are alive and not in a Rout.
pub fn is_broken(set_out: u32, fighting: u32) -> bool {
    fighting.saturating_mul(2) < set_out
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
    position: Vec2,
    member: WaveMember,
    routing: bool,
}

#[derive(Default)]
struct SwarmDefenders {
    /// Defenders in the Muster, gathered or not.
    muster: Vec<Entity>,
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
    calls: Res<MusterCalls>,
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
            Has<MusterMember>,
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
    for (entity, transform, kind, member, health, mustering, wave_member, routing) in &defenders {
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
                if mustering {
                    defenders.muster.push(entity);
                }
                let standing = DefenderStanding {
                    mustering,
                    stronghold: false,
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

        // An Objective the swarm holds has ended, though it stays published
        // until the next Filament planning review: its Muster is released.
        let objective = objective.filter(|objective| !ground.is_held_by(objective.cell, swarm));
        if objective.is_none() {
            for entity in defenders.muster.drain(..) {
                commands.entity(entity).remove::<MusterMember>();
            }
            defenders.gathered.clear();
        }

        let gathered = defenders.gathered.len() as u32;
        let ready = objective
            .filter(|objective| objective.contested)
            .and_then(|objective| {
                let joins = match waves.out.get(&swarm) {
                    Some(wave) => wave.objective == objective.cell,
                    None => !waves.is_barred(swarm, objective.cell, tick),
                };
                joins.then(|| wave_ready(calls.get(swarm), objective.hostile_defenders, &tuning))
            });
        if let (Some(objective), Some(ready)) = (objective, ready)
            && gathered >= ready
        {
            let member = WaveMember {
                muster: objective.muster,
                returning_to: None,
            };
            for &entity in &defenders.gathered {
                commands
                    .entity(entity)
                    .remove::<MusterMember>()
                    .insert(member);
            }
            let wave = waves.out.entry(swarm).or_insert(Wave {
                objective: objective.cell,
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
    fn a_wave_is_broken_below_half_its_defenders_fighting() {
        assert!(!is_broken(8, 4));
        assert!(is_broken(8, 3));
        assert!(!is_broken(9, 5));
        assert!(is_broken(9, 4));
    }
}
