use bevy::{ecs::entity::EntityHashMap, prelude::*};

use super::{
    ClearingEvacuation, CombatIdentity, DefenderResponse, DefenderRout, GarrisonPost, Health,
    HeldGround, HeldGroundBuff, Nanobot, NanobotType, Objectives, SwarmId, SwarmMember, WaveMember,
    Waves,
    acts_on::{Actor, Hostile, acts_on, is_mustering},
    combat::combat_hash,
    combat_key, defender_strength_multiplier,
    move_system::{BODY_DIAMETER, coincident_pair_direction},
    world_to_cell,
};
use crate::tuning::Tuning;

mod index;

use index::DefenderIndex;

const FRIENDLY_DENSITY_RADIUS: f32 = BODY_DIAMETER * 2.0;

#[derive(Clone, Copy)]
pub(super) struct EngagementDefender {
    pub(super) entity: Entity,
    pub(super) key: u64,
    pub(super) position: Vec2,
    pub(super) swarm: SwarmId,
    pub(super) strength: f64,
    pub(super) routing: bool,
    evacuating: bool,
    /// The Defender as an actor and as a hostile, for the rule of which
    /// hostiles a Defender acts on; `None` without held ground, where every
    /// hostile is acted on.
    pub(super) actor: Option<Actor>,
    pub(super) hostile: Option<Hostile>,
}

impl EngagementDefender {
    /// Whether this Defender acts on `hostile`.
    fn acts_on(&self, hostile: &EngagementDefender) -> bool {
        match (self.actor, hostile.hostile) {
            (Some(actor), Some(hostile)) => acts_on(actor, hostile),
            _ => true,
        }
    }
}

#[derive(Clone, Copy)]
struct Engagement {
    defender: EngagementDefender,
    toward_hostile: Vec2,
    velocity: Vec2,
}

#[derive(Default, Resource)]
pub struct DefenderEngagements {
    contacts: EntityHashMap<Engagement>,
    defenders: Option<DefenderIndex>,
    /// Each indexed Defender's place in the index.
    places: EntityHashMap<usize>,
}

impl DefenderEngagements {
    pub(super) fn is_engaged(&self, entity: Entity) -> bool {
        self.contacts.contains_key(&entity)
    }

    pub(super) fn controls_movement(&self, entity: Entity) -> bool {
        self.contacts
            .get(&entity)
            .is_some_and(|engagement| !engagement.defender.evacuating)
    }

    pub(super) fn stop_engaged_movement(&mut self, entity: Entity) {
        self.contacts.remove(&entity);
    }

    /// `defender` as the rule of which hostiles a Defender acts on sees it,
    /// as of the latest engagement pass; `None` without held ground or for
    /// a Defender not indexed.
    pub(super) fn actor(&self, defender: Entity) -> Option<Actor> {
        let index = self.defenders.as_ref()?;
        let &place = self.places.get(&defender)?;
        index.defenders()[place].actor
    }

    /// Whether a hostile Defender that `actor` would act on is within
    /// `radius` of `position`; without held ground, any hostile Defender.
    pub(super) fn hostile_near(&self, position: Vec2, actor: Actor, radius: f32) -> bool {
        self.defenders.as_ref().is_some_and(|defenders| {
            defenders.any_hostile_where(position, actor.swarm, radius, &|hostile| {
                hostile
                    .hostile
                    .is_none_or(|hostile| acts_on(actor, hostile))
            })
        })
    }

    /// Whether a hostile Defender that `defender` acts on is within `radius`
    /// of it.
    pub(super) fn acted_on_near(&self, defender: Entity, radius: f32) -> bool {
        let Some(index) = self.defenders.as_ref() else {
            return false;
        };
        let Some(actor) = self
            .places
            .get(&defender)
            .map(|&place| index.defenders()[place])
        else {
            return false;
        };
        index.any_hostile_where(actor.position, actor.swarm, radius, &|hostile| {
            actor.acts_on(hostile)
        })
    }

    /// Whether Defender strength within `radius` of `defender` leaves its swarm
    /// below `ratio` of the strength of the hostiles it acts on there. Routing
    /// friends add no strength.
    pub(super) fn outnumbered(&self, defender: Entity, radius: f32, ratio: f32) -> bool {
        let Some(index) = self.defenders.as_ref() else {
            return false;
        };
        let Some(actor) = self
            .places
            .get(&defender)
            .map(|&place| index.defenders()[place])
        else {
            return false;
        };
        // Without held ground, and out in a Wave, a Defender acts on every
        // hostile Defender.
        if actor.actor.is_none_or(|actor| actor.wave) {
            return index.outnumbered(actor.position, actor.swarm, radius, ratio);
        }
        index.outnumbered_where(actor.position, actor.swarm, radius, ratio, &|hostile| {
            actor.acts_on(hostile)
        })
    }

    pub(super) fn velocity_with_separation(
        &self,
        entity: Entity,
        current: Vec2,
        push: Vec2,
    ) -> Vec2 {
        let Some(engagement) = self.contacts.get(&entity) else {
            return current + push;
        };
        let movement = if engagement.defender.evacuating {
            current
        } else {
            engagement.velocity
        };
        movement + self.redirect_separation(engagement, push)
    }

    fn redirect_separation(&self, engagement: &Engagement, push: Vec2) -> Vec2 {
        let toward = engagement.toward_hostile;
        let forward = push.dot(toward);
        if forward <= 0.0 {
            return push;
        }

        let defender = engagement.defender;
        let tangent = toward.perp();
        let (positive, negative) = self
            .defenders
            .as_ref()
            .expect("engagement indexes its Defender")
            .friendly_sides(&defender, FRIENDLY_DENSITY_RADIUS, tangent);
        let side = match positive.cmp(&negative) {
            std::cmp::Ordering::Less => 1.0,
            std::cmp::Ordering::Greater => -1.0,
            std::cmp::Ordering::Equal => hash_side(defender.key, 0),
        };
        tangent * (push.dot(tangent) + side * forward)
    }
}

pub(super) fn direction_to_hostile(position: Vec2, key: u64, hostile: &EngagementDefender) -> Vec2 {
    let offset = hostile.position - position;
    if let Some(direction) = offset.try_normalize() {
        direction
    } else if key < hostile.key {
        -coincident_pair_direction(key, hostile.key)
    } else {
        coincident_pair_direction(hostile.key, key)
    }
}

fn hash_side(key: u64, tick: u64) -> f32 {
    if combat_hash(key, tick) & 1 == 0 {
        1.0
    } else {
        -1.0
    }
}

#[allow(clippy::type_complexity)]
pub fn defender_engagement_system(
    bots: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            &Health,
            Has<HeldGroundBuff>,
            Has<ClearingEvacuation>,
            Has<DefenderRout>,
            Option<&CombatIdentity>,
            (
                Option<&WaveMember>,
                Option<&DefenderResponse>,
                Has<GarrisonPost>,
            ),
        ),
        With<Nanobot>,
    >,
    (ground, waves, objectives): (
        Option<Res<HeldGround>>,
        Option<Res<Waves>>,
        Option<Res<Objectives>>,
    ),
    mut engagements: ResMut<DefenderEngagements>,
    tuning: Res<Tuning>,
    time: Res<Time<Fixed>>,
) {
    engagements.contacts.clear();
    engagements.defenders = None;
    engagements.places.clear();
    let mut defenders: Vec<_> = bots
        .iter()
        .filter(|(_, _, kind, _, health, ..)| **kind == NanobotType::Defender && health.current > 0)
        .map(
            |(
                entity,
                transform,
                _,
                member,
                health,
                buffed,
                evacuating,
                routing,
                identity,
                (wave, response, posted),
            )| {
                let position = transform.translation.truncate();
                let cell = world_to_cell(position);
                let mustering =
                    is_mustering(objectives.as_deref(), member.0, posted, wave.is_some());
                let (actor, hostile) = ground.as_deref().map_or((None, None), |ground| {
                    let actor = Actor {
                        swarm: member.0,
                        wave: wave.is_some(),
                        objective: waves
                            .as_deref()
                            .and_then(|waves| waves.out(member.0))
                            .map(|wave| wave.objective),
                        answering: response.map(|response| response.target),
                        mustering,
                    };
                    let hostile = Hostile {
                        entity,
                        cell,
                        holder: ground.holder(cell),
                        structure: false,
                        wave_defender: wave.is_some(),
                        mustering,
                    };
                    (Some(actor), Some(hostile))
                });
                EngagementDefender {
                    actor,
                    hostile,
                    entity,
                    key: combat_key(entity, identity),
                    position: transform.translation.truncate(),
                    swarm: member.0,
                    strength: f64::from(health.current) / f64::from(health.max.max(1))
                        * f64::from(defender_strength_multiplier(buffed, &tuning)),
                    evacuating,
                    routing,
                }
            },
        )
        .collect();
    let Some(first) = defenders.first() else {
        return;
    };
    if defenders
        .iter()
        .all(|defender| defender.swarm == first.swarm)
    {
        return;
    }
    let range = tuning.combat.attack_range * tuning.combat.engage_range_factor;
    let outer = (tuning.combat.attack_range - 4.0).max(0.0);
    let inner = (tuning.combat.attack_range - tuning.combat.band_depth).clamp(0.0, outer);
    let speed = tuning.logistics.bot_speed;
    let tick = crate::tuning::elapsed_fixed_ticks(&time);
    let bucket_size = range.max(FRIENDLY_DENSITY_RADIUS);
    defenders.sort_unstable_by_key(|defender| (defender.key, defender.entity));
    let index = DefenderIndex::new(defenders, bucket_size);
    engagements.places = index
        .defenders()
        .iter()
        .enumerate()
        .map(|(place, defender)| (defender.entity, place))
        .collect();
    for &defender in index
        .defenders()
        .iter()
        .filter(|defender| !defender.routing)
    {
        let Some((distance_squared, hostile)) = index.nearest_hostile_where(
            defender.position,
            defender.swarm,
            range,
            Some(1),
            &|hostile| defender.acts_on(hostile),
        ) else {
            continue;
        };
        let distance = distance_squared.sqrt();
        let toward_hostile = direction_to_hostile(defender.position, defender.key, hostile);
        let velocity = if distance > outer {
            toward_hostile * speed
        } else if distance < inner {
            -toward_hostile * speed
        } else {
            let period = 60 + combat_hash(defender.key, 0) % 61;
            toward_hostile.perp()
                * (speed
                    * tuning.combat.strafe_speed_fraction
                    * hash_side(defender.key, tick / period))
        };
        engagements.contacts.insert(
            defender.entity,
            Engagement {
                defender,
                toward_hostile,
                velocity,
            },
        );
    }
    engagements.defenders = Some(index);
}
