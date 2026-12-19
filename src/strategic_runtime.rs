//! The Strategic Controller: read-only world observation and owner-scoped
//! application of the claim edits a scripted plan or policy chooses.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use bevy::prelude::*;
use rand::{SeedableRng, rngs::StdRng};
use serde::{Deserialize, Serialize};

use crate::{
    brush_policy::{
        ArmyOrder, AttackState, Board, BotState, BrushAction, BrushModel, ClaimEdit,
        DECISION_PERIOD_TICKS, DepositState, Encoder, Observation, Plan, StrongholdState,
        StructureKind, StructureState, SwarmState, defender_target,
    },
    claim::{ClaimAction, ClaimGrid},
    nanobot::{
        Attacks, DefenderPosture, DefenderRoles, DefenderTargets, Filament, GatherQuotas, Health,
        HeldGround, HeldGroundBuff, MatchOutcome, Nanobot, NanobotType, OwnerSwarm, PlannedKind,
        PlannedStructure, PopulationDemand, ProductionFacility, RegionalAllocationSet, Strongholds,
        Structure, Swarm, SwarmId, SwarmMember, ThreatResponder, claimed_cells, garrisoned_cells,
        hostile_defenders, share_of,
    },
    navigation::Obstacle,
    reachability::{ClaimWriteError, SwarmReachabilityMap, apply_claim},
    resources::{ResourceDeposit, ResourceLedger, Stockpile, StockpileRole, buffered_minerals},
    session_lifecycle::SessionLocal,
    terrain::RockFormation,
};

/// Window over which a swarm's extraction rate is measured.
const INCOME_WINDOW_TICKS: u64 = 20 * crate::SIMULATION_HZ as u64;

/// How a swarm's controller chooses its edits.
#[derive(Debug, Clone)]
pub enum ControllerKind {
    /// A scripted plan.
    Scripted(Plan),
    /// A trained policy, which keeps these weights for the match.
    Policy(Arc<BrushModel>),
    /// Edits come from the [`BrushDriver`].
    Driven,
    /// Edits come from a driver outside the game, through agent control; the
    /// controller only keeps the swarm's latest observation for it.
    Outside,
}

impl Default for ControllerKind {
    fn default() -> Self {
        Self::Scripted(Plan::default())
    }
}

/// The controller that the scenario gives its automatic swarms.
#[derive(Resource, Debug, Clone, Default)]
pub struct DefaultController(pub ControllerKind);

/// The launch option that leaves a Standard match's Opponent Swarm to a
/// driver outside the game: its controller is [`ControllerKind::Outside`].
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct OutsideOpponent;

/// One driven swarm's due decision and its encoded observation.
#[derive(Debug)]
pub struct BrushDecision {
    pub owner: SwarmId,
    pub input: Vec<u8>,
}

/// Chooses edits for [`ControllerKind::Driven`] swarms.
#[derive(Resource)]
pub struct BrushDriver(Mutex<Box<dyn DriveBrush>>);

impl BrushDriver {
    pub fn new(driver: impl DriveBrush + 'static) -> Self {
        Self(Mutex::new(Box::new(driver)))
    }
}

pub trait DriveBrush: Send {
    /// Actions for each decision in order.
    fn decide(&mut self, tick: u64, decisions: Vec<BrushDecision>) -> Vec<Vec<BrushAction>>;
}

#[derive(Component, Debug)]
pub struct StrategicController {
    owner: SwarmId,
    kind: ControllerKind,
    encoder: Option<Encoder>,
    last_decision: Option<u64>,
    rng: StdRng,
    /// The latest decision's tick and encoded observation, kept for an
    /// outside driver.
    latest: Option<(u64, Vec<u8>)>,
    /// Edits an outside driver made since the latest decision.
    outside_edits: Vec<ClaimEdit>,
}

impl StrategicController {
    /// `seed` decides a policy's sampling, independently for each owner.
    pub fn new(owner: SwarmId, kind: ControllerKind, seed: u64) -> Self {
        Self {
            owner,
            kind,
            encoder: None,
            last_decision: None,
            rng: StdRng::seed_from_u64(seed ^ u64::from(owner.0).rotate_left(32)),
            latest: None,
            outside_edits: Vec::new(),
        }
    }

    /// When it last decided and what an outside driver has edited since, for the
    /// simulation checksum.
    pub(crate) fn clocks(&self) -> impl std::fmt::Debug + '_ {
        (self.last_decision, &self.outside_edits)
    }

    /// The trained policy in control, if any.
    pub fn policy(&self) -> Option<&Arc<BrushModel>> {
        match &self.kind {
            ControllerKind::Policy(model) => Some(model),
            ControllerKind::Scripted(_) | ControllerKind::Driven | ControllerKind::Outside => None,
        }
    }

    pub(crate) fn kind(&self) -> &ControllerKind {
        &self.kind
    }

    /// The scripted plan in control, if any.
    pub fn plan(&self) -> Option<Plan> {
        match &self.kind {
            ControllerKind::Scripted(plan) => Some(*plan),
            _ => None,
        }
    }

    /// Whether a driver outside the game chooses this swarm's edits.
    pub fn is_outside(&self) -> bool {
        matches!(self.kind, ControllerKind::Outside)
    }

    /// The latest decision's tick and encoded observation of an outside
    /// driver's swarm, and the board it was encoded on.
    pub fn latest_observation(&self) -> Option<(u64, &[u8], Board)> {
        let (tick, input) = self.latest.as_ref()?;
        Some((*tick, input, self.encoder.as_ref()?.board()))
    }

    /// Record an edit an outside driver made, so that the swarm's next
    /// observation shows it as its own recent edits do.
    pub(crate) fn note_outside_edit(&mut self, edit: ClaimEdit) {
        self.outside_edits.push(edit);
    }

    pub fn owner(&self) -> SwarmId {
        self.owner
    }

    fn due(&self, tick: u64) -> bool {
        self.last_decision
            .is_none_or(|last| tick < last || tick - last >= DECISION_PERIOD_TICKS)
    }
}

/// The controller of `swarm` when an outside driver chooses its edits.
pub(crate) fn outside_controller(
    world: &mut World,
    swarm: SwarmId,
) -> Option<Mut<'_, StrategicController>> {
    world
        .query::<&mut StrategicController>()
        .iter_mut(world)
        .find(|controller| controller.owner() == swarm && controller.is_outside())
}

pub struct StrategicControllerPlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StrategicControllerSet;

impl Plugin for StrategicControllerPlugin {
    fn build(&self, app: &mut App) {
        crate::nanobot::SimIdPlugin::ensure(app);
        app.init_resource::<crate::tuning::Tuning>()
            .init_resource::<ControllerTelemetry>()
            .add_systems(
                FixedUpdate,
                strategic_claim_system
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
    pub edits: u64,
    /// Claims the controller released.
    pub claims_released: u64,
    /// Wall-clock time spent deciding, except by a driver.
    pub planning_micros: u64,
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
fn strategic_claim_system(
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
            Has<HeldGroundBuff>,
            DefenderPosture,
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
            Has<Filament>,
            Option<&PlannedStructure>,
        ),
        Or<(
            With<ProductionFacility>,
            With<Stockpile>,
            With<Filament>,
            With<PlannedStructure>,
        )>,
    >,
    deposits: Query<(Entity, &Transform, &ResourceDeposit, Option<&OwnerSwarm>)>,
    rocks: Query<(&RockFormation, &Transform)>,
    (ledger, gather_quotas, demand, outcome, driver, ground, ids): (
        Res<ResourceLedger>,
        Option<Res<GatherQuotas>>,
        Option<Res<PopulationDemand>>,
        Option<Res<MatchOutcome>>,
        Option<Res<BrushDriver>>,
        Option<Res<HeldGround>>,
        Res<crate::nanobot::SimIds>,
    ),
    mut grid: ResMut<ClaimGrid>,
    mut targets: Option<ResMut<DefenderTargets>>,
    (mut strongholds, mut attacks): (Option<ResMut<Strongholds>>, Option<ResMut<Attacks>>),
    responders: Query<ThreatResponder, With<Nanobot>>,
    reachability: Res<SwarmReachabilityMap>,
    time: Res<Time<Fixed>>,
    mut telemetry: ResMut<ControllerTelemetry>,
    mut income: SessionLocal<IncomeHistory>,
) {
    let income = income.of_session();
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
            .any(|(_, _, controller)| controller.due(tick))
    {
        return;
    }

    // Counted as agent control counts them.
    let mut defender_roles = BTreeMap::<SwarmId, DefenderRoles>::new();
    let mut bot_states: Vec<BotState> = bots
        .iter()
        .map(
            |(entity, member, kind, transform, health, buffed, posture)| {
                let position = transform.translation.truncate();
                let routing = posture.standing().routing;
                if *kind == NanobotType::Defender && health.current > 0 {
                    defender_roles
                        .entry(member.0)
                        .or_default()
                        .count(posture.standing());
                }
                BotState {
                    id: ids.key(entity),
                    owner: member.0,
                    kind: *kind,
                    position,
                    health: health.current,
                    max_health: health.max,
                    buffed,
                    available: !routing,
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
            |(entity, transform, owner, condition, facility, (stockpile, role), line, plan)| {
                let owner = *owners.get(&owner.0)?;
                let transform = transform?;
                let kind = match plan.map(|plan| plan.kind) {
                    Some(PlannedKind::ProductionFacility) => StructureKind::Facility,
                    Some(PlannedKind::SourceStockpile) => StructureKind::Source,
                    Some(PlannedKind::SinkStockpile) => StructureKind::Sink,
                    // A planned route's many lines would swamp the plan plane;
                    // lines show once built.
                    Some(PlannedKind::Filament) => return None,
                    None if facility.is_some() => StructureKind::Facility,
                    None if line => StructureKind::Filament,
                    None if role == Some(&StockpileRole::Sink) => StructureKind::Sink,
                    None if stockpile.is_some() => StructureKind::Source,
                    None => return None,
                };
                let operational = plan.is_none() && condition.is_none_or(Structure::is_operational);
                let minerals = buffered_minerals(facility, stockpile);
                if operational {
                    *banked.entry(owner).or_default() += minerals;
                    let full_and_idle = facility.is_some_and(|facility| {
                        !facility.serves_demand()
                            && facility.input_amount >= facility.input_capacity
                    });
                    *idle.entry(owner).or_default() |= full_and_idle;
                }
                let condition = condition.map_or(1.0, |condition| {
                    condition.health as f32 / condition.kind.max_health(&tuning).max(1) as f32
                });
                let (center, half) = Obstacle::structure(transform).bounds();
                Some(StructureState {
                    id: ids.key(entity),
                    owner,
                    kind,
                    planned: plan.is_some(),
                    center,
                    half,
                    operational,
                    condition,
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
            income_capacity: gather_quotas
                .as_ref()
                .and_then(|quotas| quotas.economy(*id))
                .map_or(0.0, |economy| economy.income_capacity),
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
            defenders: defender_roles.get(id).copied().unwrap_or_default(),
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
                id: ids.key(entity),
                exclusive,
                position: transform.translation.truncate(),
                radius: deposit.radius,
                amount: deposit.amount,
                capacity: deposit.capacity,
            })
        })
        .collect();
    deposit_states.sort_by_key(|deposit| deposit.id);

    let mut held: Vec<_> = ground
        .as_ref()
        .map(|ground| ground.cells().collect())
        .unwrap_or_default();
    held.sort_unstable_by_key(|(cell, _)| (cell.y, cell.x));

    let stronghold_states: Vec<StrongholdState> = strongholds
        .as_deref()
        .map(|strongholds| {
            strongholds
                .iter()
                .map(|(owner, cell, stronghold)| {
                    let living = defender_roles.get(&owner).map_or(0, |roles| roles.living());
                    StrongholdState {
                        owner,
                        cell,
                        share: stronghold.share,
                        size: share_of(living, stronghold.share),
                        standing: stronghold.standing,
                        attack: attacks
                            .as_deref()
                            .and_then(|attacks| attacks.get(owner, cell))
                            .map(|attack| AttackState {
                                target: attack.target,
                                alive: attack.alive,
                                set_out: attack.set_out,
                            }),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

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
    let (mut seats, mut requests) = (Vec::new(), Vec::new());
    let mut army_orders: Vec<(SwarmId, Vec<ArmyOrder>)> = Vec::new();
    let mut planned_targets = Vec::new();
    {
        let observation = Observation {
            tick,
            grid: &grid,
            reachability: &reachability,
            terrain: &terrain,
            swarms: &swarm_states,
            bots: &bot_states,
            structures: &structure_states,
            deposits: &deposit_states,
            strongholds: &stronghold_states,
            held: &held,
            tuning: &tuning,
        };
        for (owner, entity) in ordered {
            let Ok((_, _, mut controller)) = controllers.get_mut(entity) else {
                continue;
            };
            if controller.owner() != owner || !controller.due(tick) {
                continue;
            }
            controller.last_decision = Some(tick);
            let controller = &mut *controller;
            // A controller that sets no target is given the plans' rule. The
            // plan owns a scripted or policy swarm's target; a driver outside
            // the game has the rule only until it first sets its own target.
            if !controller.is_outside() || targets.as_deref().is_none_or(|t| !t.is_driven(owner)) {
                planned_targets.push(owner);
            }
            let started = Instant::now();
            if controller.encoder.is_none() {
                controller.encoder = Encoder::new(owner, &observation);
            }
            let mut edits = Vec::new();
            let mut orders = Vec::new();
            let mut outside_edits = 0;
            if let Some(encoder) = &mut controller.encoder {
                if matches!(controller.kind, ControllerKind::Outside) {
                    let made = std::mem::take(&mut controller.outside_edits);
                    outside_edits = made.len() as u64;
                    encoder.note_edits(&made);
                }
                let input = encoder.encode(owner, &observation);
                match &controller.kind {
                    ControllerKind::Scripted(plan) => {
                        let board = encoder.board();
                        edits = plan
                            .choose(&input)
                            .into_iter()
                            .filter_map(|action| action.edit(board, owner, &grid, &reachability))
                            .collect();
                        encoder.note_edits(&edits);
                        let own = stronghold_states
                            .iter()
                            .filter(|state| state.owner == owner)
                            .copied()
                            .collect::<Vec<_>>();
                        let hostile = hostile_defenders(owner, &tuning, responders.iter());
                        orders = plan.orders(&input, board, &own, &hostile, &tuning);
                    }
                    ControllerKind::Policy(model) => {
                        let board = encoder.board();
                        edits = model
                            .choose(&input, &mut controller.rng)
                            .into_iter()
                            .filter_map(|action| action.edit(board, owner, &grid, &reachability))
                            .collect();
                        encoder.note_edits(&edits);
                    }
                    ControllerKind::Driven => {
                        seats.push((entity, decisions.len()));
                        requests.push(BrushDecision { owner, input });
                    }
                    ControllerKind::Outside => controller.latest = Some((tick, input)),
                }
            }
            let profile = telemetry.profiles.entry(owner.0).or_default();
            profile.planning_micros += started.elapsed().as_micros() as u64;
            profile.edits += outside_edits;
            decisions.push((owner, edits));
            army_orders.push((owner, orders));
        }
    }
    if let Some(driver) = driver.filter(|_| !requests.is_empty()) {
        let choices = driver
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .decide(tick, requests);
        for ((entity, slot), choice) in seats.into_iter().zip(choices) {
            let Ok((_, _, mut controller)) = controllers.get_mut(entity) else {
                continue;
            };
            let Some(encoder) = &mut controller.encoder else {
                continue;
            };
            let (owner, edits) = &mut decisions[slot];
            let board = encoder.board();
            edits.extend(
                choice
                    .into_iter()
                    .filter_map(|action| action.edit(board, *owner, &grid, &reachability)),
            );
            encoder.note_edits(edits);
        }
    }
    if let Some(targets) = targets.as_deref_mut() {
        for owner in planned_targets {
            let held = ground.as_deref().map_or_else(
                || claimed_cells(&grid, owner).len(),
                |ground| garrisoned_cells(&grid, ground, owner).len(),
            );
            targets.set(
                owner,
                defender_target(
                    held,
                    swarm_states
                        .iter()
                        .find(|swarm| swarm.id == owner)
                        .map_or(0.0, |swarm| swarm.income_capacity),
                    tuning.production.defender_upkeep_per_minute,
                ),
            );
        }
    }
    // A plan's orders go through the write functions the player's do. A
    // refusal is an ordinary result: the plan asks again at its next decision.
    if let (Some(strongholds), Some(attacks), Some(ground)) = (
        strongholds.as_deref_mut(),
        attacks.as_deref_mut(),
        ground.as_deref(),
    ) {
        for (owner, orders) in army_orders {
            for order in orders {
                let _ = match order {
                    ArmyOrder::Stronghold { cell, share } => strongholds
                        .set(ground, owner, cell, share)
                        .map_err(|refusal| refusal.code()),
                    ArmyOrder::Clear { cell } => strongholds
                        .clear(owner, cell)
                        .map_err(|refusal| refusal.code()),
                    ArmyOrder::Attack { from, target } => attacks
                        .order(strongholds, ground, owner, from, target)
                        .map_err(|refusal| refusal.code()),
                    ArmyOrder::Cancel { target } => attacks
                        .cancel(owner, target)
                        .map_err(|refusal| refusal.code()),
                };
            }
        }
    }
    for (owner, edits) in decisions {
        let profile = telemetry.profiles.entry(owner.0).or_default();
        profile.reviews += 1;
        profile.edits += edits.len() as u64;
        for edit in edits {
            match apply_claim(
                &mut grid,
                &reachability,
                ground.as_deref(),
                owner,
                edit.cell,
                edit.action,
            ) {
                Ok(true) if edit.action == ClaimAction::Release => profile.claims_released += 1,
                Ok(_) => {}
                // A claim on a cell another swarm holds is an ordinary
                // refusal: a plan's wanted cells there go to its attack rule.
                Err(ClaimWriteError::HeldByAnother) => {}
                Err(error) => {
                    log::error!("Strategic Controller emitted rejected claim edit: {error}")
                }
            }
        }
    }
}

/// Build every controller's encoder, resolving the reachability of each board
/// cell and sampling its terrain, so the first decision does not stall the
/// match. The encoder reads only the home, the terrain and reachability.
pub(crate) fn warm_policies(world: &mut World) {
    let terrain: Vec<Obstacle> = world
        .query::<(&RockFormation, &Transform)>()
        .iter(world)
        .map(|(rock, transform)| rock.obstacle(transform))
        .collect();
    let mut controllers = world.query::<(Entity, &StrategicController, &Transform)>();
    let warm: Vec<_> = controllers
        .iter(world)
        .filter(|(_, controller, _)| controller.encoder.is_none())
        .map(|(entity, controller, home)| (entity, controller.owner(), home.translation.truncate()))
        .collect();
    let (Some(reachability), Some(grid)) = (
        world.get_resource::<SwarmReachabilityMap>(),
        world.get_resource::<ClaimGrid>(),
    ) else {
        return;
    };
    let tuning = world.get_resource::<crate::tuning::Tuning>().cloned();
    let tuning = tuning.unwrap_or_default();
    let encoders: Vec<_> = warm
        .into_iter()
        .map(|(entity, owner, home)| {
            let swarms = [SwarmState {
                id: owner,
                home,
                income: 0.0,
                income_capacity: 0.0,
                banked: 0,
                production_idle: false,
                gather_quota: 0,
                demand: Default::default(),
                defenders: Default::default(),
            }];
            let observation = Observation {
                tick: 0,
                grid,
                reachability,
                terrain: &terrain,
                swarms: &swarms,
                bots: &[],
                structures: &[],
                deposits: &[],
                strongholds: &[],
                held: &[],
                tuning: &tuning,
            };
            (entity, Encoder::new(owner, &observation))
        })
        .collect();
    for (entity, encoder) in encoders {
        if let Some(mut controller) = world.get_mut::<StrategicController>(entity) {
            controller.encoder = encoder;
        }
    }
}

/// Flag controllers whose policy was trained on a balance other than `tuning`.
pub fn reconcile_controller_tuning(
    world: &mut World,
    _: &crate::tuning::Tuning,
    tuning: &crate::tuning::Tuning,
) {
    let mut controllers = world.query::<&StrategicController>();
    world.init_resource::<ControllerTelemetry>();
    world.resource_scope(|world, mut telemetry: Mut<ControllerTelemetry>| {
        for controller in controllers.iter(world) {
            telemetry.check_balance(controller, tuning);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warming_builds_the_encoder_of_every_kind_of_controller() {
        let mut world = World::new();
        let grid = ClaimGrid::new(64, 64);
        let reachability =
            SwarmReachabilityMap::new(&grid, [], [(SwarmId::PLAYER, Vec2::ZERO)]).unwrap();
        world.insert_resource(grid);
        world.insert_resource(reachability);
        let controllers = [
            ControllerKind::Scripted(Plan::Expand),
            ControllerKind::Driven,
            ControllerKind::Outside,
        ]
        .map(|kind| {
            world
                .spawn((
                    StrategicController::new(SwarmId::PLAYER, kind, 0),
                    Transform::default(),
                ))
                .id()
        });

        warm_policies(&mut world);

        for entity in controllers {
            let controller = world.get::<StrategicController>(entity).unwrap();
            assert!(controller.encoder.is_some(), "{:?}", controller.kind);
        }
    }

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
