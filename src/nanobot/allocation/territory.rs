//! Owner-scoped projection of Held Cells and the Threats in them.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use super::AllocationRegion;
use crate::{
    ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    nanobot::{
        Attacks, CombatIdentity, Health, HeldGround, Nanobot, NanobotType, OwnerSwarm, Structure,
        Swarm, SwarmId, SwarmMember, combat_key, world_to_cell,
    },
    reachability::SwarmReachabilityMap,
    spatial::FixedSpatialBuckets,
};

/// Gameplay category used to rank and resolve a territory Threat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreatKind {
    DefenderNanobot,
    OtherNanobot,
    Structure,
}

/// Ordered response priority for one kind of territory Threat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThreatPriority {
    HostileDefender,
    HostileNanobot,
    HostileStructure,
}

/// Stable danger ordering for Defender response work.
pub const fn threat_danger_rank(kind: ThreatKind) -> ThreatPriority {
    match kind {
        ThreatKind::DefenderNanobot => ThreatPriority::HostileDefender,
        ThreatKind::OtherNanobot => ThreatPriority::HostileNanobot,
        ThreatKind::Structure => ThreatPriority::HostileStructure,
    }
}

/// A response changes targets only when newly available work is more dangerous.
pub fn higher_tier_threat_preempts(current: ThreatKind, candidate: ThreatKind) -> bool {
    threat_danger_rank(candidate) < threat_danger_rank(current)
}

/// Whether an existing response target is in a Held Cell or in the one-cell
/// Chebyshev Pursuit Halo around one.
pub fn pursuit_claim_is_spatially_valid(target: IVec2, held_cells: &[IVec2]) -> bool {
    held_cells
        .iter()
        .any(|cell| (target - *cell).abs().max_element() <= 1)
}

/// Stable entity identity and current physical state for one territory Threat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThreatSnapshot {
    pub entity: Entity,
    pub(crate) combat_key: u64,
    pub cell: IVec2,
    pub position: Vec2,
    pub kind: ThreatKind,
}

#[derive(Debug, Clone, Copy)]
struct ThreatCandidate {
    swarm: SwarmId,
    snapshot: ThreatSnapshot,
}

#[derive(Debug, Default)]
struct TerritoryRegion {
    held_cells: Vec<IVec2>,
    threats: Vec<ThreatSnapshot>,
}

#[derive(Debug, Default)]
struct SwarmTerritory {
    regions: BTreeMap<AllocationRegion, TerritoryRegion>,
    threat_count: u32,
}

/// Deterministic regional view of each swarm's Held Cells and the Threats in
/// them, and of the Threats to each Wave: the hostile Nanobots and structures
/// in the cell its Attack is at.
#[derive(Debug, Default, Resource)]
pub struct TerritorySnapshot {
    by_swarm: BTreeMap<SwarmId, SwarmTerritory>,
    waves: BTreeMap<(SwarmId, (i32, i32)), Vec<ThreatSnapshot>>,
}

impl TerritorySnapshot {
    /// Swarms represented by the current projection, in stable identity order.
    pub fn swarms(&self) -> impl Iterator<Item = SwarmId> + '_ {
        self.by_swarm.keys().copied()
    }

    /// Number of active Threats on `swarm`'s reachable ground.
    pub fn threat_count(&self, swarm: SwarmId) -> u32 {
        self.by_swarm
            .get(&swarm)
            .map(|territory| territory.threat_count)
            .unwrap_or_default()
    }

    /// Allocation regions containing at least one of `swarm`'s Held Cells.
    pub fn regions(&self, swarm: SwarmId) -> impl Iterator<Item = AllocationRegion> + '_ {
        self.by_swarm
            .get(&swarm)
            .into_iter()
            .flat_map(|territory| territory.regions.keys().copied())
    }

    /// `swarm`'s Held Cells in one allocation region, in row-major order.
    pub fn held_cells_in_region(&self, swarm: SwarmId, region: AllocationRegion) -> &[IVec2] {
        self.by_swarm
            .get(&swarm)
            .and_then(|territory| territory.regions.get(&region))
            .map_or(&[], |region| region.held_cells.as_slice())
    }

    /// Threats on `swarm`'s reachable ground in one allocation region, ordered by cell and
    /// combat identity.
    pub fn threats_in_region(&self, swarm: SwarmId, region: AllocationRegion) -> &[ThreatSnapshot] {
        self.by_swarm
            .get(&swarm)
            .and_then(|territory| territory.regions.get(&region))
            .map_or(&[], |region| region.threats.as_slice())
    }

    /// The Threats to `swarm`'s Wave out at `target`, ordered by combat
    /// identity: empty unless an Attack is out at that cell.
    pub fn wave_threats(&self, swarm: SwarmId, target: IVec2) -> &[ThreatSnapshot] {
        self.waves
            .get(&(swarm, (target.y, target.x)))
            .map_or(&[], Vec::as_slice)
    }

    /// The cells `swarm` has an Attack out at that have Threats recorded.
    pub fn wave_targets(&self, swarm: SwarmId) -> impl Iterator<Item = IVec2> + '_ {
        self.waves
            .range((swarm, (i32::MIN, i32::MIN))..=(swarm, (i32::MAX, i32::MAX)))
            .map(|(&(_, (y, x)), _)| IVec2::new(x, y))
    }

    /// Whether a Wave member's existing claim may continue pursuing a target
    /// in `cell`: `cell` is in the cell its Attack is at, or in the one-cell
    /// band around it.
    pub fn wave_pursuit_is_valid(&self, swarm: SwarmId, attack: IVec2, cell: IVec2) -> bool {
        self.waves.contains_key(&(swarm, (attack.y, attack.x)))
            && pursuit_claim_is_spatially_valid(cell, &[attack])
    }

    /// Whether an existing claim may continue pursuing a target in `cell`.
    pub fn pursuit_claim_is_spatially_valid(&self, swarm: SwarmId, cell: IVec2) -> bool {
        (-1..=1).any(|dy| {
            (-1..=1).any(|dx| {
                let region = AllocationRegion::for_cell(cell + IVec2::new(dx, dy));
                pursuit_claim_is_spatially_valid(cell, self.held_cells_in_region(swarm, region))
            })
        })
    }
}

/// Rebuild the owner-scoped regional territory snapshot from held ground: a
/// hostile Nanobot or structure in a swarm's Held Cell, cut off or not, is a
/// Threat to it.
#[allow(clippy::type_complexity)]
pub fn project_territory_snapshot_system(
    grid: Res<ClaimGrid>,
    (ground, attacks, parties): (
        Option<Res<HeldGround>>,
        Option<Res<Attacks>>,
        Option<Res<super::SkirmishParties>>,
    ),
    reachability: Option<Res<SwarmReachabilityMap>>,
    swarms: Query<(Entity, &SwarmId), With<Swarm>>,
    nanobots: Query<
        (
            Entity,
            &Transform,
            &SwarmMember,
            &NanobotType,
            Option<&Health>,
            Option<&CombatIdentity>,
        ),
        With<Nanobot>,
    >,
    structures: Query<(
        Entity,
        &Transform,
        &OwnerSwarm,
        &Structure,
        Option<&CombatIdentity>,
    )>,
    mut snapshot: ResMut<TerritorySnapshot>,
) {
    snapshot.by_swarm.clear();
    snapshot.waves.clear();
    let mut live_swarms = swarms
        .iter()
        .map(|(_, swarm)| *swarm)
        .collect::<BTreeSet<_>>();
    if live_swarms.is_empty() {
        live_swarms.insert(SwarmId::PLAYER);
    }

    let mut threats = FixedSpatialBuckets::new(ZONE_BLOCK_SIZE);
    for (entity, transform, member, kind, health, identity) in &nanobots {
        if health.is_some_and(|health| health.current == 0) {
            continue;
        }
        let position = transform.translation.truncate();
        threats.insert(
            position,
            ThreatCandidate {
                swarm: member.0,
                snapshot: ThreatSnapshot {
                    entity,
                    combat_key: combat_key(entity, identity),
                    cell: world_to_cell(position),
                    position,
                    kind: if *kind == NanobotType::Defender {
                        ThreatKind::DefenderNanobot
                    } else {
                        ThreatKind::OtherNanobot
                    },
                },
            },
        );
    }
    for (entity, transform, owner, structure, identity) in &structures {
        if structure.is_collapsed() {
            continue;
        }
        let Ok((_, swarm)) = swarms.get(owner.0) else {
            continue;
        };
        let position = transform.translation.truncate();
        threats.insert(
            position,
            ThreatCandidate {
                swarm: *swarm,
                snapshot: ThreatSnapshot {
                    entity,
                    combat_key: combat_key(entity, identity),
                    cell: world_to_cell(position),
                    position,
                    kind: ThreatKind::Structure,
                },
            },
        );
    }
    threats.sort_entries_by(|left, right| left.snapshot.combat_key.cmp(&right.snapshot.combat_key));

    for swarm in live_swarms {
        let mut territory = SwarmTerritory::default();
        for (cell, _) in ground
            .as_deref()
            .map(|ground| ground.held_cells(swarm))
            .unwrap_or_default()
        {
            territory
                .regions
                .entry(AllocationRegion::for_cell(cell))
                .or_default()
                .held_cells
                .push(cell);
        }
        for region in territory.regions.values_mut() {
            for cell in &region.held_cells {
                region.threats.extend(
                    threats
                        .entries(*cell)
                        .iter()
                        .filter(|candidate| {
                            candidate.swarm != swarm
                                && reachability.as_ref().is_none_or(|map| {
                                    map.position_is_reachable(
                                        swarm,
                                        candidate.snapshot.position,
                                        &grid,
                                    )
                                })
                        })
                        .map(|candidate| candidate.snapshot),
                );
            }
            territory.threat_count = territory
                .threat_count
                .saturating_add(u32::try_from(region.threats.len()).unwrap_or(u32::MAX));
        }
        snapshot.by_swarm.insert(swarm, territory);

        // The cells the swarm's Waves and Skirmish Parties are out in.
        let attacked = attacks
            .as_deref()
            .into_iter()
            .flat_map(|attacks| attacks.of(swarm))
            .map(|(_, attack)| attack.target)
            .chain(
                parties
                    .as_deref()
                    .into_iter()
                    .flat_map(|parties| parties.targets(swarm)),
            );
        for target in attacked {
            let hostiles = threats
                .entries(target)
                .iter()
                .filter(|candidate| candidate.swarm != swarm && candidate.snapshot.cell == target)
                .map(|candidate| candidate.snapshot)
                .collect::<Vec<_>>();
            // Waves and parties of one swarm at one cell share its Threats.
            snapshot
                .waves
                .insert((swarm, (target.y, target.x)), hostiles);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ThreatKind, higher_tier_threat_preempts, pursuit_claim_is_spatially_valid,
        threat_danger_rank,
    };
    use bevy::prelude::IVec2;

    #[test]
    fn threat_danger_rank_orders_hostile_defenders_before_nanobots_before_structures() {
        assert!(
            threat_danger_rank(ThreatKind::DefenderNanobot)
                < threat_danger_rank(ThreatKind::OtherNanobot)
        );
        assert!(
            threat_danger_rank(ThreatKind::OtherNanobot)
                < threat_danger_rank(ThreatKind::Structure)
        );
    }

    #[test]
    fn higher_tier_threats_preempt_current_responses() {
        assert!(higher_tier_threat_preempts(
            ThreatKind::Structure,
            ThreatKind::OtherNanobot,
        ));
        assert!(!higher_tier_threat_preempts(
            ThreatKind::OtherNanobot,
            ThreatKind::OtherNanobot,
        ));
        assert!(!higher_tier_threat_preempts(
            ThreatKind::DefenderNanobot,
            ThreatKind::Structure,
        ));
    }

    #[test]
    fn pursuit_claim_remains_valid_only_in_held_cells_or_their_one_cell_halo() {
        let held_cells = [IVec2::new(3, 4), IVec2::new(-2, 7)];
        for target in [
            IVec2::new(3, 4),
            IVec2::new(4, 4),
            IVec2::new(2, 4),
            IVec2::new(3, 5),
            IVec2::new(3, 3),
            IVec2::new(4, 5),
            IVec2::new(2, 3),
        ] {
            assert!(
                pursuit_claim_is_spatially_valid(target, &held_cells),
                "target {target:?} should remain within pursuit reach",
            );
        }
        assert!(!pursuit_claim_is_spatially_valid(
            IVec2::new(5, 4),
            &held_cells,
        ));
        assert!(!pursuit_claim_is_spatially_valid(
            IVec2::new(5, 6),
            &held_cells,
        ));
    }
}
