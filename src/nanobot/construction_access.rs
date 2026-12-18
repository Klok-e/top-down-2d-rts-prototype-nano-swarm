//! Friendly interaction access across the combined construction commitment.

use super::{
    Filament, InteractionRegion, Nanobot, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure,
    ProductionFacility, Structure, SwarmId, SwarmMember, gather::cell_overlaps_circle,
};
use crate::{
    claim::ClaimGrid,
    navigation::{AccessCheck, AccessStatus, Navigation, Obstacle, RoutePriority},
    resources::{ResourceDeposit, Stockpile},
    terrain::RockFormation,
};
use bevy::{ecs::system::SystemParam, prelude::*};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum AccessOwner {
    Shared,
    Swarm(SwarmId),
    Orphaned,
    Terrain,
}

#[derive(Clone)]
struct AccessObject {
    entity: Entity,
    transform: Transform,
    shape: Obstacle,
    owner: AccessOwner,
    deposit: Option<ResourceDeposit>,
    planned: bool,
}

/// Snapshot includes plans as commitments, while its baseline contains only solids.
pub struct AccessLayout {
    objects: Vec<AccessObject>,
    builders: Vec<(SwarmId, Vec2)>,
    /// The holder of every Held Cell, where held ground is simulated.
    held: Option<std::collections::HashMap<IVec2, SwarmId>>,
    pending: std::cell::RefCell<std::collections::HashSet<SwarmId>>,
    /// Object-derived parts of `validation_key` and the cancelled-site signature.
    /// Every candidate check needs them, so they are built once per object set.
    derived: std::cell::OnceCell<DerivedKeys>,
}

type Signature = Vec<(u64, [u32; 4], bool)>;

struct DerivedKeys {
    signature: Signature,
    objects_hash: u64,
}

impl AccessLayout {
    #[cfg(test)]
    fn accepts(
        &self,
        grid: &ClaimGrid,
        swarm: SwarmId,
        candidate: &Transform,
        ignored_plan: Option<Entity>,
        builder: Option<Vec2>,
    ) -> bool {
        let navigation = Navigation::new(grid, vec![]);
        self.accepts_on(&navigation, grid, swarm, candidate, ignored_plan, builder)
    }

    /// Like `accepts`, against a navigation whose access cache persists between calls.
    #[cfg(test)]
    fn accepts_on(
        &self,
        navigation: &Navigation,
        grid: &ClaimGrid,
        swarm: SwarmId,
        candidate: &Transform,
        ignored_plan: Option<Entity>,
        builder: Option<Vec2>,
    ) -> bool {
        for _ in 0..1000 {
            match self.check(navigation, grid, swarm, candidate, ignored_plan, builder) {
                AccessStatus::Accepted => return true,
                AccessStatus::Rejected => return false,
                AccessStatus::Pending => {
                    navigation.advance(grid, 32_768);
                }
            }
        }
        panic!("access check did not finish within its deterministic work allowance");
    }

    pub fn check(
        &self,
        navigation: &Navigation,
        grid: &ClaimGrid,
        swarm: SwarmId,
        candidate: &Transform,
        ignored_plan: Option<Entity>,
        builder: Option<Vec2>,
    ) -> AccessStatus {
        let shape = Obstacle::structure(candidate);
        let (center, half) = shape.bounds();
        if self
            .objects
            .iter()
            .filter(|object| Some(object.entity) != ignored_plan)
            .any(|object| object.shape.overlaps_rectangle(center, half, 0.0))
        {
            return AccessStatus::Rejected;
        }
        let builders = builder.map_or_else(|| self.builders_for(swarm), |position| vec![position]);
        if builders.is_empty() {
            return AccessStatus::Rejected;
        }
        navigation.query_access(
            Self::access_key(self.validation_key(grid), swarm, shape, ignored_plan),
            &builders,
            || {
                let baseline = self
                    .objects
                    .iter()
                    .filter(|object| !object.planned)
                    .map(|object| object.shape)
                    .collect();
                let mut completed: Vec<_> = self
                    .objects
                    .iter()
                    .filter(|object| Some(object.entity) != ignored_plan)
                    .map(|object| object.shape)
                    .collect();
                completed.push(shape);
                let endpoints = self
                    .objects
                    .iter()
                    .filter(|object| {
                        Some(object.entity) != ignored_plan && self.protects(object, swarm)
                    })
                    .map(|object| {
                        object.deposit.map_or_else(
                            || InteractionRegion::structure(&object.transform),
                            |deposit| InteractionRegion::deposit(&object.transform, deposit.radius),
                        )
                    })
                    .collect();
                AccessCheck {
                    baseline,
                    completed,
                    builders: builders.clone(),
                    target: InteractionRegion::structure(candidate),
                    endpoints,
                    swarm,
                }
            },
            if ignored_plan.is_some() {
                RoutePriority::Clearing
            } else {
                RoutePriority::Routine
            },
        )
    }

    fn builders_for(&self, swarm: SwarmId) -> Vec<Vec2> {
        self.builders
            .iter()
            .filter_map(|&(owner, position)| (owner == swarm).then_some(position))
            .collect()
    }

    fn access_key(
        layout: u64,
        swarm: SwarmId,
        shape: Obstacle,
        ignored_plan: Option<Entity>,
    ) -> u64 {
        use std::hash::{Hash, Hasher};
        let (center, half) = shape.bounds();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        layout.hash(&mut hasher);
        swarm.hash(&mut hasher);
        ignored_plan.hash(&mut hasher);
        [
            center.x.to_bits(),
            center.y.to_bits(),
            half.x.to_bits(),
            half.y.to_bits(),
        ]
        .hash(&mut hasher);
        hasher.finish()
    }

    fn protects(&self, object: &AccessObject, swarm: SwarmId) -> bool {
        if let Some(deposit) = object.deposit {
            return deposit.amount > 0
                && self.held.as_ref().is_none_or(|held| {
                    held.iter().any(|(cell, holder)| {
                        *holder == swarm
                            && cell_overlaps_circle(
                                *cell,
                                object.transform.translation.truncate(),
                                deposit.radius,
                            )
                    })
                });
        }
        matches!(object.owner, AccessOwner::Shared) || object.owner == AccessOwner::Swarm(swarm)
    }

    fn new(objects: Vec<AccessObject>, builders: Vec<(SwarmId, Vec2)>) -> Self {
        Self {
            objects,
            builders,
            held: None,
            pending: Default::default(),
            derived: std::cell::OnceCell::new(),
        }
    }

    /// Objects for modification; derived keys are rebuilt on next use.
    fn objects_mut(&mut self) -> &mut Vec<AccessObject> {
        self.derived.take();
        &mut self.objects
    }

    fn derived(&self) -> &DerivedKeys {
        use std::hash::{Hash, Hasher};
        self.derived.get_or_init(|| {
            let signature = self.signature(None);
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            signature.hash(&mut hasher);
            let mut eligibility: Vec<_> = self
                .objects
                .iter()
                .map(|object| {
                    (
                        object.entity.to_bits(),
                        object.owner,
                        object.deposit.is_some_and(|deposit| deposit.amount > 0),
                    )
                })
                .collect();
            eligibility.sort_unstable();
            eligibility.hash(&mut hasher);
            DerivedKeys {
                signature,
                objects_hash: hasher.finish(),
            }
        })
    }

    /// Include same-system deferred commitments in subsequent candidate checks.
    pub fn reserve(&mut self, swarm: SwarmId, transform: Transform) {
        self.objects_mut().push(AccessObject {
            entity: Entity::PLACEHOLDER,
            transform,
            shape: Obstacle::structure(&transform),
            owner: AccessOwner::Swarm(swarm),
            deposit: None,
            planned: true,
        });
    }

    /// Invalidate a saved access decision when geometry, commitments, ownership,
    /// or the ground a swarm holds changes. Moving crowds do not change static access.
    pub fn validation_key(&self, grid: &ClaimGrid) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.derived().objects_hash.hash(&mut hasher);
        (grid.width(), grid.height()).hash(&mut hasher);
        if let Some(held) = &self.held {
            let mut held: Vec<_> = held
                .iter()
                .map(|(cell, owner)| (cell.x, cell.y, *owner))
                .collect();
            held.sort_unstable();
            held.hash(&mut hasher);
        }
        hasher.finish()
    }

    fn signature(&self, ignored: Option<Entity>) -> Signature {
        let mut result: Vec<_> = self
            .objects
            .iter()
            .filter(|object| Some(object.entity) != ignored)
            .map(|object| {
                let geometry = match object.shape {
                    Obstacle::Rectangle { center, half } => [
                        center.x.to_bits(),
                        center.y.to_bits(),
                        half.x.to_bits(),
                        half.y.to_bits(),
                    ],
                    Obstacle::Circle { center, radius } => [
                        center.x.to_bits(),
                        center.y.to_bits(),
                        radius.to_bits(),
                        u32::MAX,
                    ],
                };
                (object.entity.to_bits(), geometry, object.planned)
            })
            .collect();
        result.sort_unstable();
        result
    }
}

/// Query snapshot shared by placement and the completion access check.
#[derive(SystemParam)]
pub struct ConstructionAccess<'w, 's> {
    navigation: Res<'w, Navigation>,
    #[allow(clippy::type_complexity)]
    objects: Query<
        'w,
        's,
        (
            Entity,
            &'static Transform,
            Option<&'static ResourceDeposit>,
            Option<&'static PlannedStructure>,
            Option<&'static OwnerSwarm>,
            Option<&'static RockFormation>,
        ),
        (
            Or<(
                With<RockFormation>,
                With<ResourceDeposit>,
                With<Structure>,
                With<Stockpile>,
                With<ProductionFacility>,
                With<PlannedStructure>,
            )>,
            Without<Filament>,
        ),
    >,
    swarms: Query<'w, 's, &'static SwarmId>,
    workers: Query<
        'w,
        's,
        (
            Entity,
            &'static Transform,
            &'static NanobotType,
            &'static SwarmMember,
        ),
        With<Nanobot>,
    >,
    ids: Res<'w, super::SimIds>,
    cancelled: Option<Res<'w, CancelledSites>>,
    ground: Option<Res<'w, super::HeldGround>>,
}
impl ConstructionAccess<'_, '_> {
    pub fn snapshot(&self) -> AccessLayout {
        // The checks search the objects and builders in this order, so it is the order
        // of their identity, not of a query.
        let mut objects = self
            .objects
            .iter()
            // Planned Filaments, like built ones, never block movement.
            .filter(|(_, _, _, planned, ..)| planned.is_none_or(|plan| plan.kind.blocks_movement()))
            .map(|(entity, transform, deposit, planned, owner, rock)| {
                (
                    self.ids.key(entity),
                    AccessObject {
                        entity,
                        transform: *transform,
                        shape: rock.map_or_else(
                            || {
                                deposit.map_or_else(
                                    || Obstacle::structure(transform),
                                    |deposit| {
                                        Obstacle::deposit(
                                            transform.translation.truncate(),
                                            deposit.radius,
                                        )
                                    },
                                )
                            },
                            |rock| rock.obstacle(transform),
                        ),
                        owner: if rock.is_some() {
                            AccessOwner::Terrain
                        } else {
                            owner.map_or(AccessOwner::Shared, |owner| {
                                self.swarms
                                    .get(owner.0)
                                    .copied()
                                    .map_or(AccessOwner::Orphaned, AccessOwner::Swarm)
                            })
                        },
                        deposit: deposit.copied(),
                        planned: planned.is_some(),
                    },
                )
            })
            .collect::<Vec<_>>();
        objects.sort_unstable_by_key(|&(key, _)| key);
        let mut builders = self
            .workers
            .iter()
            .filter(|(_, _, kind, _)| **kind == NanobotType::Worker)
            .map(|(entity, transform, _, member)| {
                (
                    self.ids.key(entity),
                    (member.0, transform.translation.truncate()),
                )
            })
            .collect::<Vec<_>>();
        builders.sort_unstable_by_key(|&(key, _)| key);
        let mut layout = AccessLayout::new(
            objects.into_iter().map(|(_, object)| object).collect(),
            builders.into_iter().map(|(_, builder)| builder).collect(),
        );
        layout.held = self.ground.as_ref().map(|ground| {
            ground
                .cells()
                .map(|(cell, held)| (cell, held.holder))
                .collect()
        });
        layout
    }
    /// Defer later candidates while an earlier candidate's access is unresolved.
    pub fn placement_status(
        &self,
        layout: &AccessLayout,
        grid: &ClaimGrid,
        swarm: SwarmId,
        kind: PlannedKind,
        position: Vec2,
    ) -> AccessStatus {
        if layout.pending.borrow().contains(&swarm) {
            return AccessStatus::Pending;
        }
        let status = self.site_status(layout, grid, swarm, kind, position);
        if status == AccessStatus::Pending {
            layout.pending.borrow_mut().insert(swarm);
        }
        status
    }

    /// One site's access, whatever other candidates are waiting for.
    pub(crate) fn site_status(
        &self,
        layout: &AccessLayout,
        grid: &ClaimGrid,
        swarm: SwarmId,
        kind: PlannedKind,
        position: Vec2,
    ) -> AccessStatus {
        let transform = kind.footprint_transform(position.extend(0.0));
        if self
            .cancelled
            .as_ref()
            .is_some_and(|sites| sites.excludes(layout, swarm, kind, &transform))
        {
            return AccessStatus::Rejected;
        }
        layout.check(&self.navigation, grid, swarm, &transform, None, None)
    }
}

#[derive(Resource, Default)]
pub struct CancelledSites {
    sites: Vec<CancelledSite>,
}
struct CancelledSite {
    entity: Entity,
    swarm: SwarmId,
    kind: PlannedKind,
    shape: Obstacle,
    signature: Vec<(u64, [u32; 4], bool)>,
}
impl CancelledSites {
    pub fn record(
        &mut self,
        layout: &AccessLayout,
        cancelled: Entity,
        swarm: SwarmId,
        kind: PlannedKind,
        transform: &Transform,
    ) {
        let cancelled_ids: std::collections::HashSet<_> = self
            .sites
            .iter()
            .map(|site| site.entity.to_bits())
            .chain([cancelled.to_bits()])
            .collect();
        let mut signature = layout.signature(Some(cancelled));
        signature.retain(|(entity, _, _)| !cancelled_ids.contains(entity));
        for site in &mut self.sites {
            site.signature
                .retain(|(entity, _, _)| !cancelled_ids.contains(entity));
        }
        self.sites.retain(|site| site.signature == signature);
        self.sites.push(CancelledSite {
            entity: cancelled,
            swarm,
            kind,
            shape: Obstacle::structure(transform),
            signature,
        });
    }
    pub fn excludes(
        &self,
        layout: &AccessLayout,
        swarm: SwarmId,
        kind: PlannedKind,
        transform: &Transform,
    ) -> bool {
        let shape = Obstacle::structure(transform);
        self.sites.iter().any(|site| {
            site.swarm == swarm
                && site.kind == kind
                && site.shape == shape
                && site.signature == layout.derived().signature
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structure(
        index: u32,
        center: Vec2,
        half: Vec2,
        owner: Option<SwarmId>,
        planned: bool,
    ) -> AccessObject {
        let transform =
            Transform::from_translation(center.extend(0.0)).with_scale((half / 32.0).extend(1.0));
        AccessObject {
            entity: Entity::from_bits(index as u64),
            transform,
            shape: Obstacle::structure(&transform),
            owner: owner.map_or(AccessOwner::Shared, AccessOwner::Swarm),
            deposit: None,
            planned,
        }
    }
    #[test]
    fn closing_last_passage_rejects_site_between_connected_friendly_terminals() {
        // A vertical wall has a 144-unit opening; one 72-unit site in its middle
        // leaves two 36-unit gaps, neither admitting a 68-unit body.
        let layout = AccessLayout::new(
            vec![
                structure(
                    1,
                    Vec2::new(36.0, -292.0),
                    Vec2::new(36.0, 220.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    2,
                    Vec2::new(36.0, 292.0),
                    Vec2::new(36.0, 220.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    3,
                    Vec2::new(-252.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
                structure(
                    4,
                    Vec2::new(324.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
            ],
            vec![(SwarmId::PLAYER, Vec2::new(-108.0, 0.0))],
        );
        let candidate = Transform::from_xyz(36.0, 0.0, 0.0).with_scale(Vec3::splat(72.0 / 64.0));
        assert!(!layout.accepts(
            &ClaimGrid::new(2, 2),
            SwarmId::PLAYER,
            &candidate,
            None,
            None
        ));
    }
    #[test]
    fn disconnected_friendly_networks_need_not_be_joined_by_new_construction() {
        let layout = AccessLayout::new(
            vec![
                structure(
                    1,
                    Vec2::new(36.0, 0.0),
                    Vec2::new(36.0, 512.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    2,
                    Vec2::new(-324.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
                structure(
                    3,
                    Vec2::new(324.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
            ],
            vec![(SwarmId::PLAYER, Vec2::new(-108.0, 0.0))],
        );
        let candidate = crate::navigation::align_structure(Transform::from_xyz(-180.0, 180.0, 0.0));
        assert!(layout.accepts(
            &ClaimGrid::new(2, 2),
            SwarmId::PLAYER,
            &candidate,
            None,
            None
        ));
    }

    #[test]
    fn a_reserved_plan_invalidates_cached_access_for_the_same_snapshot() {
        let mut layout = AccessLayout::new(
            vec![
                structure(
                    1,
                    Vec2::new(36.0, -310.0),
                    Vec2::new(36.0, 202.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    2,
                    Vec2::new(36.0, 310.0),
                    Vec2::new(36.0, 202.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    3,
                    Vec2::new(-252.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
                structure(
                    4,
                    Vec2::new(324.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
            ],
            vec![(SwarmId::PLAYER, Vec2::new(-108.0, 0.0))],
        );
        let candidate = crate::navigation::align_structure(Transform::from_xyz(36.0, 36.0, 0.0));
        let grid = ClaimGrid::new(2, 2);
        let navigation = Navigation::new(&grid, vec![]);
        assert!(layout.accepts_on(&navigation, &grid, SwarmId::PLAYER, &candidate, None, None));
        // A same-tick commitment beside the passage makes the candidate close it.
        layout.reserve(
            SwarmId::PLAYER,
            crate::navigation::align_structure(Transform::from_xyz(36.0, -36.0, 0.0)),
        );
        assert!(!layout.accepts_on(&navigation, &grid, SwarmId::PLAYER, &candidate, None, None));
    }

    #[test]
    fn individually_open_plans_cannot_jointly_close_the_friendly_passage() {
        let mut layout = AccessLayout::new(
            vec![
                structure(
                    1,
                    Vec2::new(36.0, -310.0),
                    Vec2::new(36.0, 202.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    2,
                    Vec2::new(36.0, 310.0),
                    Vec2::new(36.0, 202.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    3,
                    Vec2::new(-252.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
                structure(
                    4,
                    Vec2::new(324.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
            ],
            vec![(SwarmId::PLAYER, Vec2::new(-108.0, 0.0))],
        );
        let candidate = crate::navigation::align_structure(Transform::from_xyz(36.0, 36.0, 0.0));
        let grid = ClaimGrid::new(2, 2);
        assert!(layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None));
        layout.objects_mut().push(structure(
            5,
            Vec2::new(36.0, -36.0),
            Vec2::splat(36.0),
            Some(SwarmId::PLAYER),
            true,
        ));
        assert!(!layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None));
        // Enemy terminals receive no friendly-access guarantee.
        for object in layout.objects_mut() {
            object.owner = AccessOwner::Swarm(SwarmId(2));
        }
        assert!(layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None));
    }

    #[test]
    fn only_deposits_on_held_cells_receive_connection_protection() {
        let mut layout = AccessLayout::new(
            vec![
                structure(
                    1,
                    Vec2::new(36.0, -292.0),
                    Vec2::new(36.0, 220.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    2,
                    Vec2::new(36.0, 292.0),
                    Vec2::new(36.0, 220.0),
                    Some(SwarmId(2)),
                    false,
                ),
                structure(
                    3,
                    Vec2::new(-252.0, 0.0),
                    Vec2::splat(36.0),
                    Some(SwarmId::PLAYER),
                    false,
                ),
            ],
            vec![(SwarmId::PLAYER, Vec2::new(-108.0, 0.0))],
        );
        let transform = Transform::from_xyz(324.0, 0.0, 0.0);
        layout.objects_mut().push(AccessObject {
            entity: Entity::from_bits(4),
            transform,
            shape: Obstacle::deposit(Vec2::new(324.0, 0.0), 36.0),
            owner: AccessOwner::Shared,
            deposit: Some(ResourceDeposit {
                kind: crate::resources::ResourceKind::Minerals,
                amount: 20,
                capacity: 20,
                radius: 36.0,
            }),
            planned: false,
        });
        let candidate = Transform::from_xyz(36.0, 0.0, 0.0).with_scale(Vec3::splat(72.0 / 64.0));
        let grid = ClaimGrid::new(2, 2);
        layout.held = Some(Default::default());
        assert!(layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None));
        layout.held = Some([(IVec2::ZERO, SwarmId::PLAYER)].into());
        assert!(!layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None));
        layout
            .objects_mut()
            .last_mut()
            .unwrap()
            .deposit
            .as_mut()
            .unwrap()
            .amount = 0;
        assert!(layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None));
    }

    #[test]
    fn a_builder_in_another_disconnected_network_cannot_service_the_site() {
        let layout = AccessLayout::new(
            vec![structure(
                1,
                Vec2::new(36.0, 0.0),
                Vec2::new(36.0, 512.0),
                Some(SwarmId(2)),
                false,
            )],
            vec![(SwarmId::PLAYER, Vec2::new(-108.0, 0.0))],
        );
        let candidate = crate::navigation::align_structure(Transform::from_xyz(252.0, 0.0, 0.0));
        assert!(!layout.accepts(
            &ClaimGrid::new(2, 2),
            SwarmId::PLAYER,
            &candidate,
            None,
            None
        ));
    }

    /// A wall that can be walked around, with friendly structures to keep connected.
    fn divided_layout(builder: Vec2) -> AccessLayout {
        let mut objects = vec![structure(
            1,
            Vec2::new(36.0, 0.0),
            Vec2::new(36.0, 360.0),
            Some(SwarmId(2)),
            false,
        )];
        objects.extend((0..6).map(|index| {
            structure(
                index + 2,
                Vec2::new(
                    if index % 2 == 0 { -396.0 } else { 468.0 },
                    (index / 2) as f32 * 288.0 - 288.0,
                ),
                Vec2::splat(36.0),
                Some(SwarmId::PLAYER),
                false,
            )
        }));
        AccessLayout::new(objects, vec![(SwarmId::PLAYER, builder)])
    }

    #[test]
    fn a_check_finishes_while_workers_keep_moving_out_of_sight() {
        let grid = ClaimGrid::new(8, 8);
        let navigation = Navigation::new(&grid, vec![]);
        let candidate = crate::navigation::align_structure(Transform::from_xyz(252.0, 0.0, 0.0));
        let sides = [Vec2::new(-108.0, 0.0), Vec2::new(180.0, 0.0)];
        // Long enough for a reach search, too short for the passage search.
        const STAY: usize = 12;
        for step in 0..10_000 {
            let layout = divided_layout(sides[step / STAY % 2]);
            match layout.check(&navigation, &grid, SwarmId::PLAYER, &candidate, None, None) {
                AccessStatus::Accepted => {
                    assert!(step > STAY, "the check outlasts the first stay");
                    return;
                }
                AccessStatus::Rejected => panic!("both sides reach the site"),
                AccessStatus::Pending => navigation.advance(&grid, 128),
            };
        }
        panic!("moving Workers kept discarding the check");
    }

    #[test]
    fn a_warm_cache_answers_moved_workers_like_a_cold_one() {
        let grid = ClaimGrid::new(2, 2);
        let navigation = Navigation::new(&grid, vec![]);
        let candidate = crate::navigation::align_structure(Transform::from_xyz(252.0, 0.0, 0.0));
        let mut answers = std::collections::BTreeSet::new();
        for workers in [
            &[180.0][..],
            &[400.0, -108.0],
            &[-108.0],
            &[-300.0, -108.0],
            &[-300.0, 180.0],
            &[-108.0, -300.0],
            &[400.0],
        ] {
            // The wall spans the map, so only Workers on the right reach the site.
            let layout = AccessLayout::new(
                vec![structure(
                    1,
                    Vec2::new(36.0, 0.0),
                    Vec2::new(36.0, 512.0),
                    Some(SwarmId(2)),
                    false,
                )],
                workers
                    .iter()
                    .map(|&x| (SwarmId::PLAYER, Vec2::new(x, 200.0)))
                    .collect(),
            );
            let warm =
                layout.accepts_on(&navigation, &grid, SwarmId::PLAYER, &candidate, None, None);
            let cold = layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None);
            assert_eq!(warm, cold, "Workers at x {workers:?}");
            answers.insert(warm);
        }
        assert_eq!(answers.len(), 2, "both answers are exercised");
    }

    #[test]
    fn an_unreachable_site_stops_its_passage_search() {
        let grid = ClaimGrid::new(2, 2);
        let navigation = Navigation::new(&grid, vec![]);
        // The wall spans the map, so the Worker on the left cannot reach the site.
        let mut layout = divided_layout(Vec2::new(-108.0, 0.0));
        layout.objects_mut()[0] = structure(
            1,
            Vec2::new(36.0, 0.0),
            Vec2::new(36.0, 512.0),
            Some(SwarmId(2)),
            false,
        );
        let candidate = crate::navigation::align_structure(Transform::from_xyz(252.0, 0.0, 0.0));
        let check = || layout.check(&navigation, &grid, SwarmId::PLAYER, &candidate, None, None);
        let mut status = check();
        for _ in 0..10_000 {
            if status != AccessStatus::Pending {
                break;
            }
            navigation.advance(&grid, 16);
            status = check();
        }
        assert_eq!(status, AccessStatus::Rejected);
        assert_eq!(
            navigation.advance(&grid, 1_000_000).work,
            0,
            "the passage search must not outlive the rejection"
        );
        // A Worker that crosses the wall starts the check again.
        layout.builders = vec![(SwarmId::PLAYER, Vec2::new(180.0, 0.0))];
        let check = || layout.check(&navigation, &grid, SwarmId::PLAYER, &candidate, None, None);
        for _ in 0..10_000 {
            match check() {
                AccessStatus::Accepted => return,
                AccessStatus::Rejected => panic!("the moved Worker reaches the site"),
                AccessStatus::Pending => navigation.advance(&grid, 16),
            };
        }
        panic!("the check did not start again");
    }

    #[test]
    fn cancelled_site_stays_excluded_after_its_own_removal_until_layout_changes() {
        let cancelled = structure(
            1,
            Vec2::new(36.0, 36.0),
            Vec2::splat(36.0),
            Some(SwarmId::PLAYER),
            true,
        );
        let candidate = cancelled.transform;
        let mut layout = AccessLayout::new(vec![cancelled], vec![]);
        let mut sites = CancelledSites::default();
        sites.record(
            &layout,
            Entity::from_bits(1),
            SwarmId::PLAYER,
            PlannedKind::SinkStockpile,
            &candidate,
        );
        layout.objects_mut().clear();
        assert!(sites.excludes(
            &layout,
            SwarmId::PLAYER,
            PlannedKind::SinkStockpile,
            &candidate
        ));
        layout.objects_mut().push(structure(
            2,
            Vec2::new(324.0, 36.0),
            Vec2::splat(36.0),
            Some(SwarmId::PLAYER),
            false,
        ));
        assert!(!sites.excludes(
            &layout,
            SwarmId::PLAYER,
            PlannedKind::SinkStockpile,
            &candidate
        ));
    }
}
