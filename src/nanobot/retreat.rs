use std::collections::HashMap;

use bevy::{ecs::entity::EntityHashMap, prelude::*};

use super::{
    ClearingEvacuation, DefenderEngagements, DefenderResponse, DirectMovementComponent, Health,
    HeldGround, Nanobot, NanobotType, OwnerSwarm, PlannedStructure, RegionalLease, STOP_THRESHOLD,
    SimId, Structure, Swarm, SwarmId, SwarmMember, acts_on::Actor, sim_key, world_to_cell,
};
use crate::{
    ZONE_BLOCK_SIZE,
    ai::get_world_from_zone,
    claim::ClaimGrid,
    navigation::{CELL_WIDTH, ConnectivityStatus, Navigation, RouteGoal},
    reachability::SwarmReachabilityMap,
    session_lifecycle::SessionLocal,
    tuning::{Tuning, elapsed_fixed_ticks},
};

#[derive(Component, Debug, Clone, Copy)]
pub struct DefenderRout {
    pub cell: IVec2,
    pub started_tick: u64,
    destination: RetreatDestination,
    navigation_revision: u64,
}

#[derive(Debug, Clone, Copy)]
enum RetreatDestination {
    Pending,
    Target(Vec2),
    Unreachable,
}

impl DefenderRout {
    fn destination(
        &mut self,
        position: Vec2,
        navigation: &Navigation,
        ground: Option<(&SwarmReachabilityMap, SwarmId, &ClaimGrid)>,
    ) -> Option<Vec2> {
        let revision = navigation.revision();
        if self.navigation_revision != revision
            || matches!(self.destination, RetreatDestination::Pending)
        {
            self.destination = retreat_destination(self.cell, position, navigation, ground);
            self.navigation_revision = revision;
        }
        match self.destination {
            RetreatDestination::Target(point) => Some(point),
            RetreatDestination::Pending | RetreatDestination::Unreachable => None,
        }
    }
}

impl DefenderEngagements {
    /// Whether `cell` is safe for `actor` to rout to: no hostile Defender it
    /// would act on stands within `radius` of its centre.
    pub(crate) fn safe_rout_cell(&self, actor: Actor, cell: IVec2, radius: f32) -> bool {
        !self.hostile_near(get_world_from_zone(cell), actor, radius)
    }
}

/// The safe cells a Defender of `actor.swarm` may rout to: its swarm's Held
/// Cells, or with none the cells its completed structures stand in.
fn retreat_cells(
    actor: Actor,
    grid: &ClaimGrid,
    ground: Option<&HeldGround>,
    structure_cells: impl FnOnce() -> Vec<IVec2>,
    engagements: &DefenderEngagements,
    radius: f32,
    reachability: Option<&SwarmReachabilityMap>,
) -> Vec<IVec2> {
    let swarm = actor.swarm;
    let mut cells = ground.map_or_else(Vec::new, |ground| {
        ground
            .held_cells(swarm)
            .into_iter()
            .map(|(cell, _)| cell)
            .collect()
    });
    if cells.is_empty() {
        cells = structure_cells();
    }
    cells.retain(|&cell| {
        reachability.is_none_or(|map| map.contains(swarm, cell, grid))
            && engagements.safe_rout_cell(actor, cell, radius)
    });
    cells
}

fn retreat_destination(
    cell: IVec2,
    position: Vec2,
    navigation: &Navigation,
    ground: Option<(&SwarmReachabilityMap, SwarmId, &ClaimGrid)>,
) -> RetreatDestination {
    let center = get_world_from_zone(cell);
    let preferred = match ground {
        Some((map, swarm, grid)) => map.reachable_point(swarm, cell, grid),
        None => Some(center),
    };
    if let Some(point) = preferred.filter(|point| navigation.point_clear_for_entry(*point)) {
        if navigation.movement_clear(position, point) {
            return RetreatDestination::Target(point);
        }
        match navigation.query_connectivity(position, RouteGoal::Point(point)) {
            ConnectivityStatus::Connected { .. } => return RetreatDestination::Target(point),
            ConnectivityStatus::Pending => return RetreatDestination::Pending,
            ConnectivityStatus::Unreachable => {}
        }
    }

    let lower = cell.as_vec2() * ZONE_BLOCK_SIZE;
    let min = (lower / CELL_WIDTH).floor().as_ivec2();
    let max = ((lower + Vec2::splat(ZONE_BLOCK_SIZE)) / CELL_WIDTH)
        .ceil()
        .as_ivec2();
    let mut candidates = Vec::new();
    for y in min.y..max.y {
        for x in min.x..max.x {
            let point = (IVec2::new(x, y).as_vec2() + Vec2::splat(0.5)) * CELL_WIDTH;
            if world_to_cell(point) == cell
                && navigation.point_clear_for_entry(point)
                && ground
                    .is_none_or(|(map, swarm, grid)| map.position_is_reachable(swarm, point, grid))
            {
                candidates.push(point);
            }
        }
    }
    candidates.sort_by(|a, b| {
        center
            .distance_squared(*a)
            .total_cmp(&center.distance_squared(*b))
            .then_with(|| a.y.total_cmp(&b.y))
            .then_with(|| a.x.total_cmp(&b.x))
    });
    if let Some(&point) = candidates
        .iter()
        .find(|point| navigation.movement_clear(position, **point))
    {
        return RetreatDestination::Target(point);
    }
    for point in candidates {
        match navigation.query_connectivity(position, RouteGoal::Point(point)) {
            ConnectivityStatus::Connected { .. } => return RetreatDestination::Target(point),
            ConnectivityStatus::Pending => return RetreatDestination::Pending,
            ConnectivityStatus::Unreachable => {}
        }
    }
    RetreatDestination::Unreachable
}

fn retreat_movement(point: Vec2) -> DirectMovementComponent {
    DirectMovementComponent {
        xy: point,
        interaction: None,
        speed: None,
        stop_radius: 0.0,
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn defender_retreat_system(
    mut commands: Commands,
    mut engagements: ResMut<DefenderEngagements>,
    mut understrength_ticks: SessionLocal<EntityHashMap<u32>>,
    grid: Res<ClaimGrid>,
    held_ground: Option<Res<HeldGround>>,
    navigation: Res<Navigation>,
    reachability: Option<Res<SwarmReachabilityMap>>,
    tuning: Res<Tuning>,
    time: Res<Time<Fixed>>,
    structures: Query<(&Transform, &OwnerSwarm, &Structure), Without<PlannedStructure>>,
    swarms: Query<&SwarmId, With<Swarm>>,
    mut bots: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            &Health,
            Has<ClearingEvacuation>,
            Option<&mut DefenderRout>,
            Option<&DirectMovementComponent>,
            Option<&SimId>,
        ),
        With<Nanobot>,
    >,
) {
    let understrength_ticks = understrength_ticks.of_session();
    let tick = elapsed_fixed_ticks(&time);
    let radius = tuning.combat.rout_radius;
    // By the routing Defender as the rule of which hostiles it acts on sees
    // it, once it has stopped answering its Threat.
    let mut safe_cells = HashMap::new();
    understrength_ticks.retain(|entity, _| engagements.is_engaged(*entity));

    let mut ordered = Vec::new();
    for (entity, _, kind, _, health, _, rout, _, identity) in &bots {
        if *kind == NanobotType::Defender && health.current > 0 {
            let engaged = engagements.is_engaged(entity);
            if engaged || rout.is_some() {
                ordered.push((sim_key(entity, identity), entity, engaged));
            }
        }
    }
    ordered.sort_unstable();
    for (_, entity, engaged) in ordered {
        let (_, transform, _, member, _, evacuating, rout, movement, _) = bots
            .get_mut(entity)
            .expect("Defender was in the retreat snapshot");
        let position = transform.translation.truncate();
        let swarm = member.0;
        let ground = reachability.as_deref().map(|map| (map, swarm, &*grid));

        if let Some(mut rout) = rout {
            if tick.saturating_sub(rout.started_tick) >= u64::from(tuning.combat.rout_min_ticks)
                && !engagements.acted_on_near(entity, 2.0 * radius)
            {
                commands
                    .entity(entity)
                    .remove::<(DefenderRout, DirectMovementComponent)>();
            } else if let Some(point) = rout.destination(position, &navigation, ground) {
                if movement.is_none_or(|movement| movement.xy != point) {
                    if position.distance_squared(point) > STOP_THRESHOLD.powi(2) {
                        commands.entity(entity).insert(retreat_movement(point));
                    } else if movement.is_some() && !evacuating {
                        commands.entity(entity).remove::<DirectMovementComponent>();
                    }
                }
            } else if movement.is_some() && !evacuating {
                commands.entity(entity).remove::<DirectMovementComponent>();
            }
            continue;
        }

        if engaged {
            if engagements.outnumbered(entity, radius, tuning.combat.rout_ratio) {
                let ticks = understrength_ticks.entry(entity).or_default();
                *ticks = ticks.saturating_add(1);
                if *ticks >= tuning.combat.rout_confirm_ticks {
                    let actor = engagements.actor(entity).map_or_else(
                        || Actor::posted(swarm),
                        |actor| Actor {
                            answering: None,
                            ..actor
                        },
                    );
                    let cells = safe_cells.entry(actor).or_insert_with(|| {
                        let structure_cells = || {
                            let mut cells = structures
                                .iter()
                                .filter(|(_, owner, structure)| {
                                    !structure.is_collapsed()
                                        && swarms.get(owner.0).is_ok_and(|id| *id == swarm)
                                })
                                .map(|(transform, ..)| {
                                    world_to_cell(transform.translation.truncate())
                                })
                                .collect::<Vec<_>>();
                            cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
                            cells.dedup();
                            cells
                        };
                        retreat_cells(
                            actor,
                            &grid,
                            held_ground.as_deref(),
                            structure_cells,
                            &engagements,
                            radius,
                            reachability.as_deref(),
                        )
                    });
                    if let Some(&cell) = cells.iter().min_by(|a, b| {
                        position
                            .distance_squared(get_world_from_zone(**a))
                            .total_cmp(&position.distance_squared(get_world_from_zone(**b)))
                            .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
                    }) {
                        engagements.stop_engaged_movement(entity);
                        understrength_ticks.remove(&entity);
                        let mut rout = DefenderRout {
                            cell,
                            started_tick: tick,
                            destination: RetreatDestination::Pending,
                            navigation_revision: navigation.revision(),
                        };
                        let point = rout.destination(position, &navigation, ground);
                        let mut defender = commands.entity(entity);
                        defender
                            .remove::<(DefenderResponse, RegionalLease)>()
                            .insert(rout);
                        if let Some(point) = point {
                            defender.insert(retreat_movement(point));
                        } else if !evacuating {
                            defender.remove::<DirectMovementComponent>();
                        }
                    }
                }
            } else {
                understrength_ticks.remove(&entity);
            }
        }
    }
}
