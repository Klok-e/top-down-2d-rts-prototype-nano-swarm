//! Staging and continuous local roaming for Defenders without a response.
//!
//! A Defender posted to a Garrison roams in its post, unless it is out in its
//! Front Cell's Skirmish Party, which roams in the enemy cell the party is
//! out in. A Defender out in a
//! Wave roams in its Attack's target cell, or once the Attack has ended
//! travels to the cell it returns to. A Defender called by a Stronghold gathers
//! in the Stronghold's cell. Any other Defender, one not yet posted, roams in
//! the cell it stands in.

use bevy::{ecs::entity::EntityHashMap, prelude::*};

use super::{GarrisonPost, SkirmishMember, StrongholdMember};
use crate::{
    ZONE_BLOCK_SIZE,
    ai::get_world_from_zone,
    claim::ClaimGrid,
    nanobot::{
        Attacks, ClearingEvacuation, Commitment, DefenderResponse, DefenderRout,
        DirectMovementComponent, Health, Nanobot, NanobotType, SimIds, SwarmMember, WaveMember,
        world_to_cell,
    },
    navigation::{CELL_WIDTH, ConnectivityStatus, Navigation, RouteGoal},
    reachability::SwarmReachabilityMap,
    session_lifecycle::SessionLocal,
};

#[derive(Debug, Clone, Copy, Component)]
pub(super) struct DefenderStaging {
    cell: IVec2,
    waypoint_index: u64,
    waypoint: Vec2,
    navigation_revision: u64,
}

impl DefenderStaging {
    /// Exact identity, so a stored staging is replaced unless it is bit for bit the same.
    fn bits(&self) -> (IVec2, u64, [u32; 2], u64) {
        (
            self.cell,
            self.waypoint_index,
            [self.waypoint.x.to_bits(), self.waypoint.y.to_bits()],
            self.navigation_revision,
        )
    }
}

/// Destinations chosen by shared allocation, including assignments awaiting a route.
#[derive(Default, Resource)]
pub struct DefenderStagingAssignments {
    by_defender: EntityHashMap<IVec2>,
}

impl DefenderStagingAssignments {
    pub fn destination(&self, defender: Entity) -> Option<IVec2> {
        self.by_defender.get(&defender).copied()
    }
}

fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn procedural_waypoint(key: u64, cell: IVec2, index: u64) -> Vec2 {
    let cell_bits = (cell.x as u32 as u64) << 32 | cell.y as u32 as u64;
    let first = splitmix64(key ^ cell_bits.rotate_left(17) ^ index);
    let second = splitmix64(first);
    let unit = |bits: u64| (bits >> 40) as f32 / ((1_u32 << 24) - 1) as f32;
    let offset =
        (Vec2::new(unit(first), unit(second)) - Vec2::splat(0.5)) * (ZONE_BLOCK_SIZE * 0.7);
    get_world_from_zone(cell) + offset
}

/// The first clear roaming waypoint for `entity` in `cell`, trying procedural points
/// from `index`, then the cell's lattice, then `anchor`.
///
/// The procedural and lattice candidates depend only on the entity, cell and index, and
/// whether they lie in the cell and are clear for entry only on the navigation geometry.
/// `known_misses` of them are already known to fail that test and are skipped. Also
/// returns how many leading procedural and lattice candidates fail it.
#[allow(clippy::too_many_arguments)]
fn clear_roaming_waypoint(
    key: u64,
    cell: IVec2,
    index: u64,
    position: Vec2,
    navigation: &Navigation,
    anchor: Option<Vec2>,
    reachable: impl Fn(Vec2) -> bool,
    known_misses: u64,
) -> (Option<(u64, Vec2)>, u64) {
    const PROCEDURAL: u64 = 64;
    let lower = cell.as_vec2() * ZONE_BLOCK_SIZE;
    let min = (lower / CELL_WIDTH).floor().as_ivec2();
    let max = ((lower + Vec2::splat(ZONE_BLOCK_SIZE)) / CELL_WIDTH)
        .ceil()
        .as_ivec2();
    let size = max - min;
    let count = (size.x * size.y) as u64;
    let fixed = PROCEDURAL + count;
    let known_misses = known_misses.min(fixed);
    let procedural = (known_misses.min(PROCEDURAL)..PROCEDURAL).map(|offset| {
        let index = index.wrapping_add(offset);
        (index, procedural_waypoint(key, cell, index))
    });
    let lattice = (known_misses.saturating_sub(PROCEDURAL)..count).map(|offset| {
        let candidate = index.wrapping_add(offset) % count;
        let tile = min + IVec2::new(candidate as i32 % size.x, candidate as i32 / size.x);
        (index, (tile.as_vec2() + Vec2::splat(0.5)) * CELL_WIDTH)
    });
    let mut misses = None;
    for (offset, (index, waypoint)) in (known_misses..).zip(
        procedural
            .chain(lattice)
            .chain(anchor.map(|point| (index, point))),
    ) {
        if world_to_cell(waypoint) != cell || !navigation.point_clear_for_entry(waypoint) {
            continue;
        }
        let misses = *misses.get_or_insert(offset.min(fixed));
        if !reachable(waypoint) {
            continue;
        }
        if navigation.movement_clear(position, waypoint) {
            return (Some((index, waypoint)), misses);
        }
        match navigation.query_connectivity(position, RouteGoal::Point(waypoint)) {
            ConnectivityStatus::Connected { .. } => return (Some((index, waypoint)), misses),
            ConnectivityStatus::Pending => return (None, misses),
            ConnectivityStatus::Unreachable => {}
        }
    }
    (None, misses.unwrap_or(fixed))
}

/// Everything a roaming search's geometry test depends on, besides the Defender.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct RoamingSearch {
    cell: IVec2,
    index: u64,
    clearance: u64,
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn reconcile_defender_staging_system(
    mut commands: Commands,
    grid: Res<ClaimGrid>,
    navigation: Res<Navigation>,
    attacks: Option<Res<Attacks>>,
    reachability: Option<Res<SwarmReachabilityMap>>,
    mut published: ResMut<DefenderStagingAssignments>,
    // Per Defender, its last search and how many leading candidates failed the geometry test.
    mut roaming_misses: SessionLocal<EntityHashMap<(RoamingSearch, u64)>>,
    ids: Res<SimIds>,
    mut defenders: Query<
        (
            Entity,
            &Transform,
            &NanobotType,
            &SwarmMember,
            &Commitment,
            Option<&Health>,
            Option<&DefenderResponse>,
            Option<&DefenderStaging>,
            Option<&DirectMovementComponent>,
            Has<DefenderRout>,
            Has<ClearingEvacuation>,
            (
                Option<&GarrisonPost>,
                Option<&WaveMember>,
                Option<&StrongholdMember>,
                Option<&SkirmishMember>,
            ),
        ),
        With<Nanobot>,
    >,
) {
    let roaming_misses = roaming_misses.of_session();
    let assignments = &mut published.by_defender;
    assignments.clear();
    for (
        entity,
        transform,
        kind,
        member,
        commitment,
        health,
        response,
        staging,
        _,
        routing,
        evacuating,
        (post, wave_member, stronghold, party),
    ) in &mut defenders
    {
        let available = *kind == NanobotType::Defender
            && *commitment == Commitment::Idle
            && health.is_none_or(|health| health.current > 0)
            && response.is_none()
            && !routing
            && !evacuating;
        if !available {
            if staging.is_some() {
                commands.entity(entity).remove::<DefenderStaging>();
            }
            continue;
        }
        let cell = if let Some(party) = party {
            party.target
        } else if let Some(post) = post {
            post.cell
        } else if let Some(out) = wave_member {
            let target = attacks
                .as_deref()
                .and_then(|attacks| attacks.target_of(member.0, out.stronghold));
            out.returning_to.or(target).unwrap_or(out.stronghold)
        } else if let Some(stronghold) = stronghold {
            stronghold.cell
        } else {
            world_to_cell(transform.translation.truncate())
        };
        assignments.insert(entity, cell);
    }

    let navigation_revision = navigation.revision();
    roaming_misses.retain(|entity, _| assignments.contains_key(entity));
    // Each search asks the navigation scheduler for a route, which serves requests in
    // the order they are made: Defenders ask in the order of their identity.
    let mut asking = defenders
        .iter()
        .map(|(entity, ..)| (ids.key(entity), entity))
        .collect::<Vec<_>>();
    asking.sort_unstable();
    for (_, entity) in asking {
        let Ok((_, transform, _, member, _, _, _, staging, movement, ..)) = defenders.get(entity)
        else {
            continue;
        };
        let Some(&target_cell) = assignments.get(&entity) else {
            continue;
        };
        let position = transform.translation.truncate();
        let current_cell = world_to_cell(position);
        let previous = staging.filter(|staging| staging.cell == target_cell);
        let arrived = previous.is_some_and(|staging| {
            current_cell == target_cell
                && position.distance(staging.waypoint) <= crate::nanobot::STOP_THRESHOLD
        });
        let selected = if let Some(previous) = previous
            && !arrived
            && previous.navigation_revision == navigation_revision
        {
            Some((previous.waypoint_index, previous.waypoint))
        } else {
            let index = previous.map_or(0, |staging| staging.waypoint_index);
            let anchor = reachability
                .as_ref()
                .and_then(|map| map.reachable_point(member.0, target_cell, &grid));
            let index = index.wrapping_add(u64::from(arrived));
            // A search repeated against the same geometry skips the candidates it rejected.
            let search = RoamingSearch {
                cell: target_cell,
                index,
                clearance: navigation.clearance_identity(),
            };
            let known_misses = roaming_misses
                .get(&entity)
                .filter(|(known, _)| *known == search)
                .map_or(0, |&(_, misses)| misses);
            let (selected, misses) = clear_roaming_waypoint(
                ids.key(entity),
                target_cell,
                index,
                position,
                &navigation,
                anchor,
                |point| {
                    reachability
                        .as_ref()
                        .is_none_or(|map| map.position_is_reachable(member.0, point, &grid))
                },
                known_misses,
            );
            roaming_misses.insert(entity, (search, misses));
            selected
        };
        let Some((waypoint_index, waypoint)) = selected else {
            if staging.is_some_and(|staging| staging.cell != target_cell) {
                // An older waypoint cannot stand in for the pending layout assignment.
                commands.entity(entity).remove::<DefenderStaging>();
            }
            if movement.is_some() {
                commands.entity(entity).remove::<DirectMovementComponent>();
            }
            continue;
        };
        let speed = (current_cell == target_cell).then_some(crate::nanobot::BOT_SPREAD_FORCE);
        if movement.is_none_or(|movement| movement.xy != waypoint || movement.speed != speed) {
            commands.entity(entity).insert(DirectMovementComponent {
                xy: waypoint,
                stop_radius: 0.0,
                interaction: None,
                speed,
            });
        }
        let selected = DefenderStaging {
            cell: target_cell,
            waypoint_index,
            waypoint,
            navigation_revision,
        };
        // Nothing reads when staging changed, so an identical staging needs no command.
        if staging.is_none_or(|staging| staging.bits() != selected.bits()) {
            commands.entity(entity).insert(selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipping_known_roaming_misses_finds_the_same_waypoint() {
        use rand::{RngExt, SeedableRng, rngs::StdRng};

        use crate::navigation::Obstacle;

        let mut rng = StdRng::seed_from_u64(0x0A11_5EED);
        let grid = ClaimGrid::new(8, 8);
        let mut skipped = 0;
        for layout in 0..20 {
            // Dense rocks leave few clear points, so many searches begin with misses.
            let obstacles = (0..rng.random_range(20..400))
                .map(|_| Obstacle::Circle {
                    center: Vec2::new(
                        rng.random_range(-1_100.0..1_100.0),
                        rng.random_range(-1_100.0..1_100.0),
                    ),
                    radius: rng.random_range(20.0..160.0),
                })
                .collect();
            let navigation = Navigation::new(&grid, obstacles);
            for search in 0..40 {
                let key = 1 + layout * 100 + search;
                let cell = IVec2::new(rng.random_range(-2..2), rng.random_range(-2..2));
                let index = rng.random_range(0..200);
                let position = Vec2::new(
                    rng.random_range(-1_000.0..1_000.0),
                    rng.random_range(-1_000.0..1_000.0),
                );
                let anchor = rng.random_bool(0.5).then(|| get_world_from_zone(cell));
                let unreachable = Vec2::new(rng.random_range(-1_000.0..1_000.0), 0.0);
                let reachable = |point: Vec2| point.x < unreachable.x;
                let search = |known_misses| {
                    clear_roaming_waypoint(
                        key,
                        cell,
                        index,
                        position,
                        &navigation,
                        anchor,
                        reachable,
                        known_misses,
                    )
                };
                let (expected, misses) = search(0);
                for known_misses in [misses, rng.random_range(0..=misses)] {
                    assert_eq!(search(known_misses), (expected, misses));
                }
                skipped += misses;
            }
        }
        assert!(
            skipped > 1_000,
            "the searches must skip rejected candidates"
        );
    }
}
