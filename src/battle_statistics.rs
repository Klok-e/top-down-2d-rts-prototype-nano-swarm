//! Per-battle measurements, kept in memory and served by `battle.stats`.

mod mineral_starvation;

use crate::{
    ai_battle::AiBattleConfig,
    claim::ClaimGrid,
    nanobot::{
        Attacks, AutomaticClaims, Cargo, DefenderPosture, DefenderTargets, DefenderUpkeep,
        Filament, GarrisonPost, GatherQuotas, HaulQuotas, Health, HeldGround, MatchOutcome,
        Nanobot, NanobotType, OwnerSwarm, PendingClaims, PlannedStructure, ProductionFacility,
        Strongholds, Structure, Swarm, SwarmEliminationSet, SwarmEliminationState, SwarmId,
        SwarmMember, border_cells, claimed_cells, pending_cells, world_to_cell,
    },
    perf::{HitchEpisodeSummary, HitchRecorderPlugin},
    reachability::SwarmReachabilityMap,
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
    pub worker_deaths: u64,
    pub hauler_deaths: u64,
    pub defender_deaths: u64,
    /// Defenders disbanded for want of upkeep: not counted in `deaths`.
    #[serde(default)]
    pub defenders_disbanded: u64,
    pub minerals_gathered: u64,
    pub minerals_consumed: u64,
    pub structures_built: u64,
    pub structures_lost: u64,
    pub effective_damage_total: u64,
    pub effective_damage_nanobots: u64,
    pub effective_damage_structures: u64,
    pub filaments_built: u64,
    pub filaments_lost: u64,
    pub construction_minerals_spent: u64,
    #[serde(default)]
    pub party_deaths: u64,
    #[serde(default)]
    pub party_cells_taken: u64,
}

pub enum BattleEvent {
    Birth,
    Death(NanobotType),
    /// A Defender disbanded for want of upkeep.
    Disbanded,
    FilamentBuilt,
    FilamentLost,
    /// Build Cost minerals a completed structure used up.
    ConstructionSpent(u32),
    Gathered {
        amount: u32,
        deposit: Entity,
    },
    MineralStarvedFacilityTick,
    Consumed(u32),
    StructureBuilt,
    StructureLost,
    EffectiveNanobotDamage(u32),
    EffectiveStructureDamage(u32),
    /// A Defender died out in a Skirmish Party.
    PartyDeath,
    /// A Skirmish Party took a cell.
    PartyTookCell,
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
            BattleEvent::Death(kind) => {
                total.deaths += 1;
                *match kind {
                    NanobotType::Worker => &mut total.worker_deaths,
                    NanobotType::Hauler => &mut total.hauler_deaths,
                    NanobotType::Defender => &mut total.defender_deaths,
                } += 1;
            }
            BattleEvent::Disbanded => total.defenders_disbanded += 1,
            BattleEvent::FilamentBuilt => total.filaments_built += 1,
            BattleEvent::FilamentLost => total.filaments_lost += 1,
            BattleEvent::ConstructionSpent(amount) => {
                total.construction_minerals_spent += u64::from(amount);
                total.minerals_consumed += u64::from(amount);
            }
            BattleEvent::Gathered { amount, deposit } => {
                total.minerals_gathered += u64::from(amount);
                if amount > 0 {
                    *self
                        .minerals_by_deposit
                        .entry((swarm, deposit))
                        .or_default() += u64::from(amount);
                    self.economy_windows
                        .entry(swarm.0)
                        .or_default()
                        .extracted_deposits
                        .insert(deposit);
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
            BattleEvent::PartyDeath => total.party_deaths += 1,
            BattleEvent::PartyTookCell => total.party_cells_taken += 1,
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
                collect_tick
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
    pub production_facilities: u64,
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
    /// Of the controller's pending claims the swarm is not growing into, those
    /// that wait for the claims before them and those wire cannot reach.
    #[serde(default)]
    pub waiting_claims: u64,
    #[serde(default)]
    pub blocked_claims: u64,
    /// Claims the swarm made for itself since the match began, and its idle
    /// Workers at its latest Filament planning review.
    #[serde(default)]
    pub automatic_claims: u64,
    #[serde(default)]
    pub idle_workers: u64,
    /// The swarm's Defender Target at sample time.
    #[serde(default)]
    pub defender_target: u64,
    /// Living Defenders posted to Garrisons or awaiting a post, called by a
    /// Stronghold and not out in a Wave, and out in a Wave, returning ones
    /// included.
    #[serde(default)]
    pub garrison_defenders: u64,
    #[serde(default)]
    pub stronghold_defenders: u64,
    /// Living Defenders posted to a Front Cell, and to another Border Cell.
    #[serde(default)]
    pub front_posted_defenders: u64,
    #[serde(default)]
    pub border_posted_defenders: u64,
    #[serde(default)]
    pub wave_defenders: u64,
    /// Members of a Wave whose Attack has ended, on their way back.
    #[serde(default)]
    pub returning_defenders: u64,
    /// Living Defenders out in a Skirmish Party at sample time, who are also
    /// counted in their other role.
    #[serde(default)]
    pub party_defenders: u64,
    /// The swarm's Strongholds, and the Defenders standing in them, at sample
    /// time.
    #[serde(default)]
    pub strongholds: u64,
    #[serde(default)]
    pub stronghold_standing_defenders: u64,
    /// Attacks that are out at sample time.
    #[serde(default)]
    pub attacks_out: u64,
    /// Attacks the swarm has ordered, cancelled, won (the target held) and
    /// lost (all members dead), since the match began.
    #[serde(default)]
    pub attacks_ordered: u32,
    #[serde(default)]
    pub attacks_cancelled: u32,
    #[serde(default)]
    pub attacks_won: u32,
    #[serde(default)]
    pub attacks_lost: u32,
    /// Gather Quota inputs and result at sample time.
    #[serde(default)]
    pub spending_capacity: f32,
    /// Minerals per second the swarm's Defenders cost to keep, minerals of it
    /// paid since the match began, and the debt not yet paid.
    #[serde(default)]
    pub upkeep: f32,
    #[serde(default)]
    pub upkeep_paid: u64,
    #[serde(default)]
    pub upkeep_debt: u32,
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
    pub haul_quota: u32,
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
                schema_version: 28,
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
                "worker_deaths": c.worker_deaths,
                "hauler_deaths": c.hauler_deaths,
                "defender_deaths": c.defender_deaths,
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
                "controller_claim_edits": controller.edits,
                "controller_planning_micros": controller.planning_micros,
                "owned_deposits": s.owned_deposits,
                "mineral_income": s.mineral_income,
                "mineral_starved_facility_seconds": s.mineral_starved_facility_seconds,
                "unspent_minerals": s.unspent_minerals,
                "production_facilities": s.production_facilities,
                "held_cells": s.held_cells,
                "cut_off_cells": s.cut_off_cells,
                "filaments": s.filaments,
                "withering_filaments": s.withering_filaments,
                "claimed_cells": s.claimed_cells,
                "pending_cells": s.pending_cells,
                "waiting_claims": s.waiting_claims,
                "blocked_claims": s.blocked_claims,
                "automatic_claims": s.automatic_claims,
                "idle_workers": s.idle_workers,
                "defender_target": s.defender_target,
                "garrison_defenders": s.garrison_defenders,
                "stronghold_defenders": s.stronghold_defenders,
                "front_posted_defenders": s.front_posted_defenders,
                "border_posted_defenders": s.border_posted_defenders,
                "wave_defenders": s.wave_defenders,
                "returning_defenders": s.returning_defenders,
                "party_defenders": s.party_defenders,
                "party_deaths": c.party_deaths,
                "party_cells_taken": c.party_cells_taken,
                "strongholds": s.strongholds,
                "stronghold_standing_defenders": s.stronghold_standing_defenders,
                "attacks_out": s.attacks_out,
                "attacks_ordered": s.attacks_ordered,
                "attacks_cancelled": s.attacks_cancelled,
                "attacks_won": s.attacks_won,
                "attacks_lost": s.attacks_lost,
                "filaments_built": c.filaments_built,
                "filaments_lost": c.filaments_lost,
                "construction_minerals_spent": c.construction_minerals_spent,
                "claims_released": controller.claims_released,
                "spending_capacity": s.spending_capacity,
                "upkeep": s.upkeep,
                "upkeep_paid": s.upkeep_paid,
                "upkeep_debt": s.upkeep_debt,
                "defenders_disbanded": c.defenders_disbanded,
                "reserve_target": s.reserve_target,
                "reserve_stock": s.reserve_stock,
                "gather_quota": s.gather_quota,
                "gathering_workers": s.gathering_workers,
                "gather_rate": s.gather_rate,
                "haul_target_flow": s.haul_target_flow,
                "delivered_rate": s.delivered_rate,
                "haul_quota": s.haul_quota,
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
    ), (
        Without<PlannedStructure>,
        Or<(With<ProductionFacility>, With<Stockpile>)>,
    )>();
    for (_, owner, condition, facility, stockpile) in structures.iter(world) {
        if condition.is_none_or(|condition| !condition.is_collapsed())
            && let Ok(id) = owners.get(world, owner.0)
        {
            let swarm = swarms.entry(id.0).or_default();
            let minerals = buffered_minerals(facility, stockpile);
            swarm.unspent_minerals = swarm.unspent_minerals.saturating_add(minerals);
            if facility.is_some() {
                swarm.production_facilities += 1;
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
        Option<&Cargo>,
        Option<&Health>,
        DefenderPosture,
        Option<&GarrisonPost>,
    ), With<Nanobot>>();
    let mut posts = Vec::<(SwarmId, IVec2)>::new();
    for (owner, kind, cargo, health, posture, post) in nanobots.iter(world) {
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
                let standing = posture.standing();
                if standing.party {
                    s.party_defenders += 1;
                }
                if let Some(post) = post.filter(|_| !standing.out && !standing.stronghold) {
                    posts.push((owner.0, post.cell));
                }
                if standing.returning {
                    s.returning_defenders += 1;
                } else if standing.out {
                    s.wave_defenders += 1;
                } else if standing.stronghold {
                    s.stronghold_defenders += 1;
                } else {
                    s.garrison_defenders += 1;
                }
            }
        }
    }
    if let (Some(grid), Some(ground)) = (
        world.get_resource::<ClaimGrid>(),
        world.get_resource::<HeldGround>(),
    ) {
        let reachability = world.get_resource::<SwarmReachabilityMap>();
        let mut borders = std::collections::HashMap::new();
        for (swarm, cell) in posts {
            let border = borders
                .entry(swarm)
                .or_insert_with(|| border_cells(grid, ground, reachability, swarm));
            let s = swarms.entry(swarm.0).or_default();
            match border.iter().find(|border| border.cell == cell) {
                Some(border) if border.front => s.front_posted_defenders += 1,
                _ => s.border_posted_defenders += 1,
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
                swarm.upkeep = economy.upkeep;
                swarm.reserve_target = economy.reserve_target;
                swarm.reserve_stock = economy.reserve_stock;
                swarm.gather_quota = economy.gather_quota;
                swarm.gathering_workers = economy.gathering_workers;
                swarm.gather_rate = economy.gather_rate;
            }
        }
    }
    if let Some(upkeep) = world.get_resource::<DefenderUpkeep>() {
        for (id, swarm) in &mut swarms {
            let account = upkeep.account(SwarmId(*id));
            swarm.upkeep_paid = account.paid;
            swarm.upkeep_debt = account.debt;
        }
    }
    if let Some(quotas) = world.get_resource::<HaulQuotas>() {
        for (id, economy) in quotas.iter() {
            if let Some(swarm) = swarms.get_mut(&id.0) {
                swarm.haul_target_flow = economy.target_flow;
                swarm.delivered_rate = economy.delivered_rate;
                swarm.haul_quota = economy.haul_quota;
            }
        }
    }
    let held_ground = world.get_resource::<HeldGround>();
    let grid = world.get_resource::<ClaimGrid>();
    let counters = world.resource::<BattleCounters>();
    for (id, swarm) in &mut swarms {
        let swarm_id = SwarmId(*id);
        swarm.totals = counters.totals_for(swarm_id);
        if let Some(ground) = held_ground {
            let cells = ground.held_cells(swarm_id);
            swarm.held_cells = cells.len() as u64;
            swarm.cut_off_cells = cells.iter().filter(|(_, cut_off)| *cut_off).count() as u64;
        }
        if let Some(claims) = world.get_resource::<PendingClaims>() {
            swarm.waiting_claims = claims.waiting(swarm_id).len() as u64;
            swarm.blocked_claims = claims.blocked(swarm_id).len() as u64;
        }
        if let Some(automatic) = world.get_resource::<AutomaticClaims>() {
            swarm.automatic_claims = u64::from(automatic.made(swarm_id));
            swarm.idle_workers = u64::from(automatic.idle_workers(swarm_id));
        }
        if let Some(targets) = world.get_resource::<DefenderTargets>() {
            swarm.defender_target = u64::from(targets.get(swarm_id).unwrap_or_default());
        }
        if let Some(grid) = grid {
            swarm.claimed_cells = claimed_cells(grid, swarm_id).len() as u64;
            swarm.pending_cells = held_ground.map_or(swarm.claimed_cells, |ground| {
                pending_cells(grid, ground, swarm_id).len() as u64
            });
        }
        if let Some(strongholds) = world.get_resource::<Strongholds>() {
            for (_, stronghold) in strongholds.of(swarm_id) {
                swarm.strongholds += 1;
                swarm.stronghold_standing_defenders += u64::from(stronghold.standing);
            }
        }
        if let Some(attacks) = world.get_resource::<Attacks>() {
            let counts = attacks.counts(swarm_id);
            swarm.attacks_out = attacks.of(swarm_id).count() as u64;
            swarm.attacks_ordered = counts.ordered;
            swarm.attacks_cancelled = counts.cancelled;
            swarm.attacks_won = counts.won;
            swarm.attacks_lost = counts.lost;
        }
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
