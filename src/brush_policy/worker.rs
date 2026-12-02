//! Headless match worker for training and evaluation.
//!
//! The trainer and worker exchange little-endian binary frames, each prefixed
//! with its `u32` byte length. The worker first writes a JSON hello frame that
//! describes the schema, then plays one match per start frame:
//!
//! ```text
//! start     layout u8, seat kinds [u8; 2], record u8, seed u64, max ticks u32
//! decision  1 u8, tick u32, seats u8, then per seat:
//!           swarm u8, kind u8, totals [u32; 8], input [u8; INPUT_BYTES],
//!           edit count u8, edits [u16] (the scripted edits)
//! reply     per driven seat of the decision: edit count u8, edits [u16]
//! end       2 u8, JSON match result
//! ```
//!
//! Seat kinds are 0 for driven, 1 for paced scripted and 2 for scripted. The
//! worker expects a reply only to decisions with a driven seat, and includes
//! scripted seats only when recording.

use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use bevy::{app::App, time::TimeUpdateStrategy};

use super::{
    BrushAction, CELLS, DECISION_PERIOD_TICKS, EDITS_PER_DECISION, INPUT_BYTES, PLANES, SCALARS,
    SCHEMA_VERSION, SIDE, gameplay_balance,
};
use crate::{
    Presentation,
    ai_battle::{AiBattleConfig, AiBattleLayout},
    battle_statistics::{BattleCounters, BattleRun, BattleTotals},
    build_app_with_tuning,
    intent::IntentKind,
    nanobot::{MatchOutcome, SwarmId},
    scenario_selection::{Scenario, ScenarioSelection},
    session::SimulationSeed,
    strategic_runtime::{
        BrushDecision, BrushDriver, ControllerKind, ControllerRoster, ControllerTelemetry,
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
        "schema": SCHEMA_VERSION,
        "side": SIDE,
        "cells": CELLS,
        "kinds": IntentKind::COUNT,
        "planes": PLANES,
        "scalars": SCALARS,
        "input_bytes": INPUT_BYTES,
        "edits_per_decision": EDITS_PER_DECISION,
        "decision_period_ticks": DECISION_PERIOD_TICKS,
        "totals": TOTALS,
        "code_revision": env!("NANO_SWARM_CODE_REVISION"),
        "dirty_worktree": env!("NANO_SWARM_DIRTY_WORKTREE") == "true",
        "balance": gameplay_balance(tuning),
    })
}

/// Cumulative per-swarm totals in decision frames, in order.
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
    seats: [ControllerKind; 2],
    record: bool,
    seed: u64,
    max_ticks: u32,
}

impl Start {
    fn parse(frame: &[u8]) -> Result<Self> {
        ensure!(frame.len() == 16, "start frame holds {} bytes", frame.len());
        let seat = |kind| {
            Ok(match kind {
                0 => ControllerKind::Driven,
                1 => ControllerKind::PacedScripted,
                2 => ControllerKind::Scripted,
                _ => bail!("unknown seat kind {kind}"),
            })
        };
        Ok(Self {
            layout: match frame[0] {
                0 => AiBattleLayout::Standard,
                1 => AiBattleLayout::Flanks,
                layout => bail!("unknown layout {layout}"),
            },
            seats: [seat(frame[1])?, seat(frame[2])?],
            record: frame[3] != 0,
            seed: u64::from_le_bytes(frame[4..12].try_into()?),
            max_ticks: u32::from_le_bytes(frame[12..16].try_into()?),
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
        .insert_resource(ControllerRoster {
            swarms: SWARMS.into_iter().zip(start.seats.clone()).collect(),
            ..Default::default()
        });
    let records = start.record || start.seats.iter().any(is_driven);
    if records {
        app.insert_resource(BrushDriver::new(FrameDriver {
            seats: start.seats.clone(),
            record: start.record,
            link: link.clone(),
        }));
    }
    app.finish();
    app.cleanup();
    Ok(app)
}

fn play(tuning_file: &Path, start: &Start) -> Result<serde_json::Value> {
    let started = Instant::now();
    let link = Arc::new(Mutex::new(Link::default()));
    let mut app = build_match(tuning_file, start, &link)?;
    let (ticks, outcome) = loop {
        app.update();
        // Recording statistics samples costs time and nothing here reads them.
        app.world_mut().remove_resource::<BattleRun>();
        if let Some(error) = link.lock().unwrap().error.take() {
            return Err(error);
        }
        let ticks = crate::tuning::fixed_tick(app.world());
        match *app.world().resource::<MatchOutcome>() {
            MatchOutcome::InProgress if ticks < u64::from(start.max_ticks) => {}
            outcome => break (ticks, outcome),
        }
    };
    let world = app.world();
    let counters = world.resource::<BattleCounters>();
    let profiles = world.resource::<ControllerTelemetry>().profiles();
    let swarms: Vec<_> = SWARMS
        .iter()
        .map(|&swarm| {
            let mut entry: serde_json::Map<_, _> = TOTALS
                .iter()
                .zip(totals(counters.totals_for(swarm)))
                .map(|(name, total)| (name.to_string(), total.into()))
                .collect();
            let profile = profiles.get(&swarm.0).cloned().unwrap_or_default();
            entry.insert("decisions".into(), profile.reviews.into());
            entry.insert("edits".into(), profile.intent_edits.into());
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

fn is_driven(kind: &ControllerKind) -> bool {
    matches!(kind, ControllerKind::Driven)
}

struct FrameDriver {
    seats: [ControllerKind; 2],
    record: bool,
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
        frame.push(0);
        let mut driven = 0;
        for decision in &decisions {
            let is_driven = is_driven(&self.seats[decision.owner.0 as usize]);
            driven += usize::from(is_driven);
            if !is_driven && !self.record {
                continue;
            }
            frame[5] += 1;
            frame.push(decision.owner.0 as u8);
            frame.push(u8::from(!is_driven));
            for total in totals(decision.totals) {
                frame.extend((total as u32).to_le_bytes());
            }
            frame.extend(&decision.input);
            let edits = decision.scripted.as_deref().unwrap_or_default();
            frame.push(u8::try_from(edits.len())?);
            for edit in edits {
                frame.extend((edit.index() as u16).to_le_bytes());
            }
        }
        if frame[5] > 0 {
            write_frame(&frame)?;
        }
        if driven == 0 {
            return Ok(vec![Vec::new(); decisions.len()]);
        }
        let started = Instant::now();
        let reply = read_frame()?.context("the trainer closed a match in progress")?;
        self.link.lock().unwrap().waited += started.elapsed();
        let mut reply = reply.as_slice();
        let mut choices = Vec::with_capacity(decisions.len());
        for decision in &decisions {
            if decision.scripted.is_some() {
                choices.push(Vec::new());
                continue;
            }
            let (&edits, rest) = reply.split_first().context("the reply is too short")?;
            let edits = usize::from(edits);
            ensure!(edits <= EDITS_PER_DECISION, "the reply has {edits} edits");
            ensure!(rest.len() >= 2 * edits, "the reply is too short");
            let (actions, rest) = rest.split_at(2 * edits);
            reply = rest;
            choices.push(
                actions
                    .chunks_exact(2)
                    .map(|bytes| {
                        let index = u16::from_le_bytes([bytes[0], bytes[1]]).into();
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
