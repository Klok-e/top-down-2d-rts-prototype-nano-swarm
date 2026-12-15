//! Upkeep before growth: a Worker goes to a Planned Structure only while its
//! swarm has no structure due for Maintenance that lacks a Worker and no
//! gathering it could take up to its Gather Quota. Work that cannot be taken
//! holds no Worker back, and planned building asks for one Worker per plan.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        GatherAssignment, MaintenanceAssignment, MaintenancePlugin, MaintenanceProgress,
        PlannedKind, PlannedStructure, PlannedStructureClaim, PopulationDemandPlugin, PowerPlugin,
        Structure, SwarmId, configure_structure_paint,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

/// The cell the swarm holds, where its deposit and structures stand.
const GROUND: IVec2 = IVec2::new(1, 1);

/// Ticks for the Gather Quota, reachability and a few allocation passes.
const SETTLE_TICKS: usize = 90;

struct Fixture {
    app: App,
    swarm: Entity,
}

impl Fixture {
    fn new() -> Self {
        let mut app = common::sim_app_with_gather();
        app.insert_resource(IntentGrid::new(16, 16)).add_plugins((
            PowerPlugin,
            MaintenancePlugin,
            PopulationDemandPlugin,
        ));
        configure_structure_paint(&mut app);
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        common::hold_cell(&mut app, swarm, GROUND);
        app.update();
        Self { app, swarm }
    }

    fn center() -> Vec2 {
        common::cell_world_center(GROUND)
    }

    fn paint(&mut self, kind: IntentKind) {
        assert!(self.app.world_mut().resource_mut::<IntentGrid>().paint(
            GROUND,
            kind,
            SwarmId::PLAYER
        ));
    }

    /// A Gather-painted deposit in `GROUND`, with a Source Stockpile beside
    /// it when `source` is set.
    fn with_deposit(mut self, source: bool) -> Self {
        self.paint(IntentKind::Gather);
        common::spawn_deposit(
            &mut self.app,
            common::DepositFixture {
                world_pos: Self::center(),
                amount: 1_000,
                capacity: 1_000,
                radius: 32.0,
            },
        );
        if source {
            common::spawn_owned_source(
                &mut self.app,
                self.swarm,
                Self::center() + Vec2::new(0.0, 180.0),
                0,
                1_000,
            );
        }
        self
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
fn a_free_worker_gathers_below_the_gather_quota_while_a_filament_plan_waits() {
    let mut fixture = Fixture::new().with_deposit(true);
    fixture.plan(PlannedKind::Filament, BESIDE, 120);
    let [worker] = fixture.workers(1, BESIDE).try_into().unwrap();

    assert_eq!(fixture.first_job(worker), Job::Gather);
    assert!(!fixture.run(), "the plan waits while the Worker gathers");
}

#[test]
fn a_free_worker_maintains_a_structure_due_while_a_filament_plan_waits() {
    let mut fixture = Fixture::new();
    // A Source Stockpile stands on Gather paint; no deposit is painted.
    fixture.paint(IntentKind::Gather);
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
    fixture.paint(IntentKind::Gather);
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

#[test]
fn ten_plans_draw_at_most_ten_workers_however_much_work_each_has_left() {
    let mut fixture = Fixture::new();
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
