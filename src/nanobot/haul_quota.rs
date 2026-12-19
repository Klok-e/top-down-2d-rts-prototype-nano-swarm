//! Haul Quota: the Haulers a swarm needs to carry the minerals its Production
//! Facilities spend, sized from an estimate. The flow to deliver is measured
//! over windows of 20 seconds; each facility's share of it is carried from the
//! nearest Stockpiles that hold minerals, the ones Haulers draw from, each by
//! its own route and in proportion to its stock, and a Hauler's round trip over
//! a route, divided by its load, says how many Haulers the share needs.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use crate::nanobot::logistics_leg::within_nearest_pickup_slack;
use crate::nanobot::{
    GatherQuotas, InteractionRegion, Nanobot, NanobotType, OwnerSwarm, PlannedStructure,
    ProductionFacility, SupportCondition, Swarm, SwarmId, SwarmMember, TerritorySnapshot,
    reserve_target, spending_capacity,
};
use crate::navigation::{Navigation, PhysicalRouteStatus};
use crate::resources::{ResourceKind, ResourceLedger, Stockpile, StockpileRole};
use crate::tuning::{LogisticsTuning, Tuning};

const TICKS_PER_SECOND: u64 = crate::SIMULATION_HZ as u64;
/// The estimate is refreshed once per this many ticks.
const SAMPLE_TICKS: u64 = 6;
/// One measuring window. Long enough to span several Hauler trips, so one
/// delivery does not swing the flow.
pub const HAUL_WINDOW_TICKS: u64 = 20 * TICKS_PER_SECOND;

/// One swarm's hauling as the Haul Quota saw it at the end of the last window.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HaulEconomy {
    /// Income over the window: minerals per second Workers gathered.
    pub income: f32,
    /// Mean Spending Capacity over the same window.
    pub spending_capacity: f32,
    /// Minerals per second there are to deliver: `base_flow` plus the flow
    /// that moves the stock above the Reserve Target, at most the mean
    /// Spending Capacity.
    pub target_flow: f32,
    /// The part of `target_flow` that income and the refilling of the reserve
    /// ask for.
    pub base_flow: f32,
    /// Minerals the window's mean stock held above the Reserve Target.
    pub stock_excess: f32,
    /// Minerals per second the swarm's terminals consumed.
    pub delivered_rate: f32,
    pub haulers: u32,
    /// Consecutive windows, up to the latest, in which income exceeded
    /// Spending Capacity.
    pub windows_over_capacity: u32,
    /// The mean round trip of a Hauler over the swarm's flows, weighted by
    /// rate; 0 without a flow.
    pub round_trip_ticks: f32,
    /// Haulers the flows need, with `haul_slack`; refreshed every few ticks.
    pub haul_quota: u32,
    /// The most Haulers the minerals owed to facilities may ask for: those
    /// income needs, plus the ones a share of the stock above the Reserve
    /// Target pays for at a Hauler's Build Cost.
    pub haul_bound: u32,
}

/// Per-swarm Haul Quotas.
#[derive(Debug, Default, Resource)]
pub struct HaulQuotas {
    tick: u64,
    swarms: BTreeMap<SwarmId, HaulWindow>,
    /// Swarms whose window clock and capacity count restart at the next
    /// sample.
    restarts: BTreeSet<SwarmId>,
}

impl HaulQuotas {
    /// The last finished window's figures; `None` before the first one ends.
    pub fn economy(&self, swarm: SwarmId) -> Option<HaulEconomy> {
        self.swarms.get(&swarm).and_then(|window| window.economy)
    }

    pub fn iter(&self) -> impl Iterator<Item = (SwarmId, HaulEconomy)> + '_ {
        self.swarms
            .iter()
            .filter_map(|(swarm, window)| Some((*swarm, window.economy?)))
    }

    /// Count the windows in which income exceeds Spending Capacity afresh,
    /// as after the swarm planned a facility for that excess: the window in
    /// progress is dropped, so the first one counted begins at the next
    /// sample after the last call.
    pub fn restart_capacity_windows(&mut self, swarm: SwarmId) {
        self.restarts.insert(swarm);
    }
}

/// A swarm's ledger counters at one moment.
#[derive(Debug, Clone, Copy, Default)]
struct LedgerMarks {
    /// Minerals its terminals consumed.
    consumed: u64,
    /// Minerals its Workers gathered.
    extracted: u64,
}

impl LedgerMarks {
    fn of(ledger: Option<&ResourceLedger>, swarm: SwarmId) -> Self {
        ledger.map_or_else(Self::default, |ledger| Self {
            consumed: ledger.consumed_minerals_for(swarm),
            extracted: ledger.extracted_minerals_for(swarm),
        })
    }

    /// What accrued between `earlier` and these marks.
    fn since(self, earlier: Self) -> Self {
        Self {
            consumed: self.consumed.saturating_sub(earlier.consumed),
            extracted: self.extracted.saturating_sub(earlier.extracted),
        }
    }
}

#[derive(Debug)]
struct HaulWindow {
    started: u64,
    at_start: LedgerMarks,
    spending_capacity_ticks: f32,
    /// The part of `spending_capacity_ticks` that is Defender upkeep, which no
    /// Hauler delivers.
    upkeep_ticks: f32,
    /// Reserve stock summed over the window's ticks, for its mean.
    stock_ticks: f32,
    windows_over_capacity: u32,
    economy: Option<HaulEconomy>,
}

impl HaulWindow {
    fn new(tick: u64, at_start: LedgerMarks) -> Self {
        Self {
            started: tick,
            at_start,
            spending_capacity_ticks: 0.0,
            upkeep_ticks: 0.0,
            stock_ticks: 0.0,
            windows_over_capacity: 0,
            economy: None,
        }
    }

    /// Start the next window where this one ended.
    fn reopen(&mut self, tick: u64, at_start: LedgerMarks) {
        self.started = tick;
        self.at_start = at_start;
        self.spending_capacity_ticks = 0.0;
        self.upkeep_ticks = 0.0;
        self.stock_ticks = 0.0;
    }
}

/// The flows to deliver, in minerals per second: the base flow, which is income
/// less the shortfall to the Reserve Target spread over `reserve_seconds`
/// (gathering refills the reserve first), between 0 and Spending Capacity; and
/// the extra flow that moves the stock above the target over `horizon_seconds`,
/// at most what Spending Capacity leaves over the base.
pub fn flows_to_deliver(
    income: f32,
    stock: f32,
    reserve_target: u32,
    reserve_seconds: f32,
    horizon_seconds: f32,
    spending_capacity: f32,
) -> (f32, f32) {
    let spending_capacity = spending_capacity.max(0.0);
    let target = reserve_target as f32;
    // `reserve_seconds` may be tuned to 0; the Gather Quota spreads its gap
    // over at least a second too.
    let shortfall = (target - stock).max(0.0) / reserve_seconds.max(1.0);
    let base = (income - shortfall).clamp(0.0, spending_capacity);
    let extra = ((stock - target).max(0.0) / horizon_seconds.max(1.0))
        .min(spending_capacity - base)
        .max(0.0);
    (base, extra)
}

/// Ticks a Hauler needs to load, carry to a terminal `route_length` away,
/// unload and return.
pub fn round_trip_ticks(logistics: &LogisticsTuning, route_length: f32) -> f32 {
    let load = logistics.hauler_carry_capacity.max(1);
    let transfer = u64::from(load.div_ceil(logistics.hauler_transfer_per_pulse.max(1)))
        * u64::from(logistics.material_work_ticks);
    2.0 * transfer as f32 + 2.0 * route_length.max(0.0) / logistics.bot_speed.max(0.01)
}

/// Haulers a flow of `rate` minerals a second needs over a route of
/// `route_length` units, before slack: its rate times the round trip, over a
/// load.
pub fn haulers_for_flow(logistics: &LogisticsTuning, rate: f32, route_length: f32) -> f32 {
    let load = logistics.hauler_carry_capacity.max(1) as f32;
    rate.max(0.0) * round_trip_ticks(logistics, route_length) / TICKS_PER_SECOND as f32 / load
}

/// Haulers for a swarm's flows, each a rate over a route length, with
/// `haul_slack` standing in for queues, traffic and waits.
pub fn hauler_demand(
    logistics: &LogisticsTuning,
    flows: impl IntoIterator<Item = (f32, f32)>,
) -> u32 {
    let needed = flows
        .into_iter()
        .map(|(rate, route)| haulers_for_flow(logistics, rate, route))
        .sum::<f32>();
    (needed * logistics.haul_slack.max(0.0) - 1e-4)
        .ceil()
        .max(0.0) as u32
}

/// What is known of the route a Hauler takes from a Source Stockpile to a
/// terminal.
pub(super) enum RouteLength {
    Known(f32),
    /// The route is still being searched; the straight way is the least it is.
    Pending(f32),
    Unreachable,
}

pub(super) fn route_status(
    navigation: Option<&Navigation>,
    source: &Transform,
    terminal: &Transform,
) -> RouteLength {
    let goal = InteractionRegion::structure(terminal);
    let dropoff = goal.approach(source.translation.truncate());
    let pickup = InteractionRegion::structure(source).approach(dropoff);
    let straight = pickup.distance(dropoff);
    let Some(navigation) = navigation else {
        return RouteLength::Known(straight);
    };
    match navigation.query_physical_route(pickup, goal) {
        PhysicalRouteStatus::Found { distance, .. } => RouteLength::Known(distance),
        PhysicalRouteStatus::Pending => RouteLength::Pending(straight),
        PhysicalRouteStatus::Unreachable => RouteLength::Unreachable,
    }
}

/// The length of the route a Hauler takes from `source` to `terminal`; `None`
/// when there is none. A route not yet known counts as the straight way.
fn route_length(
    navigation: Option<&Navigation>,
    source: &Transform,
    terminal: &Transform,
) -> Option<f32> {
    match route_status(navigation, source, terminal) {
        RouteLength::Known(length) | RouteLength::Pending(length) => Some(length),
        RouteLength::Unreachable => None,
    }
}

/// A Stockpile of minerals a Hauler can take a load from.
struct Pickup {
    swarm: SwarmId,
    transform: Transform,
    stock: u32,
    role: StockpileRole,
}

/// The legs of the route minerals take to `terminal`, as shares of its flow.
/// Haulers draw from the terminal's nearest stocked pickups, those within the
/// slack allocation allows of the nearest one, so the flow splits over them in
/// proportion to their stock, each by its route. A Sink Stockpile's share was
/// carried to it from the nearest stocked Source Stockpile: that filling leg
/// carries the same share. Without stock anywhere the minerals come from the
/// nearest Source, where Workers drop them.
fn legs(
    swarm: SwarmId,
    terminal: &Transform,
    load: u32,
    pickups: &[Pickup],
    navigation: Option<&Navigation>,
) -> Vec<(f32, f32)> {
    let own = || pickups.iter().filter(|pickup| pickup.swarm == swarm);
    let stocked = || own().filter(|pickup| pickup.stock >= load);
    let straight = |pickup: &Pickup| {
        pickup
            .transform
            .translation
            .truncate()
            .distance(terminal.translation.truncate())
    };
    let nearest = stocked().map(straight).min_by(f32::total_cmp);
    let supplies = stocked()
        .filter(|pickup| {
            nearest.is_some_and(|nearest| within_nearest_pickup_slack(straight(pickup), nearest))
        })
        .filter_map(|pickup| {
            let route = route_length(navigation, &pickup.transform, terminal)?;
            Some((pickup, route))
        })
        .collect::<Vec<_>>();
    let stock = supplies
        .iter()
        .map(|(pickup, _)| pickup.stock as f32)
        .sum::<f32>();
    if stock <= 0.0 {
        let nearest = own()
            .filter(|pickup| pickup.role == StockpileRole::Source)
            .filter_map(|pickup| route_length(navigation, &pickup.transform, terminal))
            .min_by(f32::total_cmp);
        return nearest.map(|route| (1.0, route)).into_iter().collect();
    }
    let mut legs = Vec::new();
    for (pickup, route) in supplies {
        let share = pickup.stock as f32 / stock;
        legs.push((share, route));
        if pickup.role == StockpileRole::Sink
            && let Some(filling) = stocked()
                .filter(|source| source.role == StockpileRole::Source)
                .filter_map(|source| route_length(navigation, &source.transform, &pickup.transform))
                .min_by(f32::total_cmp)
        {
            legs.push((share, filling));
        }
    }
    legs
}

/// A swarm's flows: its `target_flow` split over its producing facilities by
/// what each can spend, each over the legs its minerals travel.
fn flows(
    swarm: SwarmId,
    target_flow: f32,
    load: u32,
    terminals: &[(SwarmId, Transform, f32)],
    pickups: &[Pickup],
    navigation: Option<&Navigation>,
) -> Vec<(f32, f32)> {
    // A terminal no route joins to a pickup takes no share of the flow.
    let reached = terminals
        .iter()
        .filter(|(owner, ..)| *owner == swarm)
        .filter_map(|(_, terminal, share)| {
            let legs = legs(swarm, terminal, load, pickups, navigation);
            (!legs.is_empty()).then_some((*share, legs))
        })
        .collect::<Vec<_>>();
    let spending = reached.iter().map(|(share, _)| share).sum::<f32>();
    if spending <= 0.0 {
        return Vec::new();
    }
    reached
        .into_iter()
        .flat_map(|(share, legs)| {
            legs.into_iter()
                .map(move |(part, route)| (target_flow * share / spending * part, route))
        })
        .collect()
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn haul_quota_system(
    tuning: Res<Tuning>,
    territory: Res<TerritorySnapshot>,
    gather: Res<GatherQuotas>,
    ledger: Option<Res<ResourceLedger>>,
    navigation: Option<Res<Navigation>>,
    mut quotas: ResMut<HaulQuotas>,
    bots: Query<(&NanobotType, &SwarmMember), With<Nanobot>>,
    swarm_ids: Query<&SwarmId, With<Swarm>>,
    facilities: Query<
        (
            Entity,
            &ProductionFacility,
            &OwnerSwarm,
            &Transform,
            Option<&SupportCondition>,
        ),
        Without<PlannedStructure>,
    >,
    upkeep: Option<Res<crate::nanobot::DefenderUpkeep>>,
    stockpiles: Query<
        (
            Entity,
            &Stockpile,
            &OwnerSwarm,
            &Transform,
            Option<&StockpileRole>,
            Option<&SupportCondition>,
        ),
        Without<PlannedStructure>,
    >,
    ids: Res<crate::nanobot::SimIds>,
) {
    quotas.tick += 1;
    let tick = quotas.tick;
    if !tick.is_multiple_of(SAMPLE_TICKS) {
        return;
    }
    let live_swarms = territory.swarms().collect::<Vec<_>>();
    quotas.swarms.retain(|swarm, _| live_swarms.contains(swarm));
    let ledger = ledger.as_deref();
    let navigation = navigation.as_deref();
    let operational = |condition: Option<&SupportCondition>| {
        condition.is_none_or(SupportCondition::is_operational)
    };
    let mut terminals = facilities
        .iter()
        .filter(|(.., condition)| operational(*condition))
        .filter_map(|(entity, facility, owner, transform, _)| {
            let kind = facility.production_type()?;
            Some((
                ids.key(entity),
                (
                    swarm_ids.get(owner.0).copied().ok()?,
                    *transform,
                    spending_capacity([kind], &tuning),
                ),
            ))
        })
        .collect::<Vec<_>>();
    // Routes are asked for, and shares summed, in the order of the identity of the
    // facilities and Stockpiles, whatever order the queries have.
    terminals.sort_unstable_by_key(|&(key, _)| key);
    let terminals = terminals
        .into_iter()
        .map(|(_, terminal)| terminal)
        .collect::<Vec<_>>();
    let mut pickups = stockpiles
        .iter()
        .filter(|(_, stockpile, .., condition)| {
            stockpile.kind == ResourceKind::Minerals && operational(*condition)
        })
        .filter_map(|(entity, stockpile, owner, transform, role, _)| {
            Some((
                ids.key(entity),
                Pickup {
                    swarm: swarm_ids.get(owner.0).copied().ok()?,
                    transform: *transform,
                    // Minerals kept for upkeep are not stock a Hauler can bring.
                    stock: stockpile.amount.saturating_sub(
                        upkeep
                            .as_ref()
                            .map_or(0, |upkeep| upkeep.reserved_at(entity)),
                    ),
                    role: role.copied().unwrap_or(StockpileRole::Source),
                },
            ))
        })
        .collect::<Vec<_>>();
    pickups.sort_unstable_by_key(|&(key, _)| key);
    let pickups = pickups
        .into_iter()
        .map(|(_, pickup)| pickup)
        .collect::<Vec<_>>();
    let mut haulers = BTreeMap::<SwarmId, u32>::new();
    for (kind, member) in &bots {
        if *kind == NanobotType::Hauler {
            *haulers.entry(member.0).or_default() += 1;
        }
    }

    let quotas = &mut *quotas;
    for swarm in live_swarms {
        let Some(window) = quotas.swarms.get_mut(&swarm) else {
            // Samples cover the span after them, so a new window counts from
            // its next sample.
            quotas
                .swarms
                .insert(swarm, HaulWindow::new(tick, LedgerMarks::of(ledger, swarm)));
            continue;
        };
        if quotas.restarts.remove(&swarm) {
            window.reopen(tick, LedgerMarks::of(ledger, swarm));
            window.windows_over_capacity = 0;
            if let Some(economy) = window.economy.as_mut() {
                economy.windows_over_capacity = 0;
            }
            continue;
        }
        let economy = gather.economy(swarm).unwrap_or_default();
        window.spending_capacity_ticks += economy.spending_capacity * SAMPLE_TICKS as f32;
        window.upkeep_ticks += economy.upkeep * SAMPLE_TICKS as f32;
        window.stock_ticks += economy.reserve_stock as f32 * SAMPLE_TICKS as f32;
        let elapsed = tick - window.started;
        if elapsed >= HAUL_WINDOW_TICKS {
            let now = LedgerMarks::of(ledger, swarm);
            let accrued = now.since(window.at_start);
            let seconds = elapsed as f32 / TICKS_PER_SECOND as f32;
            let income = accrued.extracted as f32 / seconds;
            let spending_capacity = window.spending_capacity_ticks / elapsed as f32;
            // Haulers deliver to facilities only: upkeep is paid where the
            // minerals stand.
            let facility_capacity =
                (window.spending_capacity_ticks - window.upkeep_ticks) / elapsed as f32;
            window.windows_over_capacity = if income > spending_capacity {
                window.windows_over_capacity + 1
            } else {
                0
            };
            let stock = window.stock_ticks / elapsed as f32;
            let (base_flow, extra_flow) = flows_to_deliver(
                income,
                stock,
                reserve_target(spending_capacity, tuning.production.reserve_seconds),
                tuning.production.reserve_seconds,
                tuning.production.backlog_horizon_seconds,
                facility_capacity,
            );
            window.economy = Some(HaulEconomy {
                income,
                spending_capacity,
                target_flow: base_flow + extra_flow,
                base_flow,
                stock_excess: (stock
                    - reserve_target(spending_capacity, tuning.production.reserve_seconds) as f32)
                    .max(0.0),
                delivered_rate: accrued.consumed as f32 / seconds,
                windows_over_capacity: window.windows_over_capacity,
                ..default()
            });
            window.reopen(tick, now);
        }
        let Some(economy) = window.economy.as_mut() else {
            continue;
        };
        let flows = flows(
            swarm,
            economy.target_flow,
            tuning.logistics.hauler_carry_capacity.max(1),
            &terminals,
            &pickups,
            navigation,
        );
        let rate = flows.iter().map(|(rate, _)| rate).sum::<f32>();
        economy.round_trip_ticks = if rate > 0.0 {
            flows
                .iter()
                .map(|&(rate, route)| rate * round_trip_ticks(&tuning.logistics, route))
                .sum::<f32>()
                / rate
        } else {
            0.0
        };
        // Haulers beyond what income needs move the stock above the reserve;
        // they are never worth more than a share of that stock.
        let base_share = if economy.target_flow > 0.0 {
            economy.base_flow / economy.target_flow
        } else {
            0.0
        };
        let base_flows = flows
            .iter()
            .map(|&(rate, route)| (rate * base_share, route))
            .collect::<Vec<_>>();
        let base_haulers = hauler_demand(&tuning.logistics, base_flows);
        let all_haulers = hauler_demand(&tuning.logistics, flows);
        let affordable = (tuning.logistics.haul_stock_cost_share.max(0.0) * economy.stock_excess
            / tuning.production.cost_per_bot.max(1) as f32)
            .floor() as u32;
        economy.haul_bound = base_haulers + affordable;
        economy.haul_quota =
            base_haulers + all_haulers.saturating_sub(base_haulers).min(affordable);
        economy.haulers = haulers.get(&swarm).copied().unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped_logistics() -> LogisticsTuning {
        LogisticsTuning {
            hauler_carry_capacity: 10,
            hauler_transfer_per_pulse: 2,
            material_work_ticks: 24,
            bot_speed: 5.0,
            haul_slack: 1.0,
            ..default()
        }
    }

    #[test]
    fn a_new_session_forgets_the_previous_quota() {
        let mut window = HaulWindow::new(
            0,
            LedgerMarks {
                consumed: 500,
                extracted: 900,
            },
        );
        window.economy = Some(HaulEconomy {
            spending_capacity: 0.0,
            haul_quota: 30,
            ..default()
        });
        let mut world = World::new();
        world.insert_resource(HaulQuotas {
            tick: 9_000,
            swarms: BTreeMap::from([(SwarmId::PLAYER, window)]),
            restarts: BTreeSet::new(),
        });
        crate::nanobot::reset_session(&mut world);
        let quotas = world.resource::<HaulQuotas>();
        assert_eq!(quotas.economy(SwarmId::PLAYER), None);
        assert_eq!(quotas.tick, 0);
    }

    #[test]
    fn stock_above_the_reserve_adds_a_flow_over_the_horizon_up_to_spending_capacity() {
        // Income alone at the target; 120 minerals above it over 60 s add 2.
        assert_eq!(
            flows_to_deliver(3.0, 100.0, 100, 10.0, 60.0, 15.0),
            (3.0, 0.0)
        );
        assert_eq!(
            flows_to_deliver(3.0, 220.0, 100, 10.0, 60.0, 15.0),
            (3.0, 2.0)
        );
        // Spending Capacity less income bounds the extra.
        assert_eq!(
            flows_to_deliver(3.0, 4_000.0, 100, 10.0, 60.0, 15.0),
            (3.0, 12.0)
        );
        // Below the target gathering refills first.
        assert_eq!(
            flows_to_deliver(3.0, 90.0, 100, 10.0, 60.0, 15.0),
            (2.0, 0.0)
        );
        assert_eq!(
            flows_to_deliver(3.0, 0.0, 100, 10.0, 60.0, 15.0),
            (0.0, 0.0)
        );
        // No facility serves demand.
        assert_eq!(flows_to_deliver(3.0, 400.0, 0, 10.0, 60.0, 0.0), (0.0, 0.0));
    }

    fn pickup(x: f32, stock: u32, role: StockpileRole) -> Pickup {
        Pickup {
            swarm: SwarmId::PLAYER,
            transform: Transform::from_xyz(x, 0.0, 0.0),
            stock,
            role,
        }
    }

    #[test]
    fn without_stock_the_minerals_come_from_the_nearest_source_where_workers_drop_them() {
        let terminal = Transform::from_xyz(10_000.0, 0.0, 0.0);
        let pickups = [
            pickup(9_000.0, 0, StockpileRole::Source),
            pickup(2_000.0, 5, StockpileRole::Source),
            pickup(9_500.0, 0, StockpileRole::Sink),
        ];
        let legs = legs(SwarmId::PLAYER, &terminal, 10, &pickups, None);
        assert_eq!(legs.len(), 1);
        assert_eq!(legs[0].0, 1.0);
        let near = route_length(None, &pickups[0].transform, &terminal).unwrap();
        assert_eq!(legs[0].1, near);
    }

    #[test]
    fn stock_beyond_the_nearest_pickups_slack_takes_no_share() {
        let terminal = Transform::from_xyz(10_000.0, 0.0, 0.0);
        let cell = crate::navigation::CELL_WIDTH;
        let pickups = [
            pickup(10_000.0 - 3.0 * cell, 100, StockpileRole::Source),
            pickup(10_000.0 - 5.0 * cell, 100, StockpileRole::Source),
            pickup(10_000.0 - 9.0 * cell, 800, StockpileRole::Source),
        ];
        let legs = legs(SwarmId::PLAYER, &terminal, 10, &pickups, None);
        assert_eq!(legs.len(), 2, "{legs:?}");
        assert!(legs.iter().all(|(share, _)| (share - 0.5).abs() < 1e-6));
    }

    #[test]
    fn a_flow_needs_its_rate_times_the_round_trip_over_a_load() {
        let logistics = shipped_logistics();
        // 3.6 minerals a second over 2, 10 and 20 cells of 512 units.
        for (cells, haulers) in [(2.0, 4), (10.0, 14), (20.0, 27)] {
            assert_eq!(
                hauler_demand(&logistics, [(3.6, cells * 512.0)]),
                haulers,
                "{cells} cells"
            );
        }
    }

    #[test]
    fn slack_scales_the_demand_and_flows_add_up() {
        let mut logistics = shipped_logistics();
        logistics.haul_slack = 1.2;
        // 3.9 and 13.7 Haulers of the 2 and 10 cell flows, with 20% more.
        assert_eq!(
            hauler_demand(&logistics, [(3.6, 1024.0), (3.6, 5120.0)]),
            22
        );
        assert_eq!(hauler_demand(&logistics, []), 0);
        assert_eq!(hauler_demand(&logistics, [(0.0, 5120.0)]), 0);
    }
}
