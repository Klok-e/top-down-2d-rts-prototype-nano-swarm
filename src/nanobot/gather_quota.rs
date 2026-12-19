//! Gather Quota: the Workers a swarm assigns to gathering so its income covers
//! its Spending Capacity and refills its Reserve Target.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bevy::prelude::*;

use super::work_access::{WorkAccess, WorkReachability};
use crate::nanobot::{
    ActionableProjection, Cargo, DefenderTargets, DirectMovementComponent, ExtractProgress,
    GatherAssignment, Health, HeldGround, Nanobot, NanobotType, OpportunityTarget, OwnerSwarm,
    PlannedKind, PlannedStructure, ProductionFacility, ReturningToStockpile, SupportCondition,
    Swarm, SwarmId, SwarmMember, TerritorySnapshot,
};
use crate::resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile, StockpileRole};
use crate::tuning::Tuning;

const TICKS_PER_SECOND: u64 = crate::SIMULATION_HZ as u64;
/// Trailing window for the measured gather rate. Long enough to span several
/// Worker trips, so one delivery does not swing the quota.
const RATE_WINDOW_TICKS: u64 = 20 * TICKS_PER_SECOND;

/// Why a swarm's gathering is stopped by its Gather Quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatherStop {
    /// Nothing to spend and the Source Stockpiles are full.
    StorageFull,
    /// No deposit on the swarm's held ground to gather from.
    NoDeposit,
    /// The quota asks for gatherers and none gathers: every Worker is on wire
    /// or maintenance. Reported once that has lasted [`STALL_TICKS`].
    NoFreeWorker,
}

/// How long the quota may ask for gatherers while none gathers before that is
/// reported: gathering starts and restarts take a few seconds.
pub const STALL_TICKS: u32 = 5 * TICKS_PER_SECOND as u32;

/// One swarm's mineral economy as the Gather Quota sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SwarmEconomy {
    /// Minerals per second the swarm would spend at the full rate of its
    /// operational facilities serving demand, plus its Defenders' upkeep.
    pub spending_capacity: f32,
    /// The part of `spending_capacity` that is Defender upkeep.
    pub upkeep: f32,
    /// Minerals per second the swarm's ground can yield: see
    /// [`income_capacity`].
    pub income_capacity: f32,
    pub reserve_target: u32,
    /// Minerals in the swarm's operational Source and Sink Stockpiles, each
    /// counted by how soon it could reach a consumer: see
    /// [`reserve_weight`].
    pub reserve_stock: u32,
    /// Minerals one gathering Worker brings in per second while not waiting
    /// for Source Stockpile room.
    pub gather_rate: f32,
    /// Workers gathering now: travelling to, working at, or returning from a deposit.
    pub gathering_workers: u32,
    pub gather_quota: u32,
    /// Why the quota is zero, when it is.
    pub gather_stop: Option<GatherStop>,
    /// Income per second that Workers in the free Work Positions of the
    /// swarm's Gather-painted deposits could add, as far as the room in the
    /// Source Stockpiles beside them allows. A deposit that turned one of the
    /// swarm's Workers away within the rate window has no free Work Position.
    pub income_headroom: f32,
    pub(super) has_free_work_positions: bool,
}

/// Per-swarm Gather Quotas, recomputed every fixed tick.
#[derive(Debug, Default, Resource)]
pub struct GatherQuotas {
    tick: u64,
    swarms: BTreeMap<SwarmId, SwarmEconomy>,
    rates: BTreeMap<SwarmId, GatherRateHistory>,
    /// The part of [`SwarmEconomy::income_headroom`] each Source Stockpile's
    /// room takes.
    income_headroom: BTreeMap<Entity, f32>,
    /// The tick each deposit last turned one of a swarm's Workers away.
    turned_away: BTreeMap<(SwarmId, Entity), u64>,
    /// The turn-away it was read at, and the Workers occupying a position at
    /// the deposit then: the positions its ring really has, while the
    /// turn-away stays in the rate window.
    ring_size: BTreeMap<(SwarmId, Entity), (u64, u32)>,
    /// Consecutive ticks each swarm's quota asked for gatherers and none
    /// gathered while it had Workers.
    stalled: BTreeMap<SwarmId, u32>,
}

impl GatherQuotas {
    pub fn economy(&self, swarm: SwarmId) -> Option<SwarmEconomy> {
        self.swarms.get(&swarm).copied()
    }

    /// Records that `deposit` had no open Work Position for one of `swarm`'s
    /// Workers.
    pub fn record_turned_away(&mut self, swarm: SwarmId, deposit: Entity) {
        self.turned_away.insert((swarm, deposit), self.tick);
    }

    /// The state that outlives a tick besides what names a deposit: its clock, the
    /// rate windows and the stalls, for the simulation checksum.
    pub(crate) fn clocks(&self) -> impl std::fmt::Debug + '_ {
        (self.tick, &self.swarms, &self.rates, &self.stalled)
    }

    /// Each deposit that turned a swarm's Workers away: when, and the positions read
    /// at that time.
    pub(crate) fn turn_aways(
        &self,
    ) -> impl Iterator<Item = (SwarmId, Entity, u64, Option<(u64, u32)>)> + '_ {
        self.turned_away.iter().map(|(&(swarm, deposit), &tick)| {
            let ring = self.ring_size.get(&(swarm, deposit)).copied();
            (swarm, deposit, tick, ring)
        })
    }

    /// Income per second free Work Positions could bring to `stockpile`.
    pub fn income_headroom_at(&self, stockpile: Entity) -> f32 {
        self.income_headroom
            .get(&stockpile)
            .copied()
            .unwrap_or_default()
    }

    pub fn iter(&self) -> impl Iterator<Item = (SwarmId, SwarmEconomy)> + '_ {
        self.swarms
            .iter()
            .map(|(swarm, economy)| (*swarm, *economy))
    }
}

/// Minerals extracted per gatherer-second over a trailing window. Dividing by
/// gatherer-time rather than the current count keeps the rate steady while
/// gatherers join or leave.
#[derive(Debug, Default)]
struct GatherRateHistory {
    gatherer_ticks: u64,
    samples: VecDeque<RateSample>,
}

#[derive(Debug, Clone, Copy)]
struct RateSample {
    tick: u64,
    extracted: u64,
    gatherer_ticks: u64,
}

impl GatherRateHistory {
    fn record(&mut self, tick: u64, extracted: u64, gatherers: u32) -> Option<f32> {
        if self
            .samples
            .back()
            .is_some_and(|sample| extracted < sample.extracted)
        {
            *self = Self::default();
        }
        self.gatherer_ticks += u64::from(gatherers);
        if self
            .samples
            .back()
            .is_none_or(|sample| tick.saturating_sub(sample.tick) >= TICKS_PER_SECOND)
        {
            self.samples.push_back(RateSample {
                tick,
                extracted,
                gatherer_ticks: self.gatherer_ticks,
            });
        }
        while self.samples.len() > 1
            && tick.saturating_sub(self.samples[1].tick) >= RATE_WINDOW_TICKS
        {
            self.samples.pop_front();
        }
        let start = *self.samples.front()?;
        let gatherer_ticks = self.gatherer_ticks - start.gatherer_ticks;
        let minerals = extracted - start.extracted;
        (tick.saturating_sub(start.tick) >= RATE_WINDOW_TICKS && gatherer_ticks > 0 && minerals > 0)
            .then_some(minerals as f32 * TICKS_PER_SECOND as f32 / gatherer_ticks.max(1) as f32)
    }
}

/// Minerals per second one Worker delivers from a deposit of `deposit_radius`
/// at shipped tuning: a load of `worker_carry_capacity` is extracted a pulse
/// at a time, `material_work_ticks` a pulse, and carried to a Source Stockpile
/// and back. The walk is estimated as the deposit's radius plus half the
/// drop-off radius (`source_proximity_radius`, how far from the deposit a
/// Source may stand) each way, at `bot_speed` a tick, the estimate
/// [`crate::nanobot::estimated_lead_ticks`] makes for a Hauler's pickup.
pub fn gatherer_yield(tuning: &Tuning, deposit_radius: f32) -> f32 {
    let logistics = &tuning.logistics;
    let carry = logistics.worker_carry_capacity.max(1);
    let extracting = (carry.div_ceil(logistics.worker_extract_per_pulse.max(1))
        * logistics.material_work_ticks) as f32;
    let walk = deposit_radius + logistics.source_proximity_radius / 2.0;
    let cycle = extracting + 2.0 * walk / logistics.bot_speed.max(0.01);
    carry as f32 * TICKS_PER_SECOND as f32 / cycle.max(1.0)
}

/// Minerals per second `swarm`'s ground can yield: for each Resource Deposit
/// with minerals left in a live Held Cell of the swarm, a full ring of
/// Workers (`deposit_work_positions`) each delivering [`gatherer_yield`]. What
/// the ground can give, not what the swarm now gathers: income follows
/// spending, so a swarm that spends little gathers little.
pub fn income_capacity<'a>(
    swarm: SwarmId,
    deposits: impl IntoIterator<Item = (&'a ResourceDeposit, &'a Transform)>,
    ground: &HeldGround,
    tuning: &Tuning,
) -> f32 {
    deposits
        .into_iter()
        .filter(|(deposit, _)| deposit.kind == ResourceKind::Minerals && deposit.amount > 0)
        .filter(|(_, transform)| {
            ground
                .cell(super::world_to_cell(transform.translation.truncate()))
                .is_some_and(|held| held.holder == swarm && !held.cut_off)
        })
        .map(|(deposit, _)| {
            tuning.logistics.deposit_work_positions as f32 * gatherer_yield(tuning, deposit.radius)
        })
        .sum()
}

/// Minerals per second a swarm would spend with `producing_facilities` running
/// continuously.
pub fn spending_capacity(
    producing_types: impl IntoIterator<Item = NanobotType>,
    tuning: &Tuning,
) -> f32 {
    let hz = crate::SIMULATION_HZ as f32;
    let production = &tuning.production;
    producing_types
        .into_iter()
        .map(|kind| {
            let per_bot = production.cycle_cost(kind) as f32;
            per_bot * hz / production.cycle_ticks(kind).max(1) as f32
        })
        .sum::<f32>()
}

/// Share of a stockpile's minerals that counts toward Reserve stock: all of it
/// when a delivery from it to the nearest consumer fits within
/// `reserve_seconds`, otherwise `reserve_seconds` over that delivery's time.
/// Stock with no consumer to reach counts for nothing.
pub fn reserve_weight(tuning: &Tuning, consumer_distance: Option<f32>) -> f32 {
    let Some(distance) = consumer_distance else {
        return 0.0;
    };
    let lead_seconds = crate::nanobot::estimated_lead_ticks(&tuning.logistics, distance)
        / crate::SIMULATION_HZ as f32;
    let horizon = tuning.production.reserve_seconds.max(1.0);
    if lead_seconds <= horizon {
        1.0
    } else {
        horizon / lead_seconds
    }
}

pub fn reserve_target(spending_capacity: f32, reserve_seconds: f32) -> u32 {
    (spending_capacity * reserve_seconds.max(0.0)).round() as u32
}

/// Workers needed for income to match spending and close the gap to a
/// `reserve_seconds` Reserve Target over `backlog_seconds`, kept between
/// `floor` and `ceiling`.
pub fn gather_quota(
    spending_capacity: f32,
    stock: u32,
    reserve_seconds: f32,
    backlog_seconds: f32,
    gather_rate: f32,
    floor: u32,
    ceiling: u32,
) -> u32 {
    let target = reserve_target(spending_capacity, reserve_seconds);
    let gap = (target as f32 - stock as f32) / backlog_seconds.max(1.0);
    let needed = spending_capacity + gap;
    let wanted = if needed <= 0.0 {
        0
    } else if gather_rate > 0.0 {
        (needed / gather_rate).ceil().min(u32::MAX as f32) as u32
    } else {
        u32::MAX
    };
    wanted.clamp(floor, ceiling.max(floor))
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn gather_quota_system(
    tuning: Res<Tuning>,
    projection: Res<ActionableProjection>,
    territory: Res<TerritorySnapshot>,
    access: WorkAccess,
    ledger: Option<Res<ResourceLedger>>,
    mut quotas: ResMut<GatherQuotas>,
    deposits: Query<(&ResourceDeposit, &Transform)>,
    swarm_ids: Query<&SwarmId, With<Swarm>>,
    defender_targets: Option<Res<DefenderTargets>>,
    ground: Option<Res<HeldGround>>,
    plans: Query<(&PlannedStructure, &OwnerSwarm)>,
    bots: Query<
        (
            &NanobotType,
            &SwarmMember,
            Option<&Health>,
            Option<&GatherAssignment>,
            Has<ReturningToStockpile>,
            Has<Cargo>,
            Has<ExtractProgress>,
            Has<DirectMovementComponent>,
        ),
        With<Nanobot>,
    >,
    structures: Query<
        (
            Entity,
            &OwnerSwarm,
            &Transform,
            Option<&SupportCondition>,
            Option<&ProductionFacility>,
            Option<&Stockpile>,
            Option<&StockpileRole>,
        ),
        (
            Without<PlannedStructure>,
            Or<(With<ProductionFacility>, With<Stockpile>)>,
        ),
    >,
    ids: Res<super::SimIds>,
) {
    quotas.tick += 1;
    let tick = quotas.tick;
    let live_swarms = territory.swarms().collect::<Vec<_>>();

    let mut gather_deposits = BTreeMap::<SwarmId, BTreeSet<Entity>>::new();
    for (_, opportunities) in projection.iter_regions() {
        for opportunity in opportunities {
            let OpportunityTarget::Gather { deposit, .. } = opportunity.target else {
                continue;
            };
            if !deposits.contains(deposit) {
                continue;
            }
            let owners = opportunity
                .owner
                .map_or_else(|| live_swarms.clone(), |owner| vec![owner]);
            for swarm in owners {
                if access.opportunity(swarm, opportunity.target) == WorkReachability::Unreachable {
                    continue;
                }
                gather_deposits.entry(swarm).or_default().insert(deposit);
            }
        }
    }

    let mut gathering = BTreeMap::<SwarmId, u32>::new();
    // Gatherers moving, extracting, or returning. One waiting at its deposit
    // for Source Stockpile room holds its quota slot but brings nothing in,
    // so counting it would read a full Source as slow Workers and raise the
    // quota exactly when more gatherers cannot help.
    let mut productive = BTreeMap::<SwarmId, u32>::new();
    // Workers holding each deposit's Work Positions.
    let mut assigned = BTreeMap::<Entity, u32>::new();
    // Workers at each deposit that hold a position: not still on their way.
    let mut occupying = BTreeMap::<Entity, u32>::new();
    let mut defenders = BTreeMap::<SwarmId, u32>::new();
    let mut workers = BTreeMap::<SwarmId, u32>::new();
    for (kind, member, health, gather, returning, loaded, extracting, moving) in &bots {
        if *kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0) {
            *defenders.entry(member.0).or_default() += 1;
        }
        if *kind == NanobotType::Worker {
            *workers.entry(member.0).or_default() += 1;
        }
        if *kind == NanobotType::Worker
            && let Some(gather) = gather
        {
            *assigned.entry(gather.deposit).or_default() += 1;
            if extracting || returning || !moving {
                *occupying.entry(gather.deposit).or_default() += 1;
            }
        }
        match kind {
            // A Worker's cargo only ever comes from a deposit; one holding it
            // between destinations is still on its gather trip.
            NanobotType::Worker if gather.is_some() || returning || loaded => {
                *gathering.entry(member.0).or_default() += 1;
                if returning || extracting || moving {
                    *productive.entry(member.0).or_default() += 1;
                }
            }
            _ => {}
        }
    }

    let operational = structures
        .iter()
        .filter(|(_, _, _, condition, ..)| {
            condition.is_none_or(|condition| condition.is_operational())
        })
        .filter_map(|(entity, owner, transform, _, facility, stockpile, role)| {
            let swarm = swarm_ids.get(owner.0).copied().ok()?;
            Some((
                entity,
                swarm,
                transform.translation.truncate(),
                facility,
                stockpile,
                role,
            ))
        })
        .collect::<Vec<_>>();
    // Every sum and every greedy fill below takes the structures in the same order.
    let mut operational = operational;
    operational.sort_by_key(|&(entity, ..)| ids.key(entity));
    // Where each swarm spends minerals: its facilities.
    let mut consumers = BTreeMap::<SwarmId, Vec<Vec2>>::new();
    let mut facility_spending = BTreeMap::<SwarmId, f32>::new();
    let planned_facilities = plans
        .iter()
        .filter_map(|(plan, owner)| {
            (plan.kind == PlannedKind::ProductionFacility)
                .then(|| swarm_ids.get(owner.0).ok().copied())
                .flatten()
        })
        .collect::<BTreeSet<_>>();
    for &(_, swarm, position, facility, _, _) in &operational {
        if facility.is_some() {
            consumers.entry(swarm).or_default().push(position);
        }
        if let Some(kind) = facility.and_then(ProductionFacility::production_type) {
            *facility_spending.entry(swarm).or_default() += spending_capacity([kind], &tuning);
        }
    }
    let carry = tuning.logistics.worker_carry_capacity.max(1);
    let mut weighted_stock = BTreeMap::<SwarmId, f32>::new();
    let mut source_room = BTreeMap::<SwarmId, u32>::new();
    // Source Stockpiles beside gathered deposits, by swarm.
    let mut gathering_sources = BTreeMap::<SwarmId, u32>::new();
    // The Source Stockpiles beside each gathered deposit, and the full loads
    // each of them can still take.
    let mut deposit_sources = BTreeMap::<(SwarmId, Entity), BTreeSet<Entity>>::new();
    let mut source_loads = BTreeMap::<Entity, u32>::new();
    // How many gathered deposits each Source Stockpile is beside.
    let mut shared_by = BTreeMap::<Entity, u32>::new();
    for &(entity, swarm, position, _, stockpile, role, ..) in &operational {
        let Some(stockpile) =
            stockpile.filter(|stockpile| stockpile.kind == ResourceKind::Minerals)
        else {
            continue;
        };
        let consumer_distance = consumers.get(&swarm).and_then(|consumers| {
            consumers
                .iter()
                .map(|consumer| consumer.distance(position))
                .min_by(f32::total_cmp)
        });
        *weighted_stock.entry(swarm).or_default() +=
            stockpile.amount as f32 * reserve_weight(&tuning, consumer_distance);
        if role == Some(&StockpileRole::Sink) {
            continue;
        }
        // Gatherers drop off only at Sources beside their deposit, so room
        // elsewhere cannot take their loads.
        let mut serves_gathering = false;
        for deposit in gather_deposits.get(&swarm).into_iter().flatten() {
            let beside = deposits.get(*deposit).is_ok_and(|(state, transform)| {
                super::gather::DropOffArea::for_deposit(
                    transform.translation.truncate(),
                    state.radius,
                    &tuning,
                )
                .contains(position)
            });
            if beside {
                serves_gathering = true;
                deposit_sources
                    .entry((swarm, *deposit))
                    .or_default()
                    .insert(entity);
                *shared_by.entry(entity).or_default() += 1;
            }
        }
        if serves_gathering {
            *gathering_sources.entry(swarm).or_default() += 1;
            let room = source_room.entry(swarm).or_default();
            *room = room.saturating_add(stockpile.free_space());
            source_loads.insert(entity, stockpile.free_space().div_ceil(carry));
        }
    }

    let capacities = live_swarms
        .iter()
        .filter_map(|&swarm| {
            let capacity = income_capacity(swarm, deposits.iter(), ground.as_deref()?, &tuning);
            Some((swarm, capacity))
        })
        .collect::<BTreeMap<_, _>>();
    let reserve_seconds = tuning.production.reserve_seconds;
    let GatherQuotas {
        swarms,
        rates,
        income_headroom,
        turned_away,
        ring_size,
        stalled,
        ..
    } = &mut *quotas;
    swarms.clear();
    income_headroom.clear();
    turned_away.retain(|_, then| tick.saturating_sub(*then) < RATE_WINDOW_TICKS);
    ring_size.retain(|key, _| turned_away.contains_key(key));
    for (&(swarm, deposit), &stamp) in turned_away.iter() {
        // Each turn-away reads the ring again: Workers still on their way
        // are turned away themselves and do not count.
        if ring_size
            .get(&(swarm, deposit))
            .is_none_or(|(read, _)| *read != stamp)
        {
            let held = occupying.get(&deposit).copied().unwrap_or_default();
            ring_size.insert((swarm, deposit), (stamp, held));
        }
    }
    rates.retain(|swarm, _| live_swarms.contains(swarm));
    stalled.retain(|swarm, _| live_swarms.contains(swarm));
    for swarm in live_swarms {
        let gathering_workers = gathering.get(&swarm).copied().unwrap_or_default();
        let extracted = ledger
            .as_ref()
            .map_or(0, |ledger| ledger.extracted_minerals_for(swarm));
        let gather_rate = rates
            .entry(swarm)
            .or_default()
            .record(
                tick,
                extracted,
                productive.get(&swarm).copied().unwrap_or_default(),
            )
            .unwrap_or(tuning.production.gather_rate_fallback);
        // Upkeep is spending like a facility's: Workers gather for it and the
        // reserve holds seconds of it.
        let upkeep =
            super::upkeep_per_second(defenders.get(&swarm).copied().unwrap_or_default(), &tuning);
        let spending = facility_spending.remove(&swarm).unwrap_or_default() + upkeep;
        let reserve_stock = weighted_stock
            .get(&swarm)
            .copied()
            .unwrap_or_default()
            .round() as u32;
        let deposits = gather_deposits.remove(&swarm).unwrap_or_default();
        let floor = deposits.len() as u32;
        let defender_shortage = defender_targets
            .as_ref()
            .and_then(|targets| targets.get(swarm))
            .is_some_and(|target| target > defenders.get(&swarm).copied().unwrap_or_default());
        // Gatherers beyond the full loads Source Stockpiles can still take
        // only split that room into smaller loads.
        let loads = source_room
            .get(&swarm)
            .copied()
            .unwrap_or_default()
            .div_ceil(carry);
        // Each free Work Position takes one full load of room at a Source
        // beside its deposit, and a Source beside several deposits shares its
        // room among them. Deposits with the fewest Sources fill first, each
        // from the Sources beside the fewest deposits, so shared room goes
        // where nothing else can take the loads. A deposit that just turned
        // a Worker away showed its ring has fewer positions than it counts.
        let mut swarm_headroom = 0.0;
        let slots = tuning.logistics.deposit_work_positions;
        // A deposit that turned a Worker away has as many positions as it held
        // then, so a gatherer that leaves frees its own.
        let free_work_positions = |deposit: Entity| {
            let positions = ring_size
                .get(&(swarm, deposit))
                .map_or(slots, |(_, held)| *held);
            positions.saturating_sub(assigned.get(&deposit).copied().unwrap_or_default())
        };
        let has_free_work_positions = deposits
            .iter()
            .any(|&deposit| free_work_positions(deposit) > 0);
        let mut filling = deposits
            .iter()
            .filter_map(|deposit| {
                let sources = deposit_sources.get(&(swarm, *deposit))?;
                Some((sources.len(), *deposit, sources))
            })
            .collect::<Vec<_>>();
        filling.sort_unstable_by_key(|&(count, deposit, ..)| (count, ids.key(deposit)));
        for (_, deposit, sources) in filling {
            let mut free = free_work_positions(deposit);
            let mut sources = sources.iter().copied().collect::<Vec<_>>();
            sources
                .sort_unstable_by_key(|source| (shared_by.get(source).copied(), ids.key(*source)));
            for source in &sources {
                let Some(loads) = source_loads.get_mut(source) else {
                    continue;
                };
                let workers = free.min(*loads);
                *loads -= workers;
                free -= workers;
                let income = workers as f32 * gather_rate;
                swarm_headroom += income;
                *income_headroom.entry(*source).or_default() += income;
            }
        }
        // Nothing to spend: gathering goes on until the Source Stockpiles
        // beside the gathered deposits are full, and then stops, so the bank
        // is the storage built while spending and no Source is built for
        // minerals with no use.
        // With no Source beside a gathered deposit the floor remains: the
        // swarm builds its first.
        let storage_full = gathering_sources.contains_key(&swarm)
            && source_room.get(&swarm).copied().unwrap_or_default() == 0;
        let ceiling = floor.saturating_mul(slots).min(floor.saturating_add(loads));
        let storage_full_and_idle = spending == 0.0
            && reserve_stock > 0
            && !planned_facilities.contains(&swarm)
            && !defender_shortage
            && storage_full;
        let gather_quota = gather_quota(
            spending,
            reserve_stock,
            reserve_seconds,
            tuning.production.backlog_horizon_seconds,
            gather_rate,
            if storage_full_and_idle { 0 } else { floor },
            ceiling,
        );
        let stall = stalled.entry(swarm).or_default();
        *stall = if gather_quota > 0
            && gathering_workers == 0
            && workers.get(&swarm).copied().unwrap_or_default() > 0
        {
            stall.saturating_add(1)
        } else {
            0
        };
        let gather_stop = if gather_quota > 0 {
            (*stall >= STALL_TICKS).then_some(GatherStop::NoFreeWorker)
        } else if floor == 0 {
            Some(GatherStop::NoDeposit)
        } else {
            storage_full_and_idle.then_some(GatherStop::StorageFull)
        };
        swarms.insert(
            swarm,
            SwarmEconomy {
                spending_capacity: spending,
                upkeep,
                income_capacity: capacities.get(&swarm).copied().unwrap_or_default(),
                reserve_target: reserve_target(spending, reserve_seconds),
                reserve_stock,
                gather_rate,
                gathering_workers,
                gather_quota,
                gather_stop,
                income_headroom: swarm_headroom,
                has_free_work_positions,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_covers_spending_and_closes_the_reserve_gap_over_the_backlog_horizon() {
        // 2/s spending, 10 s reserve: target 20, stock 0. Closing the gap
        // over 10 s needs 2 + 2 = 4/s; over 20 s, 2 + 1 = 3/s.
        assert_eq!(gather_quota(2.0, 0, 10.0, 10.0, 0.5, 1, 100), 8);
        assert_eq!(gather_quota(2.0, 0, 10.0, 20.0, 0.5, 1, 100), 6);
        // At the target only spending remains.
        assert_eq!(gather_quota(2.0, 20, 10.0, 20.0, 0.5, 1, 100), 4);
    }

    #[test]
    fn quota_stays_between_one_per_deposit_and_the_ring_slots() {
        assert_eq!(gather_quota(0.0, 0, 10.0, 30.0, 0.5, 3, 27), 3);
        assert_eq!(gather_quota(2.0, 500, 10.0, 30.0, 0.5, 2, 18), 2);
        assert_eq!(gather_quota(100.0, 0, 10.0, 30.0, 0.5, 1, 9), 9);
        assert_eq!(gather_quota(1.0, 0, 10.0, 30.0, 0.5, 0, 0), 0);
    }

    #[test]
    fn a_deposit_with_a_full_ring_in_live_held_ground_yields_about_seven_and_a_half_a_second() {
        let (_, tuning) =
            crate::tuning::TuningStore::load(crate::tuning::TuningStore::default_path())
                .expect("shipped tuning");
        let at = |cell: IVec2| {
            let centre = cell.as_vec2() * 256.0 + Vec2::splat(128.0);
            Transform::from_translation(centre.extend(0.0))
        };
        let deposit = |amount| ResourceDeposit {
            kind: ResourceKind::Minerals,
            amount,
            capacity: 1_000,
            radius: 32.0,
        };
        let mine = IVec2::new(0, 0);
        let (theirs, empty, cut) = (IVec2::new(5, 5), IVec2::new(9, 9), IVec2::new(0, 5));
        let held = |holder, cut_off| crate::nanobot::HeldCell { holder, cut_off };
        let ground = HeldGround::from_held_cells([
            (mine, held(SwarmId::PLAYER, false)),
            (theirs, held(SwarmId(1), false)),
            (cut, held(SwarmId::PLAYER, true)),
        ]);
        let (here, there, spent, severed) = (at(mine), at(theirs), at(empty), at(cut));
        let capacity = |deposits: Vec<(&ResourceDeposit, &Transform)>| {
            income_capacity(SwarmId::PLAYER, deposits, &ground, &tuning)
        };
        let full = deposit(500);
        // One carried load of 4 takes 96 ticks of extraction and a walk of
        // 224 units each way at 5 a tick: 4 a 185.6 ticks, six Workers.
        let one = capacity(vec![(&full, &here)]);
        assert!((one - 7.76).abs() < 0.01, "{one}");
        assert_eq!(capacity(vec![(&full, &here), (&full, &here)]), 2.0 * one);
        // Nothing for a deposit on another swarm's ground, on ground held by
        // nobody, on the swarm's own cut-off ground, or with no minerals left.
        assert_eq!(capacity(vec![(&full, &there), (&full, &spent)]), 0.0);
        assert_eq!(capacity(vec![(&full, &severed)]), 0.0);
        assert_eq!(capacity(vec![(&deposit(0), &here)]), 0.0);
        assert_eq!(capacity(vec![]), 0.0);
    }

    #[test]
    fn spending_capacity_counts_the_minerals_production_spends() {
        let tuning = Tuning::default();
        let hz = crate::SIMULATION_HZ as f32;
        let worker =
            tuning.production.cost_per_bot as f32 * hz / tuning.production.ticks_per_bot as f32;
        let defender =
            tuning.production.defender_cost as f32 * hz / tuning.production.defender_ticks as f32;
        let spending = spending_capacity(
            [
                NanobotType::Worker,
                NanobotType::Worker,
                NanobotType::Defender,
            ],
            &tuning,
        );
        assert!((spending - (2.0 * worker + defender)).abs() < 1e-4);
    }

    #[test]
    fn rate_is_minerals_per_gatherer_second_after_a_full_window() {
        let mut history = GatherRateHistory::default();
        let mut extracted = 0;
        let mut rate = None;
        // Two gatherers bring in one mineral per second between them.
        for tick in 1..=RATE_WINDOW_TICKS + 1 {
            if tick % TICKS_PER_SECOND == 0 {
                extracted += 1;
            }
            rate = history.record(tick, extracted, 2);
            if tick < RATE_WINDOW_TICKS {
                assert_eq!(rate, None, "no rate before a full window");
            }
        }
        let rate = rate.expect("a full window yields a rate");
        assert!((rate - 0.5).abs() < 0.05, "rate {rate}");
    }
}
