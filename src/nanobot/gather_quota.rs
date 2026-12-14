//! Gather Quota: the Workers a swarm assigns to gathering so its income covers
//! its Spending Capacity and refills its Reserve Target.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bevy::prelude::*;

use super::work_access::{WorkAccess, WorkReachability};
use crate::nanobot::{
    ActionableProjection, Cargo, Charger, DirectMovementComponent, ExtractProgress,
    GatherAssignment, Nanobot, NanobotType, OpportunityTarget, OwnerSwarm, PlannedStructure,
    PowerNetworks, PowerStation, ProductionFacility, ReturningToStockpile, SupportCondition, Swarm,
    SwarmId, SwarmMember, TerritorySnapshot, is_powered,
};
use crate::resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile, StockpileRole};
use crate::tuning::Tuning;

const TICKS_PER_SECOND: u64 = crate::SIMULATION_HZ as u64;
/// Trailing window for the measured gather rate. Long enough to span several
/// Worker trips, so one delivery does not swing the quota.
const RATE_WINDOW_TICKS: u64 = 20 * TICKS_PER_SECOND;

/// One swarm's mineral economy as the Gather Quota sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SwarmEconomy {
    /// Minerals per second the swarm would spend at the full rate of its
    /// operational facilities serving demand, plus Charge demand.
    pub spending_capacity: f32,
    /// Minerals per second recharging Defenders needs: see [`ChargeHistory::demand`].
    pub charge_demand: f32,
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
    charge: BTreeMap<SwarmId, ChargeHistory>,
    /// Chargers that have been powered; the rest still await their first power.
    powered_chargers: BTreeSet<Entity>,
    /// The part of [`SwarmEconomy::income_headroom`] each Source Stockpile's
    /// room takes.
    income_headroom: BTreeMap<Entity, f32>,
    /// The tick each deposit last turned one of a swarm's Workers away.
    turned_away: BTreeMap<(SwarmId, Entity), u64>,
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

/// Minerals a swarm's Power Stations spent on Charge over a trailing Charge cycle.
#[derive(Debug, Default)]
struct ChargeHistory {
    /// `(tick, cumulative pulse minerals)`, from the first pulse on.
    samples: VecDeque<(u64, u64)>,
    last_limited: Option<u64>,
}

impl ChargeHistory {
    /// Minerals per second to plan for recharging Defenders: what pulses
    /// consumed over the window, or `upkeep` while that is unknown or power
    /// limited it: the swarm had no powered Charger, or one that had been
    /// powered was not.
    fn demand(
        &mut self,
        tick: u64,
        consumed: u64,
        supply_limited: bool,
        window_ticks: u64,
        upkeep: f32,
    ) -> f32 {
        if self
            .samples
            .back()
            .is_some_and(|&(_, then)| consumed < then)
        {
            *self = Self::default();
        }
        if supply_limited {
            self.last_limited = Some(tick);
        }
        if consumed > 0
            && self
                .samples
                .back()
                .is_none_or(|(then, _)| tick - then >= TICKS_PER_SECOND)
        {
            self.samples.push_back((tick, consumed));
        }
        while self.samples.len() > 1 && tick - self.samples[1].0 >= window_ticks {
            self.samples.pop_front();
        }
        let Some(&(start, consumed_at_start)) = self.samples.front() else {
            return upkeep;
        };
        let elapsed = tick - start;
        let limited = self
            .last_limited
            .is_some_and(|last| tick - last < window_ticks);
        if elapsed < window_ticks || limited {
            return upkeep;
        }
        (consumed - consumed_at_start) as f32 * TICKS_PER_SECOND as f32 / elapsed as f32
    }
}

/// Ticks a full Charge lasts, so a window this long sees each Defender
/// recharged about once.
fn charge_cycle_ticks(tuning: &Tuning) -> u64 {
    let charge = &tuning.charge;
    if charge.drain_per_tick > 0.0 {
        ((charge.max_charge / charge.drain_per_tick).ceil() as u64).max(1)
    } else {
        // A Charge that never drains never completes a cycle.
        u64::MAX
    }
}

/// Minerals per second that keep `defenders` charged.
pub fn charge_upkeep(defenders: u32, tuning: &Tuning) -> f32 {
    let charge = &tuning.charge;
    if charge.max_charge > 0.0 {
        defenders as f32 * charge.drain_per_tick * crate::SIMULATION_HZ as f32 / charge.max_charge
            * charge.minerals_per_full_charge
    } else {
        0.0
    }
}

/// Minerals per second a swarm would spend with `producing_facilities` running
/// continuously and its charge demand met.
pub fn spending_capacity(
    producing_types: impl IntoIterator<Item = NanobotType>,
    charge_demand: f32,
    tuning: &Tuning,
) -> f32 {
    let hz = crate::SIMULATION_HZ as f32;
    let production = &tuning.production;
    let production_rate = producing_types
        .into_iter()
        .map(|kind| {
            let per_bot = production.cycle_cost(kind) as f32 + tuning.power.power_per_bot;
            per_bot * hz / production.cycle_ticks(kind).max(1) as f32
        })
        .sum::<f32>();
    production_rate + charge_demand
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
    bots: Query<
        (
            &NanobotType,
            &SwarmMember,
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
            (Has<Charger>, Option<&PowerStation>),
        ),
        (
            Without<PlannedStructure>,
            Or<(
                With<ProductionFacility>,
                With<Stockpile>,
                With<Charger>,
                With<PowerStation>,
            )>,
        ),
    >,
    networks: Option<Res<PowerNetworks>>,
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
    let mut defenders = BTreeMap::<SwarmId, u32>::new();
    // Workers holding each deposit's Work Positions.
    let mut assigned = BTreeMap::<Entity, u32>::new();
    for (kind, member, gather, returning, loaded, extracting, moving) in &bots {
        if *kind == NanobotType::Worker
            && let Some(gather) = gather
        {
            *assigned.entry(gather.deposit).or_default() += 1;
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
            NanobotType::Defender => *defenders.entry(member.0).or_default() += 1,
            _ => {}
        }
    }

    let operational = structures
        .iter()
        .filter(|(_, _, _, condition, ..)| {
            condition.is_none_or(|condition| condition.is_operational())
        })
        .filter_map(
            |(entity, owner, transform, _, facility, stockpile, role, (charger, station))| {
                let swarm = swarm_ids.get(owner.0).copied().ok()?;
                Some((
                    entity,
                    swarm,
                    transform.translation.truncate(),
                    facility,
                    stockpile,
                    role,
                    charger,
                    station,
                ))
            },
        )
        .collect::<Vec<_>>();
    // Where each swarm spends minerals: its facilities and Power Stations.
    let mut consumers = BTreeMap::<SwarmId, Vec<Vec2>>::new();
    let mut facility_spending = BTreeMap::<SwarmId, f32>::new();
    // Absent for a swarm with no powered Charger.
    let mut any_charger_dry = BTreeMap::<SwarmId, bool>::new();
    quotas
        .powered_chargers
        .retain(|charger| structures.contains(*charger));
    for &(entity, swarm, position, facility, _, _, charger, station) in &operational {
        if facility.is_some() || station.is_some() {
            consumers.entry(swarm).or_default().push(position);
        }
        if let Some(kind) = facility.and_then(ProductionFacility::production_type) {
            *facility_spending.entry(swarm).or_default() += spending_capacity([kind], 0.0, &tuning);
        }
        if charger {
            if is_powered(networks.as_deref(), entity) {
                any_charger_dry.entry(swarm).or_default();
                quotas.powered_chargers.insert(entity);
            } else if quotas.powered_chargers.contains(&entity) {
                any_charger_dry.insert(swarm, true);
            }
        }
    }
    let carry = tuning.logistics.worker_carry_capacity.max(1);
    let mut weighted_stock = BTreeMap::<SwarmId, f32>::new();
    let mut source_room = BTreeMap::<SwarmId, u32>::new();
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
            let room = source_room.entry(swarm).or_default();
            *room = room.saturating_add(stockpile.free_space());
            source_loads.insert(entity, stockpile.free_space().div_ceil(carry));
        }
    }

    let reserve_seconds = tuning.production.reserve_seconds;
    let GatherQuotas {
        swarms,
        rates,
        charge,
        income_headroom,
        turned_away,
        ..
    } = &mut *quotas;
    swarms.clear();
    income_headroom.clear();
    turned_away.retain(|_, then| tick.saturating_sub(*then) < RATE_WINDOW_TICKS);
    rates.retain(|swarm, _| live_swarms.contains(swarm));
    charge.retain(|swarm, _| live_swarms.contains(swarm));
    let charge_window = charge_cycle_ticks(&tuning);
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
        let charge_demand = charge.entry(swarm).or_default().demand(
            tick,
            ledger
                .as_ref()
                .map_or(0, |ledger| ledger.charge_minerals_for(swarm)),
            any_charger_dry.get(&swarm).copied().unwrap_or(true),
            charge_window,
            charge_upkeep(defenders.get(&swarm).copied().unwrap_or_default(), &tuning),
        );
        let spending = facility_spending.remove(&swarm).unwrap_or_default() + charge_demand;
        let reserve_stock = weighted_stock
            .get(&swarm)
            .copied()
            .unwrap_or_default()
            .round() as u32;
        let deposits = gather_deposits.remove(&swarm).unwrap_or_default();
        let floor = deposits.len() as u32;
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
        let free_work_positions = |deposit: Entity| {
            slots.saturating_sub(assigned.get(&deposit).copied().unwrap_or_default())
        };
        let has_free_work_positions = deposits.iter().any(|&deposit| {
            !turned_away.contains_key(&(swarm, deposit)) && free_work_positions(deposit) > 0
        });
        let mut filling = deposits
            .iter()
            .filter(|deposit| !turned_away.contains_key(&(swarm, **deposit)))
            .filter_map(|deposit| {
                let sources = deposit_sources.get(&(swarm, *deposit))?;
                Some((sources.len(), *deposit, sources))
            })
            .collect::<Vec<_>>();
        filling.sort_unstable_by_key(|&(count, deposit, ..)| (count, deposit));
        for (_, deposit, sources) in filling {
            let mut free = free_work_positions(deposit);
            let mut sources = sources.iter().copied().collect::<Vec<_>>();
            sources.sort_unstable_by_key(|source| (shared_by.get(source).copied(), *source));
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
        let ceiling = floor.saturating_mul(slots).min(floor.saturating_add(loads));
        let gather_quota = gather_quota(
            spending,
            reserve_stock,
            reserve_seconds,
            tuning.production.backlog_horizon_seconds,
            gather_rate,
            floor,
            ceiling,
        );
        swarms.insert(
            swarm,
            SwarmEconomy {
                spending_capacity: spending,
                charge_demand,
                reserve_target: reserve_target(spending, reserve_seconds),
                reserve_stock,
                gather_rate,
                gathering_workers,
                gather_quota,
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
    fn spending_capacity_counts_production_power_and_charge_upkeep() {
        let tuning = Tuning::default();
        let hz = crate::SIMULATION_HZ as f32;
        let facility = (tuning.production.cost_per_bot as f32 + tuning.power.power_per_bot) * hz
            / tuning.production.ticks_per_bot as f32;
        let defender = tuning.charge.drain_per_tick * hz / tuning.charge.max_charge
            * tuning.charge.minerals_per_full_charge;
        let spending =
            spending_capacity([NanobotType::Worker; 2], charge_upkeep(3, &tuning), &tuning);
        assert!((spending - (2.0 * facility + 3.0 * defender)).abs() < 1e-4);
    }

    const WINDOW: u64 = 5_400;
    const UPKEEP: f32 = 7.0;

    /// Demand after the last tick with two minerals pulsed every ten seconds.
    fn pulsing_demand(
        history: &mut ChargeHistory,
        ticks: std::ops::RangeInclusive<u64>,
        supply_limited: bool,
    ) -> f32 {
        let mut demand = UPKEEP;
        for tick in ticks {
            demand = history.demand(tick, tick / 600 * 2, supply_limited, WINDOW, UPKEEP);
        }
        demand
    }

    #[test]
    fn charge_demand_is_upkeep_until_a_full_cycle_after_the_first_pulse() {
        let mut history = ChargeHistory::default();
        assert_eq!(pulsing_demand(&mut history, 1..=599, false), UPKEEP);
        assert_eq!(pulsing_demand(&mut history, 600..=5_999, false), UPKEEP);
        let measured = pulsing_demand(&mut history, 6_000..=6_000, false);
        assert!((measured - 0.2).abs() < 1e-4, "measured {measured}");
        // Defenders that stop pulsing stop counting.
        let mut demand = measured;
        for tick in 6_001..=6_000 + WINDOW + TICKS_PER_SECOND {
            demand = history.demand(tick, 20, false, WINDOW, UPKEEP);
        }
        assert_eq!(demand, 0.0);
    }

    #[test]
    fn charge_demand_is_upkeep_for_a_cycle_after_supply_limited_pulses() {
        let mut history = ChargeHistory::default();
        pulsing_demand(&mut history, 1..=12_000, false);
        let limited = pulsing_demand(&mut history, 12_001..=12_001, true);
        assert_eq!(limited, UPKEEP);
        let last = 12_001 + WINDOW;
        let recent = pulsing_demand(&mut history, 12_002..=last - 1, false);
        assert_eq!(recent, UPKEEP);
        let after = pulsing_demand(&mut history, last..=last, false);
        assert!((after - 0.2).abs() < 0.03, "measured {after}");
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
