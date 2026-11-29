//! Friendly interaction access across the combined construction commitment.

use super::{
    Charger, InteractionRegion, Nanobot, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure,
    ProductionFacility, Structure, SwarmId, SwarmMember, gather::cell_overlaps_circle,
};
use crate::{
    intent::{IntentGrid, IntentKind},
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
    pending: std::cell::Cell<bool>,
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
    #[allow(clippy::too_many_arguments)]
    fn assess_source_site(
        &self,
        navigation: &Navigation,
        swarm: SwarmId,
        candidate: &Transform,
        mine: (InteractionRegion, Vec2),
        gather_cells: &[IVec2],
        deferred: bool,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Result<AccessStatus, ()> {
        let shape = Obstacle::structure(candidate);
        let (center, half) = shape.bounds();
        let mut baseline = Vec::new();
        let mut completed = Vec::new();
        let mut endpoints = Vec::new();
        for object in &self.objects {
            if !allow_work() {
                return Err(());
            }
            if object.shape.overlaps_rectangle(center, half, 0.0) {
                return Ok(AccessStatus::Rejected);
            }
            if !object.planned {
                baseline.push(object.shape);
            }
            completed.push(object.shape);
            if let Some(deposit) = object.deposit {
                if deposit.amount == 0 {
                    continue;
                }
                for &cell in gather_cells {
                    if !allow_work() {
                        return Err(());
                    }
                    if cell_overlaps_circle(
                        cell,
                        object.transform.translation.truncate(),
                        deposit.radius,
                    ) {
                        endpoints.push(InteractionRegion::deposit(
                            &object.transform,
                            deposit.radius,
                        ));
                        break;
                    }
                }
            } else if matches!(object.owner, AccessOwner::Shared)
                || object.owner == AccessOwner::Swarm(swarm)
            {
                endpoints.push(InteractionRegion::structure(&object.transform));
            }
        }
        let (gather, approach) = mine;
        let mut builders = vec![approach];
        // The controller has already proved a route to this approach. Keeping it
        // as the sole queued origin lets the check survive moving Workers.
        if !deferred {
            for &(owner, position) in &self.builders {
                if !allow_work() {
                    return Err(());
                }
                if owner == swarm {
                    builders.push(position);
                }
            }
        }
        completed.push(shape);
        let check = || AccessCheck {
            baseline,
            completed,
            builders: builders.clone(),
            target: InteractionRegion::structure(candidate),
            endpoints,
            swarm,
        };
        if deferred {
            use std::hash::{Hash, Hasher};
            let mut key = std::collections::hash_map::DefaultHasher::new();
            "prospective source".hash(&mut key);
            self.derived().objects_hash.hash(&mut key);
            gather_cells.hash(&mut key);
            gather.bits().hash(&mut key);
            approach.to_array().map(f32::to_bits).hash(&mut key);
            let key = Self::access_key(key.finish(), swarm, shape, None);
            Ok(navigation.query_access_with_interaction(
                key,
                &builders,
                check,
                RoutePriority::Routine,
                Some(gather),
            ))
        } else {
            navigation
                .assess_construction_with_budget(&check(), gather, allow_work)
                .map(|accepted| {
                    if accepted {
                        AccessStatus::Accepted
                    } else {
                        AccessStatus::Rejected
                    }
                })
        }
    }

    #[cfg(test)]
    fn accepts(
        &self,
        grid: &IntentGrid,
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
        grid: &IntentGrid,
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
        grid: &IntentGrid,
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
                        Some(object.entity) != ignored_plan && self.protects(object, grid, swarm)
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

    fn protects(&self, object: &AccessObject, grid: &IntentGrid, swarm: SwarmId) -> bool {
        if let Some(deposit) = object.deposit {
            return deposit.amount > 0
                && grid.iter_active_cells().any(|(cell, paint)| {
                    paint.has(IntentKind::Gather)
                        && paint.has_owned(IntentKind::Gather, swarm)
                        && cell_overlaps_circle(
                            cell,
                            object.transform.translation.truncate(),
                            deposit.radius,
                        )
                });
        }
        matches!(object.owner, AccessOwner::Shared) || object.owner == AccessOwner::Swarm(swarm)
    }

    fn new(objects: Vec<AccessObject>, builders: Vec<(SwarmId, Vec2)>) -> Self {
        Self {
            objects,
            builders,
            pending: std::cell::Cell::new(false),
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
    /// or Gather eligibility changes. Moving crowds do not change static access.
    pub fn validation_key(&self, grid: &IntentGrid) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.derived().objects_hash.hash(&mut hasher);
        (grid.width(), grid.height()).hash(&mut hasher);
        let mut gather: Vec<_> = grid
            .iter_active_cells()
            .filter(|(_, paint)| paint.has(IntentKind::Gather))
            .flat_map(|(cell, paint)| {
                paint
                    .owners(IntentKind::Gather)
                    .map(move |owner| (cell.x, cell.y, owner))
            })
            .collect();
        gather.sort_unstable();
        gather.hash(&mut hasher);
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
        Or<(
            With<RockFormation>,
            With<ResourceDeposit>,
            With<Structure>,
            With<Stockpile>,
            With<ProductionFacility>,
            With<Charger>,
            With<PlannedStructure>,
        )>,
    >,
    swarms: Query<'w, 's, &'static SwarmId>,
    workers: Query<
        'w,
        's,
        (
            &'static Transform,
            &'static NanobotType,
            &'static SwarmMember,
        ),
        With<Nanobot>,
    >,
    cancelled: Option<Res<'w, CancelledSites>>,
}
impl ConstructionAccess<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn assess_source_site(
        &self,
        layout: &AccessLayout,
        swarm: SwarmId,
        position: Vec2,
        mine: (InteractionRegion, Vec2),
        gather_cells: &[IVec2],
        deferred: bool,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Result<AccessStatus, ()> {
        let kind = PlannedKind::SourceStockpile;
        let transform = kind.footprint_transform(position.extend(0.0));
        if self
            .cancelled
            .as_ref()
            .is_some_and(|sites| sites.excludes(layout, swarm, kind, &transform))
        {
            return Ok(AccessStatus::Rejected);
        }
        layout.assess_source_site(
            &self.navigation,
            swarm,
            &transform,
            mine,
            gather_cells,
            deferred,
            allow_work,
        )
    }

    pub fn snapshot(&self) -> AccessLayout {
        AccessLayout::new(
            self.objects
                .iter()
                .map(
                    |(entity, transform, deposit, planned, owner, rock)| AccessObject {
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
                .collect(),
            self.workers
                .iter()
                .filter(|(_, kind, _)| **kind == NanobotType::Worker)
                .map(|(transform, _, member)| (member.0, transform.translation.truncate()))
                .collect(),
        )
    }
    /// Test known rejections without scheduling checks for unranked sites.
    pub(crate) fn known_rejection<'a>(
        &'a self,
        layout: &'a AccessLayout,
        grid: &IntentGrid,
        swarm: SwarmId,
        kind: PlannedKind,
    ) -> impl Fn(Vec2) -> bool + 'a {
        let key = layout.validation_key(grid);
        let builders = layout.builders_for(swarm);
        move |position| {
            let transform = kind.footprint_transform(position.extend(0.0));
            self.cancelled
                .as_ref()
                .is_some_and(|sites| sites.excludes(layout, swarm, kind, &transform))
                || self.navigation.cached_access(
                    AccessLayout::access_key(key, swarm, Obstacle::structure(&transform), None),
                    &builders,
                ) == Some(AccessStatus::Rejected)
        }
    }

    /// Defer later candidates while an earlier candidate's access is unresolved.
    pub fn placement_status(
        &self,
        layout: &AccessLayout,
        grid: &IntentGrid,
        swarm: SwarmId,
        kind: PlannedKind,
        position: Vec2,
    ) -> AccessStatus {
        if layout.pending.get() {
            return AccessStatus::Pending;
        }
        let transform = kind.footprint_transform(position.extend(0.0));
        if self
            .cancelled
            .as_ref()
            .is_some_and(|sites| sites.excludes(layout, swarm, kind, &transform))
        {
            return AccessStatus::Rejected;
        }
        let status = layout.check(&self.navigation, grid, swarm, &transform, None, None);
        if status == AccessStatus::Pending {
            layout.pending.set(true);
        }
        status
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

    #[test]
    fn a_source_can_cover_the_current_approach_when_another_delivery_route_remains() {
        let swarm = SwarmId::PLAYER;
        let cell = IVec2::ZERO;
        let position = Vec2::new(156.0, 180.0);
        let deposit_transform = Transform::from_translation(position.extend(0.0));
        let deposit = ResourceDeposit {
            kind: crate::resources::ResourceKind::Minerals,
            amount: 20,
            capacity: 20,
            radius: 32.0,
        };
        let shape = Obstacle::deposit(position, deposit.radius);
        let builder = Vec2::new(380.0, 180.0);
        let layout = AccessLayout::new(
            vec![AccessObject {
                entity: Entity::from_bits(1),
                transform: deposit_transform,
                shape,
                owner: AccessOwner::Shared,
                deposit: Some(deposit),
                planned: false,
            }],
            vec![(swarm, builder)],
        );
        let navigation = Navigation::new(&IntentGrid::new(8, 8), vec![shape]);
        let source = PlannedKind::SourceStockpile.footprint_transform(Vec3::new(252.0, 180.0, 0.0));
        let gather =
            InteractionRegion::deposit(&deposit_transform, deposit.radius).within_cell(cell);
        let approach = gather.approach(builder);
        assert!(!Obstacle::structure(&source).admits_body(approach));
        assert_eq!(
            layout.assess_source_site(
                &navigation,
                swarm,
                &source,
                (gather, approach),
                &[cell],
                false,
                &mut || true
            ),
            Ok(AccessStatus::Accepted)
        );
    }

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
            &IntentGrid::new(2, 2),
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
            &IntentGrid::new(2, 2),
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
        let grid = IntentGrid::new(2, 2);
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
        let grid = IntentGrid::new(2, 2);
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
    fn only_gather_eligible_deposits_receive_connection_protection() {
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
        let mut grid = IntentGrid::new(2, 2);
        assert!(layout.accepts(&grid, SwarmId::PLAYER, &candidate, None, None));
        grid.paint(IVec2::ZERO, IntentKind::Gather, SwarmId::PLAYER);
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
            &IntentGrid::new(2, 2),
            SwarmId::PLAYER,
            &candidate,
            None,
            None
        ));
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
            PlannedKind::Charger,
            &candidate,
        );
        layout.objects_mut().clear();
        assert!(sites.excludes(&layout, SwarmId::PLAYER, PlannedKind::Charger, &candidate));
        layout.objects_mut().push(structure(
            2,
            Vec2::new(324.0, 36.0),
            Vec2::splat(36.0),
            Some(SwarmId::PLAYER),
            false,
        ));
        assert!(!sites.excludes(&layout, SwarmId::PLAYER, PlannedKind::Charger, &candidate));
    }
}
