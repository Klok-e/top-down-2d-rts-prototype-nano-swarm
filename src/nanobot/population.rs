//! Workload-derived total population demand.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::work_access::{WorkAccess, WorkReachability};
use crate::resources::Stockpile;
use bevy::prelude::*;

use crate::nanobot::DefenderTargets;
use crate::nanobot::{
    ActionableProjection, DefenderUpkeep, GatherQuotas, HaulQuotas, Health, Nanobot, NanobotType,
    OpportunityCategory, OpportunityTarget, RegionalAllocationSet, SwarmId, SwarmMember,
    TerritorySnapshot, defender_upkeep_system, gather_quota_system, haul_quota_system,
    production_facility_pick_target_system, start_defender_target,
};

/// Desired population by swarm and Nanobot Type, derived from discrete useful
/// work capacity.
#[derive(Debug, Default, Resource)]
pub struct PopulationDemand {
    desired: HashMap<(SwarmId, NanobotType), u32>,
}

impl PopulationDemand {
    pub fn desired_for(&self, swarm: SwarmId, kind: NanobotType) -> u32 {
        self.desired
            .get(&(swarm, kind))
            .copied()
            .unwrap_or_default()
    }

    pub fn total_for(&self, swarm: SwarmId) -> u32 {
        NanobotType::ALL
            .iter()
            .map(|kind| self.desired_for(swarm, *kind))
            .sum()
    }

    pub fn has_shortage(&self, swarm: SwarmId, counts: &HashMap<NanobotType, u32>) -> bool {
        NanobotType::ALL.iter().any(|kind| {
            counts.get(kind).copied().unwrap_or_default() < self.desired_for(swarm, *kind)
        })
    }

    /// Return the type production serves next: the greatest shortage relative
    /// to its own demand among Workers and Haulers, and the Defender shortage
    /// only once both are covered. Defender demand is a target the controller
    /// sets and is seldom met, so ranking Defenders with the types that gather
    /// and deliver would leave facilities waiting for minerals.
    pub(crate) fn production_target(
        &self,
        swarm: SwarmId,
        covered: &HashMap<NanobotType, u32>,
    ) -> Option<NanobotType> {
        [
            &[NanobotType::Worker, NanobotType::Hauler][..],
            &[NanobotType::Defender],
        ]
        .into_iter()
        .find_map(|kinds| self.greatest_relative_shortage(swarm, covered, kinds))
    }

    /// The type in `kinds` with the greatest shortage relative to its own
    /// demand. Equal ratios prefer the larger missing count, then the order of
    /// `kinds`.
    fn greatest_relative_shortage(
        &self,
        swarm: SwarmId,
        covered: &HashMap<NanobotType, u32>,
        kinds: &[NanobotType],
    ) -> Option<NanobotType> {
        let mut best: Option<(u32, u32, NanobotType)> = None;
        for &kind in kinds {
            let desired = self.desired_for(swarm, kind);
            let available = covered.get(&kind).copied().unwrap_or_default();
            let missing = desired.saturating_sub(available);
            if missing == 0 {
                continue;
            }
            let is_better = best.is_none_or(|(best_missing, best_desired, _)| {
                let candidate_ratio = missing as u64 * best_desired as u64;
                let best_ratio = best_missing as u64 * desired as u64;
                candidate_ratio > best_ratio
                    || (candidate_ratio == best_ratio && missing > best_missing)
            });
            if is_better {
                best = Some((missing, desired, kind));
            }
        }
        best.map(|(_, _, kind)| kind)
    }

    fn add(&mut self, swarm: SwarmId, kind: NanobotType, slots: u32) {
        *self.desired.entry((swarm, kind)).or_default() += slots;
    }
}

fn seconds_to_ticks(seconds: f32) -> u64 {
    (seconds.max(0.0) * crate::SIMULATION_HZ as f32).round() as u64
}

/// Workers that clear `work_ticks` of construction and Maintenance, split into
/// `items` jobs, within the backlog horizon, counting a walk to each job.
pub fn backlog_workers(work_ticks: u64, items: u32, tuning: &crate::tuning::Tuning) -> u32 {
    let production = &tuning.production;
    let walking = seconds_to_ticks(production.backlog_travel_seconds) * u64::from(items);
    let horizon = seconds_to_ticks(production.backlog_horizon_seconds).max(1);
    (work_ticks + walking).div_ceil(horizon) as u32
}

/// Haulers that deliver `owed` minerals within the backlog horizon. Each
/// delivers one full load per round trip of `round_trip_ticks`, the swarm's
/// mean over its flows, and at least one load per horizon, which is also all
/// it is credited with when the swarm has no flow.
pub fn backlog_haulers(
    owed: u32,
    round_trip_ticks: Option<f32>,
    tuning: &crate::tuning::Tuning,
) -> u32 {
    if owed == 0 {
        return 0;
    }
    let full_load = tuning.logistics.hauler_carry_capacity.max(1) as f32;
    let horizon = seconds_to_ticks(tuning.production.backlog_horizon_seconds) as f32;
    let loads = round_trip_ticks
        .filter(|trip| *trip > 0.0)
        .map_or(1.0, |trip| (horizon / trip).floor().max(1.0));
    (owed as f32 / (full_load * loads)).ceil() as u32
}

/// One swarm's Work Backlog as Population Demand sizes it.
#[derive(Default)]
struct Backlog {
    work_ticks: u64,
    jobs: u32,
    /// Room each Terminal Consumer awaits, and the pickups that could fill it.
    owed: HashMap<Entity, (u32, HashSet<Entity>)>,
    /// Stock at each of those pickups.
    stock: HashMap<Entity, u32>,
    /// The Terminal Consumers among them that are Planned Structures.
    plans: HashSet<Entity>,
}

impl Backlog {
    /// Each Terminal Consumer's room, capped by the stock at its own pickups,
    /// and all of it by the stock at every pickup.
    fn owed_minerals(&self) -> u32 {
        self.owed_minerals_where(|_| true)
    }

    /// The minerals owed to Planned Structures alone.
    fn owed_to_plans(&self) -> u32 {
        self.owed_minerals_where(|terminal| self.plans.contains(&terminal))
    }

    fn owed_minerals_where(&self, wanted: impl Fn(Entity) -> bool) -> u32 {
        let owed = self
            .owed
            .iter()
            .filter(|(terminal, _)| wanted(**terminal))
            .map(|(_, (room, pickups))| {
                (*room).min(pickups.iter().map(|pickup| self.stock[pickup]).sum())
            })
            .sum::<u32>();
        owed.min(self.stock.values().sum())
    }
}

/// Convert actionable work into bounded nanobot slots. Gathering Workers come
/// from the swarm's Gather Quota, which balances income against spending, and
/// Haulers from its Haul Quota. The Work Backlog adds the Workers and Haulers
/// that clear it within the backlog horizon, Haulers only beyond the quota.
/// Defenders come from the swarm's Defender Target and its active Threats.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn population_demand_system(
    tuning: Res<crate::tuning::Tuning>,
    projection: Res<ActionableProjection>,
    territory: Res<TerritorySnapshot>,
    targets: Res<DefenderTargets>,
    upkeep: Res<DefenderUpkeep>,
    bots: Query<(&NanobotType, &SwarmMember, Option<&Health>), With<Nanobot>>,
    mut demand: ResMut<PopulationDemand>,
    access: WorkAccess,
    quotas: Res<GatherQuotas>,
    haul_quotas: Res<HaulQuotas>,
    stockpiles: Query<&Stockpile>,
    structures: Query<&super::Structure>,
    facilities: Query<&super::ProductionFacility>,
    plans: Query<&super::PlannedStructure>,
) {
    demand.desired.clear();
    let mut living_defenders = HashMap::<SwarmId, u32>::new();
    for (kind, member, health) in &bots {
        if *kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0) {
            *living_defenders.entry(member.0).or_default() += 1;
        }
    }
    let mut backlogs = HashMap::<SwarmId, Backlog>::new();
    let live_swarms = territory.swarms().collect::<BTreeSet<_>>();
    for (_, opportunities) in projection.iter_regions() {
        for opportunity in opportunities {
            let owners = opportunity
                .owner
                .map(|owner| vec![owner])
                .unwrap_or_else(|| live_swarms.iter().copied().collect());
            for swarm in owners {
                if opportunity.category == OpportunityCategory::Gather
                    || access.opportunity(swarm, opportunity.target)
                        == WorkReachability::Unreachable
                {
                    continue;
                }
                let backlog = backlogs.entry(swarm).or_default();
                match opportunity.target {
                    // Skipped above: the swarm's Gather Quota sizes gathering.
                    OpportunityTarget::Gather { .. } => {}
                    OpportunityTarget::PlannedBuild { .. } => {
                        backlog.work_ticks += u64::from(opportunity.available_work);
                        backlog.jobs += 1;
                    }
                    OpportunityTarget::Maintenance { structure } => {
                        backlog.work_ticks += structures
                            .get(structure)
                            .map_or(u64::from(tuning.maintenance.work_ticks), |structure| {
                                u64::from(structure.maintenance_work_ticks(&tuning))
                            });
                        backlog.jobs += 1;
                    }
                    // Stockpile-to-stockpile legs only move stored minerals,
                    // so they justify no Haulers beyond the Haul Quota;
                    // counting them turned banked minerals into Hauler
                    // production. Neither does an idle facility's room.
                    OpportunityTarget::Haul { source, sink, .. } => {
                        if stockpiles.contains(sink)
                            || facilities
                                .get(sink)
                                .is_ok_and(|facility| !facility.serves_demand())
                        {
                            continue;
                        }
                        let Ok(pickup) = stockpiles.get(source) else {
                            continue;
                        };
                        backlog.stock.insert(source, pickup.amount);
                        let (_, pickups) = backlog.owed.entry(sink).or_insert_with(|| {
                            let room = facilities
                                .get(sink)
                                .map(|facility| facility.claimable_space(&tuning))
                                .or_else(|_| {
                                    plans
                                        .get(sink)
                                        .map(super::PlannedStructure::minerals_needed)
                                })
                                .unwrap_or(opportunity.available_work);
                            (room, HashSet::new())
                        });
                        pickups.insert(source);
                        if plans.contains(sink) {
                            backlog.plans.insert(sink);
                        }
                    }
                }
            }
        }
    }
    for swarm in live_swarms {
        let backlog = backlogs.remove(&swarm).unwrap_or_default();
        let haul = haul_quotas.economy(swarm);
        let haul_quota = haul.map_or(0, |economy| economy.haul_quota);
        let round_trip = haul.map(|economy| economy.round_trip_ticks);
        let owed_haulers = backlog_haulers(backlog.owed_minerals(), round_trip, &tuning);
        // Minerals owed to facilities from stock above the reserve ask for no
        // more Haulers than the Haul Quota's bound, and one: those Haulers are
        // worth a share of the stock they move. Plans' Build Costs are asked
        // in full.
        let owed_haulers = haul.map_or(owed_haulers, |economy| {
            let plans = backlog_haulers(backlog.owed_to_plans(), round_trip, &tuning);
            owed_haulers.min(plans.max(economy.haul_bound).max(1))
        });
        demand.add(swarm, NanobotType::Hauler, haul_quota.max(owed_haulers));
        let gather_quota = quotas
            .economy(swarm)
            .map_or(0, |economy| economy.gather_quota);
        demand.add(
            swarm,
            NanobotType::Worker,
            gather_quota + backlog_workers(backlog.work_ticks, backlog.jobs, &tuning),
        );
        // The swarm's Defender Target, or its active Threats if more. While
        // upkeep goes unpaid nothing is built for the army: Defenders built
        // now would only be disbanded.
        let wanted = targets
            .get(swarm)
            .unwrap_or(tuning.combat.defender_target_start)
            .max(territory.threat_count(swarm));
        let living = living_defenders.get(&swarm).copied().unwrap_or_default();
        demand.add(
            swarm,
            NanobotType::Defender,
            if upkeep.account(swarm).holds_the_army() {
                wanted.min(living)
            } else {
                wanted
            },
        );
    }
    // Work owned by a swarm missing from the territory snapshot.
    for (swarm, backlog) in backlogs {
        demand.add(
            swarm,
            NanobotType::Hauler,
            backlog_haulers(backlog.owed_minerals(), None, &tuning),
        );
        demand.add(
            swarm,
            NanobotType::Worker,
            backlog_workers(backlog.work_ticks, backlog.jobs, &tuning),
        );
    }
}

pub struct PopulationDemandPlugin;

impl Plugin for PopulationDemandPlugin {
    fn build(&self, app: &mut App) {
        crate::nanobot::SimIdPlugin::ensure(app);
        app.init_resource::<crate::tuning::Tuning>()
            .init_resource::<PopulationDemand>()
            .init_resource::<DefenderTargets>()
            .init_resource::<GatherQuotas>()
            .init_resource::<HaulQuotas>()
            .init_resource::<DefenderUpkeep>()
            .add_observer(start_defender_target)
            .add_systems(
                FixedUpdate,
                (
                    defender_upkeep_system,
                    gather_quota_system,
                    haul_quota_system,
                    population_demand_system,
                )
                    .chain()
                    .after(RegionalAllocationSet::Invalidate)
                    .before(RegionalAllocationSet::Acquire)
                    .before(production_facility_pick_target_system),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demand_for(entries: &[(NanobotType, u32)]) -> PopulationDemand {
        let mut demand = PopulationDemand::default();
        for (kind, desired) in entries {
            demand.desired.insert((SwarmId::PLAYER, *kind), *desired);
        }
        demand
    }

    #[test]
    fn completely_unstaffed_small_role_beats_partially_staffed_large_role() {
        let demand = demand_for(&[(NanobotType::Worker, 10), (NanobotType::Hauler, 2)]);
        let covered = HashMap::from([(NanobotType::Worker, 5), (NanobotType::Hauler, 0)]);

        assert_eq!(
            demand.production_target(SwarmId::PLAYER, &covered),
            Some(NanobotType::Hauler),
        );
    }

    #[test]
    fn worker_and_hauler_shortages_come_before_a_greater_defender_shortage() {
        let demand = demand_for(&[
            (NanobotType::Worker, 6),
            (NanobotType::Hauler, 5),
            (NanobotType::Defender, 300),
        ]);
        let covered = HashMap::from([
            (NanobotType::Worker, 6),
            (NanobotType::Hauler, 4),
            (NanobotType::Defender, 60),
        ]);
        assert_eq!(
            demand.production_target(SwarmId::PLAYER, &covered),
            Some(NanobotType::Hauler),
        );

        let covered = HashMap::from([
            (NanobotType::Worker, 6),
            (NanobotType::Hauler, 7),
            (NanobotType::Defender, 60),
        ]);
        assert_eq!(
            demand.production_target(SwarmId::PLAYER, &covered),
            Some(NanobotType::Defender),
            "Defenders once Workers and Haulers are covered, excess Haulers included",
        );
    }

    #[test]
    fn larger_missing_count_breaks_equal_relative_shortage() {
        let demand = demand_for(&[(NanobotType::Worker, 10), (NanobotType::Hauler, 4)]);
        let covered = HashMap::from([(NanobotType::Worker, 5), (NanobotType::Hauler, 2)]);

        assert_eq!(
            demand.production_target(SwarmId::PLAYER, &covered),
            Some(NanobotType::Worker),
        );
    }

    #[test]
    fn stable_type_order_breaks_an_exact_shortage_tie() {
        let demand = demand_for(&[(NanobotType::Worker, 2), (NanobotType::Hauler, 2)]);

        assert_eq!(
            demand.production_target(SwarmId::PLAYER, &HashMap::new()),
            Some(NanobotType::Worker),
        );
    }

    #[test]
    fn a_backlog_asks_for_the_workers_that_clear_it_within_the_horizon() {
        let tuning = crate::tuning::Tuning::default();
        // Twelve Filaments of 2 s each, plus a 2 s walk to each: 48 s.
        assert_eq!(backlog_workers(12 * 120, 12, &tuning), 1);
        // Fifty of them take 200 s: a Worker takes job after job, so the
        // 60 s horizon asks for four, not twenty.
        assert_eq!(backlog_workers(50 * 120, 50, &tuning), 4);
        // Four Maintenance visits of half a second, plus the walks: 10 s.
        assert_eq!(backlog_workers(4 * 30, 4, &tuning), 1);
        assert_eq!(backlog_workers(0, 0, &tuning), 0);
    }

    #[test]
    fn owed_minerals_ask_for_haulers_by_the_loads_each_fits_into_the_horizon() {
        let mut tuning = crate::tuning::Tuning::default();
        tuning.logistics.hauler_carry_capacity = 10;
        assert_eq!(
            backlog_haulers(12, None, &tuning),
            2,
            "unmeasured: a full load per Hauler"
        );
        // A 20 s round trip fits three loads into the 60 s horizon.
        assert_eq!(backlog_haulers(40, Some(1200.0), &tuning), 2);
        // A trip longer than the horizon still carries one load each.
        assert_eq!(backlog_haulers(40, Some(7200.0), &tuning), 4);
        assert_eq!(backlog_haulers(0, Some(1200.0), &tuning), 0);
    }

    #[test]
    fn covered_and_zero_demand_types_do_not_produce() {
        let demand = demand_for(&[(NanobotType::Worker, 1)]);
        let covered = HashMap::from([(NanobotType::Worker, 1)]);

        assert_eq!(demand.production_target(SwarmId::PLAYER, &covered), None,);
    }
}
