//! Dirty-region projection from authoritative Intent/ECS state.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use super::{ActionableOpportunity, AllocationRegion, OpportunityCategory, OpportunityTarget};
use crate::ZONE_BLOCK_SIZE;
use crate::intent::{IntentGrid, IntentKind};
use crate::nanobot::{
    Charger, HeldGroundRules, OwnerSwarm, PlannedStructure, PowerStation, ProductionFacility,
    Structure, StructureKind, SupportCondition, Swarm, SwarmId, cell_overlaps_circle,
    logistics_leg::{Destination, DestinationRole},
};
use crate::resources::{ResourceDeposit, ResourceKind, SinkUpkeep, Stockpile, StockpileRole};

/// Region-indexed derived work. Callers may invalidate cells/regions without
/// owning projection logic; next projection pass replaces those regions only.
#[derive(Debug, Default, Resource)]
pub struct ActionableProjection {
    by_region: BTreeMap<AllocationRegion, Vec<ActionableOpportunity>>,
    dirty_regions: BTreeSet<AllocationRegion>,
}

impl ActionableProjection {
    pub fn invalidate_cell(&mut self, cell: IVec2) {
        self.invalidate_region(AllocationRegion::for_cell(cell));
    }

    pub fn invalidate_region(&mut self, region: AllocationRegion) {
        self.dirty_regions.insert(region);
    }

    pub fn dirty_region_count(&self) -> usize {
        self.dirty_regions.len()
    }

    pub fn opportunities(&self, region: AllocationRegion) -> &[ActionableOpportunity] {
        self.by_region.get(&region).map_or(&[], Vec::as_slice)
    }

    pub fn iter_regions(
        &self,
    ) -> impl Iterator<Item = (AllocationRegion, &[ActionableOpportunity])> {
        self.by_region
            .iter()
            .map(|(region, opportunities)| (*region, opportunities.as_slice()))
    }

    fn take_dirty_regions(&mut self) -> Vec<AllocationRegion> {
        std::mem::take(&mut self.dirty_regions)
            .into_iter()
            .collect()
    }
}

#[derive(Clone, Copy)]
struct StockpileSnapshot {
    entity: Entity,
    cell: IVec2,
    kind: ResourceKind,
    role: StockpileRole,
    amount: u32,
    free_space: u32,
    owner: Option<SwarmId>,
    accepts_fill: bool,
}

#[derive(Clone, Copy)]
struct SinkSnapshot {
    entity: Entity,
    destination: Destination,
}

/// Consume independent projection dirtiness, include changed ECS work, then
/// replace only affected allocation regions. This system is intentionally not
/// registered by production plugins during foundation phase.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn project_actionable_opportunities_system(
    tuning: Res<crate::tuning::Tuning>,
    mut grid: ResMut<IntentGrid>,
    mut projection: ResMut<ActionableProjection>,
    deposits: Query<(
        Entity,
        Ref<ResourceDeposit>,
        Ref<Transform>,
        Option<Ref<OwnerSwarm>>,
    )>,
    mut removed_deposit_owners: RemovedComponents<OwnerSwarm>,
    planned: Query<(Entity, Ref<PlannedStructure>, Option<&OwnerSwarm>)>,
    structures: Query<(Entity, Ref<Structure>, Ref<Transform>, Option<&OwnerSwarm>)>,
    stockpiles: Query<(
        Entity,
        Ref<Stockpile>,
        Ref<Transform>,
        Option<Ref<StockpileRole>>,
        Option<Ref<OwnerSwarm>>,
        Option<Ref<SupportCondition>>,
        Option<Ref<SinkUpkeep>>,
    )>,
    facilities: Query<(
        Entity,
        Ref<ProductionFacility>,
        Option<Ref<OwnerSwarm>>,
        Option<Ref<SupportCondition>>,
    )>,
    chargers: Query<(
        Entity,
        Ref<Charger>,
        Option<Ref<OwnerSwarm>>,
        Option<Ref<SupportCondition>>,
    )>,
    stations: Query<(
        Entity,
        Ref<PowerStation>,
        Ref<Transform>,
        Option<Ref<OwnerSwarm>>,
        Option<Ref<SupportCondition>>,
    )>,
    swarm_queries: (Query<&SwarmId>, Query<&SwarmId, With<Swarm>>),
    entities: Query<Entity>,
    held: HeldGroundRules,
) {
    let (swarms, facility_swarms) = swarm_queries;
    for cell in grid.drain_projection_dirty() {
        projection.invalidate_cell(cell);
        for (_, deposit, transform, _) in &deposits {
            if cell_overlaps_circle(cell, transform.translation.truncate(), deposit.radius) {
                invalidate_circle_regions(
                    &mut projection,
                    transform.translation.truncate(),
                    deposit.radius,
                );
            }
        }
    }

    let stale_regions = projection
        .iter_regions()
        .filter_map(|(region, opportunities)| {
            opportunities
                .iter()
                .any(|opportunity| match opportunity.target {
                    OpportunityTarget::Gather { deposit, .. } => match deposits.get(deposit) {
                        Err(_) => true,
                        Ok((_, deposit, transform, owner)) => {
                            deposit.is_changed()
                                || transform.is_changed()
                                || owner.as_ref().is_some_and(|owner| owner.is_changed())
                                || deposit.amount == 0
                        }
                    },
                    OpportunityTarget::PlannedBuild { structure, .. } => {
                        planned.get(structure).is_err()
                    }
                    OpportunityTarget::Maintenance { structure } => {
                        structures.get(structure).is_err()
                    }
                    OpportunityTarget::Haul { source, sink, .. } => {
                        entities.get(source).is_err() || entities.get(sink).is_err()
                    }
                })
                .then_some(region)
        })
        .collect::<Vec<_>>();
    for region in stale_regions {
        projection.invalidate_region(region);
    }

    for (_, deposit, transform, owner) in &deposits {
        if deposit.is_changed()
            || transform.is_changed()
            || owner.as_ref().is_some_and(|owner| owner.is_changed())
        {
            invalidate_circle_regions(
                &mut projection,
                transform.translation.truncate(),
                deposit.radius,
            );
        }
    }
    for entity in removed_deposit_owners.read() {
        if let Ok((_, deposit, transform, _)) = deposits.get(entity) {
            invalidate_circle_regions(
                &mut projection,
                transform.translation.truncate(),
                deposit.radius,
            );
        }
    }
    let mut haul_sinks_changed = false;
    for (_, planned, _) in &planned {
        if planned.is_changed() {
            projection.invalidate_cell(planned.cell);
            // Construction ticks do not change what a paid plan can receive.
            haul_sinks_changed |= planned.mineral_cost() > 0 && !planned.construction_started();
        }
    }
    // Held ground decides which deposits are worked and which structures are
    // maintained.
    let held_changed = held.is_changed();
    if held_changed {
        for (_, deposit, transform, _) in &deposits {
            invalidate_circle_regions(
                &mut projection,
                transform.translation.truncate(),
                deposit.radius,
            );
        }
    }
    for (_, structure, transform, ..) in &structures {
        if structure.is_changed()
            || transform.is_changed()
            || held_changed && structure.kind != StructureKind::Filament
        {
            projection.invalidate_cell(crate::nanobot::world_to_cell(
                transform.translation.truncate(),
            ));
        }
    }

    for (_, stockpile, transform, role, owner, condition, upkeep) in &stockpiles {
        if stockpile.is_changed()
            || transform.is_changed()
            || role.as_ref().is_some_and(|role| role.is_changed())
            || owner.as_ref().is_some_and(|owner| owner.is_changed())
            || condition
                .as_ref()
                .is_some_and(|condition| condition.is_changed())
            || upkeep.as_ref().is_some_and(|upkeep| upkeep.is_changed())
        {
            projection.invalidate_cell(crate::nanobot::world_to_cell(
                transform.translation.truncate(),
            ));
            haul_sinks_changed = true;
        }
    }
    haul_sinks_changed |= facilities.iter().any(|(_, facility, owner, condition)| {
        facility.is_changed()
            || owner.as_ref().is_some_and(|owner| owner.is_changed())
            || condition
                .as_ref()
                .is_some_and(|condition| condition.is_changed())
    });
    for (_, charger, owner, condition) in &chargers {
        if charger.is_changed()
            || owner.as_ref().is_some_and(|owner| owner.is_changed())
            || condition
                .as_ref()
                .is_some_and(|condition| condition.is_changed())
        {
            projection.invalidate_cell(charger.cell);
        }
    }
    for (_, station, transform, owner, condition) in &stations {
        if station.is_changed()
            || owner.as_ref().is_some_and(|owner| owner.is_changed())
            || condition
                .as_ref()
                .is_some_and(|condition| condition.is_changed())
        {
            projection.invalidate_cell(crate::nanobot::world_to_cell(
                transform.translation.truncate(),
            ));
            haul_sinks_changed = true;
        }
    }
    if haul_sinks_changed {
        for (_, stockpile, transform, ..) in &stockpiles {
            if stockpile.amount > 0 {
                projection.invalidate_cell(crate::nanobot::world_to_cell(
                    transform.translation.truncate(),
                ));
            }
        }
    }

    let stockpile_snapshots = stockpiles
        .iter()
        .filter_map(
            |(entity, stockpile, transform, role, owner, condition, upkeep)| {
                if condition.is_some_and(|condition| !condition.is_operational()) {
                    return None;
                }
                Some(StockpileSnapshot {
                    entity,
                    cell: crate::nanobot::world_to_cell(transform.translation.truncate()),
                    kind: stockpile.kind,
                    role: role.as_deref().copied().unwrap_or_default(),
                    amount: stockpile.amount,
                    free_space: stockpile.free_space(),
                    owner: resolve_owner(owner.as_deref(), &swarms)?,
                    accepts_fill: SinkUpkeep::paid(upkeep.as_deref()),
                })
            },
        )
        .collect::<Vec<_>>();
    let mut sinks = stockpile_snapshots
        .iter()
        .filter(|stockpile| stockpile.role == StockpileRole::Sink)
        .map(|stockpile| SinkSnapshot {
            entity: stockpile.entity,
            destination: Destination {
                kind: stockpile.kind,
                free_space: stockpile.free_space,
                owner: stockpile.owner,
                role: DestinationRole::Stockpile(stockpile.role),
                accepts_fill: stockpile.accepts_fill,
            },
        })
        .collect::<Vec<_>>();
    sinks.extend(
        facilities
            .iter()
            .filter_map(|(entity, facility, owner, condition)| {
                if condition.is_some_and(|condition| !condition.is_operational()) {
                    return None;
                }
                let owner = owner.as_deref()?;
                let owner = facility_swarms.get(owner.0).ok().copied()?;
                Some(SinkSnapshot {
                    entity,
                    destination: Destination {
                        kind: facility.input_kind,
                        free_space: facility.claimable_space(&tuning),
                        owner: Some(owner),
                        role: DestinationRole::ProductionFacility,
                        accepts_fill: true,
                    },
                })
            }),
    );
    sinks.extend(
        stations
            .iter()
            .filter_map(|(entity, station, _, owner, condition)| {
                if condition.is_some_and(|condition| !condition.is_operational()) {
                    return None;
                }
                Some(SinkSnapshot {
                    entity,
                    destination: Destination {
                        kind: station.kind,
                        free_space: station.free_space(),
                        owner: resolve_owner(owner.as_deref(), &swarms)?,
                        role: DestinationRole::PowerStation,
                        accepts_fill: true,
                    },
                })
            }),
    );
    sinks.extend(
        planned
            .iter()
            .filter(|(_, plan, _)| plan.minerals_needed() > 0)
            .filter_map(|(entity, plan, owner)| {
                Some(SinkSnapshot {
                    entity,
                    destination: Destination {
                        kind: ResourceKind::Minerals,
                        free_space: plan.minerals_needed(),
                        owner: resolve_owner(owner, &swarms)?,
                        role: DestinationRole::PlannedStructure,
                        accepts_fill: true,
                    },
                })
            }),
    );

    let dirty_regions = projection.take_dirty_regions();
    for region in dirty_regions {
        let mut opportunities = Vec::new();
        project_intent_work(region, &grid, &held, &deposits, &swarms, &mut opportunities);
        project_maintenance_work(
            &tuning,
            &held,
            region,
            &structures,
            &facilities,
            &chargers,
            &stockpiles,
            &swarms,
            &facility_swarms,
            &mut opportunities,
        );
        project_planned_work(region, &planned, &swarms, &mut opportunities);
        project_haul_work(region, &stockpile_snapshots, &sinks, &mut opportunities);
        opportunities.sort_by_key(opportunity_sort_key);
        projection.by_region.insert(region, opportunities);
    }
}

#[allow(clippy::type_complexity)]
fn project_intent_work(
    region: AllocationRegion,
    grid: &IntentGrid,
    held: &HeldGroundRules,
    deposits: &Query<(
        Entity,
        Ref<ResourceDeposit>,
        Ref<Transform>,
        Option<Ref<OwnerSwarm>>,
    )>,
    swarms: &Query<&SwarmId>,
    out: &mut Vec<ActionableOpportunity>,
) {
    for (entity, deposit, transform, owner) in deposits.iter() {
        let Some(deposit_owner) = resolve_owner(owner.as_deref(), swarms) else {
            continue;
        };
        if deposit.amount == 0 {
            continue;
        }

        let mut anchors = Vec::<(Option<SwarmId>, IVec2)>::new();
        for (cell, intent) in grid.iter_active_cells().filter(|(cell, intent)| {
            intent.has(IntentKind::Gather)
                && cell_overlaps_circle(*cell, transform.translation.truncate(), deposit.radius)
        }) {
            for swarm in intent.owners(IntentKind::Gather) {
                if deposit_owner.is_some_and(|owner| owner != swarm)
                    || !held.holds_deposit(swarm, transform.translation.truncate())
                {
                    continue;
                }
                let effective_owner = Some(swarm);
                if let Some((_, anchor)) = anchors
                    .iter_mut()
                    .find(|(owner, _)| *owner == effective_owner)
                {
                    if (cell.x, cell.y) < (anchor.x, anchor.y) {
                        *anchor = cell;
                    }
                } else {
                    anchors.push((effective_owner, cell));
                }
            }
        }

        anchors.sort_by_key(|(owner, _)| owner.map_or((false, 0), |owner| (true, owner.0)));

        for (owner, cell) in anchors {
            if AllocationRegion::for_cell(cell) == region {
                out.push(ActionableOpportunity {
                    region,
                    category: OpportunityCategory::Gather,
                    target: OpportunityTarget::Gather {
                        deposit: entity,
                        cell,
                    },
                    cell,
                    owner,
                    available_work: deposit.amount,
                });
            }
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn project_maintenance_work(
    tuning: &crate::tuning::Tuning,
    held: &HeldGroundRules,
    region: AllocationRegion,
    structures: &Query<(Entity, Ref<Structure>, Ref<Transform>, Option<&OwnerSwarm>)>,
    facilities: &Query<(
        Entity,
        Ref<ProductionFacility>,
        Option<Ref<OwnerSwarm>>,
        Option<Ref<SupportCondition>>,
    )>,
    chargers: &Query<(
        Entity,
        Ref<Charger>,
        Option<Ref<OwnerSwarm>>,
        Option<Ref<SupportCondition>>,
    )>,
    stockpiles: &Query<(
        Entity,
        Ref<Stockpile>,
        Ref<Transform>,
        Option<Ref<StockpileRole>>,
        Option<Ref<OwnerSwarm>>,
        Option<Ref<SupportCondition>>,
        Option<Ref<SinkUpkeep>>,
    )>,
    swarms: &Query<&SwarmId>,
    facility_swarms: &Query<&SwarmId, With<Swarm>>,
    out: &mut Vec<ActionableOpportunity>,
) {
    for (entity, structure, transform, owner) in structures.iter() {
        if !structure.needs_maintenance(tuning) {
            continue;
        }
        // A Sink that repays its Maintenance for no facility is left to decay.
        if stockpiles
            .get(entity)
            .is_ok_and(|(.., upkeep)| !SinkUpkeep::paid(upkeep.as_deref()))
        {
            continue;
        }
        if let Ok((_, charger, charger_owner, condition)) = chargers.get(entity)
            && !charger_requests_maintenance(
                &charger,
                charger_owner.as_deref(),
                condition.as_deref(),
                swarms,
            )
        {
            continue;
        }
        let cell = crate::nanobot::world_to_cell(transform.translation.truncate());
        if AllocationRegion::for_cell(cell) != region {
            continue;
        }
        let owner = if facilities.get(entity).is_ok() {
            let Some(owner) = owner else {
                continue;
            };
            let Ok(owner) = facility_swarms.get(owner.0).copied() else {
                continue;
            };
            Some(owner)
        } else {
            let Some(owner) = resolve_owner(owner, swarms) else {
                continue;
            };
            owner
        };
        if let Some(swarm) = owner
            && !held.allows_maintenance(structure.kind, &transform, swarm)
        {
            continue;
        }
        out.push(ActionableOpportunity {
            region,
            category: OpportunityCategory::Maintenance,
            target: OpportunityTarget::Maintenance { structure: entity },
            cell,
            owner,
            available_work: 1,
        });
    }
}

/// A standing Charger on its owner's Build paint asks for Maintenance while a
/// friendly Defender stands within its radius, powered or not: power planning
/// reconnects it.
fn charger_requests_maintenance(
    charger: &Charger,
    owner: Option<&OwnerSwarm>,
    condition: Option<&SupportCondition>,
    swarms: &Query<&SwarmId>,
) -> bool {
    owner.is_some_and(|owner| swarms.contains(owner.0))
        && charger.defender_in_radius
        && condition.is_some_and(SupportCondition::is_operational)
}

fn project_planned_work(
    region: AllocationRegion,
    planned: &Query<(Entity, Ref<PlannedStructure>, Option<&OwnerSwarm>)>,
    swarms: &Query<&SwarmId>,
    out: &mut Vec<ActionableOpportunity>,
) {
    for (entity, planned, owner) in planned.iter() {
        if AllocationRegion::for_cell(planned.cell) != region || planned.available_work() == 0 {
            continue;
        }
        let Some(owner) = resolve_owner(owner, swarms) else {
            continue;
        };
        out.push(ActionableOpportunity {
            region,
            category: OpportunityCategory::PlannedBuild,
            target: OpportunityTarget::PlannedBuild {
                structure: entity,
                kind: planned.kind,
            },
            cell: planned.cell,
            owner,
            available_work: planned.available_work(),
        });
    }
}

fn project_haul_work(
    region: AllocationRegion,
    stockpiles: &[StockpileSnapshot],
    sinks: &[SinkSnapshot],
    out: &mut Vec<ActionableOpportunity>,
) {
    for source in stockpiles {
        if AllocationRegion::for_cell(source.cell) != region || source.amount == 0 {
            continue;
        }
        for sink in sinks {
            let available_work = sink.destination.projected_amount(
                source.owner,
                source.kind,
                source.role,
                source.amount,
            );
            if source.entity == sink.entity || available_work == 0 {
                continue;
            }
            out.push(ActionableOpportunity {
                region,
                category: OpportunityCategory::Haul,
                target: OpportunityTarget::Haul {
                    source: source.entity,
                    sink: sink.entity,
                    kind: source.kind,
                },
                cell: source.cell,
                owner: source.owner,
                available_work,
            });
        }
    }
}

fn invalidate_circle_regions(projection: &mut ActionableProjection, center: Vec2, radius: f32) {
    let radius = radius.max(0.0);
    let lower = center - Vec2::splat(radius);
    let mut min = crate::nanobot::world_to_cell(lower);
    if (lower.x / ZONE_BLOCK_SIZE).fract() == 0.0 {
        min.x -= 1;
    }
    if (lower.y / ZONE_BLOCK_SIZE).fract() == 0.0 {
        min.y -= 1;
    }
    let max = crate::nanobot::world_to_cell(center + Vec2::splat(radius));
    for y in min.y..=max.y {
        for x in min.x..=max.x {
            projection.invalidate_cell(IVec2::new(x, y));
        }
    }
}

fn resolve_owner(owner: Option<&OwnerSwarm>, swarms: &Query<&SwarmId>) -> Option<Option<SwarmId>> {
    match owner {
        None => Some(None),
        Some(owner) => swarms.get(owner.0).ok().copied().map(Some),
    }
}

fn opportunity_sort_key(opportunity: &ActionableOpportunity) -> (u8, u8, u64, u64, i32, i32) {
    let category = match opportunity.category {
        OpportunityCategory::PlannedBuild => 0,
        OpportunityCategory::Maintenance => 1,
        OpportunityCategory::Gather => 2,
        OpportunityCategory::Haul => 3,
    };
    let (target_kind, first, second) = match opportunity.target {
        OpportunityTarget::Gather { deposit, .. } => (0, deposit.to_bits(), 0),
        OpportunityTarget::PlannedBuild { structure, .. } => (1, structure.to_bits(), 0),
        OpportunityTarget::Maintenance { structure } => (2, structure.to_bits(), 0),
        OpportunityTarget::Haul { source, sink, .. } => (3, source.to_bits(), sink.to_bits()),
    };
    (
        category,
        target_kind,
        first,
        second,
        opportunity.cell.y,
        opportunity.cell.x,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_invalidation_includes_cells_touching_exact_lower_boundary() {
        let mut projection = ActionableProjection::default();
        let center = Vec2::new(9.0 * ZONE_BLOCK_SIZE, 0.5 * ZONE_BLOCK_SIZE);

        invalidate_circle_regions(&mut projection, center, ZONE_BLOCK_SIZE);

        assert!(
            projection
                .dirty_regions
                .contains(&AllocationRegion::for_cell(IVec2::new(7, 0)))
        );
    }
}
