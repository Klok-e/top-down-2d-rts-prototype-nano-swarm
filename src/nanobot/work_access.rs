//! Shared tri-state work reachability for assignment, demand, and recovery.
use super::{
    GatherAssignment, HeldGroundRules, InteractionRegion, Nanobot, NanobotType, OpportunityTarget,
    OwnerSwarm, ProductionFacility, SupportCondition, SwarmId, SwarmMember,
    gather::held_gather_regions,
};
use crate::{
    claim::ClaimGrid,
    navigation::{ConnectivityStatus, Navigation, RouteGoal},
    resources::ResourceDeposit,
};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::collections::HashMap;

/// A delayed search is possible work until navigation proves otherwise.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkReachability {
    Pending,
    Reachable,
    Unreachable,
}

#[derive(Default)]
struct WorkOrigins {
    generation: Option<u64>,
    tick: Option<u64>,
    by_crew: HashMap<(SwarmId, NanobotType, bool), std::sync::Arc<[Vec2]>>,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct WorkAccess<'w, 's> {
    origins: Local<'s, std::cell::RefCell<WorkOrigins>>,
    generation: Option<Res<'w, crate::session_lifecycle::SessionGeneration>>,
    navigation: Res<'w, Navigation>,
    grid: Res<'w, ClaimGrid>,
    held: HeldGroundRules<'w>,
    ids: Res<'w, super::SimIds>,
    bots: Query<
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
    facilities: Query<
        'w,
        's,
        (
            Entity,
            &'static Transform,
            &'static OwnerSwarm,
            Option<&'static SupportCondition>,
        ),
        With<ProductionFacility>,
    >,
    swarms: Query<'w, 's, &'static SwarmId, With<super::Swarm>>,
    targets: Query<
        'w,
        's,
        (
            &'static Transform,
            Option<&'static ResourceDeposit>,
            Option<&'static SupportCondition>,
        ),
    >,
}

impl WorkAccess<'_, '_> {
    pub(crate) fn held(&self) -> &HeldGroundRules<'_> {
        &self.held
    }

    pub(crate) fn assigned_gather_region(
        &self,
        assignment: GatherAssignment,
        swarm: SwarmId,
    ) -> Option<InteractionRegion> {
        if !assignment.has_ground_support(&self.grid, &self.held, swarm) {
            return None;
        }
        let (transform, deposit, _) = self.targets.get(assignment.deposit).ok()?;
        if !self
            .held
            .holds_deposit(swarm, transform.translation.truncate())
        {
            return None;
        }
        Some(assignment.interaction(transform, deposit?.radius))
    }

    pub(crate) fn region(&self, entity: Entity) -> Option<InteractionRegion> {
        let (transform, deposit, condition) = self.targets.get(entity).ok()?;
        condition
            .is_none_or(SupportCondition::is_operational)
            .then(|| {
                deposit.map_or_else(
                    || InteractionRegion::structure(transform),
                    |deposit| InteractionRegion::deposit(transform, deposit.radius),
                )
            })
    }

    pub(crate) fn reachability_from(
        &self,
        start: Vec2,
        destination: InteractionRegion,
    ) -> WorkReachability {
        match self
            .navigation
            .query_connectivity(start, RouteGoal::Interaction(destination))
        {
            ConnectivityStatus::Pending => WorkReachability::Pending,
            ConnectivityStatus::Connected { .. } => WorkReachability::Reachable,
            ConnectivityStatus::Unreachable => WorkReachability::Unreachable,
        }
    }

    fn starts(
        &self,
        swarm: SwarmId,
        kind: NanobotType,
        include_production: bool,
    ) -> std::sync::Arc<[Vec2]> {
        let mut origins = self.origins.borrow_mut();
        if let Some(generation) = self.generation.as_deref().map(|generation| generation.0)
            && origins.generation != Some(generation)
        {
            *origins = WorkOrigins::default();
            origins.generation = Some(generation);
        }
        let tick = self.navigation.work().tick;
        if origins.tick != Some(tick) {
            origins.tick = Some(tick);
            origins.by_crew.clear();
        }
        origins
            .by_crew
            .entry((swarm, kind, include_production))
            .or_insert_with(|| {
                // Routes are asked for in the order of the crew's identity, so that the
                // scheduler's requests do not follow the order of a query.
                let mut crew = self
                    .bots
                    .iter()
                    .filter_map(|(entity, transform, bot_kind, member)| {
                        (*bot_kind == kind && member.0 == swarm)
                            .then_some((self.ids.key(entity), transform.translation.truncate()))
                    })
                    .collect::<Vec<_>>();
                crew.sort_unstable_by_key(|&(key, _)| key);
                let mut starts = crew
                    .into_iter()
                    .map(|(_, position)| position)
                    .collect::<Vec<_>>();
                if include_production {
                    let mut facilities = self
                        .facilities
                        .iter()
                        .filter(|(_, _, owner, condition)| {
                            self.swarms.get(owner.0).copied() == Ok(swarm)
                                && condition.is_none_or(SupportCondition::is_operational)
                        })
                        .map(|(entity, transform, ..)| (self.ids.key(entity), transform))
                        .collect::<Vec<_>>();
                    facilities.sort_unstable_by_key(|&(key, _)| key);
                    for (_, transform) in facilities {
                        starts.extend(
                            InteractionRegion::structure(transform)
                                .candidates(transform.translation.truncate())
                                .into_iter()
                                .filter(|point| self.navigation.point_clear(*point)),
                        );
                    }
                }
                starts.into()
            })
            .clone()
    }

    /// Potential production exits also count: demand can exist before its crew does.
    pub(crate) fn crew(
        &self,
        swarm: SwarmId,
        kind: NanobotType,
        destination: InteractionRegion,
        include_production: bool,
    ) -> WorkReachability {
        let starts = self.starts(swarm, kind, include_production);
        if starts.is_empty() {
            return WorkReachability::Pending;
        }
        let mut pending = false;
        for &start in starts.iter() {
            match self.reachability_from(start, destination) {
                WorkReachability::Reachable => return WorkReachability::Reachable,
                WorkReachability::Pending => pending = true,
                WorkReachability::Unreachable => {}
            }
        }
        if pending {
            WorkReachability::Pending
        } else {
            WorkReachability::Unreachable
        }
    }

    pub(crate) fn chain_from(
        &self,
        start: Vec2,
        source: InteractionRegion,
        destination: InteractionRegion,
    ) -> WorkReachability {
        match self
            .navigation
            .query_connectivity(start, RouteGoal::Interaction(source))
        {
            ConnectivityStatus::Pending => WorkReachability::Pending,
            ConnectivityStatus::Unreachable => WorkReachability::Unreachable,
            ConnectivityStatus::Connected { endpoint } => {
                self.reachability_from(endpoint, destination)
            }
        }
    }

    fn haul_chain(
        &self,
        swarm: SwarmId,
        source: InteractionRegion,
        destination: InteractionRegion,
    ) -> WorkReachability {
        let starts = self.starts(swarm, NanobotType::Hauler, true);
        if starts.is_empty() {
            return WorkReachability::Pending;
        }
        let mut pending = false;
        for &start in starts.iter() {
            match self.chain_from(start, source, destination) {
                WorkReachability::Reachable => return WorkReachability::Reachable,
                WorkReachability::Pending => pending = true,
                WorkReachability::Unreachable => {}
            }
        }
        if pending {
            WorkReachability::Pending
        } else {
            WorkReachability::Unreachable
        }
    }

    pub(crate) fn opportunity(
        &self,
        swarm: SwarmId,
        target: OpportunityTarget,
    ) -> WorkReachability {
        let (entity, kind) = match target {
            OpportunityTarget::Gather { deposit, cell } => {
                let Ok((transform, Some(deposit), _)) = self.targets.get(deposit) else {
                    return WorkReachability::Unreachable;
                };
                let preferred =
                    InteractionRegion::deposit(transform, deposit.radius).within_cell(cell);
                let preferred_access = self.crew(swarm, NanobotType::Worker, preferred, true);
                if preferred_access == WorkReachability::Reachable {
                    return preferred_access;
                }
                let mut pending = preferred_access == WorkReachability::Pending;
                for (_, region) in
                    held_gather_regions(&self.grid, &self.held, swarm, *transform, deposit.radius)
                        .filter(|(candidate, _)| *candidate != cell)
                {
                    match self.crew(swarm, NanobotType::Worker, region, true) {
                        WorkReachability::Reachable => return WorkReachability::Reachable,
                        WorkReachability::Pending => pending = true,
                        WorkReachability::Unreachable => {}
                    }
                }
                return if pending {
                    WorkReachability::Pending
                } else {
                    WorkReachability::Unreachable
                };
            }
            OpportunityTarget::PlannedBuild { structure, .. }
            | OpportunityTarget::Maintenance { structure } => (structure, NanobotType::Worker),
            OpportunityTarget::Haul { source, .. } => (source, NanobotType::Hauler),
        };
        let Some(region) = self.region(entity) else {
            return WorkReachability::Unreachable;
        };
        if let OpportunityTarget::Haul { sink, .. } = target {
            let Some(destination) = self.region(sink) else {
                return WorkReachability::Unreachable;
            };
            return self.haul_chain(swarm, region, destination);
        }
        self.crew(swarm, kind, region, true)
    }
}
