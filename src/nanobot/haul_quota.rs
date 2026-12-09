//! Haul Quota: the Haulers a swarm needs to deliver the minerals it has to
//! its terminals, grown only while added Haulers raise delivery, with one
//! more judgement each time its Production Facilities start waiting for
//! minerals it has banked.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::nanobot::{
    Cargo, GatherQuotas, HaulerAssignment, HaulerLoading, Nanobot, NanobotType, SwarmId,
    SwarmMember, TerritorySnapshot,
};
use crate::resources::ResourceLedger;
use crate::tuning::{LogisticsTuning, Tuning};

const TICKS_PER_SECOND: u64 = crate::SIMULATION_HZ as u64;
/// Haulers are counted once per this many ticks, each count standing for the
/// whole span; the quota only changes once per window.
const SAMPLE_TICKS: u64 = 6;
/// One measurement window. Long enough to span several Hauler trips, so one
/// delivery does not swing the quota.
pub const HAUL_WINDOW_TICKS: u64 = 20 * TICKS_PER_SECOND;

/// One swarm's hauling as the Haul Quota saw it at the end of the last window.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HaulEconomy {
    /// Income over the window: minerals per second Workers gathered.
    pub income: f32,
    /// Mean Spending Capacity over the same window as the delivery rate.
    pub spending_capacity: f32,
    /// Minerals per second there are to deliver: income plus stock above the
    /// Reserve Target spread over `reserve_seconds`, at most the mean Spending
    /// Capacity.
    pub target_flow: f32,
    /// Minerals per second the swarm's terminals consumed.
    pub delivered_rate: f32,
    /// Minerals terminals consumed per busy-Hauler-second; 0 when nothing was
    /// delivered.
    pub haul_rate: f32,
    pub haulers: u32,
    /// Whether the swarm's Production Facilities lost at least one production
    /// cycle waiting for minerals in their hoppers, with its stock above the
    /// Reserve Target when the window ended.
    pub delivery_short: bool,
    /// Whether Hauler demand may exceed the current Hauler count.
    pub growing: bool,
    pub haul_quota: u32,
}

/// Per-swarm Haul Quotas, recomputed once per [`HAUL_WINDOW_TICKS`].
#[derive(Debug, Default, Resource)]
pub struct HaulQuotas {
    tick: u64,
    swarms: BTreeMap<SwarmId, HaulWindow>,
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
}

/// A swarm's ledger counters at one moment.
#[derive(Debug, Clone, Copy, Default)]
struct LedgerMarks {
    /// Minerals its terminals consumed.
    consumed: u64,
    /// Minerals its Workers gathered.
    extracted: u64,
    /// Facility-ticks its Production Facilities waited for minerals in their
    /// hoppers.
    starved_facility_ticks: u64,
}

impl LedgerMarks {
    fn of(ledger: Option<&ResourceLedger>, swarm: SwarmId) -> Self {
        ledger.map_or_else(Self::default, |ledger| Self {
            consumed: ledger.consumed_minerals_for(swarm),
            extracted: ledger.extracted_minerals_for(swarm),
            starved_facility_ticks: ledger.mineral_starved_facility_ticks_for(swarm),
        })
    }

    /// What accrued between `earlier` and these marks.
    fn since(self, earlier: Self) -> Self {
        Self {
            consumed: self.consumed.saturating_sub(earlier.consumed),
            extracted: self.extracted.saturating_sub(earlier.extracted),
            starved_facility_ticks: self
                .starved_facility_ticks
                .saturating_sub(earlier.starved_facility_ticks),
        }
    }
}

#[derive(Debug)]
struct HaulWindow {
    started: u64,
    at_start: LedgerMarks,
    hauler_ticks: u64,
    busy_hauler_ticks: u64,
    spending_capacity_ticks: f32,
    guard: GrowthGuard,
    economy: Option<HaulEconomy>,
}

impl HaulWindow {
    fn new(tick: u64, at_start: LedgerMarks) -> Self {
        Self {
            started: tick,
            at_start,
            hauler_ticks: 0,
            busy_hauler_ticks: 0,
            spending_capacity_ticks: 0.0,
            guard: GrowthGuard::default(),
            economy: None,
        }
    }

    /// Start the next window where this one ended.
    fn reopen(&mut self, tick: u64, at_start: LedgerMarks) {
        self.started = tick;
        self.at_start = at_start;
        self.hauler_ticks = 0;
        self.busy_hauler_ticks = 0;
        self.spending_capacity_ticks = 0.0;
    }
}

/// Minerals per second there are to deliver: income plus the stock above the
/// Reserve Target spread over `reserve_seconds`, between 0 and Spending
/// Capacity. Stock below the target lowers it while gathering refills.
pub fn target_flow(
    income: f32,
    stock: u32,
    reserve_target: u32,
    reserve_seconds: f32,
    spending_capacity: f32,
) -> f32 {
    // `reserve_seconds` may be tuned to 0; the Gather Quota spreads its gap
    // over at least a second too.
    let backlog = (stock as f32 - reserve_target as f32) / reserve_seconds.max(1.0);
    (income + backlog).clamp(0.0, spending_capacity)
}

/// Haulers needed to deliver `target_flow` at `haul_rate` per Hauler; none
/// until a rate is measured.
pub fn throughput_quota(target_flow: f32, haul_rate: f32) -> u32 {
    if haul_rate > 0.0 && target_flow > 0.0 {
        (target_flow / haul_rate).ceil() as u32
    } else {
        0
    }
}

/// Whether Haulers left Production Facilities short of minerals the swarm
/// had: they lost at least one production cycle of `cycle_ticks` waiting for
/// minerals in their hoppers, and its stock is above the Reserve Target.
/// Briefer waits happen between timely deliveries too.
pub fn delivery_short(
    starved_facility_ticks: u64,
    reserve_stock: u32,
    reserve_target: u32,
    cycle_ticks: u32,
) -> bool {
    starved_facility_ticks >= u64::from(cycle_ticks) && reserve_stock > reserve_target
}

/// One finished window as the growth guard judges it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSample {
    /// Haulers averaged over the window, so Haulers that arrived late count
    /// only for the time they could deliver.
    pub mean_haulers: f32,
    pub delivered_rate: f32,
    pub haul_rate: f32,
}

/// Each new window weighs at least `1 / AVERAGED_WINDOWS` in an average, so
/// about this many recent windows decide it; one window's deliveries swing too
/// much to judge added Haulers on.
const AVERAGED_WINDOWS: u32 = 3;

/// A running average of [`WindowSample`]s in which each new window weighs at
/// least `1 / AVERAGED_WINDOWS`, so it follows a changing economy.
#[derive(Debug, Clone, Copy)]
struct Averaged {
    sample: WindowSample,
    windows: u32,
}

impl Averaged {
    fn new(sample: WindowSample) -> Self {
        Self { sample, windows: 1 }
    }

    fn add(&mut self, sample: WindowSample) {
        self.windows = (self.windows + 1).min(AVERAGED_WINDOWS);
        let weight = 1.0 / self.windows as f32;
        let average = &mut self.sample;
        average.mean_haulers += (sample.mean_haulers - average.mean_haulers) * weight;
        average.delivered_rate += (sample.delivered_rate - average.delivered_rate) * weight;
        average.haul_rate += (sample.haul_rate - average.haul_rate) * weight;
    }
}

/// Lets Hauler demand exceed the Haulers that raised delivery when they were
/// added only while further additions keep raising it, so a bottleneck
/// elsewhere cannot make the quota run away. Haulers beyond that count are not
/// replaced when lost. Haulers that fail their trial in a [`delivery_short`]
/// window are judged once more from that window, since delivery measured
/// before a new facility, a power cut or a fight may no longer hold. That
/// window is a low one, so a gain against it allows no further such judgement;
/// only a window without the wait does.
#[derive(Debug, Clone, Copy, Default)]
pub struct GrowthGuard {
    /// Delivery with the Haulers present before the ones on trial arrived.
    reference: Option<Averaged>,
    /// Delivery since Haulers rose above the reference.
    trial: Option<Averaged>,
    /// The most Haulers that raised delivery when added, or were present when
    /// a failed trial was judged once more from a delivery-short window.
    justified: u32,
    /// When Haulers on trial last failed to raise delivery; growing while
    /// `None`.
    stopped_at: Option<u64>,
    /// A failed trial was judged once more since the last window that was not
    /// delivery-short, so the next failure stops growth.
    rebased: bool,
}

impl GrowthGuard {
    pub fn growing(&self) -> bool {
        self.stopped_at.is_none()
    }

    /// Judge the window that just ended and return the most Haulers demand may
    /// ask for next, given `haulers` now.
    pub fn update(
        &mut self,
        tick: u64,
        sample: WindowSample,
        haulers: u32,
        delivery_short: bool,
        tuning: &LogisticsTuning,
    ) -> u32 {
        if !delivery_short {
            self.rebased = false;
        }
        match self.reference.as_mut() {
            None => {
                self.reference = Some(Averaged::new(sample));
                self.justified = haulers;
            }
            // Half a Hauler more on average is enough evidence to judge.
            Some(reference) if sample.mean_haulers >= reference.sample.mean_haulers + 0.5 => {
                let trial = match self.trial.as_mut() {
                    Some(trial) => {
                        trial.add(sample);
                        *trial
                    }
                    None => *self.trial.insert(Averaged::new(sample)),
                };
                let (before, after) = (reference.sample, trial.sample);
                // Added Haulers should deliver at the rate Haulers delivered
                // before they came, not the rate they have already diluted.
                let expected = before.haul_rate * (after.mean_haulers - before.mean_haulers);
                let gained = after.delivered_rate - before.delivered_rate;
                if gained >= tuning.haul_growth_threshold * expected {
                    *reference = trial;
                    self.trial = None;
                    self.justified = self.justified.max(haulers);
                    self.stopped_at = None;
                } else if delivery_short && !self.rebased {
                    // The reference may predate a change in consumption:
                    // judge the next step from the Haulers present.
                    *reference = Averaged::new(sample);
                    self.trial = None;
                    self.justified = self.justified.max(haulers);
                    self.stopped_at = None;
                    self.rebased = true;
                } else {
                    self.stopped_at = Some(tick);
                }
            }
            Some(reference) => {
                self.trial = None;
                if sample.mean_haulers > reference.sample.mean_haulers - 0.5 {
                    reference.add(sample);
                } else {
                    // Lost Haulers: judge later additions from what is left.
                    *reference = Averaged::new(sample);
                }
            }
        }
        if self.stopped_at.is_some_and(|stopped| {
            tick.saturating_sub(stopped) >= u64::from(tuning.haul_growth_retry_ticks)
        }) {
            self.stopped_at = None;
        }
        if self.growing() {
            let step = ((self.justified as f32 * tuning.haul_growth_step).floor() as u32).max(1);
            self.justified.saturating_add(step)
        } else {
            self.justified
        }
    }
}

#[allow(clippy::type_complexity)]
pub fn haul_quota_system(
    tuning: Res<Tuning>,
    territory: Res<TerritorySnapshot>,
    gather: Res<GatherQuotas>,
    ledger: Option<Res<ResourceLedger>>,
    mut quotas: ResMut<HaulQuotas>,
    bots: Query<
        (
            &NanobotType,
            &SwarmMember,
            Has<HaulerAssignment>,
            Has<Cargo>,
            Has<HaulerLoading>,
        ),
        With<Nanobot>,
    >,
) {
    quotas.tick += 1;
    let tick = quotas.tick;
    if !tick.is_multiple_of(SAMPLE_TICKS) {
        return;
    }
    let mut haulers = BTreeMap::<SwarmId, u32>::new();
    let mut busy = BTreeMap::<SwarmId, u32>::new();
    for (kind, member, assigned, loaded, loading) in &bots {
        if *kind != NanobotType::Hauler {
            continue;
        }
        *haulers.entry(member.0).or_default() += 1;
        if assigned || loaded || loading {
            *busy.entry(member.0).or_default() += 1;
        }
    }

    let live_swarms = territory.swarms().collect::<Vec<_>>();
    quotas.swarms.retain(|swarm, _| live_swarms.contains(swarm));
    let ledger = ledger.as_deref();
    for swarm in live_swarms {
        let Some(window) = quotas.swarms.get_mut(&swarm) else {
            // Samples cover the span after them, so a new window counts from
            // its next sample.
            quotas
                .swarms
                .insert(swarm, HaulWindow::new(tick, LedgerMarks::of(ledger, swarm)));
            continue;
        };
        let haulers = haulers.get(&swarm).copied().unwrap_or_default();
        window.hauler_ticks += u64::from(haulers) * SAMPLE_TICKS;
        window.busy_hauler_ticks +=
            u64::from(busy.get(&swarm).copied().unwrap_or_default()) * SAMPLE_TICKS;
        let economy = gather.economy(swarm).unwrap_or_default();
        window.spending_capacity_ticks += economy.spending_capacity * SAMPLE_TICKS as f32;
        let elapsed = tick - window.started;
        if elapsed < HAUL_WINDOW_TICKS {
            continue;
        }
        let now = LedgerMarks::of(ledger, swarm);
        let accrued = now.since(window.at_start);
        let seconds = elapsed as f32 / TICKS_PER_SECOND as f32;
        let delivered = accrued.consumed;
        let income = accrued.extracted as f32 / seconds;
        let sample = WindowSample {
            mean_haulers: window.hauler_ticks as f32 / elapsed as f32,
            delivered_rate: delivered as f32 / seconds,
            haul_rate: if window.busy_hauler_ticks > 0 {
                delivered as f32 * TICKS_PER_SECOND as f32 / window.busy_hauler_ticks as f32
            } else {
                0.0
            },
        };
        let spending_capacity = window.spending_capacity_ticks / elapsed as f32;
        let target_flow = target_flow(
            income,
            economy.reserve_stock,
            economy.reserve_target,
            tuning.production.reserve_seconds,
            spending_capacity,
        );
        let delivery_short = delivery_short(
            accrued.starved_facility_ticks,
            economy.reserve_stock,
            economy.reserve_target,
            tuning.production.ticks_per_bot,
        );
        let cap = window
            .guard
            .update(tick, sample, haulers, delivery_short, &tuning.logistics);
        window.economy = Some(HaulEconomy {
            income,
            spending_capacity,
            target_flow,
            delivered_rate: sample.delivered_rate,
            haul_rate: sample.haul_rate,
            haulers,
            delivery_short,
            growing: window.guard.growing(),
            haul_quota: throughput_quota(target_flow, sample.haul_rate).min(cap),
        });
        window.reopen(tick, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logistics() -> LogisticsTuning {
        LogisticsTuning {
            haul_growth_step: 0.25,
            haul_growth_threshold: 0.5,
            haul_growth_retry_ticks: 3600,
            ..default()
        }
    }

    fn sample(mean_haulers: f32, delivered_rate: f32, haul_rate: f32) -> WindowSample {
        WindowSample {
            mean_haulers,
            delivered_rate,
            haul_rate,
        }
    }

    #[test]
    fn a_new_session_forgets_the_previous_quota() {
        let mut window = HaulWindow::new(
            0,
            LedgerMarks {
                consumed: 500,
                extracted: 900,
                starved_facility_ticks: 40,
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
        });
        crate::nanobot::reset_session(&mut world);
        let quotas = world.resource::<HaulQuotas>();
        assert_eq!(quotas.economy(SwarmId::PLAYER), None);
        assert_eq!(quotas.tick, 0);
    }

    #[test]
    fn target_flow_adds_backlog_above_the_reserve_and_caps_at_spending() {
        assert_eq!(target_flow(3.0, 100, 100, 10.0, 15.0), 3.0);
        assert_eq!(target_flow(3.0, 200, 100, 10.0, 15.0), 13.0);
        assert_eq!(target_flow(3.0, 400, 100, 10.0, 15.0), 15.0);
        assert_eq!(
            target_flow(3.0, 0, 100, 10.0, 15.0),
            0.0,
            "refilling the reserve"
        );
    }

    #[test]
    fn throughput_quota_waits_for_a_measured_rate() {
        assert_eq!(throughput_quota(10.0, 0.0), 0);
        assert_eq!(throughput_quota(10.0, 0.3), 34);
        assert_eq!(throughput_quota(0.0, 0.3), 0);
    }

    #[test]
    fn delivery_is_short_once_facilities_lose_a_cycle_beside_banked_stock() {
        assert!(!delivery_short(119, 100, 50, 120), "less than a cycle");
        assert!(delivery_short(120, 100, 50, 120));
        assert!(
            !delivery_short(120, 50, 50, 120),
            "stock only at the Reserve Target"
        );
        assert!(
            !delivery_short(600, 20, 50, 120),
            "stock below the Reserve Target"
        );
    }

    #[test]
    fn a_delivery_short_window_restarts_judgement_from_the_haulers_present() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        assert_eq!(
            guard.update(1200, sample(5.0, 5.0, 1.0), 5, false, &tuning),
            6
        );
        // A power cut during the trial: the sixth Hauler raised nothing.
        assert_eq!(
            guard.update(2400, sample(6.0, 4.9, 0.82), 6, false, &tuning),
            5
        );
        assert_eq!(
            guard.update(3600 + 4800, sample(6.0, 5.4, 0.9), 6, false, &tuning),
            5,
            "while the sixth Hauler lives, its failed trial never retries"
        );
        assert_eq!(
            guard.update(3600 + 6000, sample(6.0, 5.4, 0.9), 6, true, &tuning),
            7,
            "facilities waited for banked minerals: all six count, and one more may follow"
        );
        assert!(guard.growing());
        // The seventh is judged against the six: half a Hauler's 0.9/s more
        // passes, where against the five it would need 1.0/s for two.
        assert_eq!(
            guard.update(3600 + 7200, sample(7.0, 5.9, 0.84), 7, false, &tuning),
            8
        );
    }

    #[test]
    fn a_step_that_fails_after_a_delivery_short_window_stops_growth() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        assert_eq!(
            guard.update(1200, sample(10.0, 8.0, 0.8), 10, false, &tuning),
            12
        );
        // Facilities wait beside banked stock in every window, but added
        // Haulers deliver nothing more.
        assert_eq!(
            guard.update(2400, sample(12.0, 8.0, 0.67), 12, true, &tuning),
            15,
            "the first failure is judged once more from the Haulers present"
        );
        assert_eq!(
            guard.update(3600, sample(15.0, 8.0, 0.53), 15, true, &tuning),
            12,
            "a step that fails from that window stops growth"
        );
        assert!(!guard.growing());
        assert_eq!(
            guard.update(4800, sample(15.0, 8.0, 0.53), 15, true, &tuning),
            12,
            "later waits change nothing while the failed Haulers live"
        );
    }

    #[test]
    fn a_gain_while_facilities_still_wait_earns_no_second_judgement() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        guard.update(1200, sample(10.0, 8.0, 0.8), 10, false, &tuning);
        assert_eq!(
            guard.update(2400, sample(12.0, 8.0, 0.67), 12, true, &tuning),
            15
        );
        // Delivery recovers from the low window the guard was re-based on:
        // three more Haulers at 0.67/s should add 2.0/s, and 2.0/s is enough.
        assert_eq!(
            guard.update(3600, sample(15.0, 10.0, 0.67), 15, true, &tuning),
            18
        );
        assert_eq!(
            guard.update(4800, sample(18.0, 10.0, 0.56), 18, true, &tuning),
            15,
            "the next failure during the same wait stops growth"
        );
        assert!(!guard.growing());
    }

    #[test]
    fn a_gain_after_the_wait_ends_allows_another_judgement() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        guard.update(1200, sample(10.0, 8.0, 0.8), 10, false, &tuning);
        assert_eq!(
            guard.update(2400, sample(12.0, 8.0, 0.67), 12, true, &tuning),
            15
        );
        assert_eq!(
            guard.update(3600, sample(15.0, 10.0, 0.67), 15, false, &tuning),
            18,
            "the added Haulers deliver, and facilities stop waiting"
        );
        assert_eq!(
            guard.update(4800, sample(18.0, 10.0, 0.56), 18, true, &tuning),
            22,
            "a new wait judges the next failure once more"
        );
    }

    #[test]
    fn a_window_without_the_wait_allows_another_judgement() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        guard.update(1200, sample(10.0, 8.0, 0.8), 10, false, &tuning);
        assert_eq!(
            guard.update(2400, sample(12.0, 8.0, 0.67), 12, true, &tuning),
            15
        );
        assert_eq!(
            guard.update(3600, sample(15.0, 8.0, 0.53), 15, false, &tuning),
            12,
            "the step fails once facilities stop waiting"
        );
        assert_eq!(
            guard.update(4800, sample(15.0, 8.0, 0.53), 15, true, &tuning),
            18,
            "a new wait judges the Haulers present once more"
        );
        assert!(guard.growing());
    }

    #[test]
    fn a_delivery_short_window_without_a_trial_changes_nothing() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        guard.update(1200, sample(10.0, 8.0, 0.8), 10, false, &tuning);
        assert_eq!(
            guard.update(2400, sample(10.2, 8.0, 0.8), 12, true, &tuning),
            12,
            "Haulers that arrived as the window ended are not on trial yet"
        );
        // Two more Haulers at 0.8/s should add 1.5/s; nothing is not enough.
        assert_eq!(
            guard.update(3600, sample(12.0, 8.0, 0.67), 12, true, &tuning),
            15,
            "the first failure during the wait is judged once more"
        );
    }

    #[test]
    fn losing_haulers_during_the_wait_earns_no_second_judgement() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        guard.update(1200, sample(10.0, 8.0, 0.8), 10, false, &tuning);
        assert_eq!(
            guard.update(2400, sample(12.0, 8.0, 0.67), 12, true, &tuning),
            15
        );
        assert_eq!(
            guard.update(3600, sample(9.0, 6.5, 0.72), 9, true, &tuning),
            15,
            "lost Haulers are replaced up to the quota"
        );
        assert_eq!(
            guard.update(4800, sample(15.0, 6.5, 0.43), 15, true, &tuning),
            12,
            "their replacements fail during the same wait"
        );
        assert!(!guard.growing());
    }

    #[test]
    fn growth_steps_by_a_quarter_of_the_haulers() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        assert_eq!(
            guard.update(1200, sample(2.0, 1.0, 0.5), 2, false, &tuning),
            3,
            "at least one"
        );
        assert_eq!(
            guard.update(2400, sample(2.0, 1.0, 0.5), 2, false, &tuning),
            3,
            "no evidence yet"
        );
        assert_eq!(
            guard.update(3600, sample(19.0, 9.0, 0.5), 20, false, &tuning),
            25
        );
    }

    #[test]
    fn growth_holds_at_the_haulers_that_raised_delivery_and_retries_once_extras_are_gone() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        assert_eq!(
            guard.update(1200, sample(20.0, 4.0, 0.2), 20, false, &tuning),
            25
        );
        // Four more Haulers at the earlier 0.2/s should add 0.8/s; 0.3/s is
        // under half.
        assert_eq!(
            guard.update(2400, sample(24.0, 4.3, 0.18), 24, false, &tuning),
            20
        );
        assert!(!guard.growing());
        assert_eq!(
            guard.update(2400 + 3600, sample(24.0, 4.3, 0.18), 24, false, &tuning),
            20,
            "no retry while the added Haulers still fail"
        );
        assert_eq!(
            guard.update(2400 + 4800, sample(20.0, 4.0, 0.2), 20, false, &tuning),
            20,
            "the delay counts from the last failure"
        );
        assert_eq!(
            guard.update(6000 + 3600, sample(20.0, 4.0, 0.2), 20, false, &tuning),
            25,
            "retried after the delay"
        );
    }

    #[test]
    fn a_lucky_window_does_not_justify_haulers_that_failed_on_average() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        assert_eq!(
            guard.update(1200, sample(16.0, 3.2, 0.2), 16, false, &tuning),
            20
        );
        // Four more Haulers should add 0.8/s, so they need 0.4/s.
        assert_eq!(
            guard.update(2400, sample(20.0, 3.3, 0.165), 20, false, &tuning),
            16
        );
        assert_eq!(
            guard.update(3600, sample(20.0, 3.1, 0.155), 20, false, &tuning),
            16
        );
        assert_eq!(
            guard.update(4800, sample(20.0, 3.9, 0.195), 20, false, &tuning),
            16,
            "+0.7/s in one window, +0.23/s on average"
        );
        for window in 0..20 {
            assert_eq!(
                guard.update(
                    6000 + 1200 * window,
                    sample(20.0, 3.2, 0.16),
                    20,
                    false,
                    &tuning
                ),
                16,
                "unproven Haulers are not replaced and do not ratchet the quota up"
            );
        }
    }

    #[test]
    fn late_haulers_count_only_for_the_time_they_were_present() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        guard.update(1200, sample(20.0, 4.0, 0.2), 20, false, &tuning);
        // Four Haulers arrived halfway through: two more on average, which
        // should add 0.4/s; 0.25/s is enough.
        assert_eq!(
            guard.update(2400, sample(22.0, 4.25, 0.19), 24, false, &tuning),
            30
        );
        assert!(guard.growing());
    }

    #[test]
    fn growth_resumes_once_added_haulers_raise_delivery_on_average() {
        let tuning = logistics();
        let mut guard = GrowthGuard::default();
        guard.update(1200, sample(20.0, 4.0, 0.2), 20, false, &tuning);
        guard.update(2400, sample(24.0, 4.0, 0.17), 24, false, &tuning);
        assert!(!guard.growing());
        // Averaged with the failed window: 26 Haulers delivering 4.5/s, short
        // of the 0.6/s gain six more should bring.
        assert_eq!(
            guard.update(3600, sample(28.0, 5.0, 0.18), 28, false, &tuning),
            20
        );
        assert_eq!(
            guard.update(4800, sample(28.0, 5.2, 0.19), 28, false, &tuning),
            35
        );
        assert!(guard.growing());
    }
}
