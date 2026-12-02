//! Read-only world observation and owner-scoped application of strategic intent.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use bevy::prelude::*;
use rand::{SeedableRng, rngs::StdRng};
use serde::{Deserialize, Serialize};

use crate::{
    battle_statistics::{BattleCounters, BattleTotals},
    brush_policy::{
        Board, BrushAction, BrushModel, CELLS, DECISION_PERIOD_TICKS, EDITS_PER_DECISION, Encoder,
    },
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Charge, Charger, ChargerAssignment, ChargerProgress, DefenderDisengagement, DefenderRout,
        GatherQuotas, Health, MatchOutcome, Nanobot, NanobotType, OwnerSwarm, PlannedKind,
        PlannedStructure, PopulationDemand, ProductionFacility, RegionalAllocationSet, Structure,
        Swarm, SwarmId, SwarmMember,
    },
    navigation::Obstacle,
    reachability::{IntentWriteAction, SwarmReachabilityMap, apply_reachable_intent},
    resources::{ResourceDeposit, ResourceLedger, Stockpile, StockpileRole, buffered_minerals},
    strategic_controller::{
        BotState, Controller, DepositState, IntentEditAction, Observation, StructureKind,
        StructureState, SwarmState,
    },
    terrain::RockFormation,
};

/// Window over which a swarm's extraction rate is measured.
const INCOME_WINDOW_TICKS: u64 = 20 * crate::SIMULATION_HZ as u64;

/// How a swarm's controller chooses its edits.
#[derive(Debug, Clone, Default)]
pub enum ControllerKind {
    /// The scripted rules, without an edit limit.
    #[default]
    Scripted,
    /// The scripted rules under the policy's cadence and edit limit.
    PacedScripted,
    /// A trained policy, which keeps these weights for the match.
    Policy(Arc<BrushModel>),
    /// Edits come from the [`BrushDriver`].
    Driven,
}

impl ControllerKind {
    pub fn is_scripted(&self) -> bool {
        matches!(self, Self::Scripted | Self::PacedScripted)
    }

    /// The scripted planning limit and cadence apply to everything but the
    /// unpaced scripted rules.
    fn is_paced(&self) -> bool {
        !matches!(self, Self::Scripted)
    }
}

/// Controllers that the scenario gives its automatic swarms.
#[derive(Resource, Debug, Clone, Default)]
pub struct ControllerRoster {
    pub default: ControllerKind,
    pub swarms: BTreeMap<SwarmId, ControllerKind>,
}

impl ControllerRoster {
    pub fn kind(&self, swarm: SwarmId) -> ControllerKind {
        self.swarms.get(&swarm).unwrap_or(&self.default).clone()
    }
}

/// One swarm's due decision: its encoded observation, and the edits the
/// scripted rules made when they control it.
#[derive(Debug)]
pub struct BrushDecision {
    pub owner: SwarmId,
    pub input: Vec<u8>,
    pub totals: BattleTotals,
    pub scripted: Option<Vec<BrushAction>>,
}

/// Chooses edits for [`ControllerKind::Driven`] swarms and observes every
/// decision of the match.
#[derive(Resource)]
pub struct BrushDriver(Mutex<Box<dyn DriveBrush>>);

impl BrushDriver {
    pub fn new(driver: impl DriveBrush + 'static) -> Self {
        Self(Mutex::new(Box::new(driver)))
    }
}

pub trait DriveBrush: Send {
    /// Actions for each decision in order; ignored for scripted swarms.
    fn decide(&mut self, tick: u64, decisions: Vec<BrushDecision>) -> Vec<Vec<BrushAction>>;
}

#[derive(Component, Debug)]
pub struct StrategicController {
    planner: Controller,
    kind: ControllerKind,
    encoder: Option<Encoder>,
    last_decision: Option<u64>,
    rng: StdRng,
}

impl StrategicController {
    pub fn new(owner: SwarmId) -> Self {
        Self::with_kind(owner, ControllerKind::default(), 0)
    }

    /// `seed` decides a policy's sampling, independently for each owner.
    pub fn with_kind(owner: SwarmId, kind: ControllerKind, seed: u64) -> Self {
        Self {
            planner: Controller::new(owner),
            kind,
            encoder: None,
            last_decision: None,
            rng: StdRng::seed_from_u64(seed ^ u64::from(owner.0).rotate_left(32)),
        }
    }

    /// The trained policy in control, if any.
    pub fn policy(&self) -> Option<&Arc<BrushModel>> {
        match &self.kind {
            ControllerKind::Policy(model) => Some(model),
            _ => None,
        }
    }

    pub fn owner(&self) -> SwarmId {
        self.planner.owner()
    }

    /// Resource Deposits this controller has committed to mining.
    pub fn claimed_mines(&self) -> impl Iterator<Item = u64> + '_ {
        self.planner.claimed_mines()
    }

    fn due(&self, tuning: &crate::tuning::StrategyTuning, tick: u64) -> bool {
        if self.kind.is_paced() {
            self.last_decision
                .is_none_or(|last| tick < last || tick - last >= DECISION_PERIOD_TICKS)
        } else {
            self.planner.due(tuning, tick)
        }
    }
}

pub struct StrategicControllerPlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StrategicControllerSet;

impl Plugin for StrategicControllerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::tuning::Tuning>()
            .init_resource::<ControllerTelemetry>()
            .add_systems(
                FixedUpdate,
                strategic_intent_system
                    .in_set(StrategicControllerSet)
                    .after(crate::nanobot::NanobotSimulationSet::Movement)
                    .before(RegionalAllocationSet::Project)
                    .run_if(resource_exists::<SwarmReachabilityMap>),
            );
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ControllerProfile {
    pub reviews: u64,
    pub intent_edits: u64,
    pub defend_erased: u64,
    /// Wall-clock time spent planning reviews.
    pub planning_micros: u64,
    pub last_explanation: String,
    /// The swarm's policy was trained on a different gameplay balance.
    #[serde(default)]
    pub stale_policy: bool,
}

#[derive(Resource, Default)]
pub struct ControllerTelemetry {
    profiles: BTreeMap<u32, ControllerProfile>,
}

impl ControllerTelemetry {
    pub fn profiles(&self) -> BTreeMap<u32, ControllerProfile> {
        self.profiles.clone()
    }

    /// Record and warn when a policy plays a balance it was not trained on.
    pub(crate) fn check_balance(
        &mut self,
        controller: &StrategicController,
        tuning: &crate::tuning::Tuning,
    ) {
        let owner = controller.owner();
        let stale = controller
            .policy()
            .is_some_and(|model| !model.matches_balance(tuning));
        let profile = self.profiles.entry(owner.0).or_default();
        if stale && !profile.stale_policy {
            warn!(
                "Swarm {}'s policy was trained on a different gameplay balance; \
                 retrain it to adapt",
                owner.0
            );
        }
        profile.stale_policy = stale;
    }
}

/// Extracted minerals per swarm, sampled once per second.
#[derive(Default)]
struct IncomeHistory {
    samples: BTreeMap<SwarmId, VecDeque<(u64, u64)>>,
}

impl IncomeHistory {
    fn rate(&mut self, swarm: SwarmId, tick: u64, total: u64) -> f32 {
        let samples = self.samples.entry(swarm).or_default();
        if samples
            .back()
            .is_some_and(|&(last_tick, last_total)| tick < last_tick || total < last_total)
        {
            samples.clear();
        }
        if samples
            .back()
            .is_none_or(|&(last_tick, _)| tick - last_tick >= crate::SIMULATION_HZ as u64)
        {
            samples.push_back((tick, total));
        }
        while samples.len() > 1 && tick - samples[1].0 >= INCOME_WINDOW_TICKS {
            samples.pop_front();
        }
        let (start_tick, start_total) = samples[0];
        let seconds = ((tick - start_tick) as f32 / crate::SIMULATION_HZ as f32).max(1.0);
        (total - start_total) as f32 / seconds
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn strategic_intent_system(
    tuning: Res<crate::tuning::Tuning>,
    mut controllers: Query<(Entity, &SwarmId, &mut StrategicController)>,
    swarms: Query<(Entity, &SwarmId, Option<&Transform>), With<Swarm>>,
    bots: Query<
        (
            Entity,
            &SwarmMember,
            &NanobotType,
            &Transform,
            &Health,
            Option<&Charge>,
            (
                Has<ChargerAssignment>,
                Has<ChargerProgress>,
                Has<DefenderDisengagement>,
                Has<DefenderRout>,
            ),
        ),
        With<Nanobot>,
    >,
    structures: Query<
        (
            Entity,
            Option<&Transform>,
            &OwnerSwarm,
            Option<&Structure>,
            Option<&ProductionFacility>,
            (Option<&Stockpile>, Option<&StockpileRole>),
            Option<&Charger>,
            Option<&PlannedStructure>,
        ),
        Or<(
            With<ProductionFacility>,
            With<Stockpile>,
            With<Charger>,
            With<PlannedStructure>,
        )>,
    >,
    deposits: Query<(Entity, &Transform, &ResourceDeposit, Option<&OwnerSwarm>)>,
    rocks: Query<(&RockFormation, &Transform)>,
    (ledger, gather_quotas, demand, outcome, counters, driver): (
        Res<ResourceLedger>,
        Option<Res<GatherQuotas>>,
        Option<Res<PopulationDemand>>,
        Option<Res<MatchOutcome>>,
        Option<Res<BattleCounters>>,
        Option<Res<BrushDriver>>,
    ),
    mut grid: ResMut<IntentGrid>,
    reachability: Res<SwarmReachabilityMap>,
    time: Res<Time<Fixed>>,
    mut telemetry: ResMut<ControllerTelemetry>,
    mut income: Local<IncomeHistory>,
) {
    let tick = (time.elapsed_secs_f64() * crate::SIMULATION_HZ).round() as u64;
    let owners: BTreeMap<Entity, SwarmId> =
        swarms.iter().map(|(entity, id, _)| (entity, *id)).collect();
    let rates: BTreeMap<SwarmId, f32> = owners
        .values()
        .map(|&id| (id, income.rate(id, tick, ledger.extracted_minerals_for(id))))
        .collect();
    let finished = outcome
        .as_deref()
        .is_some_and(|outcome| *outcome != MatchOutcome::InProgress);
    if finished
        || !controllers
            .iter()
            .any(|(_, _, controller)| controller.due(&tuning.strategy, tick))
    {
        return;
    }

    let mut bot_states: Vec<BotState> = bots
        .iter()
        .map(
            |(
                entity,
                member,
                kind,
                transform,
                health,
                charge,
                (assigned, charging, disengaged, routing),
            )| {
                BotState {
                    id: entity.to_bits(),
                    owner: member.0,
                    kind: *kind,
                    position: transform.translation.truncate(),
                    health: health.current,
                    max_health: health.max,
                    charge: charge.map_or(0.0, |charge| charge.current),
                    available: !(assigned || charging || disengaged || routing),
                }
            },
        )
        .collect();
    bot_states.sort_by_key(|bot| bot.id);

    let mut banked = BTreeMap::<SwarmId, u32>::new();
    let mut idle = BTreeMap::<SwarmId, bool>::new();
    let mut structure_states: Vec<StructureState> = structures
        .iter()
        .filter_map(
            |(entity, transform, owner, condition, facility, (stockpile, role), charger, plan)| {
                let owner = *owners.get(&owner.0)?;
                let transform = transform?;
                let kind = match plan.map(|plan| plan.kind) {
                    Some(PlannedKind::ProductionFacility) => StructureKind::Facility,
                    Some(PlannedKind::SourceStockpile) => StructureKind::Source,
                    Some(PlannedKind::SinkStockpile) => StructureKind::Sink,
                    Some(PlannedKind::Charger) => StructureKind::Charger,
                    None if facility.is_some() => StructureKind::Facility,
                    None if charger.is_some() => StructureKind::Charger,
                    None if role == Some(&StockpileRole::Sink) => StructureKind::Sink,
                    None if stockpile.is_some() => StructureKind::Source,
                    None => return None,
                };
                let operational = plan.is_none() && condition.is_none_or(Structure::is_operational);
                let minerals = buffered_minerals(facility, stockpile, charger);
                if operational {
                    *banked.entry(owner).or_default() += minerals;
                    let full_and_idle = facility.is_some_and(|facility| {
                        facility.current_target.is_none()
                            && facility.finished_at.is_none()
                            && facility.input_amount >= facility.input_capacity
                            && facility.input_amount >= tuning.production.cost_per_bot
                    });
                    *idle.entry(owner).or_default() |= full_and_idle;
                }
                let (center, half) = Obstacle::structure(transform).bounds();
                Some(StructureState {
                    id: entity.to_bits(),
                    owner,
                    kind,
                    planned: plan.is_some(),
                    center,
                    half,
                    operational,
                    condition: condition.map_or(1.0, |condition| {
                        condition.health as f32 / tuning.construction.max_health.max(1) as f32
                    }),
                    minerals,
                })
            },
        )
        .collect();
    structure_states.sort_by_key(|structure| structure.id);

    let mut swarm_states: Vec<SwarmState> = swarms
        .iter()
        .map(|(_, id, transform)| SwarmState {
            id: *id,
            home: transform.map_or(Vec2::ZERO, |transform| transform.translation.truncate()),
            income: rates.get(id).copied().unwrap_or_default(),
            banked: banked.get(id).copied().unwrap_or_default(),
            production_idle: idle.get(id).copied().unwrap_or_default(),
            gather_quota: gather_quotas
                .as_ref()
                .and_then(|quotas| quotas.economy(*id))
                .map_or(0, |economy| economy.gather_quota),
            demand: NanobotType::ALL.map(|kind| {
                demand
                    .as_ref()
                    .map_or(0, |demand| demand.desired_for(*id, kind))
            }),
        })
        .collect();
    swarm_states.sort_by_key(|swarm| swarm.id);

    let mut deposit_states: Vec<DepositState> = deposits
        .iter()
        .filter_map(|(entity, transform, deposit, owner)| {
            let exclusive = match owner {
                Some(owner) => Some(*owners.get(&owner.0)?),
                None => None,
            };
            Some(DepositState {
                id: entity.to_bits(),
                exclusive,
                position: transform.translation.truncate(),
                radius: deposit.radius,
                amount: deposit.amount,
                capacity: deposit.capacity,
            })
        })
        .collect();
    deposit_states.sort_by_key(|deposit| deposit.id);

    let terrain: Vec<Obstacle> = rocks
        .iter()
        .map(|(rock, transform)| rock.obstacle(transform))
        .collect();
    let mut ordered: Vec<_> = controllers
        .iter()
        .map(|(entity, owner, _)| (*owner, entity))
        .collect();
    ordered.sort();
    let mut decisions = Vec::with_capacity(ordered.len());
    {
        let observation = Observation {
            tick,
            finished,
            grid: &grid,
            reachability: &reachability,
            terrain: &terrain,
            swarms: &swarm_states,
            bots: &bot_states,
            structures: &structure_states,
            deposits: &deposit_states,
            charge: &tuning.charge,
            bot_speed: tuning.logistics.bot_speed,
        };
        let mut observed = Vec::new();
        for (owner, entity) in ordered {
            let Ok((_, _, mut controller)) = controllers.get_mut(entity) else {
                continue;
            };
            if controller.owner() != owner || !controller.due(&tuning.strategy, tick) {
                continue;
            }
            controller.last_decision = Some(tick);
            let controller = &mut *controller;
            let started = Instant::now();
            let mut explanation = String::new();
            let mut edits = Vec::new();
            if controller.kind.is_scripted() {
                if controller.kind.is_paced() {
                    controller.planner.request_review();
                }
                let decision = controller.planner.decide(&tuning.strategy, &observation);
                edits = decision.edits;
                explanation = decision.explanation.unwrap_or_default();
                if controller.kind.is_paced() {
                    edits.truncate(EDITS_PER_DECISION);
                }
            }
            let observes = driver.is_some() || !controller.kind.is_scripted();
            if observes && controller.encoder.is_none() {
                controller.encoder = Encoder::new(owner, &observation);
            }
            if let Some(encoder) = controller.encoder.as_mut().filter(|_| observes) {
                let board = encoder.board();
                let input = encoder.encode(owner, &observation);
                if let ControllerKind::Policy(model) = &controller.kind {
                    edits = model
                        .choose(&input, &mut controller.rng)
                        .into_iter()
                        .filter_map(|action| action.edit(board, owner, &grid, &reachability))
                        .collect();
                }
                if driver.is_some() && !matches!(controller.kind, ControllerKind::Policy(_)) {
                    let scripted = controller.kind.is_scripted().then(|| {
                        edits
                            .iter()
                            .filter_map(|&edit| BrushAction::from_edit(board, edit))
                            .collect()
                    });
                    observed.push((
                        entity,
                        decisions.len(),
                        BrushDecision {
                            owner,
                            input,
                            totals: counters
                                .as_ref()
                                .map(|counters| counters.totals_for(owner))
                                .unwrap_or_default(),
                            scripted,
                        },
                    ));
                } else {
                    encoder.note_edits(&edits);
                }
            }
            let profile = telemetry.profiles.entry(owner.0).or_default();
            profile.planning_micros += started.elapsed().as_micros() as u64;
            profile.last_explanation = explanation;
            decisions.push((owner, edits));
        }
        if let Some(driver) = driver.filter(|_| !observed.is_empty()) {
            let (seats, requests): (Vec<_>, Vec<_>) = observed
                .into_iter()
                .map(|(entity, slot, decision)| ((entity, slot), decision))
                .unzip();
            let choices = driver
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .decide(tick, requests);
            for ((entity, slot), choice) in seats.into_iter().zip(choices) {
                let Ok((_, _, mut controller)) = controllers.get_mut(entity) else {
                    continue;
                };
                let driven = matches!(controller.kind, ControllerKind::Driven);
                let Some(encoder) = &mut controller.encoder else {
                    continue;
                };
                let (owner, edits) = &mut decisions[slot];
                if driven {
                    let mut chosen = choice;
                    chosen.truncate(EDITS_PER_DECISION);
                    edits.extend(chosen.into_iter().filter_map(|action| {
                        action.edit(encoder.board(), *owner, &grid, &reachability)
                    }));
                }
                encoder.note_edits(edits);
            }
        }
    }
    for (owner, edits) in decisions {
        let profile = telemetry.profiles.entry(owner.0).or_default();
        profile.reviews += 1;
        profile.intent_edits += edits.len() as u64;
        for edit in edits {
            let action = match edit.action {
                IntentEditAction::Paint => IntentWriteAction::Paint,
                IntentEditAction::Erase => IntentWriteAction::Erase,
            };
            match apply_reachable_intent(
                &mut grid,
                &reachability,
                owner,
                edit.cell,
                edit.kind,
                action,
            ) {
                Ok(true)
                    if edit.kind == IntentKind::Defend && action == IntentWriteAction::Erase =>
                {
                    profile.defend_erased += 1;
                }
                Ok(_) => {}
                Err(error) => {
                    log::error!("Strategic Controller emitted rejected intent edit: {error}")
                }
            }
        }
    }
}

/// Resolve the reachability of every board cell that policies will read, so
/// their first decision does not stall the match.
pub(crate) fn warm_policies(world: &mut World) {
    let mut controllers = world.query::<(&StrategicController, &Transform)>();
    let (Some(reachability), Some(grid)) = (
        world.get_resource::<SwarmReachabilityMap>(),
        world.get_resource::<IntentGrid>(),
    ) else {
        return;
    };
    for (controller, home) in controllers.iter(world) {
        if controller.policy().is_some() {
            let board = Board::for_home(home.translation.truncate());
            for index in 0..CELLS {
                reachability.contains(controller.owner(), board.cell(index), grid);
            }
        }
    }
}

/// Ask existing controllers to review promptly after a strategy tuning change.
pub fn reconcile_controller_tuning(
    world: &mut World,
    old: &crate::tuning::Tuning,
    new: &crate::tuning::Tuning,
) {
    let mut controllers = world.query::<&StrategicController>();
    world.init_resource::<ControllerTelemetry>();
    world.resource_scope(|world, mut telemetry: Mut<ControllerTelemetry>| {
        for controller in controllers.iter(world) {
            telemetry.check_balance(controller, new);
        }
    });
    if old.strategy == new.strategy && old.charge == new.charge {
        return;
    }
    for mut controller in world.query::<&mut StrategicController>().iter_mut(world) {
        controller.planner.request_review();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn income_averages_extraction_over_the_window_and_expires_old_samples() {
        let second = crate::SIMULATION_HZ as u64;
        let swarm = SwarmId::PLAYER;
        let mut history = IncomeHistory::default();
        assert_eq!(history.rate(swarm, 0, 0), 0.0);
        assert_eq!(history.rate(swarm, 10 * second, 50), 5.0);
        assert_eq!(history.rate(swarm, 20 * second, 100), 5.0);
        assert_eq!(history.rate(swarm, 40 * second, 100), 0.0);
    }
}
