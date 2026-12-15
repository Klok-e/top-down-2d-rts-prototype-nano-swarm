//! Per-battle measurements, kept in memory and served by `battle.stats`.

mod mineral_starvation;

use crate::{
    ai_battle::AiBattleConfig,
    intent::IntentGrid,
    nanobot::{
        Cargo, Charge, Charger, Filament, GarrisonPost, GatherQuotas, HaulQuotas, Health,
        HeldGround, MatchOutcome, Nanobot, NanobotType, Objectives, OwnerSwarm, PlannedStructure,
        PowerNetworks, PowerStation, ProductionFacility, Structure, Swarm, SwarmEliminationSet,
        SwarmEliminationState, SwarmId, SwarmMember, WithinChargerRadius, claimed_cells,
        is_gathered, is_powered, pending_cells, world_to_cell,
    },
    perf::{HitchEpisodeSummary, HitchRecorderPlugin},
    resources::{ResourceDeposit, ResourceKind, Stockpile, buffered_minerals},
    session::SessionRules,
    strategic_runtime::{ControllerProfile, ControllerTelemetry},
    tuning::{Tuning, TuningEdit, TuningJournal},
};
use bevy::prelude::*;
use mineral_starvation::MineralStarvationLog;
#[doc(hidden)]
pub use mineral_starvation::MineralStarvationObservation;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

#[derive(Resource, Debug, Clone, Default)]
pub struct BattleStatisticsConfig {
    pub seed: u64,
    pub headless: bool,
    pub unbounded: bool,
    pub simulation_only: bool,
    pub max_ticks: Option<std::num::NonZeroU64>,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct BattleTotals {
    pub births: u64,
    pub deaths: u64,
    pub minerals_gathered: u64,
    pub minerals_consumed: u64,
    pub structures_built: u64,
    pub structures_lost: u64,
    pub effective_damage_total: u64,
    pub effective_damage_nanobots: u64,
    pub effective_damage_structures: u64,
    #[serde(default)]
    pub charger_plans_started: u64,
    #[serde(default)]
    pub chargers_built: u64,
    pub power_stations_built: u64,
    pub filaments_built: u64,
    pub filaments_lost: u64,
    pub power_minerals_spent_on_charge: u64,
    pub power_minerals_spent_on_production: u64,
    pub construction_minerals_spent: u64,
    #[serde(skip)]
    unpowered_facility_ticks: u64,
    #[serde(default)]
    pub charger_plans_paint_cancelled: u64,
    #[serde(default)]
    pub charger_plans_access_cancelled: u64,
    #[serde(default)]
    pub charger_pulses: u64,
}

pub enum BattleEvent {
    Birth,
    Death,
    ChargerPlanStarted,
    ChargerBuilt,
    PowerStationBuilt,
    FilamentBuilt,
    FilamentLost,
    PowerSpentOnCharge(u32),
    PowerSpentOnProduction(u32),
    /// Build Cost minerals a completed structure used up.
    ConstructionSpent(u32),
    UnpoweredFacilityTick,
    ChargerPlanPaintCancelled,
    ChargerPlanAccessCancelled,
    /// A Charger pulse restored Charge to at least one Defender.
    ChargerPulse,
    Gathered {
        amount: u32,
        deposit: Entity,
        painted: bool,
    },
    MineralStarvedFacilityTick,
    Consumed(u32),
    StructureBuilt,
    StructureLost,
    EffectiveNanobotDamage(u32),
    EffectiveStructureDamage(u32),
}

#[derive(Debug, Default)]
struct EconomyWindow {
    extracted_deposits: BTreeSet<Entity>,
    mineral_starved_facility_ticks: u64,
}

#[derive(Resource, Debug, Default)]
pub struct BattleCounters {
    totals: BTreeMap<u32, BattleTotals>,
    minerals_by_deposit: BTreeMap<(SwarmId, Entity), u64>,
    economy_windows: BTreeMap<u32, EconomyWindow>,
    frozen: bool,
}

impl BattleCounters {
    /// Whether the battle has ended and its statistics no longer change.
    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    pub fn record(&mut self, swarm: SwarmId, event: BattleEvent) {
        if self.frozen {
            return;
        }
        let total = self.totals.entry(swarm.0).or_default();
        match event {
            BattleEvent::Birth => total.births += 1,
            BattleEvent::Death => total.deaths += 1,
            BattleEvent::ChargerPlanStarted => total.charger_plans_started += 1,
            BattleEvent::ChargerBuilt => total.chargers_built += 1,
            BattleEvent::PowerStationBuilt => total.power_stations_built += 1,
            BattleEvent::FilamentBuilt => total.filaments_built += 1,
            BattleEvent::FilamentLost => total.filaments_lost += 1,
            BattleEvent::PowerSpentOnCharge(amount) => {
                total.power_minerals_spent_on_charge += u64::from(amount);
                total.minerals_consumed += u64::from(amount);
            }
            BattleEvent::PowerSpentOnProduction(amount) => {
                total.power_minerals_spent_on_production += u64::from(amount);
                total.minerals_consumed += u64::from(amount);
            }
            BattleEvent::ConstructionSpent(amount) => {
                total.construction_minerals_spent += u64::from(amount);
                total.minerals_consumed += u64::from(amount);
            }
            BattleEvent::UnpoweredFacilityTick => total.unpowered_facility_ticks += 1,
            BattleEvent::ChargerPlanPaintCancelled => total.charger_plans_paint_cancelled += 1,
            BattleEvent::ChargerPlanAccessCancelled => total.charger_plans_access_cancelled += 1,
            BattleEvent::ChargerPulse => total.charger_pulses += 1,
            BattleEvent::Gathered {
                amount,
                deposit,
                painted,
            } => {
                total.minerals_gathered += u64::from(amount);
                if amount > 0 {
                    *self
                        .minerals_by_deposit
                        .entry((swarm, deposit))
                        .or_default() += u64::from(amount);
                    if painted {
                        self.economy_windows
                            .entry(swarm.0)
                            .or_default()
                            .extracted_deposits
                            .insert(deposit);
                    }
                }
            }
            BattleEvent::MineralStarvedFacilityTick => {
                self.economy_windows
                    .entry(swarm.0)
                    .or_default()
                    .mineral_starved_facility_ticks += 1;
            }
            BattleEvent::Consumed(amount) => total.minerals_consumed += u64::from(amount),
            BattleEvent::StructureBuilt => total.structures_built += 1,
            BattleEvent::StructureLost => total.structures_lost += 1,
            BattleEvent::EffectiveNanobotDamage(amount) => {
                total.effective_damage_total += u64::from(amount);
                total.effective_damage_nanobots += u64::from(amount);
            }
            BattleEvent::EffectiveStructureDamage(amount) => {
                total.effective_damage_total += u64::from(amount);
                total.effective_damage_structures += u64::from(amount);
            }
        }
    }

    pub fn totals_for(&self, swarm: SwarmId) -> BattleTotals {
        self.totals.get(&swarm.0).copied().unwrap_or_default()
    }
}

pub struct BattleStatisticsPlugin;
impl Plugin for BattleStatisticsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BattleStatisticsConfig>()
            .init_resource::<SessionRules>()
            .init_resource::<Tuning>()
            .init_resource::<TuningJournal>()
            .add_message::<AppExit>()
            .add_systems(
                PostStartup,
                start_run.run_if(not(resource_exists::<
                    crate::session_lifecycle::SessionGeneration,
                >)),
            )
            .add_systems(
                FixedFirst,
                start_tick
                    .before(crate::navigation_runtime::refresh_navigation)
                    .run_if(resource_exists::<BattleRun>),
            )
            .add_systems(
                FixedLast,
                (record_unpowered_facility_ticks, collect_tick)
                    .chain()
                    .after(SwarmEliminationSet)
                    .run_if(resource_exists::<BattleRun>),
            );
        if !app
            .world()
            .resource::<BattleStatisticsConfig>()
            .simulation_only
            && !app.is_plugin_added::<HitchRecorderPlugin>()
        {
            app.add_plugins(HitchRecorderPlugin);
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Timing {
    pub count: usize,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
}

impl Timing {
    fn from_samples(samples: &mut [f64]) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        samples.sort_unstable_by(f64::total_cmp);
        let quantile = |fraction: f64| {
            samples[((samples.len() as f64 * fraction).ceil() as usize).saturating_sub(1)]
        };
        Self {
            count: samples.len(),
            mean_ms: samples.iter().sum::<f64>() / samples.len() as f64,
            p50_ms: quantile(0.5),
            p95_ms: quantile(0.95),
            p99_ms: quantile(0.99),
            max_ms: *samples.last().unwrap(),
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SwarmSample {
    pub population: u64,
    pub workers: u64,
    pub haulers: u64,
    pub defenders: u64,
    pub owned_deposits: usize,
    pub mineral_income: u64,
    pub mineral_starved_facility_seconds: f64,
    pub unspent_minerals: u32,
    pub charged_defenders: u64,
    pub defenders_within_charger_radius: u64,
    pub powered_chargers: u64,
    pub unpowered_chargers: u64,
    pub powered_production_facilities: u64,
    pub unpowered_production_facilities: u64,
    pub unpowered_facility_seconds: f64,
    #[serde(default)]
    pub held_cells: u64,
    #[serde(default)]
    pub cut_off_cells: u64,
    /// Standing, completed Filaments, and how many of them are withering.
    #[serde(default)]
    pub filaments: u64,
    #[serde(default)]
    pub withering_filaments: u64,
    #[serde(default)]
    pub claimed_cells: u64,
    #[serde(default)]
    pub pending_cells: u64,
    /// The Objective's Intent Grid cell, if any.
    #[serde(default)]
    pub objective: Option<[i32; 2]>,
    #[serde(default)]
    pub objective_contested: bool,
    /// The Muster Cell's Intent Grid cell, while there is an Objective.
    #[serde(default)]
    pub muster_cell: Option<[i32; 2]>,
    /// Living Defenders posted to Garrisons, in the Reserve, and of the
    /// Reserve gathered in the Muster Cell.
    #[serde(default)]
    pub garrison_defenders: u64,
    #[serde(default)]
    pub reserve_defenders: u64,
    #[serde(default)]
    pub gathered_defenders: u64,
    /// Gather Quota inputs and result at sample time.
    #[serde(default)]
    pub spending_capacity: f32,
    #[serde(default)]
    pub reserve_target: u32,
    #[serde(default)]
    pub reserve_stock: u32,
    #[serde(default)]
    pub gather_quota: u32,
    #[serde(default)]
    pub gathering_workers: u32,
    #[serde(default)]
    pub gather_rate: f32,
    /// Haul Quota inputs and result from the last finished window.
    #[serde(default)]
    pub haul_target_flow: f32,
    #[serde(default)]
    pub delivered_rate: f32,
    #[serde(default)]
    pub haul_rate: f32,
    #[serde(default)]
    pub haul_quota: u32,
    #[serde(default)]
    pub haul_growing: bool,
    pub elimination_seconds: Option<f64>,
    #[serde(default)]
    pub deposit_extraction: Vec<DepositExtraction>,
    #[serde(flatten)]
    pub totals: BattleTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepositExtraction {
    pub cell: [i32; 2],
    pub owner: Option<u32>,
    pub minerals_extracted: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct BattleSample {
    pub simulation_seconds: f64,
    pub fixed_tick: u64,
    pub tick_timing: Timing,
    pub frame_timing: Option<Timing>,
    pub controllers: BTreeMap<u32, ControllerProfile>,
    pub swarms: BTreeMap<u32, SwarmSample>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    InProgress,
    Completed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BattleTerminationReason {
    SwarmElimination,
    TickLimit,
}

/// The most compact hitch summaries a run keeps; later ones are only counted.
const HITCH_SUMMARY_LIMIT: usize = 1_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BattleSummary {
    pub schema_version: u32,
    pub scenario: String,
    pub seed: u64,
    pub timestep_seconds: f64,
    pub headless: bool,
    pub unbounded: bool,
    #[serde(default)]
    pub simulation_only: bool,
    #[serde(default)]
    pub max_ticks: Option<std::num::NonZeroU64>,
    pub code_revision: String,
    pub dirty_worktree: bool,
    pub ai_battle: AiBattleConfig,
    pub tuning: Tuning,
    pub tuning_edits: Vec<TuningEdit>,
    pub status: RunStatus,
    pub outcome: Option<String>,
    #[serde(default)]
    pub termination_reason: Option<BattleTerminationReason>,
    pub samples: u64,
    #[serde(default)]
    pub hitch_episodes_suppressed: u64,
    pub latest: BattleSample,
}

impl BattleSummary {
    fn records_frame_timing(&self) -> bool {
        !self.headless || !self.unbounded
    }
}

#[derive(Resource)]
pub struct BattleRun {
    pub summary: BattleSummary,
    samples: Vec<serde_json::Value>,
    hitch_summaries: Vec<HitchEpisodeSummary>,
    mineral_starvation: MineralStarvationLog,
    tick_start: Instant,
    ticks: u64,
    tuning_journal_offset: usize,
    tuning_start_tick: u64,
    elimination_ticks: BTreeMap<SwarmId, u64>,
    next_sample_seconds: f64,
    tick_samples: Vec<f64>,
    frame_samples: Vec<f64>,
}

fn start_run(world: &mut World) {
    start_session(world);
}

/// Begin recording the session just populated, replacing any earlier run.
pub(crate) fn start_session(world: &mut World) {
    if !world.resource::<SessionRules>().record_statistics {
        world.remove_resource::<BattleRun>();
        world.remove_resource::<BattleCounters>();
        return;
    }
    let config = world.resource::<BattleStatisticsConfig>().clone();
    let run = BattleRun::new(
        &config,
        world
            .get_resource::<AiBattleConfig>()
            .cloned()
            .unwrap_or_default(),
        world.resource::<Tuning>().clone(),
        world.resource::<Time<Fixed>>().timestep().as_secs_f64(),
        world.resource::<SessionRules>().scenario_name,
        world
            .get_resource::<TuningJournal>()
            .map_or(0, |journal| journal.entries.len()),
        crate::tuning::fixed_tick(world),
    );
    world.insert_resource(run);
    world.insert_resource(BattleCounters::default());
}

impl BattleRun {
    fn new(
        config: &BattleStatisticsConfig,
        ai_battle: AiBattleConfig,
        tuning: Tuning,
        timestep_seconds: f64,
        scenario_name: &str,
        tuning_journal_offset: usize,
        tuning_start_tick: u64,
    ) -> Self {
        Self {
            summary: BattleSummary {
                schema_version: 17,
                scenario: scenario_name.into(),
                seed: config.seed,
                timestep_seconds,
                headless: config.headless,
                unbounded: config.unbounded,
                simulation_only: config.simulation_only,
                max_ticks: config.max_ticks,
                code_revision: env!("NANO_SWARM_CODE_REVISION").into(),
                dirty_worktree: env!("NANO_SWARM_DIRTY_WORKTREE") == "true",
                ai_battle,
                tuning,
                tuning_edits: Vec::new(),
                status: RunStatus::InProgress,
                outcome: None,
                termination_reason: None,
                samples: 0,
                hitch_episodes_suppressed: 0,
                latest: BattleSample::default(),
            },
            samples: Vec::new(),
            hitch_summaries: Vec::new(),
            mineral_starvation: MineralStarvationLog::default(),
            tick_start: Instant::now(),
            ticks: 0,
            tuning_journal_offset,
            tuning_start_tick,
            elimination_ticks: BTreeMap::new(),
            next_sample_seconds: 1.,
            tick_samples: Vec::with_capacity(64),
            frame_samples: Vec::with_capacity(64),
        }
    }

    /// Why the simulation stopped advancing fixed ticks, if it has: a finished headless battle
    /// freezes until shutdown.
    pub(crate) fn halt_reason(&self) -> Option<BattleTerminationReason> {
        self.summary
            .headless
            .then_some(self.summary.termination_reason)
            .flatten()
    }

    pub(crate) fn record_frame(
        &mut self,
        frame_ns: u64,
        paused: bool,
        closed: Option<&HitchEpisodeSummary>,
    ) {
        if self.summary.status != RunStatus::InProgress {
            return;
        }
        if self.summary.records_frame_timing() && !paused {
            self.frame_samples.push(frame_ns as f64 / 1_000_000.);
        }
        if let Some(episode) = closed {
            if self.hitch_summaries.len() < HITCH_SUMMARY_LIMIT {
                self.hitch_summaries.push(episode.clone());
            } else {
                self.summary.hitch_episodes_suppressed += 1;
            }
        }
    }

    /// The `battle.stats` summary and records whose indices exceed each cursor.
    pub(crate) fn stats_payload(
        &self,
        after_sample: Option<u64>,
        after_hitch: Option<u64>,
        after_mineral_starvation_onset: Option<u64>,
    ) -> serde_json::Value {
        fn newer<T>(list: &[T], after: Option<u64>) -> &[T] {
            let start = after.map_or(0, |after| {
                usize::try_from(after).map_or(list.len(), |n| n.saturating_add(1))
            });
            &list[start.min(list.len())..]
        }
        let mut summary = serde_json::to_value(&self.summary).expect("summary serializes");
        if let Some(object) = summary.as_object_mut() {
            object.remove("latest");
        }
        serde_json::json!({
            "summary": summary,
            "samples": newer(&self.samples, after_sample),
            "hitches": newer(&self.hitch_summaries, after_hitch),
            "last_sample": self.samples.len().checked_sub(1),
            "last_hitch": self.hitch_summaries.len().checked_sub(1),
            "mineral_starvation_onsets": self.mineral_starvation.after(after_mineral_starvation_onset).collect::<Vec<_>>(),
            "last_mineral_starvation_onset": self.mineral_starvation.last_index(),
            "mineral_starvation_onsets_evicted": self.mineral_starvation.evicted(),
            "mineral_starvation_onsets_omitted": self.mineral_starvation.omitted_after(after_mineral_starvation_onset),
        })
    }

    fn record_sample(&mut self, sample: BattleSample) {
        self.samples.push(sample_json(&sample));
        self.summary.samples += 1;
        self.summary.latest = sample;
    }
}

/// One sample as typed JSON: a `swarms` array with one object per swarm,
/// repeating the sample-level fields in each swarm object.
fn sample_json(sample: &BattleSample) -> serde_json::Value {
    let t = &sample.tick_timing;
    let frame = sample.frame_timing.as_ref();
    let swarms: Vec<_> = sample
        .swarms
        .iter()
        .map(|(swarm, s)| {
            let c = s.totals;
            let controller = sample.controllers.get(swarm).cloned().unwrap_or_default();
            serde_json::json!({
                "simulation_seconds": sample.simulation_seconds,
                "fixed_tick": sample.fixed_tick,
                "swarm": swarm,
                "population": s.population,
                "workers": s.workers,
                "haulers": s.haulers,
                "defenders": s.defenders,
                "births": c.births,
                "deaths": c.deaths,
                "minerals_gathered": c.minerals_gathered,
                "minerals_consumed": c.minerals_consumed,
                "structures_built": c.structures_built,
                "structures_lost": c.structures_lost,
                "effective_damage_total": c.effective_damage_total,
                "effective_damage_nanobots": c.effective_damage_nanobots,
                "effective_damage_structures": c.effective_damage_structures,
                "elimination_seconds": s.elimination_seconds,
                "tick_count": t.count,
                "tick_mean_ms": t.mean_ms,
                "tick_p50_ms": t.p50_ms,
                "tick_p95_ms": t.p95_ms,
                "tick_p99_ms": t.p99_ms,
                "tick_max_ms": t.max_ms,
                "frame_count": frame.map(|f| f.count),
                "frame_mean_ms": frame.map(|f| f.mean_ms),
                "frame_p95_ms": frame.map(|f| f.p95_ms),
                "frame_max_ms": frame.map(|f| f.max_ms),
                "controller_reviews": controller.reviews,
                "controller_intent_edits": controller.intent_edits,
                "controller_planning_micros": controller.planning_micros,
                "owned_deposits": s.owned_deposits,
                "mineral_income": s.mineral_income,
                "mineral_starved_facility_seconds": s.mineral_starved_facility_seconds,
                "unspent_minerals": s.unspent_minerals,
                "charged_defenders": s.charged_defenders,
                "defenders_within_charger_radius": s.defenders_within_charger_radius,
                "powered_chargers": s.powered_chargers,
                "unpowered_chargers": s.unpowered_chargers,
                "powered_production_facilities": s.powered_production_facilities,
                "unpowered_production_facilities": s.unpowered_production_facilities,
                "unpowered_facility_seconds": s.unpowered_facility_seconds,
                "held_cells": s.held_cells,
                "cut_off_cells": s.cut_off_cells,
                "filaments": s.filaments,
                "withering_filaments": s.withering_filaments,
                "claimed_cells": s.claimed_cells,
                "pending_cells": s.pending_cells,
                "objective": s.objective,
                "objective_contested": s.objective_contested,
                "muster_cell": s.muster_cell,
                "garrison_defenders": s.garrison_defenders,
                "reserve_defenders": s.reserve_defenders,
                "gathered_defenders": s.gathered_defenders,
                "charger_plans_started": c.charger_plans_started,
                "chargers_built": c.chargers_built,
                "power_stations_built": c.power_stations_built,
                "filaments_built": c.filaments_built,
                "filaments_lost": c.filaments_lost,
                "power_minerals_spent_on_charge": c.power_minerals_spent_on_charge,
                "power_minerals_spent_on_production": c.power_minerals_spent_on_production,
                "construction_minerals_spent": c.construction_minerals_spent,
                "charger_plans_paint_cancelled": c.charger_plans_paint_cancelled,
                "charger_plans_access_cancelled": c.charger_plans_access_cancelled,
                "charger_pulses": c.charger_pulses,
                "defend_erased": controller.defend_erased,
                "spending_capacity": s.spending_capacity,
                "reserve_target": s.reserve_target,
                "reserve_stock": s.reserve_stock,
                "gather_quota": s.gather_quota,
                "gathering_workers": s.gathering_workers,
                "gather_rate": s.gather_rate,
                "haul_target_flow": s.haul_target_flow,
                "delivered_rate": s.delivered_rate,
                "haul_rate": s.haul_rate,
                "haul_quota": s.haul_quota,
                "haul_growing": s.haul_growing,
                "deposit_extraction": s.deposit_extraction,
            })
        })
        .collect();
    serde_json::json!({ "swarms": swarms })
}

fn start_tick(mut run: ResMut<BattleRun>) {
    if run.summary.status == RunStatus::InProgress {
        run.tick_start = Instant::now();
    }
}

fn snapshot(world: &mut World, run: &mut BattleRun) -> BattleSample {
    if let Some(journal) = world.get_resource::<TuningJournal>() {
        run.summary.tuning_edits.extend(
            journal.entries[run.tuning_journal_offset..]
                .iter()
                .cloned()
                .map(|mut edit| {
                    edit.fixed_tick = edit.fixed_tick.saturating_sub(run.tuning_start_tick);
                    edit
                }),
        );
        run.tuning_journal_offset = journal.entries.len();
    }
    let mut swarms = BTreeMap::new();
    let mut owners = world.query_filtered::<&SwarmId, With<Swarm>>();
    for id in owners.iter(world) {
        swarms.insert(id.0, SwarmSample::default());
    }
    let mut structures = world.query_filtered::<(
        Entity,
        &OwnerSwarm,
        Option<&Structure>,
        Option<&ProductionFacility>,
        Option<&Stockpile>,
        Option<&PowerStation>,
        Has<Charger>,
    ), (
        Without<PlannedStructure>,
        Or<(
            With<ProductionFacility>,
            With<Stockpile>,
            With<PowerStation>,
            With<Charger>,
        )>,
    )>();
    let networks = world.get_resource::<PowerNetworks>();
    for (entity, owner, condition, facility, stockpile, station, charger) in structures.iter(world)
    {
        if condition.is_none_or(|condition| !condition.is_collapsed())
            && let Ok(id) = owners.get(world, owner.0)
        {
            let swarm = swarms.entry(id.0).or_default();
            let minerals = buffered_minerals(facility, stockpile, station);
            swarm.unspent_minerals = swarm.unspent_minerals.saturating_add(minerals);
            let powered = is_powered(networks, entity);
            if charger {
                if powered {
                    swarm.powered_chargers += 1;
                } else {
                    swarm.unpowered_chargers += 1;
                }
            }
            if facility.is_some() {
                if powered {
                    swarm.powered_production_facilities += 1;
                } else {
                    swarm.unpowered_production_facilities += 1;
                }
            }
        }
    }
    let mut filaments = world
        .query_filtered::<(Entity, &OwnerSwarm), (With<Filament>, Without<PlannedStructure>)>();
    let held_ground = world.get_resource::<HeldGround>();
    for (entity, owner) in filaments.iter(world) {
        if let Ok(id) = owners.get(world, owner.0) {
            let swarm = swarms.entry(id.0).or_default();
            swarm.filaments += 1;
            if held_ground.is_some_and(|ground| !ground.is_live(entity)) {
                swarm.withering_filaments += 1;
            }
        }
    }
    for (owner, plan) in world
        .query::<(&OwnerSwarm, &PlannedStructure)>()
        .iter(world)
    {
        if let Ok(id) = owners.get(world, owner.0) {
            let swarm = swarms.entry(id.0).or_default();
            swarm.unspent_minerals = swarm.unspent_minerals.saturating_add(plan.minerals());
        }
    }
    let mut nanobots = world.query_filtered::<(
        &SwarmMember,
        &NanobotType,
        Option<&Charge>,
        Option<&Cargo>,
        Option<&Health>,
        Has<WithinChargerRadius>,
        (&Transform, Option<&GarrisonPost>),
    ), With<Nanobot>>();
    let objectives = world.get_resource::<Objectives>();
    for (owner, kind, charge, cargo, health, in_radius, (transform, post)) in nanobots.iter(world) {
        let s = swarms.entry(owner.0.0).or_default();
        let living = health.is_none_or(|health| health.current > 0);
        if let Some(cargo) = cargo
            && cargo.kind == ResourceKind::Minerals
            && living
        {
            s.unspent_minerals = s.unspent_minerals.saturating_add(cargo.amount);
        }
        s.population += 1;
        match kind {
            NanobotType::Worker => s.workers += 1,
            NanobotType::Hauler => s.haulers += 1,
            NanobotType::Defender => {
                s.defenders += 1;
                if !living {
                    continue;
                }
                s.charged_defenders += u64::from(charge.is_some_and(Charge::is_charged));
                s.defenders_within_charger_radius += u64::from(in_radius);
                if post.is_some() {
                    s.garrison_defenders += 1;
                } else {
                    s.reserve_defenders += 1;
                }
                let objective = objectives.and_then(|objectives| objectives.get(owner.0));
                s.gathered_defenders += u64::from(is_gathered(
                    objective,
                    post,
                    transform.translation.truncate(),
                ));
            }
        }
    }
    let simulation_seconds = run.ticks as f64 * run.summary.timestep_seconds;
    let economy_windows =
        std::mem::take(&mut world.resource_mut::<BattleCounters>().economy_windows);
    let mut deposits: Vec<_> = world
        .query_filtered::<(Entity, &Transform, Option<&OwnerSwarm>), With<ResourceDeposit>>()
        .iter(world)
        .map(|(deposit, transform, owner)| {
            let cell = world_to_cell(transform.translation.truncate()).to_array();
            let owner = owner.and_then(|owner| owners.get(world, owner.0).ok());
            (cell, owner.map(|id| id.0), deposit)
        })
        .collect();
    deposits.sort_unstable();
    if let Some(quotas) = world.get_resource::<GatherQuotas>() {
        for (id, economy) in quotas.iter() {
            if let Some(swarm) = swarms.get_mut(&id.0) {
                swarm.spending_capacity = economy.spending_capacity;
                swarm.reserve_target = economy.reserve_target;
                swarm.reserve_stock = economy.reserve_stock;
                swarm.gather_quota = economy.gather_quota;
                swarm.gathering_workers = economy.gathering_workers;
                swarm.gather_rate = economy.gather_rate;
            }
        }
    }
    if let Some(quotas) = world.get_resource::<HaulQuotas>() {
        for (id, economy) in quotas.iter() {
            if let Some(swarm) = swarms.get_mut(&id.0) {
                swarm.haul_target_flow = economy.target_flow;
                swarm.delivered_rate = economy.delivered_rate;
                swarm.haul_rate = economy.haul_rate;
                swarm.haul_quota = economy.haul_quota;
                swarm.haul_growing = economy.growing;
            }
        }
    }
    let held_ground = world.get_resource::<HeldGround>();
    let objectives = world.get_resource::<Objectives>();
    let grid = world.get_resource::<IntentGrid>();
    let counters = world.resource::<BattleCounters>();
    for (id, swarm) in &mut swarms {
        let swarm_id = SwarmId(*id);
        swarm.totals = counters.totals_for(swarm_id);
        if let Some(ground) = held_ground {
            let cells = ground.held_cells(swarm_id);
            swarm.held_cells = cells.len() as u64;
            swarm.cut_off_cells = cells.iter().filter(|(_, cut_off)| *cut_off).count() as u64;
        }
        if let Some(grid) = grid {
            swarm.claimed_cells = claimed_cells(grid, swarm_id).len() as u64;
            swarm.pending_cells = held_ground.map_or(swarm.claimed_cells, |ground| {
                pending_cells(grid, ground, swarm_id).len() as u64
            });
        }
        if let Some(objective) = objectives.and_then(|objectives| objectives.get(swarm_id)) {
            swarm.objective = Some([objective.cell.x, objective.cell.y]);
            swarm.objective_contested = objective.contested;
            swarm.muster_cell = Some([objective.muster.x, objective.muster.y]);
        }
        swarm.unpowered_facility_seconds =
            swarm.totals.unpowered_facility_ticks as f64 * run.summary.timestep_seconds;
        swarm.deposit_extraction = deposits
            .iter()
            .map(|&(cell, owner, deposit)| DepositExtraction {
                cell,
                owner,
                minerals_extracted: counters
                    .minerals_by_deposit
                    .get(&(SwarmId(*id), deposit))
                    .copied()
                    .unwrap_or_default(),
            })
            .collect();
        let previously_gathered = run
            .summary
            .latest
            .swarms
            .get(id)
            .map_or(0, |previous| previous.totals.minerals_gathered);
        swarm.mineral_income = swarm.totals.minerals_gathered - previously_gathered;
        if let Some(window) = economy_windows.get(id) {
            swarm.owned_deposits = window.extracted_deposits.len();
            swarm.mineral_starved_facility_seconds =
                window.mineral_starved_facility_ticks as f64 * run.summary.timestep_seconds;
        }
        swarm.elimination_seconds = run
            .elimination_ticks
            .get(&SwarmId(*id))
            .map(|tick| *tick as f64 * run.summary.timestep_seconds);
    }
    let tick_timing = Timing::from_samples(&mut run.tick_samples);
    run.tick_samples.clear();
    let frame_timing = run
        .summary
        .records_frame_timing()
        .then(|| Timing::from_samples(&mut run.frame_samples));
    run.frame_samples.clear();
    let controllers = world
        .get_resource::<ControllerTelemetry>()
        .map(ControllerTelemetry::profiles)
        .unwrap_or_default();
    BattleSample {
        simulation_seconds,
        fixed_tick: run.ticks,
        tick_timing,
        frame_timing,
        controllers,
        swarms,
    }
}

#[allow(clippy::type_complexity)]
fn record_unpowered_facility_ticks(
    networks: Option<Res<PowerNetworks>>,
    facilities: Query<
        (Entity, &OwnerSwarm, Option<&Structure>),
        (With<ProductionFacility>, Without<PlannedStructure>),
    >,
    owners: Query<&SwarmId, With<Swarm>>,
    mut counters: ResMut<BattleCounters>,
) {
    for (entity, owner, structure) in &facilities {
        if structure.is_none_or(|structure| !structure.is_collapsed())
            && !is_powered(networks.as_deref(), entity)
            && let Ok(&swarm) = owners.get(owner.0)
        {
            counters.record(swarm, BattleEvent::UnpoweredFacilityTick);
        }
    }
}

fn collect_tick(world: &mut World) {
    let mut run = world.remove_resource::<BattleRun>().unwrap();
    if run.summary.status != RunStatus::InProgress {
        world.insert_resource(run);
        return;
    }
    run.tick_samples
        .push(run.tick_start.elapsed().as_secs_f64() * 1000.);
    run.ticks += 1;
    if let Some(state) = world.get_resource::<SwarmEliminationState>() {
        for id in &state.eliminated {
            run.elimination_ticks.entry(*id).or_insert(run.ticks);
        }
    }
    let outcome = match world
        .get_resource::<MatchOutcome>()
        .copied()
        .unwrap_or_default()
    {
        MatchOutcome::InProgress => None,
        terminal => Some(world.resource::<SessionRules>().outcome_name(terminal)),
    };
    if let Some(outcome) = outcome {
        run.summary.status = RunStatus::Completed;
        run.summary.outcome = Some(outcome);
        run.summary.termination_reason = Some(BattleTerminationReason::SwarmElimination);
    } else if run
        .summary
        .max_ticks
        .is_some_and(|limit| run.ticks >= limit.get())
    {
        run.summary.status = RunStatus::Interrupted;
        run.summary.termination_reason = Some(BattleTerminationReason::TickLimit);
    }
    let terminal = run.summary.status != RunStatus::InProgress;
    if terminal {
        world.resource_mut::<BattleCounters>().frozen = true;
    }
    if terminal || run.ticks as f64 * run.summary.timestep_seconds >= run.next_sample_seconds {
        let sample = snapshot(world, &mut run);
        run.record_sample(sample);
        run.next_sample_seconds += 1.;
    }
    if terminal && run.summary.headless {
        // A non-windowed battle freezes its simulation and waits for `process.shutdown`.
        world.resource_mut::<Time<Virtual>>().pause();
        let mut clock = world.resource_mut::<Time<Fixed>>();
        let overstep = clock.overstep();
        clock.discard_overstep(overstep);
    }
    world.insert_resource(run);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_stats_keep_the_first_thousand_hitch_summaries_and_count_the_rest() {
        let mut run = BattleRun::new(
            &BattleStatisticsConfig::default(),
            AiBattleConfig::default(),
            Tuning::default(),
            1. / 60.,
            "ai-battle",
            0,
            0,
        );
        let episode = HitchEpisodeSummary::default();
        for _ in 0..HITCH_SUMMARY_LIMIT + 2 {
            run.record_frame(0, false, Some(&episode));
        }

        let stats = run.stats_payload(None, None, None);

        assert_eq!(stats["hitches"].as_array().map(Vec::len), Some(1_000));
        assert_eq!(stats["last_hitch"], 999);
        assert_eq!(stats["summary"]["hitch_episodes_suppressed"], 2);
    }
}
