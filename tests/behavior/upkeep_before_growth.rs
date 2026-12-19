//! Upkeep before growth: a Worker goes to a Planned Structure only while its
//! swarm has no structure due for Maintenance that lacks a Worker and no
//! gathering it could take, up to the smaller of its Gather Quota and all its
//! Workers but one. Work that cannot be taken holds no Worker back.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        Cargo, DefenderTargets, GatherAssignment, GatherQuotas, HaulPlugin, HeldGroundPlugin,
        MaintenanceAssignment, MaintenancePlugin, MaintenanceProgress, PlannedKind,
        PlannedStructure, PlannedStructureClaim, PlannedStructurePlugin, PlannedStructureProgress,
        PopulationDemand, PopulationDemandPlugin, ProductionFacility, ProductionPlugin, Structure,
        SwarmId, configure_structure_lifecycle,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

/// The cell the swarm holds, where its deposit and structures stand.
const GROUND: IVec2 = IVec2::new(1, 1);
/// A cell the swarm does not hold.
const UNHELD: IVec2 = IVec2::new(3, 1);

/// Ticks for the Gather Quota, reachability and a few allocation passes.
const SETTLE_TICKS: usize = 90;

struct Fixture {
    app: App,
    swarm: Entity,
}

impl Fixture {
    fn new() -> Self {
        Self::with_app(common::sim_app_with_gather())
    }

    /// Production, construction and hauling on top of the shared fixture.
    fn with_production() -> Self {
        let mut app = common::sim_app_with_gather();
        app.add_plugins((PlannedStructurePlugin, ProductionPlugin, HaulPlugin));
        Self::with_app(app)
    }

    fn with_app(mut app: App) -> Self {
        app.insert_resource(ClaimGrid::new(16, 16)).add_plugins((
            HeldGroundPlugin,
            MaintenancePlugin,
            PopulationDemandPlugin,
        ));
        configure_structure_lifecycle(&mut app);
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        common::hold_cell(&mut app, swarm, GROUND);
        common::claim_cells(&mut app, SwarmId::PLAYER, [GROUND]);
        app.update();
        Self { app, swarm }
    }

    fn center() -> Vec2 {
        common::cell_world_center(GROUND)
    }

    fn claim_home(&mut self) {
        self.claim_cell(GROUND);
    }

    fn claim_cell(&mut self, cell: IVec2) {
        assert!(
            self.app
                .world_mut()
                .resource_mut::<ClaimGrid>()
                .claim(cell, SwarmId::PLAYER)
        );
    }

    /// A deposit on held ground in `GROUND`, with a Source Stockpile beside
    /// it when `source` is set.
    fn with_deposit(mut self, source: bool) -> Self {
        self.deposits(1, source.then_some(1_000));
        self
    }

    /// Up to three deposit on held grounds in a row through the centre of
    /// `GROUND`, and a Source Stockpile with `room` beside the second one.
    fn deposits(&mut self, count: usize, room: Option<u32>) -> Vec<Entity> {
        self.claim_home();
        let deposits = (0..count)
            .map(|i| self.deposit(Self::center() + Vec2::new(120.0 * i as f32 - 120.0, 0.0)))
            .collect();
        if let Some(room) = room {
            self.source(Self::center() + Vec2::new(0.0, 180.0), 1_000 - room);
        }
        deposits
    }

    fn deposit(&mut self, position: Vec2) -> Entity {
        common::spawn_deposit(
            &mut self.app,
            common::DepositFixture {
                world_pos: position,
                amount: 1_000,
                capacity: 1_000,
                radius: 32.0,
            },
        )
    }

    /// A Source Stockpile of the swarm holding `amount` of 1,000 minerals.
    fn source(&mut self, position: Vec2, amount: u32) -> Entity {
        common::spawn_owned_source(&mut self.app, self.swarm, position, amount, 1_000)
    }

    /// A Source Stockpile of the swarm at `position`, due for Maintenance.
    fn due(&mut self, position: Vec2) -> Entity {
        let source = self.source(position, 0);
        self.app.update();
        self.app
            .world_mut()
            .get_mut::<Structure>(source)
            .expect("the Source Stockpile has a condition")
            .ticks_since_maintained = Tuning::default().maintenance.needs_threshold;
        source
    }

    fn quota(&self) -> u32 {
        self.app
            .world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .expect("the swarm has an economy")
            .gather_quota
    }

    /// Two Filament plans beside two Workers: whether both Workers build.
    fn both_build(&mut self) -> bool {
        self.plan(PlannedKind::Filament, BESIDE, 10_000);
        self.plan(PlannedKind::Filament, BESIDE + Vec2::new(0.0, 80.0), 10_000);
        let workers = self.workers(2, BESIDE);
        self.run();
        workers.iter().all(|worker| self.building(*worker))
    }

    /// A paid plan of `kind` at `offset` from the centre of `GROUND`, with
    /// `work` ticks of construction left.
    fn plan(&mut self, kind: PlannedKind, offset: Vec2, work: u32) -> Entity {
        let center = Self::center() + offset;
        let plan = PlannedStructure::with_tuning(kind, GROUND, &Tuning::default())
            .with_mineral_cost(0)
            .with_work_budget(work);
        self.app
            .world_mut()
            .spawn((plan, kind.footprint_transform(center.extend(0.0))))
            .id()
    }

    fn workers(&mut self, count: usize, offset: Vec2) -> Vec<Entity> {
        (0..count)
            .map(|row| {
                common::spawn_worker_at(
                    &mut self.app,
                    Self::center() + offset + Vec2::new(0.0, row as f32 * 40.0),
                )
            })
            .collect()
    }

    /// Run until settled, returning whether any plan got a Worker on the way.
    fn run(&mut self) -> bool {
        let mut built = false;
        for _ in 0..SETTLE_TICKS {
            self.app.update();
            let world = self.app.world_mut();
            built |= world
                .query::<&PlannedStructure>()
                .iter(world)
                .any(|plan| plan.active_worker().is_some());
        }
        built
    }

    /// Run until `worker` takes a job, and return it.
    fn first_job(&mut self, worker: Entity) -> Job {
        for _ in 0..SETTLE_TICKS {
            self.app.update();
            if self.gathering(worker) {
                return Job::Gather;
            }
            if self.maintaining(worker) {
                return Job::Maintain;
            }
            if self.building(worker) {
                return Job::Build;
            }
        }
        panic!("the Worker took no job");
    }

    fn gathering(&self, worker: Entity) -> bool {
        self.app.world().get::<GatherAssignment>(worker).is_some()
            || self
                .app
                .world()
                .get::<Cargo>(worker)
                .is_some_and(|cargo| cargo.amount > 0)
    }

    fn staffed(&self, plan: Entity) -> Option<Entity> {
        self.app
            .world()
            .get::<PlannedStructure>(plan)
            .expect("the plan stands")
            .active_worker()
    }

    fn building(&self, worker: Entity) -> bool {
        self.app
            .world()
            .get::<PlannedStructureClaim>(worker)
            .is_some()
    }

    fn maintaining(&self, worker: Entity) -> bool {
        let world = self.app.world();
        world.get::<MaintenanceAssignment>(worker).is_some()
            || world.get::<MaintenanceProgress>(worker).is_some()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Job {
    Gather,
    Maintain,
    Build,
}

/// A Filament plan beside the Workers, nearer to them than any other work.
const BESIDE: Vec2 = Vec2::new(-200.0, -150.0);

#[test]
fn idle_swarm_does_not_expand_full_source_storage() {
    let mut fixture = Fixture::new().with_deposit(false);
    fixture.app.add_plugins(PlannedStructurePlugin);
    fixture
        .app
        .world_mut()
        .resource_mut::<Tuning>()
        .combat
        .defender_target_start = 0;
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(0.0, 180.0),
        40,
        60,
    );
    common::spawn_facility_with_hopper(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(200.0, 200.0),
        0,
    );
    fixture.workers(2, BESIDE);
    for i in 0..10 {
        common::spawn_hauler_at(
            &mut fixture.app,
            Fixture::center() + Vec2::new(-300.0, i as f32 * 40.0),
        );
    }

    fixture.app.update();

    let demand = fixture.app.world().resource::<PopulationDemand>();
    assert_eq!(
        demand.desired_for(
            SwarmId::PLAYER,
            top_down_2d_rts_prototype_nano_swarm::nanobot::NanobotType::Defender
        ),
        0
    );
    assert!(
        demand.desired_for(
            SwarmId::PLAYER,
            top_down_2d_rts_prototype_nano_swarm::nanobot::NanobotType::Worker
        ) <= 2
    );
    assert!(
        demand.desired_for(
            SwarmId::PLAYER,
            top_down_2d_rts_prototype_nano_swarm::nanobot::NanobotType::Hauler
        ) <= 10
    );
    // The idle swarm fills the Source it has, and then stops gathering.
    for _ in 0..2_400 {
        fixture.app.update();
    }
    assert_eq!(fixture.quota(), 0, "storage full");
    for _ in 0..1_200 {
        fixture.app.update();
    }
    let world = fixture.app.world_mut();
    let stockpiles = world
        .query::<&top_down_2d_rts_prototype_nano_swarm::resources::Stockpile>()
        .iter(world)
        .map(|stockpile| (stockpile.amount, stockpile.capacity))
        .collect::<Vec<_>>();
    let plans = world
        .query::<&PlannedStructure>()
        .iter(world)
        .filter(|plan| plan.kind == PlannedKind::SourceStockpile)
        .count();
    assert_eq!(
        stockpiles.len() + plans,
        1,
        "idle swarm should not add a Source"
    );
    assert_eq!(stockpiles, vec![(60, 60)], "the bank is the full Source");
}

#[test]
fn gatherer_already_assigned_when_demand_ends_does_not_expand_storage() {
    let mut fixture = Fixture::new().with_deposit(false);
    fixture.app.add_plugins(PlannedStructurePlugin);
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    fixture.source(Fixture::center() + Vec2::new(0.0, 180.0), 1_000);
    common::spawn_facility_with_hopper(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(200.0, 200.0),
        0,
    );
    let deposit = fixture.app.world_mut().query_filtered::<Entity, With<top_down_2d_rts_prototype_nano_swarm::resources::ResourceDeposit>>().single(fixture.app.world()).unwrap();
    let worker = fixture.workers(1, BESIDE)[0];
    fixture
        .app
        .world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(GROUND, deposit));
    for _ in 0..90 {
        fixture.app.update();
    }
    let world = fixture.app.world_mut();
    let plans = world
        .query::<&PlannedStructure>()
        .iter(world)
        .filter(|plan| plan.kind == PlannedKind::SourceStockpile)
        .count();
    assert_eq!(plans, 0);
}

#[test]
fn full_source_expands_when_a_facility_has_unmet_demand() {
    let mut fixture = Fixture::new().with_deposit(false);
    fixture
        .app
        .add_plugins((PlannedStructurePlugin, ProductionPlugin));
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    fixture.deposit(Fixture::center() + Vec2::new(120.0, 0.0));
    fixture.plan(PlannedKind::Filament, BESIDE, 100_000);
    fixture.source(Fixture::center() + Vec2::new(0.0, 180.0), 1_000);
    let facility = common::spawn_facility_with_hopper(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(200.0, 200.0),
        0,
    );
    let deposit = fixture.app.world_mut().query_filtered::<Entity, With<top_down_2d_rts_prototype_nano_swarm::resources::ResourceDeposit>>().iter(fixture.app.world()).next().unwrap();
    let worker = fixture.workers(1, BESIDE)[0];
    fixture
        .app
        .world_mut()
        .entity_mut(worker)
        .insert(GatherAssignment::new(GROUND, deposit));
    for _ in 0..2 {
        fixture.app.update();
    }
    assert_eq!(
        fixture
            .app
            .world()
            .get::<ProductionFacility>(facility)
            .unwrap()
            .next_target,
        Some(top_down_2d_rts_prototype_nano_swarm::nanobot::NanobotType::Hauler)
    );
    for _ in 0..90 {
        fixture.app.update();
    }
    let world = fixture.app.world_mut();
    assert!(
        world
            .query::<&PlannedStructure>()
            .iter(world)
            .any(|plan| plan.kind == PlannedKind::SourceStockpile)
    );
}

fn idle_restart_fixture() -> (Fixture, Entity, Entity) {
    // Haulers spend the bank, which makes room for gathering to refill.
    let mut app = common::sim_app_with_gather_haul();
    app.add_plugins(ProductionPlugin);
    let mut fixture = Fixture::with_app(app).with_deposit(false);
    common::refuse_automatic_claims(&mut fixture.app, SwarmId::PLAYER);
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 1);
    let defender =
        common::spawn_defender_at(&mut fixture.app, Fixture::center() + Vec2::new(0.0, -200.0));
    // A full Source: the bank an idle swarm keeps.
    let source = common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(0.0, 180.0),
        40,
        40,
    );
    common::spawn_facility_with_hopper(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(200.0, 200.0),
        0,
    );
    fixture.workers(2, BESIDE);
    for i in 0..10 {
        common::spawn_hauler_at(
            &mut fixture.app,
            Fixture::center() + Vec2::new(-300.0, i as f32 * 40.0),
        );
    }
    for _ in 0..90 {
        fixture.app.update();
    }
    assert_eq!(fixture.quota(), 0);
    let demand = fixture.app.world().resource::<PopulationDemand>();
    use top_down_2d_rts_prototype_nano_swarm::nanobot::NanobotType;
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        1
    );
    assert!(demand.desired_for(SwarmId::PLAYER, NanobotType::Worker) <= 2);
    assert!(demand.desired_for(SwarmId::PLAYER, NanobotType::Hauler) <= 10);
    (fixture, defender, source)
}

fn assert_restarts(mut fixture: Fixture, source: Entity) {
    fixture.app.update();
    assert!(
        fixture.quota() > 0,
        "renewed demand must raise quota at the next review"
    );
    // Delivery shows as the stock rising after it fell: the bank was spent.
    let mut lowest = fixture
        .app
        .world()
        .get::<top_down_2d_rts_prototype_nano_swarm::resources::Stockpile>(source)
        .unwrap()
        .amount;
    let mut gathered = false;
    for _ in 0..1_200 {
        fixture.app.update();
        let world = fixture.app.world_mut();
        let amount = world
            .get::<top_down_2d_rts_prototype_nano_swarm::resources::Stockpile>(source)
            .unwrap()
            .amount;
        let rose = amount > lowest;
        lowest = lowest.min(amount);
        gathered |= world.query_filtered::<&GatherAssignment, Without<top_down_2d_rts_prototype_nano_swarm::nanobot::SpareGathering>>().iter(world).next().is_some();
        if gathered && rose {
            return;
        }
    }
    panic!("no gathering and delivery after renewed demand");
}

#[test]
fn raising_defender_target_restarts_gathering_and_delivery() {
    let (mut fixture, _, source) = idle_restart_fixture();
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 2);
    assert_restarts(fixture, source);
}

#[test]
fn losing_a_defender_restarts_gathering_and_delivery() {
    let (mut fixture, defender, source) = idle_restart_fixture();
    fixture.app.add_systems(
        FixedLast,
        top_down_2d_rts_prototype_nano_swarm::nanobot::nanobot_death_cleanup_system,
    );
    fixture
        .app
        .world_mut()
        .get_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::Health>(defender)
        .unwrap()
        .current = 0;
    fixture.app.update();
    assert!(fixture.app.world().get_entity(defender).is_err());
    assert_restarts(fixture, source);
}

#[test]
fn losing_a_worker_restarts_gathering_through_facility_demand() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{Health, NanobotType};
    let (mut fixture, _, source) = idle_restart_fixture();
    fixture.workers(1, BESIDE + Vec2::new(0.0, 80.0));
    let horizon = (fixture
        .app
        .world()
        .resource::<Tuning>()
        .production
        .backlog_horizon_seconds
        * top_down_2d_rts_prototype_nano_swarm::SIMULATION_HZ as f32) as u32;
    fixture.plan(PlannedKind::Filament, BESIDE, 2 * horizon + horizon / 2);
    for _ in 0..30 {
        fixture.app.update();
    }
    assert_eq!(fixture.quota(), 0);
    assert_eq!(
        fixture
            .app
            .world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Worker),
        3
    );
    let world = fixture.app.world_mut();
    let worker = world
        .query::<(Entity, &NanobotType)>()
        .iter(world)
        .find_map(|(e, kind)| (*kind == NanobotType::Worker).then_some(e))
        .unwrap();
    fixture.app.add_systems(
        FixedLast,
        top_down_2d_rts_prototype_nano_swarm::nanobot::nanobot_death_cleanup_system,
    );
    fixture
        .app
        .world_mut()
        .get_mut::<Health>(worker)
        .unwrap()
        .current = 0;
    fixture.app.update();
    assert!(fixture.app.world().get_entity(worker).is_err());
    let facility = fixture
        .app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .single(fixture.app.world())
        .unwrap();
    for _ in 0..3 {
        fixture.app.update();
        if fixture
            .app
            .world()
            .get::<ProductionFacility>(facility)
            .unwrap()
            .next_target
            == Some(NanobotType::Worker)
        {
            break;
        }
    }
    assert_eq!(
        fixture
            .app
            .world()
            .get::<ProductionFacility>(facility)
            .unwrap()
            .next_target,
        Some(NanobotType::Worker)
    );
    assert_restarts(fixture, source);
}

#[test]
fn threats_above_target_restart_gathering_through_facility_demand() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{NanobotType, Swarm, SwarmMember};
    let (mut fixture, _, source) = idle_restart_fixture();
    let enemy = SwarmId(7);
    fixture.app.world_mut().spawn((Swarm::default(), enemy));
    for i in 0..2 {
        let threat = common::spawn_worker_at(
            &mut fixture.app,
            Fixture::center() + Vec2::new(100.0, i as f32 * 60.0),
        );
        fixture
            .app
            .world_mut()
            .entity_mut(threat)
            .insert(SwarmMember(enemy));
    }
    let facility = fixture
        .app
        .world_mut()
        .query_filtered::<Entity, With<ProductionFacility>>()
        .single(fixture.app.world())
        .unwrap();
    for _ in 0..10 {
        fixture.app.update();
        if fixture
            .app
            .world()
            .get::<ProductionFacility>(facility)
            .unwrap()
            .next_target
            == Some(NanobotType::Defender)
        {
            break;
        }
    }
    assert_eq!(
        fixture
            .app
            .world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender),
        2
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get::<ProductionFacility>(facility)
            .unwrap()
            .next_target,
        Some(NanobotType::Defender)
    );
    assert_restarts(fixture, source);
}

#[test]
fn idle_bank_funds_a_plan_and_gathering_refills_the_room() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{NanobotType, OwnerSwarm},
        resources::{ResourceKind, ResourceLedger, Stockpile},
    };
    let mut fixture = Fixture::with_app(common::sim_app_with_gather_haul()).with_deposit(false);
    fixture
        .app
        .world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .material_work_ticks = 24;
    fixture
        .app
        .world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .hauler_carry_capacity = 10;
    common::refuse_automatic_claims(&mut fixture.app, SwarmId::PLAYER);
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    let source = common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(0.0, 180.0),
        60,
        60,
    );
    fixture
        .app
        .world_mut()
        .resource_mut::<ResourceLedger>()
        .add_for(SwarmId::PLAYER, ResourceKind::Minerals, 60);
    common::spawn_facility_with_hopper(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(200.0, 200.0),
        0,
    );
    fixture.workers(2, BESIDE);
    let hauler =
        common::spawn_hauler_at(&mut fixture.app, Fixture::center() + Vec2::new(0.0, 250.0));
    fixture.app.update();
    assert_eq!(fixture.quota(), 0);
    let plan = fixture.plan(PlannedKind::SinkStockpile, Vec2::new(-50.0, -100.0), 10_000);
    fixture
        .app
        .world_mut()
        .entity_mut(plan)
        .insert(OwnerSwarm(fixture.swarm));
    let mut structure = fixture
        .app
        .world_mut()
        .get_mut::<PlannedStructure>(plan)
        .unwrap();
    *structure = structure.with_mineral_cost(5);
    let mut emptied = false;
    let mut restarted = false;
    for _ in 0..900 {
        fixture.app.update();
        // Gathering restarts as soon as the Hauler's load makes room.
        emptied |= fixture.app.world().get::<Stockpile>(source).unwrap().amount < 60;
        if fixture.quota() > 0 {
            assert!(emptied, "gathering restarted before the bank made room");
            restarted = true;
        }
        if fixture
            .app
            .world()
            .get::<PlannedStructure>(plan)
            .is_some_and(|plan| plan.minerals() == 5)
        {
            assert!(
                emptied && restarted,
                "the bank made room and gathering restarted"
            );
            return;
        }
    }
    let plan = fixture.app.world().get::<PlannedStructure>(plan).unwrap();
    panic!(
        "plan received {} of 5 minerals; emptied={emptied}, restarted={restarted}, hauler={:?}, worker demand={}",
        plan.minerals(),
        fixture
            .app
            .world()
            .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::HaulerAssignment>(hauler),
        fixture
            .app
            .world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Worker)
    );
}

#[test]
fn free_workers_gather_below_the_gather_quota_while_a_filament_plan_waits() {
    let mut fixture = Fixture::new().with_deposit(true);
    let plan = fixture.plan(PlannedKind::Filament, BESIDE, 10_000);
    let workers = fixture.workers(2, BESIDE);

    // The first Worker to take a job gathers; the plan waits until a Worker
    // beyond the one gathering is free.
    let first = (0..SETTLE_TICKS)
        .find_map(|_| {
            fixture.app.update();
            let gathering = workers.iter().filter(|w| fixture.gathering(**w)).count();
            let building = workers.iter().filter(|w| fixture.building(**w)).count();
            (gathering + building > 0).then_some((gathering, building))
        })
        .expect("a Worker takes a job");
    assert_eq!(first, (1, 0), "a Worker gathers first and none builds");
    assert!(fixture.staffed(plan).is_none());
}

#[test]
fn a_free_worker_maintains_a_structure_due_while_a_filament_plan_waits() {
    let mut fixture = Fixture::new();
    // A Source Stockpile stands on Gather paint; no deposit is painted.
    fixture.claim_home();
    let source = common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(150.0, 150.0),
        0,
        100,
    );
    fixture.app.update();
    fixture
        .app
        .world_mut()
        .get_mut::<Structure>(source)
        .expect("the Source Stockpile has a condition")
        .ticks_since_maintained = Tuning::default().maintenance.needs_threshold;
    fixture.plan(PlannedKind::Filament, BESIDE, 120);
    let [worker] = fixture.workers(1, BESIDE).try_into().unwrap();

    assert_eq!(fixture.first_job(worker), Job::Maintain);
}

#[test]
fn a_nearer_free_worker_takes_no_plan_over_while_a_structure_is_due() {
    let mut fixture = Fixture::new();
    fixture.claim_home();
    let site = Vec2::new(2_400.0, -150.0);
    let plan = fixture.plan(PlannedKind::Filament, site, 10_000);
    let [far] = fixture
        .workers(1, Vec2::new(-300.0, -150.0))
        .try_into()
        .unwrap();
    assert_eq!(fixture.first_job(far), Job::Build);

    let source = common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(150.0, 150.0),
        0,
        100,
    );
    fixture.app.update();
    fixture
        .app
        .world_mut()
        .get_mut::<Structure>(source)
        .expect("the Source Stockpile has a condition")
        .ticks_since_maintained = Tuning::default().maintenance.needs_threshold;
    let [near] = fixture
        .workers(1, site + Vec2::new(-100.0, 0.0))
        .try_into()
        .unwrap();

    assert_eq!(fixture.first_job(near), Job::Maintain);
    assert_eq!(
        fixture
            .app
            .world()
            .get::<PlannedStructure>(plan)
            .unwrap()
            .active_worker(),
        Some(far),
        "the travelling Worker keeps the plan"
    );
}

#[test]
fn workers_build_once_the_gather_quota_is_filled_and_nothing_is_due() {
    let mut fixture = Fixture::new().with_deposit(true);
    let plan = fixture.plan(PlannedKind::Filament, BESIDE, 10_000);
    let workers = fixture.workers(2, BESIDE);

    fixture.run();

    let quota = fixture
        .app
        .world()
        .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .expect("the swarm has an economy")
        .gather_quota;
    assert_eq!(
        quota, 1,
        "one deposit with no spending asks for one gatherer"
    );
    let gathering = workers.iter().filter(|w| fixture.gathering(**w)).count();
    let building = workers.iter().filter(|w| fixture.building(**w)).count();
    assert_eq!((gathering, building), (1, 1));
    assert!(
        fixture
            .app
            .world()
            .get::<PlannedStructure>(plan)
            .unwrap()
            .active_worker()
            .is_some()
    );
}

#[test]
fn a_swarm_with_no_source_stockpile_builds_its_first_one() {
    let mut fixture = Fixture::new().with_deposit(false);
    let plan = fixture.plan(PlannedKind::SourceStockpile, Vec2::new(0.0, 180.0), 120);
    let [worker] = fixture.workers(1, BESIDE).try_into().unwrap();

    fixture.run();

    assert!(fixture.building(worker), "the Worker builds the Source");
    assert_eq!(
        fixture
            .app
            .world()
            .get::<PlannedStructure>(plan)
            .unwrap()
            .active_worker(),
        Some(worker)
    );
}

/// A plan's claim takes one Worker however much work it has left.
#[test]
fn ten_plans_with_much_work_left_each_get_one_worker() {
    let mut fixture = Fixture::new();
    // The two Workers left over would claim for the swarm.
    common::refuse_automatic_claims(&mut fixture.app, SwarmId::PLAYER);
    let plans = (0..10)
        .map(|i| {
            fixture.plan(
                PlannedKind::Filament,
                Vec2::new(-200.0 + 40.0 * i as f32, -150.0),
                100_000,
            )
        })
        .collect::<Vec<_>>();
    let workers = fixture.workers(12, Vec2::new(-200.0, 100.0));

    fixture.run();

    let building = workers.iter().filter(|w| fixture.building(**w)).count();
    assert_eq!(building, 10, "one Worker for each plan");
    let world = fixture.app.world();
    assert!(plans.iter().all(|plan| {
        world
            .get::<PlannedStructure>(*plan)
            .unwrap()
            .active_worker()
            .is_some()
    }));
}

#[test]
fn a_lone_worker_builds_while_its_gather_quota_is_unfilled() {
    let mut fixture = Fixture::new();
    fixture.deposits(2, Some(1_000));
    let plan = fixture.plan(PlannedKind::Filament, BESIDE, 10_000);
    let [worker] = fixture.workers(1, BESIDE).try_into().unwrap();

    assert_eq!(fixture.first_job(worker), Job::Build);
    assert_eq!(fixture.quota(), 2);
    assert_eq!(fixture.staffed(plan), Some(worker));
}

#[test]
fn with_a_gather_quota_one_above_its_workers_one_gathers_and_one_builds() {
    let mut fixture = Fixture::new();
    fixture.app.add_plugins(PlannedStructurePlugin);
    fixture.deposits(3, Some(1_000));
    fixture.plan(PlannedKind::Filament, BESIDE, 100_000);
    let workers = fixture.workers(2, BESIDE);

    // Both may make a first trip before the route to a site is known.
    let shared = (0..1_200).any(|_| {
        fixture.app.update();
        let at_a_site = |worker: &Entity| {
            fixture
                .app
                .world()
                .get::<PlannedStructureProgress>(*worker)
                .is_some()
        };
        let builders = workers.iter().filter(|worker| at_a_site(worker)).count();
        let gatherers = workers
            .iter()
            .filter(|worker| fixture.gathering(**worker))
            .count();
        assert!(builders < 2, "gathering holds one Worker back");
        builders == 1 && gatherers == 1
    });

    assert_eq!(fixture.quota(), 3);
    assert!(shared, "one Worker works at a site while the other gathers");
}

#[test]
fn a_swarm_without_a_production_facility_rebuilds_one_with_the_minerals_for_it() {
    let mut fixture = Fixture::with_production();
    fixture.claim_home();
    // Two deposits ask for a Gather Quota of two, above the one Worker left.
    for x in [-120.0, 0.0] {
        fixture.deposit(Fixture::center() + Vec2::new(x, 180.0));
    }
    fixture.source(Fixture::center() + Vec2::new(-60.0, 90.0), 100);
    common::spawn_hauler_at(
        &mut fixture.app,
        Fixture::center() + Vec2::new(-200.0, 60.0),
    );
    fixture.workers(1, Vec2::new(-200.0, 0.0));

    let built = (0..6_000).any(|_| {
        fixture.app.update();
        let world = fixture.app.world_mut();
        world
            .query::<&ProductionFacility>()
            .iter(world)
            .next()
            .is_some()
    });

    assert!(built, "the Production Facility is rebuilt");
}

#[test]
fn maintenance_no_worker_can_reach_holds_no_worker_back() {
    let mut fixture = Fixture::new();
    fixture.claim_home();
    let enclosed = Fixture::center() + Vec2::new(150.0, 150.0);
    common::spawn_rock_rectangle(&mut fixture.app, enclosed, Vec2::splat(120.0));
    fixture.due(enclosed);

    assert!(fixture.both_build());
}

#[test]
fn maintenance_off_held_ground_holds_no_worker_back() {
    let mut fixture = Fixture::new();
    fixture.claim_cell(UNHELD);
    fixture.due(common::cell_world_center(UNHELD));

    assert!(fixture.both_build());
}

/// Maintenance goes by held ground: erased paint suspends none of it. It takes
/// the one Worker it needs and gives it back.
#[test]
fn maintenance_on_unclaimed_held_ground_takes_one_worker_and_then_both_build() {
    let mut fixture = Fixture::new();
    fixture.app.add_plugins(PlannedStructurePlugin);
    assert!(
        fixture
            .app
            .world_mut()
            .resource_mut::<ClaimGrid>()
            .release(GROUND, SwarmId::PLAYER)
    );
    fixture.due(Fixture::center() + Vec2::new(150.0, 150.0));
    fixture.plan(PlannedKind::Filament, BESIDE, 10_000);
    fixture.plan(PlannedKind::Filament, BESIDE + Vec2::new(0.0, 80.0), 10_000);
    let workers = fixture.workers(2, BESIDE);

    let (mut maintained, mut built_meanwhile) = (false, false);
    let both_build = (0..400).any(|_| {
        fixture.app.update();
        let building = workers.iter().filter(|w| fixture.building(**w)).count();
        let maintaining = workers.iter().filter(|w| fixture.maintaining(**w)).count();
        assert!(maintaining < 2, "one Worker is enough");
        maintained |= maintaining == 1;
        built_meanwhile |= maintaining == 1 && building == 1;
        building == 2
    });

    assert!(maintained, "the due structure gets its Worker");
    assert!(built_meanwhile, "the other Worker builds meanwhile");
    assert!(both_build, "then both build");
}

#[test]
fn a_deposit_in_a_cell_the_swarm_does_not_hold_holds_no_worker_back() {
    let mut fixture = Fixture::new();
    fixture.claim_cell(UNHELD);
    let center = common::cell_world_center(UNHELD);
    fixture.deposit(center);
    fixture.source(center + Vec2::new(0.0, 180.0), 0);

    assert!(fixture.both_build());
    assert_eq!(fixture.quota(), 0);
}

/// Gathering no Worker can take holds no Worker back, though it still draws
/// the one Worker Minimum Category Activation gives it.
fn builds_beside_untakeable_gathering(fixture: &mut Fixture) {
    let plans = [BESIDE, BESIDE + Vec2::new(0.0, 80.0)]
        .map(|offset| fixture.plan(PlannedKind::Filament, offset, 10_000));
    fixture.workers(2, BESIDE);
    fixture.run();

    assert_eq!(fixture.quota(), 1);
    assert!(plans.iter().any(|plan| fixture.staffed(*plan).is_some()));
}

#[test]
fn a_deposit_with_every_work_position_taken_holds_no_worker_back() {
    let mut fixture = Fixture::new();
    let [deposit] = fixture.deposits(1, Some(1_000)).try_into().unwrap();
    fixture.app.update();
    // A deposit that turned a Worker away has no free Work Position.
    fixture
        .app
        .world_mut()
        .resource_mut::<GatherQuotas>()
        .record_turned_away(SwarmId::PLAYER, deposit);

    builds_beside_untakeable_gathering(&mut fixture);
}

#[test]
fn a_full_source_stockpile_holds_no_worker_back() {
    let mut fixture = Fixture::new();
    fixture.deposits(1, Some(0));

    builds_beside_untakeable_gathering(&mut fixture);
}

#[test]
fn raising_the_defender_target_builds_a_defender_from_the_bank() {
    use top_down_2d_rts_prototype_nano_swarm::{nanobot::NanobotType, resources::ResourceDeposit};
    let (mut fixture, _, _) = idle_restart_fixture();
    // The shipped hauling constants: the fixture's defaults load a Hauler in
    // 1,500 ticks, which would hide the delivery in the allowance.
    {
        let mut tuning = fixture.app.world_mut().resource_mut::<Tuning>();
        tuning.logistics.hauler_carry_capacity = 10;
        tuning.logistics.hauler_transfer_per_pulse = 2;
        tuning.logistics.material_work_ticks = 24;
    }
    let defenders = |fixture: &mut Fixture| {
        let world = fixture.app.world_mut();
        world
            .query::<&NanobotType>()
            .iter(world)
            .filter(|kind| **kind == NanobotType::Defender)
            .count()
    };
    assert_eq!(defenders(&mut fixture), 1);
    // The Workers the quota will ask for once spending resumes.
    fixture.workers(6, BESIDE + Vec2::new(0.0, 400.0));
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 2);
    // The deposit is spent: nothing can be gathered, so the Defender can only
    // be paid from the bank. Loading takes 240 ticks, the trip about 140, the
    // build 180.
    {
        let world = fixture.app.world_mut();
        for mut deposit in world.query::<&mut ResourceDeposit>().iter_mut(world) {
            deposit.amount = 0;
        }
    }
    let mut ticks = 0;
    while defenders(&mut fixture) < 2 {
        fixture.app.update();
        ticks += 1;
        assert!(ticks < 900, "no Defender from the bank in {ticks} ticks");
    }
}

/// Workers assigned to gathering, not counting spare gatherers.
fn gatherers(fixture: &mut Fixture) -> usize {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::SpareGathering;
    let world = fixture.app.world_mut();
    world
        .query_filtered::<&GatherAssignment, Without<SpareGathering>>()
        .iter(world)
        .count()
}

/// What a swarm with unmet Defender demand, one deposit and eight Workers
/// does over 3,600 ticks after 600 of settling, with forty claims laid at the
/// start of the 3,600 or none: the fewest and the mean of its gatherers, the
/// most Workers building at once, and the minerals its Workers extracted.
fn demand_with_claims(claims: bool) -> (usize, f32, usize, u32) {
    use top_down_2d_rts_prototype_nano_swarm::{
        battle_statistics::BattleCounters, resources::ResourceLedger,
    };
    let mut fixture = Fixture::with_production().with_deposit(false);
    fixture.app.init_resource::<BattleCounters>();
    common::refuse_automatic_claims(&mut fixture.app, SwarmId::PLAYER);
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 50);
    fixture.source(Fixture::center() + Vec2::new(0.0, 180.0), 0);
    common::spawn_facility_with_hopper(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(200.0, 200.0),
        0,
    );
    fixture.workers(8, BESIDE);
    for i in 0..4 {
        common::spawn_hauler_at(
            &mut fixture.app,
            Fixture::center() + Vec2::new(-300.0, i as f32 * 40.0),
        );
    }
    for _ in 0..600 {
        fixture.app.update();
    }
    if claims {
        // Forty claims beside the swarm's ground: wire to lay everywhere.
        let cells = (0..16)
            .flat_map(|x| (0..16).map(move |y| IVec2::new(x, y)))
            .filter(|cell| *cell != GROUND)
            .take(40)
            .collect::<Vec<_>>();
        common::claim_cells(&mut fixture.app, SwarmId::PLAYER, cells);
    }
    let (mut fewest, mut total, mut most_building) = (usize::MAX, 0, 0);
    for _ in 0..3_600 {
        fixture.app.update();
        let now = gatherers(&mut fixture);
        fewest = fewest.min(now);
        total += now;
        let world = fixture.app.world_mut();
        most_building =
            most_building.max(world.query::<&PlannedStructureClaim>().iter(world).count());
    }
    let world = fixture.app.world();
    let extracted = world.resource::<ResourceLedger>().total_for(
        SwarmId::PLAYER,
        top_down_2d_rts_prototype_nano_swarm::resources::ResourceKind::Minerals,
    ) + world
        .resource::<BattleCounters>()
        .totals_for(SwarmId::PLAYER)
        .minerals_consumed as u32;
    (fewest, total as f32 / 3_600.0, most_building, extracted)
}

#[test]
fn forty_pending_claims_do_not_take_the_workers_the_gather_quota_holds() {
    let (_, baseline_mean, _, baseline_extracted) = demand_with_claims(false);
    let (fewest, mean, building, extracted) = demand_with_claims(true);
    assert!(
        baseline_mean > 1.0,
        "gatherers without claims: {baseline_mean}"
    );
    // Gatherers stay at the positions the deposit has: briefly fewer while a
    // returning Worker is handed a job, never all of them gone for long.
    assert!(
        fewest >= 1 && mean >= 0.75 * baseline_mean,
        "gatherers fell to {fewest}, mean {mean:.1}, from {baseline_mean:.1}; extracted {extracted} against {baseline_extracted}"
    );
    assert!(
        extracted as f32 >= 0.8 * baseline_extracted as f32,
        "extracted {extracted} against {baseline_extracted} without claims"
    );
    // Workers beyond the deposit's real ring lay wire: the ring a turn-away
    // measured does not hold them off it.
    assert!(building >= 2, "{building} Workers built at most");
}

#[test]
fn with_nothing_to_spend_and_full_storage_every_worker_lays_wire() {
    let mut fixture = Fixture::with_production().with_deposit(false);
    common::refuse_automatic_claims(&mut fixture.app, SwarmId::PLAYER);
    fixture
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(0.0, 180.0),
        60,
        60,
    );
    common::spawn_facility_with_hopper(
        &mut fixture.app,
        fixture.swarm,
        Fixture::center() + Vec2::new(200.0, 200.0),
        0,
    );
    let workers = fixture.workers(3, BESIDE);
    for i in 0..3 {
        fixture.plan(
            PlannedKind::Filament,
            BESIDE + Vec2::new(0.0, 80.0 * i as f32),
            1_000,
        );
    }
    for _ in 0..SETTLE_TICKS {
        fixture.app.update();
    }
    assert_eq!(fixture.quota(), 0, "storage is full");
    assert!(
        workers.iter().all(|worker| fixture.building(*worker)),
        "every Worker lays wire"
    );
}
