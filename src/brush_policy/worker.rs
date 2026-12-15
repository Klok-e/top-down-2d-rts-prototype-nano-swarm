//! Headless match worker for training and evaluation.
//!
//! The trainer and worker exchange little-endian binary frames, each prefixed
//! with its `u32` byte length. The worker first writes a JSON hello frame that
//! names the observation's inputs and the actions, then plays one match per
//! start frame:
//!
//! ```text
//! start     layout u8, seed u64, max ticks u32
//! decision  1 u8, tick u32, seats u8, then per seat:
//!           swarm u8, input [u8; INPUT_BYTES]
//! reply     per seat of the decision: edit count u16, edits [u16]
//! end       2 u8, JSON match result
//! ```

use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use bevy::{
    app::App,
    math::IVec2,
    prelude::{With, World},
    time::TimeUpdateStrategy,
};

use super::{
    BrushAction, CELLS, DECISION_PERIOD_TICKS, INPUT_BYTES, PLANES, SCALARS, SIDE, gameplay_balance,
};
use crate::{
    Presentation,
    ai_battle::{AiBattleConfig, AiBattleLayout},
    battle_statistics::{BattleCounters, BattleRun, BattleTotals},
    build_app_with_tuning,
    intent::IntentKind,
    nanobot::{
        HeldGround, MatchOutcome, Nanobot, NanobotType, PopulationDemand, SwarmId, SwarmMember,
    },
    scenario_selection::{Scenario, ScenarioSelection},
    session::SimulationSeed,
    strategic_runtime::{
        BrushDecision, BrushDriver, ControllerKind, ControllerTelemetry, DefaultController,
        DriveBrush,
    },
    tuning::{Tuning, TuningStore},
};

const DECISION: u8 = 1;
const END: u8 = 2;
const SWARMS: [SwarmId; 2] = [SwarmId::PLAYER, SwarmId(1)];

/// Serve matches until stdin closes.
pub fn run(tuning_file: &Path) -> Result<()> {
    run_systems_on_one_thread();
    let (_, tuning) = TuningStore::load(tuning_file).map_err(anyhow::Error::msg)?;
    write_frame(&serde_json::to_vec(&hello(&tuning))?)?;
    while let Some(frame) = read_frame()? {
        let start = Start::parse(&frame)?;
        let result = play(tuning_file, &start)?;
        let mut frame = vec![END];
        frame.extend(serde_json::to_vec(&result)?);
        write_frame(&frame)?;
    }
    Ok(())
}

/// Many workers share the machine, so each simulates on its own thread only.
fn run_systems_on_one_thread() {
    use bevy::tasks::{AsyncComputeTaskPool, ComputeTaskPool, IoTaskPool, TaskPoolBuilder};
    let pool = || TaskPoolBuilder::new().num_threads(1).build();
    ComputeTaskPool::get_or_init(pool);
    AsyncComputeTaskPool::get_or_init(pool);
    IoTaskPool::get_or_init(pool);
}

fn hello(tuning: &Tuning) -> serde_json::Value {
    serde_json::json!({
        "side": SIDE,
        "cells": CELLS,
        "kinds": IntentKind::COUNT,
        "planes": PLANES,
        "scalars": SCALARS,
        "input_bytes": INPUT_BYTES,
        "decision_period_ticks": DECISION_PERIOD_TICKS,
        "code_revision": env!("NANO_SWARM_CODE_REVISION"),
        "dirty_worktree": env!("NANO_SWARM_DIRTY_WORKTREE") == "true",
        "balance": gameplay_balance(tuning),
    })
}

/// Cumulative per-swarm totals in match results.
const TOTALS: [&str; 8] = [
    "minerals_gathered",
    "minerals_consumed",
    "effective_damage_nanobots",
    "effective_damage_structures",
    "structures_built",
    "structures_lost",
    "births",
    "deaths",
];

fn totals(totals: BattleTotals) -> [u64; TOTALS.len()] {
    [
        totals.minerals_gathered,
        totals.minerals_consumed,
        totals.effective_damage_nanobots,
        totals.effective_damage_structures,
        totals.structures_built,
        totals.structures_lost,
        totals.births,
        totals.deaths,
    ]
}

struct Start {
    layout: AiBattleLayout,
    seed: u64,
    max_ticks: u32,
}

impl Start {
    fn parse(frame: &[u8]) -> Result<Self> {
        ensure!(frame.len() == 13, "start frame holds {} bytes", frame.len());
        Ok(Self {
            layout: match frame[0] {
                0 => AiBattleLayout::Standard,
                1 => AiBattleLayout::Flanks,
                layout => bail!("unknown layout {layout}"),
            },
            seed: u64::from_le_bytes(frame[1..9].try_into()?),
            max_ticks: u32::from_le_bytes(frame[9..13].try_into()?),
        })
    }
}

/// Build a match that advances one simulation tick per update.
fn build_match(tuning_file: &Path, start: &Start, link: &Arc<Mutex<Link>>) -> Result<App> {
    let mut app = build_app_with_tuning(Presentation::SimulationOnly, tuning_file)
        .map_err(anyhow::Error::msg)?;
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::AiBattle;
    app.insert_resource(selection)
        .insert_resource(AiBattleConfig {
            layout: start.layout,
        })
        .insert_resource(SimulationSeed(start.seed))
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
        .insert_resource(DefaultController(ControllerKind::Driven))
        .insert_resource(BrushDriver::new(FrameDriver { link: link.clone() }));
    app.finish();
    app.cleanup();
    Ok(app)
}

/// Ticks over which a match result measures each swarm's recent gathering.
const RECENT_TICKS: u64 = 3600;
/// Ticks between the samples recent gathering is measured from.
const GATHER_SAMPLE_TICKS: u64 = 60;

/// Minerals each swarm had gathered, sampled from the start of a match, with
/// the oldest sample the latest one at least [`RECENT_TICKS`] old, or the start.
struct GatherSamples(VecDeque<(u64, [u64; SWARMS.len()])>);

impl GatherSamples {
    fn new() -> Self {
        Self(VecDeque::from([(0, [0; SWARMS.len()])]))
    }

    fn record(&mut self, tick: u64, gathered: [u64; SWARMS.len()]) {
        self.0.push_back((tick, gathered));
        self.forget_before(tick);
    }

    fn forget_before(&mut self, tick: u64) {
        while self
            .0
            .get(1)
            .is_some_and(|&(sampled, _)| sampled + RECENT_TICKS <= tick)
        {
            self.0.pop_front();
        }
    }

    /// What each swarm had gathered [`RECENT_TICKS`] before `tick`, to the
    /// next sample, or at the start of the match.
    fn baseline(&mut self, tick: u64) -> [u64; SWARMS.len()] {
        self.forget_before(tick);
        self.0[0].1
    }
}

/// Whether `swarm` has every Nanobot its Population Demand asks for.
fn demand_met(world: &mut World, swarm: SwarmId) -> bool {
    let Some(demand) = world.get_resource::<PopulationDemand>() else {
        return true;
    };
    let desired = NanobotType::ALL.map(|kind| demand.desired_for(swarm, kind));
    let mut living = [0; NanobotType::COUNT];
    let mut bots = world.query_filtered::<(&SwarmMember, &NanobotType), With<Nanobot>>();
    for (member, kind) in bots.iter(world) {
        if member.0 == swarm {
            living[*kind as usize] += 1;
        }
    }
    living
        .iter()
        .zip(desired)
        .all(|(&living, desired)| living >= desired)
}

/// `swarm`'s Held Cells, with whether each is cut off.
fn held_cells(world: &World, swarm: SwarmId) -> Vec<(IVec2, bool)> {
    world
        .get_resource::<HeldGround>()
        .map(|ground| ground.held_cells(swarm))
        .unwrap_or_default()
}

fn play(tuning_file: &Path, start: &Start) -> Result<serde_json::Value> {
    let started = Instant::now();
    let link = Arc::new(Mutex::new(Link::default()));
    let mut app = build_match(tuning_file, start, &link)?;
    let mut starting_ground = None;
    let mut gathered = GatherSamples::new();
    let (ticks, outcome) = loop {
        app.update();
        // Recording statistics samples costs time and nothing here reads them.
        app.world_mut().remove_resource::<BattleRun>();
        if let Some(error) = link.lock().unwrap().error.take() {
            return Err(error);
        }
        let ticks = crate::tuning::fixed_tick(app.world());
        let world = app.world();
        starting_ground.get_or_insert_with(|| SWARMS.map(|swarm| held_cells(world, swarm)));
        if ticks.is_multiple_of(GATHER_SAMPLE_TICKS) {
            let counters = world.resource::<BattleCounters>();
            gathered.record(
                ticks,
                SWARMS.map(|swarm| counters.totals_for(swarm).minerals_gathered),
            );
        }
        match *app.world().resource::<MatchOutcome>() {
            MatchOutcome::InProgress if ticks < u64::from(start.max_ticks) => {}
            outcome => break (ticks, outcome),
        }
    };
    let demand_met = SWARMS.map(|swarm| demand_met(app.world_mut(), swarm));
    let recent_baseline = gathered.baseline(ticks);
    let world = app.world();
    let counters = world.resource::<BattleCounters>();
    let profiles = world.resource::<ControllerTelemetry>().profiles();
    let starting_ground = starting_ground.unwrap_or_default();
    let swarms: Vec<_> = SWARMS
        .iter()
        .enumerate()
        .map(|(seat, &swarm)| {
            let mut entry: serde_json::Map<_, _> = TOTALS
                .iter()
                .zip(totals(counters.totals_for(swarm)))
                .map(|(name, total)| (name.to_string(), total.into()))
                .collect();
            let profile = profiles.get(&swarm.0).cloned().unwrap_or_default();
            entry.insert("decisions".into(), profile.reviews.into());
            entry.insert("edits".into(), profile.intent_edits.into());
            let held = held_cells(world, swarm);
            let cut_off = held.iter().filter(|(_, cut_off)| *cut_off).count();
            let starting_lost = starting_ground[seat]
                .iter()
                .filter(|(cell, _)| !held.iter().any(|(held, _)| held == cell))
                .count();
            entry.insert("held_cells".into(), held.len().into());
            entry.insert("cut_off_cells".into(), cut_off.into());
            entry.insert("starting_cells_lost".into(), starting_lost.into());
            entry.insert(
                "recent_minerals_gathered".into(),
                (counters.totals_for(swarm).minerals_gathered - recent_baseline[seat]).into(),
            );
            entry.insert("demand_met".into(), demand_met[seat].into());
            entry
        })
        .collect();
    let waited = link.lock().unwrap().waited;
    Ok(serde_json::json!({
        "layout": start.layout,
        "seed": start.seed,
        "ticks": ticks,
        "termination": match outcome {
            MatchOutcome::InProgress => "tick_limit",
            MatchOutcome::Winner(_) | MatchOutcome::Draw => "swarm_elimination",
        },
        "winner": match outcome {
            MatchOutcome::Winner(swarm) => Some(swarm.0),
            MatchOutcome::InProgress | MatchOutcome::Draw => None,
        },
        "draw": outcome == MatchOutcome::Draw,
        "swarms": swarms,
        "wall_seconds": started.elapsed().as_secs_f64(),
        "wait_seconds": waited.as_secs_f64(),
    }))
}

/// What a match's driver reports to its match loop.
#[derive(Default)]
struct Link {
    /// Time spent waiting for the trainer.
    waited: Duration,
    error: Option<anyhow::Error>,
}

struct FrameDriver {
    link: Arc<Mutex<Link>>,
}

impl DriveBrush for FrameDriver {
    fn decide(&mut self, tick: u64, decisions: Vec<BrushDecision>) -> Vec<Vec<BrushAction>> {
        let count = decisions.len();
        self.exchange(tick, decisions).unwrap_or_else(|error| {
            self.link.lock().unwrap().error = Some(error);
            vec![Vec::new(); count]
        })
    }
}

impl FrameDriver {
    fn exchange(
        &mut self,
        tick: u64,
        decisions: Vec<BrushDecision>,
    ) -> Result<Vec<Vec<BrushAction>>> {
        let mut frame = vec![DECISION];
        frame.extend((tick as u32).to_le_bytes());
        frame.push(u8::try_from(decisions.len())?);
        for decision in &decisions {
            frame.push(decision.owner.0 as u8);
            frame.extend(&decision.input);
        }
        write_frame(&frame)?;
        let started = Instant::now();
        let reply = read_frame()?.context("the trainer closed a match in progress")?;
        self.link.lock().unwrap().waited += started.elapsed();
        let mut reply = reply.as_slice();
        let mut choices = Vec::with_capacity(decisions.len());
        for _ in &decisions {
            let (edits, rest) = reply
                .split_first_chunk::<2>()
                .context("the reply is too short")?;
            let edits = usize::from(u16::from_le_bytes(*edits));
            ensure!(rest.len() >= 2 * edits, "the reply is too short");
            let (actions, rest) = rest.split_at(2 * edits);
            reply = rest;
            choices.push(
                actions
                    .as_chunks()
                    .0
                    .iter()
                    .map(|&bytes| {
                        let index = u16::from_le_bytes(bytes).into();
                        BrushAction::from_index(index).context("the reply has an unknown action")
                    })
                    .collect::<Result<_>>()?,
            );
        }
        ensure!(reply.is_empty(), "the reply is too long");
        Ok(choices)
    }
}

fn write_frame(frame: &[u8]) -> Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(&u32::try_from(frame.len())?.to_le_bytes())?;
    out.write_all(frame)?;
    out.flush()?;
    Ok(())
}

/// The next frame, or `None` once stdin closes between frames.
fn read_frame() -> Result<Option<Vec<u8>>> {
    let mut input = io::stdin().lock();
    let mut length = [0; 4];
    if let Err(error) = input.read_exact(&mut length) {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            return Ok(None);
        }
        return Err(error.into());
    }
    let mut frame = vec![0; u32::from_le_bytes(length) as usize];
    input.read_exact(&mut frame)?;
    Ok(Some(frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_gathering_counts_from_the_latest_sample_a_minute_old_or_the_start() {
        let mut samples = GatherSamples::new();
        assert_eq!(
            samples.baseline(700),
            [0, 0],
            "a short match counts from its start"
        );
        for tick in (GATHER_SAMPLE_TICKS..=36_540).step_by(GATHER_SAMPLE_TICKS as usize) {
            samples.record(tick, [tick, 2 * tick]);
        }
        let baseline = samples.baseline(36_599);
        assert_eq!(
            baseline,
            [32_940, 65_880],
            "the latest sample at least 3,600 ticks old"
        );
    }
}
