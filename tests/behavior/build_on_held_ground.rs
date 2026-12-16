//! Building and gathering on held ground: a Planned Structure other than a
//! Filament is created only where every cell under its footprint is live
//! ground and is cancelled when a cell under it stops being held; a completed
//! structure gets Maintenance only while every cell under it is held and
//! operates until it collapses; a Resource Deposit is worked only while its
//! swarm holds the cell it stands in.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        Cargo, ExtractProgress, HeldGround, HeldGroundPlugin, LogisticsReservation,
        MaintenanceAssignment, MaintenancePlugin, MaintenanceProgress, OwnerSwarm, PlannedKind,
        PlannedStructure, PopulationDemandPlugin, ProductionPlugin, Structure, SwarmId,
        configure_structure_lifecycle, footprint_claim_cells, nav_cell_center,
    },
    navigation::Obstacle,
    resources::{ResourceDeposit, ResourceKind, ResourceLedger, StockpileRole},
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

/// The player's home Filament stands on navigation cell (5, 1) in claim cell (0, 0);
/// its Filaments run east through (6, 1) to (7, 1) in claim cell (1, 0).
const HOME_FILAMENT: IVec2 = IVec2::new(5, 1);
const LINK: IVec2 = IVec2::new(6, 1);
const REACH: IVec2 = IVec2::new(7, 1);
/// The cell the Filament at `REACH` holds.
const GROUND: IVec2 = IVec2::X;
/// The cell east of `GROUND`, held only after [`Fixture::hold_east`].
const EAST: IVec2 = IVec2::new(2, 0);

/// How the swarm stands on `GROUND`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ground {
    /// A live Filament stands in the cell.
    Live,
    /// A Filament that was live stands in the cell, cut off from the home Filament.
    CutOff,
    /// No Filament of the swarm stands in the cell.
    Unheld,
}

struct Fixture {
    app: App,
    swarm: Entity,
    reach: Option<Entity>,
}

impl Fixture {
    fn new(ground: Ground) -> Self {
        let mut app = common::sim_app_with_logistics_planned();
        app.insert_resource(ClaimGrid::new(16, 16))
            .add_plugins((HeldGroundPlugin, MaintenancePlugin));
        configure_structure_lifecycle(&mut app);
        Self::standing(app, ground)
    }

    fn standing(mut app: App, ground: Ground) -> Self {
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        {
            // A Filament needs its swarm's claim under it to operate.
            let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
            for cell in [IVec2::ZERO, GROUND] {
                assert!(grid.claim(cell, SwarmId::PLAYER));
            }
        }
        // The cell of the home Filament and its Filaments is claimed, but no structure can
        // be planned in it, so plans can only stand in `GROUND`.
        common::spawn_rock_rectangle(&mut app, Vec2::splat(256.0), Vec2::splat(256.0));
        common::spawn_filament(&mut app, swarm, nav_cell_center(HOME_FILAMENT));
        common::spawn_filament(&mut app, swarm, nav_cell_center(LINK));
        let reach = common::spawn_filament(&mut app, swarm, nav_cell_center(REACH));
        app.update();
        let mut fixture = Self {
            app,
            swarm,
            reach: Some(reach),
        };
        match ground {
            Ground::Live => {}
            Ground::CutOff => fixture.cut_off(),
            Ground::Unheld => fixture.drop_ground(),
        }
        fixture
    }

    /// Split `GROUND` from the swarm's larger network of wire: it is still held
    /// and claimed, but cut off.
    fn cut_off(&mut self) {
        let west = [IVec2::NEG_X, IVec2::new(-2, 0)];
        self.claim(west);
        // No structure can be planned in the larger group.
        common::spawn_rock_rectangle(
            &mut self.app,
            Vec2::new(-512.0, 256.0),
            Vec2::new(512.0, 256.0),
        );
        // One wire across both western cells, so its network is the larger.
        for x in -10..=-3 {
            common::spawn_filament(&mut self.app, self.swarm, nav_cell_center(IVec2::new(x, 1)));
        }
        self.app
            .world_mut()
            .resource_mut::<ClaimGrid>()
            .release(IVec2::ZERO, SwarmId::PLAYER);
        self.app.update();
        assert!(self.held(GROUND, true), "the cell is held and cut off");
    }

    /// Remove the Filament that holds `GROUND`.
    fn drop_ground(&mut self) {
        let reach = self.reach.take().expect("the Filament stands");
        self.app.world_mut().despawn(reach);
        self.app.update();
        assert_eq!(
            self.app.world().resource::<HeldGround>().cell(GROUND),
            None,
            "the cell is no longer held"
        );
    }

    /// Production planning on top of the shared fixture.
    fn with_production(mut self) -> Self {
        self.app
            .add_plugins((PopulationDemandPlugin, ProductionPlugin));
        self
    }

    /// Lay Filaments east from `GROUND` so that `EAST` is held too, and return
    /// the one that holds it.
    fn hold_east(&mut self) -> Entity {
        self.claim([EAST]);
        let tail = (8..=14)
            .map(|x| {
                common::spawn_filament(&mut self.app, self.swarm, nav_cell_center(IVec2::new(x, 1)))
            })
            .last()
            .expect("the wire has pieces");
        self.app.update();
        assert!(self.held(EAST, false), "the cell east is live ground");
        tail
    }

    fn held(&self, cell: IVec2, cut_off: bool) -> bool {
        self.app
            .world()
            .resource::<HeldGround>()
            .cell(cell)
            .is_some_and(|held| held.holder == SwarmId::PLAYER && held.cut_off == cut_off)
    }

    fn claim(&mut self, cells: impl IntoIterator<Item = IVec2>) {
        let mut grid = self.app.world_mut().resource_mut::<ClaimGrid>();
        for cell in cells {
            assert!(grid.claim(cell, SwarmId::PLAYER));
        }
    }

    /// A Worker that can reach every site, far from the swarm's cells.
    fn spawn_site_worker(&mut self) -> Entity {
        common::spawn_worker_at(&mut self.app, nav_cell_center(IVec2::new(10, 6)))
    }

    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.app.update();
        }
    }

    fn plans(&mut self, kind: PlannedKind) -> Vec<Entity> {
        let world = self.app.world_mut();
        world
            .query::<(Entity, &PlannedStructure)>()
            .iter(world)
            .filter(|(_, plan)| plan.kind == kind)
            .map(|(entity, _)| entity)
            .collect()
    }

    /// Run until a plan of `kind` exists, for at most `ticks` ticks.
    fn run_until_planned(&mut self, kind: PlannedKind, ticks: u32) -> bool {
        for _ in 0..ticks {
            self.app.update();
            if !self.plans(kind).is_empty() {
                return true;
            }
        }
        false
    }

    /// A completed Production Facility centred in `GROUND`.
    fn spawn_facility_in_ground(&mut self) -> Vec2 {
        let center = common::cell_world_center(GROUND);
        let facility = common::spawn_facility_at(&mut self.app, self.swarm, center);
        self.app
            .world_mut()
            .entity_mut(facility)
            .insert(PlannedKind::ProductionFacility.footprint_transform(center.extend(0.0)));
        center
    }
}

const GROUNDS: [Ground; 3] = [Ground::Live, Ground::CutOff, Ground::Unheld];

/// Enough ticks for a planner to settle: Production Pressure and the review
/// periods all lie within it.
const PLANNING_TICKS: u32 = 900;

#[test]
fn a_production_facility_is_planned_only_on_live_ground() {
    for ground in GROUNDS {
        let mut fixture = Fixture::new(ground).with_production();
        fixture.spawn_site_worker();

        let planned = fixture.run_until_planned(PlannedKind::ProductionFacility, PLANNING_TICKS);

        assert_eq!(planned, ground == Ground::Live, "{ground:?}");
    }
}

#[test]
fn a_sink_stockpile_is_planned_only_on_live_ground() {
    for ground in GROUNDS {
        let mut fixture = Fixture::new(ground);
        fixture.spawn_site_worker();
        let center = fixture.spawn_facility_in_ground();
        common::spawn_owned_source(
            &mut fixture.app,
            fixture.swarm,
            center + Vec2::new(1_000.0, 0.0),
            0,
            60,
        );

        let planned = fixture.run_until_planned(PlannedKind::SinkStockpile, 120);

        assert_eq!(planned, ground == Ground::Live, "{ground:?}");
    }
}

#[test]
fn a_source_stockpile_is_planned_only_on_live_ground() {
    for ground in GROUNDS {
        let mut fixture = Fixture::new(ground);
        let center = common::cell_world_center(GROUND);
        common::spawn_deposit(
            &mut fixture.app,
            common::DepositFixture {
                world_pos: center,
                amount: 100,
                capacity: 1_000,
                radius: 32.0,
            },
        );
        common::spawn_worker_at(&mut fixture.app, center + Vec2::new(0.0, -100.0));

        let planned = fixture.run_until_planned(PlannedKind::SourceStockpile, 600);

        assert_eq!(planned, ground == Ground::Live, "{ground:?}");
    }
}

const NON_FILAMENT_KINDS: [PlannedKind; 3] = [
    PlannedKind::SourceStockpile,
    PlannedKind::SinkStockpile,
    PlannedKind::ProductionFacility,
];

#[test]
fn a_plan_is_cancelled_with_its_delivered_cost_when_a_cell_under_it_stops_being_held() {
    for kind in NON_FILAMENT_KINDS {
        let mut fixture = Fixture::new(Ground::Live);
        let plan = common::spawn_planned_structure_of_kind_at_cell(&mut fixture.app, GROUND, kind);
        let mut entity = fixture.app.world_mut().entity_mut(plan);
        entity.insert(OwnerSwarm(fixture.swarm));
        // The fixture's plans are free; this one costs 10 and has received 3.
        let mut paid = entity
            .get::<PlannedStructure>()
            .copied()
            .expect("the plan exists")
            .with_mineral_cost(10);
        let delivered = paid.receive_minerals(3);
        assert_eq!(delivered, 3);
        entity.insert(paid);
        fixture
            .app
            .world_mut()
            .resource_mut::<ResourceLedger>()
            .add_for(SwarmId::PLAYER, ResourceKind::Minerals, delivered);
        let in_custody = |fixture: &Fixture| {
            fixture
                .app
                .world()
                .resource::<ResourceLedger>()
                .total_for(SwarmId::PLAYER, ResourceKind::Minerals)
        };
        fixture.run(5);
        assert_eq!(
            in_custody(&fixture),
            delivered,
            "{kind:?} holds its Build Cost"
        );
        assert!(
            fixture.app.world().get::<PlannedStructure>(plan).is_some(),
            "{kind:?} stands on live ground (delivered {delivered})"
        );

        fixture.cut_off();
        fixture.run(5);
        assert!(
            fixture.app.world().get::<PlannedStructure>(plan).is_some(),
            "{kind:?} survives a cut: the cell is still held"
        );
        assert_eq!(
            in_custody(&fixture),
            delivered,
            "{kind:?} keeps its Build Cost"
        );

        fixture.drop_ground();
        fixture.run(5);
        assert!(
            fixture.app.world().get_entity(plan).is_err(),
            "{kind:?} is cancelled once its cell is no longer held"
        );
        assert_eq!(
            in_custody(&fixture),
            0,
            "{kind:?} loses its delivered Build Cost"
        );
    }
}

#[test]
fn releasing_the_claim_cancels_a_planned_filament_but_no_other_plan_under_way() {
    for kind in NON_FILAMENT_KINDS
        .into_iter()
        .chain([PlannedKind::Filament])
    {
        let mut fixture = Fixture::new(Ground::Live);
        let plan = common::spawn_planned_structure_of_kind_at_cell(&mut fixture.app, GROUND, kind);
        fixture
            .app
            .world_mut()
            .entity_mut(plan)
            .insert(OwnerSwarm(fixture.swarm));
        fixture.run(5);
        assert!(
            fixture.app.world().get::<PlannedStructure>(plan).is_some(),
            "{kind:?} stands on a claimed, held cell"
        );

        assert!(
            fixture
                .app
                .world_mut()
                .resource_mut::<ClaimGrid>()
                .release(GROUND, SwarmId::PLAYER)
        );
        fixture.run(5);

        assert_eq!(
            fixture.app.world().get::<PlannedStructure>(plan).is_some(),
            kind != PlannedKind::Filament,
            "{kind:?} after the claim is released while the cell stays held"
        );
    }
}

#[test]
fn a_plan_under_way_on_cut_off_ground_is_finished() {
    for kind in NON_FILAMENT_KINDS {
        let mut fixture = Fixture::new(Ground::CutOff);
        let plan = common::spawn_planned_structure_of_kind_at_cell(&mut fixture.app, GROUND, kind);
        fixture
            .app
            .world_mut()
            .entity_mut(plan)
            .insert(OwnerSwarm(fixture.swarm));
        common::spawn_worker_at(
            &mut fixture.app,
            common::cell_world_center(GROUND) + Vec2::X * 72.0,
        );
        let work_ticks = Tuning::default().construction.work_ticks;
        fixture.run(work_ticks + 300);
        let entity = fixture
            .app
            .world()
            .get_entity(plan)
            .unwrap_or_else(|_| panic!("{kind:?} was cancelled on cut-off ground"));
        assert!(
            entity.get::<PlannedStructure>().is_none(),
            "{kind:?} is completed on cut-off ground"
        );
    }
}

/// A completed structure of `kind` centred in `GROUND`.
fn spawn_completed(fixture: &mut Fixture, kind: PlannedKind) -> Entity {
    let center = common::cell_world_center(GROUND);
    let footprint = kind.footprint_transform(center.extend(0.0));
    let swarm = fixture.swarm;
    let app = &mut fixture.app;
    let entity = match kind {
        PlannedKind::SourceStockpile => {
            let stockpile = common::spawn_stockpile(app, center, 0, 100);
            app.world_mut().entity_mut(stockpile).insert((
                StockpileRole::Source,
                OwnerSwarm(swarm),
                footprint,
            ));
            stockpile
        }
        PlannedKind::SinkStockpile => {
            // A Sink gets Maintenance only while it repays it: beside its
            // facility, with the Source far away.
            let facility = common::spawn_facility_at(app, swarm, center);
            app.world_mut()
                .entity_mut(facility)
                .insert(PlannedKind::ProductionFacility.footprint_transform(center.extend(0.0)));
            common::spawn_owned_source(app, swarm, center + Vec2::new(1_000.0, 0.0), 0, 60);
            let beside = center + Vec2::new(180.0, 0.0);
            let sink = common::spawn_stockpile(app, beside, 0, 100);
            app.world_mut().entity_mut(sink).insert((
                StockpileRole::Sink,
                OwnerSwarm(swarm),
                PlannedKind::SinkStockpile.footprint_transform(beside.extend(0.0)),
            ));
            sink
        }
        PlannedKind::ProductionFacility => {
            let facility = common::spawn_facility_at(app, swarm, center);
            app.world_mut().entity_mut(facility).insert(footprint);
            facility
        }
        PlannedKind::Filament => unreachable!("a Filament is no support structure"),
    };
    app.update();
    entity
}

fn maintained(app: &App, worker: Entity, target: Entity) -> bool {
    app.world()
        .get::<MaintenanceAssignment>(worker)
        .is_some_and(|assignment| assignment.target == target)
        || app
            .world()
            .get::<MaintenanceProgress>(worker)
            .is_some_and(|progress| progress.target == target)
}

#[test]
fn a_completed_structure_is_maintained_only_while_every_cell_under_it_is_held() {
    for kind in NON_FILAMENT_KINDS {
        for ground in GROUNDS {
            let mut fixture = Fixture::new(ground);
            let structure = spawn_completed(&mut fixture, kind);
            // Some Workers may be busy laying Filaments to a new facility.
            let workers = (0..3)
                .map(|row| {
                    common::spawn_worker_at(
                        &mut fixture.app,
                        common::cell_world_center(GROUND) + Vec2::new(-150.0, row as f32 * 60.0),
                    )
                })
                .collect::<Vec<_>>();
            fixture
                .app
                .world_mut()
                .get_mut::<Structure>(structure)
                .expect("the structure has a condition")
                .ticks_since_maintained = Tuning::default().maintenance.needs_threshold;

            let mut attended = false;
            for _ in 0..180 {
                fixture.app.update();
                attended |= workers
                    .iter()
                    .any(|&worker| maintained(&fixture.app, worker, structure));
            }

            let held = ground != Ground::Unheld;
            assert_eq!(attended, held, "{kind:?} on {ground:?}");
            let condition = fixture.app.world().get::<Structure>(structure).unwrap();
            assert_eq!(
                condition.is_operational(),
                held,
                "{kind:?} on {ground:?} works only while its cells are held"
            );
            if !held {
                assert!(
                    condition.ticks_since_maintained
                        >= Tuning::default().maintenance.needs_threshold + 180,
                    "{kind:?} is never maintained off held ground"
                );
            }
        }
    }
}

#[test]
fn a_structure_off_held_ground_is_suspended_and_ages_until_it_collapses() {
    for kind in NON_FILAMENT_KINDS {
        let mut fixture = Fixture::new(Ground::Unheld);
        let structure = spawn_completed(&mut fixture, kind);
        let maintenance = Tuning::default().maintenance;
        {
            let mut condition = fixture
                .app
                .world_mut()
                .get_mut::<Structure>(structure)
                .unwrap();
            condition.ticks_since_maintained = maintenance.buffer_ticks;
            condition.health = 3;
        }

        fixture.run(maintenance.degradation_interval_ticks);
        let condition = fixture.app.world().get::<Structure>(structure).unwrap();
        assert!(!condition.is_operational(), "{kind:?} is suspended");
        assert!(condition.health < 3, "{kind:?} ages without Maintenance");

        fixture.run(maintenance.degradation_interval_ticks * 3);
        assert!(
            fixture.app.world().get_entity(structure).is_err(),
            "{kind:?} collapses"
        );
    }
}

#[test]
fn a_production_facility_on_a_cell_its_swarm_lost_stops_ages_and_works_again_once_it_is_held() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Cargo, HaulerAssignment, NanobotType, ProductionFacility,
    };
    let mut fixture = Fixture::new(Ground::Live).with_production();
    let center = common::cell_world_center(GROUND);
    let facility = common::spawn_facility_at(&mut fixture.app, fixture.swarm, center);
    {
        let mut entity = fixture.app.world_mut().entity_mut(facility);
        entity.insert(PlannedKind::ProductionFacility.footprint_transform(center.extend(0.0)));
        let mut state = entity.get_mut::<ProductionFacility>().unwrap();
        state.current_target = Some(NanobotType::Worker);
        state.input_amount = 0;
    }
    // Stock a Hauler could bring, if the facility took deliveries.
    common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        center + Vec2::new(0.0, 600.0),
        100,
        100,
    );
    let hauler = common::spawn_hauler_at(&mut fixture.app, center + Vec2::new(0.0, 450.0));
    // While the cell is held the facility works.
    let progress = |fixture: &Fixture| {
        fixture
            .app
            .world()
            .get::<ProductionFacility>(facility)
            .unwrap()
            .progress
    };
    fixture.run(30);
    assert!(progress(&fixture) > 0, "the facility works on held ground");

    fixture.drop_ground();
    fixture.run(2);
    let frozen = progress(&fixture);
    let (aged, input) = {
        let world = fixture.app.world();
        (
            world
                .get::<Structure>(facility)
                .unwrap()
                .ticks_since_maintained,
            world
                .get::<ProductionFacility>(facility)
                .unwrap()
                .input_amount,
        )
    };
    assert!(
        !fixture
            .app
            .world()
            .get::<Structure>(facility)
            .unwrap()
            .is_operational(),
        "the facility is suspended"
    );
    fixture.run(300);
    let world = fixture.app.world();
    assert_eq!(progress(&fixture), frozen, "it produces nothing");
    assert_eq!(
        world
            .get::<ProductionFacility>(facility)
            .unwrap()
            .input_amount,
        input,
        "it takes no minerals"
    );
    assert!(
        world
            .get::<HaulerAssignment>(hauler)
            .is_none_or(|job| job.sink != facility),
        "no Hauler is sent to it"
    );
    assert!(
        world
            .get::<Cargo>(hauler)
            .is_none_or(|cargo| cargo.amount == 0)
    );
    assert!(
        world
            .get::<Structure>(facility)
            .unwrap()
            .ticks_since_maintained
            >= aged + 300,
        "it ages"
    );

    // The swarm holds the cell again.
    let reach = common::spawn_filament(&mut fixture.app, fixture.swarm, nav_cell_center(REACH));
    fixture.reach = Some(reach);
    fixture.run(5);
    assert!(fixture.held(GROUND, false), "the cell is held again");
    let resumed = progress(&fixture);
    fixture.run(30);
    assert!(progress(&fixture) > resumed, "it produces again");
}

/// A swarm's Source Stockpile beside a deposit in `GROUND`, with the deposit
/// painted for Gather and a Worker at hand.
fn gathering_fixture(ground: Ground) -> (Fixture, Entity) {
    gathering_fixture_at(ground, common::cell_world_center(GROUND))
}

/// [`gathering_fixture`] with the deposit centred at `center`.
fn gathering_fixture_at(ground: Ground, center: Vec2) -> (Fixture, Entity) {
    let mut app = common::sim_app_with_gather();
    app.insert_resource(ClaimGrid::new(16, 16)).add_plugins((
        HeldGroundPlugin,
        MaintenancePlugin,
        PopulationDemandPlugin,
    ));
    configure_structure_lifecycle(&mut app);
    let mut fixture = Fixture::standing(app, ground);
    let deposit = common::spawn_deposit(
        &mut fixture.app,
        common::DepositFixture {
            world_pos: center,
            amount: 1_000,
            capacity: 1_000,
            radius: 32.0,
        },
    );
    common::spawn_owned_source(
        &mut fixture.app,
        fixture.swarm,
        center + Vec2::new(0.0, 180.0),
        0,
        1_000,
    );
    common::spawn_worker_at(&mut fixture.app, center + Vec2::new(0.0, -100.0));
    (fixture, deposit)
}

fn deposit_amount(fixture: &Fixture, deposit: Entity) -> u32 {
    fixture
        .app
        .world()
        .get::<ResourceDeposit>(deposit)
        .expect("the deposit stands")
        .amount
}

#[test]
fn workers_extract_from_a_deposit_only_in_a_cell_the_swarm_holds() {
    for ground in GROUNDS {
        let (mut fixture, deposit) = gathering_fixture(ground);

        fixture.run(600);

        let extracted = deposit_amount(&fixture, deposit) < 1_000;
        assert_eq!(extracted, ground != Ground::Unheld, "{ground:?}");
    }
}

#[test]
fn the_work_positions_of_a_deposit_in_an_unheld_cell_count_for_nothing() {
    for ground in GROUNDS {
        let (mut fixture, _) = gathering_fixture(ground);

        fixture.run(5);

        let economy = fixture
            .app
            .world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .expect("the swarm has an economy");
        assert_eq!(
            economy.income_headroom > 0.0,
            ground != Ground::Unheld,
            "{ground:?}"
        );
        assert_eq!(
            economy.gather_quota > 0,
            ground != Ground::Unheld,
            "{ground:?}"
        );
    }
}

#[test]
fn a_deposit_in_an_unheld_cell_is_not_gathered_for_the_held_cell_it_overlaps() {
    // The deposit stands in `EAST`, which nobody holds, but its circle reaches
    // into the held `GROUND`.
    let edge = common::cell_world_center(EAST) - Vec2::new(256.0 - 16.0, 0.0);
    let (mut fixture, deposit) = gathering_fixture_at(Ground::Live, edge);

    fixture.run(5);
    let economy = fixture
        .app
        .world()
        .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .expect("the swarm has an economy");
    assert_eq!(economy.gather_quota, 0, "no Worker is wanted there");
    assert!(economy.income_headroom <= 0.0);

    fixture.run(600);
    assert_eq!(deposit_amount(&fixture, deposit), 1_000);
    let assigned = {
        let world = fixture.app.world_mut();
        world
            .query::<&top_down_2d_rts_prototype_nano_swarm::nanobot::GatherAssignment>()
            .iter(world)
            .count()
    };
    assert_eq!(assigned, 0, "no Worker is sent to gather it");
}

#[test]
fn a_worker_stops_extracting_when_its_deposit_cell_is_lost() {
    let (mut fixture, deposit) = gathering_fixture(Ground::Live);
    fixture.run(600);
    let before = deposit_amount(&fixture, deposit);
    assert!(before < 1_000, "the Worker gathers on held ground");

    fixture.drop_ground();
    // One trip in flight may still deliver; no new one starts.
    fixture.run(300);
    let settled = deposit_amount(&fixture, deposit);
    fixture.run(600);

    assert_eq!(deposit_amount(&fixture, deposit), settled);
}

#[test]
fn a_production_facility_is_not_planned_across_a_held_and_an_unheld_cell() {
    for east_held in [false, true] {
        let mut fixture = Fixture::new(Ground::Live).with_production();
        // Rocks leave a strip along the east edge of `GROUND`, too narrow for a
        // facility, so that the only sites are in or across `EAST`.
        common::spawn_rock_rectangle(
            &mut fixture.app,
            Vec2::new(740.0, 256.0),
            Vec2::new(140.0, 256.0),
        );
        fixture.claim([EAST]);
        if east_held {
            fixture.hold_east();
        }
        common::spawn_worker_at(&mut fixture.app, nav_cell_center(IVec2::new(13, 6)));

        let planned = fixture.run_until_planned(PlannedKind::ProductionFacility, PLANNING_TICKS);

        assert_eq!(planned, east_held, "east held: {east_held}");
    }
}

/// The centre of a Production Facility footprint straddling `GROUND` and `EAST`.
const STRADDLING_CENTER: Vec3 = Vec3::new(972.0, 252.0, 0.0);

/// A Production Facility plan whose centre stands in `GROUND` and whose
/// footprint reaches into `EAST`.
fn spawn_straddling_plan(fixture: &mut Fixture) -> Entity {
    let kind = PlannedKind::ProductionFacility;
    let plan = common::spawn_planned_structure_of_kind_at_cell(&mut fixture.app, GROUND, kind);
    let footprint = kind.footprint_transform(STRADDLING_CENTER);
    let Obstacle::Rectangle { center, half } = Obstacle::structure(&footprint) else {
        unreachable!("a facility footprint is a rectangle");
    };
    let cells = footprint_claim_cells(center, half).collect::<Vec<_>>();
    assert!(
        cells.contains(&GROUND) && cells.contains(&EAST),
        "the plan straddles two cells: {cells:?}"
    );
    let mut entity = fixture.app.world_mut().entity_mut(plan);
    entity.insert((OwnerSwarm(fixture.swarm), footprint));
    plan
}

#[test]
fn a_plan_across_two_cells_is_cancelled_when_the_second_cell_stops_being_held() {
    let mut fixture = Fixture::new(Ground::Live);
    fixture.claim([EAST]);
    let tail = fixture.hold_east();
    let plan = spawn_straddling_plan(&mut fixture);
    fixture.run(5);
    assert!(
        fixture.app.world().get::<PlannedStructure>(plan).is_some(),
        "both cells are held"
    );

    fixture.app.world_mut().despawn(tail);
    fixture.app.update();
    assert!(
        fixture.held(GROUND, false),
        "the cell of its centre stays held"
    );
    assert_eq!(
        fixture.app.world().resource::<HeldGround>().cell(EAST),
        None
    );
    fixture.run(5);

    assert!(
        fixture.app.world().get_entity(plan).is_err(),
        "a cell under the footprint is no longer held"
    );
}

/// A completed Production Facility whose footprint straddles `GROUND` and `EAST`.
fn spawn_straddling_facility(fixture: &mut Fixture) -> Entity {
    let footprint = PlannedKind::ProductionFacility.footprint_transform(STRADDLING_CENTER);
    let Obstacle::Rectangle { center, half } = Obstacle::structure(&footprint) else {
        unreachable!("a facility footprint is a rectangle");
    };
    let cells = footprint_claim_cells(center, half).collect::<Vec<_>>();
    assert!(
        cells.contains(&GROUND) && cells.contains(&EAST),
        "the facility footprint straddles two cells: {cells:?}"
    );
    let facility = common::spawn_facility_at(
        &mut fixture.app,
        fixture.swarm,
        STRADDLING_CENTER.truncate(),
    );
    fixture
        .app
        .world_mut()
        .entity_mut(facility)
        .insert(footprint);
    fixture.app.update();
    facility
}

#[test]
fn a_straddling_facility_is_maintained_only_while_every_cell_under_it_is_held() {
    for east_held in [false, true] {
        let mut fixture = Fixture::new(Ground::Live);
        fixture.claim([EAST]);
        if east_held {
            fixture.hold_east();
        }
        let facility = spawn_straddling_facility(&mut fixture);
        let maintenance = Tuning::default().maintenance;
        fixture
            .app
            .world_mut()
            .get_mut::<Structure>(facility)
            .expect("the facility has a condition")
            .ticks_since_maintained = maintenance.needs_threshold;
        let workers = (0..3)
            .map(|row| {
                common::spawn_worker_at(
                    &mut fixture.app,
                    common::cell_world_center(GROUND) + Vec2::new(-100.0, row as f32 * 60.0),
                )
            })
            .collect::<Vec<_>>();

        let mut attended = false;
        for _ in 0..180 {
            fixture.app.update();
            attended |= workers
                .iter()
                .any(|&worker| maintained(&fixture.app, worker, facility));
        }

        assert_eq!(attended, east_held, "east held: {east_held}");
        if east_held {
            let condition = fixture.app.world().get::<Structure>(facility).unwrap();
            assert!(
                condition.ticks_since_maintained < maintenance.needs_threshold,
                "a served facility keeps its Maintenance age down"
            );
        } else {
            let condition = fixture.app.world().get::<Structure>(facility).unwrap();
            assert!(!condition.is_operational(), "the facility is suspended");
            assert!(
                condition.ticks_since_maintained >= maintenance.needs_threshold + 180,
                "no Worker maintains a structure whose footprint leaves held ground"
            );
            {
                let mut condition = fixture
                    .app
                    .world_mut()
                    .get_mut::<Structure>(facility)
                    .unwrap();
                condition.ticks_since_maintained = maintenance.buffer_ticks;
                condition.health = 3;
            }
            fixture.run(maintenance.degradation_interval_ticks);
            let condition = fixture.app.world().get::<Structure>(facility).unwrap();
            assert!(condition.health < 3, "the unmaintained facility decays");
            fixture.run(maintenance.degradation_interval_ticks * 3);
            assert!(
                fixture.app.world().get_entity(facility).is_err(),
                "the unmaintained facility collapses"
            );
        }
    }
}

/// A Worker on its way to a stale Source Stockpile, or at its work.
fn maintenance_fixture() -> (Fixture, Entity, Entity) {
    let mut fixture = Fixture::new(Ground::Live);
    let structure = spawn_completed(&mut fixture, PlannedKind::SourceStockpile);
    fixture
        .app
        .world_mut()
        .get_mut::<Structure>(structure)
        .expect("the structure has a condition")
        .ticks_since_maintained = Tuning::default().maintenance.needs_threshold;
    let worker = common::spawn_worker_at(
        &mut fixture.app,
        common::cell_world_center(GROUND) + Vec2::new(200.0, 200.0),
    );
    (fixture, structure, worker)
}

#[test]
fn a_maintenance_visit_ends_when_the_ground_is_lost_on_the_way_or_at_work() {
    for working in [false, true] {
        let (mut fixture, structure, worker) = maintenance_fixture();
        let reached = (0..600).any(|_| {
            fixture.app.update();
            let world = fixture.app.world();
            if working {
                world.get::<MaintenanceProgress>(worker).is_some()
            } else {
                world.get::<MaintenanceAssignment>(worker).is_some()
                    && world.get::<MaintenanceProgress>(worker).is_none()
            }
        });
        assert!(reached, "working: {working}");

        // The ground published at the end of the tick that removed it reaches
        // the visit on the next.
        fixture.drop_ground();
        let age = |fixture: &Fixture| {
            fixture
                .app
                .world()
                .get::<Structure>(structure)
                .unwrap()
                .ticks_since_maintained
        };
        let before = age(&fixture);
        fixture.run(1);

        let world = fixture.app.world();
        assert!(
            world.get::<MaintenanceAssignment>(worker).is_none()
                && world.get::<MaintenanceProgress>(worker).is_none(),
            "the visit ends (working: {working})"
        );
        assert_eq!(
            age(&fixture),
            before + 1,
            "the visit does not reset the age (working: {working})"
        );
        fixture.run(10);
        assert_eq!(age(&fixture), before + 11, "no later visit starts");
    }
}

#[test]
fn a_loaded_extracting_worker_stops_when_its_deposit_cell_stops_being_held() {
    let (mut fixture, deposit) = gathering_fixture(Ground::Live);
    let loaded = (0..600).find_map(|_| {
        fixture.app.update();
        let world = fixture.app.world_mut();
        let extracting = world
            .query_filtered::<Entity, With<ExtractProgress>>()
            .iter(world)
            .next();
        extracting.filter(|&worker| {
            world
                .get::<Cargo>(worker)
                .is_some_and(|cargo| cargo.amount > 0)
        })
    });
    let worker = loaded.expect("a Worker extracts a mineral and keeps extracting");

    fixture.drop_ground();
    fixture.run(1);

    let world = fixture.app.world();
    assert!(
        world.get::<ExtractProgress>(worker).is_none(),
        "the loaded Worker stops extracting"
    );
    let cargo = world
        .get::<Cargo>(worker)
        .expect("the Worker keeps its cargo");
    assert!(cargo.amount > 0);
    // The Source Stockpile on the lost cell is suspended too, so the load has
    // no destination to claim.
    assert!(
        world
            .get::<LogisticsReservation>(worker)
            .is_none_or(|reservation| reservation.source_remaining == 0),
        "the Worker claims no more minerals from the deposit"
    );
    let stock = deposit_amount(&fixture, deposit);
    fixture.run(Tuning::default().logistics.material_work_ticks * 2 + 10);
    assert_eq!(
        deposit_amount(&fixture, deposit),
        stock,
        "the unheld deposit loses no more minerals"
    );
}

#[test]
fn a_worker_extracting_stops_when_its_deposit_cell_stops_being_held() {
    let (mut fixture, deposit) = gathering_fixture(Ground::Live);
    let extracting = (0..600).find_map(|_| {
        fixture.app.update();
        let world = fixture.app.world_mut();
        world
            .query_filtered::<Entity, With<ExtractProgress>>()
            .iter(world)
            .next()
    });
    let worker = extracting.expect("a Worker starts extracting on held ground");

    fixture.drop_ground();
    fixture.run(2);

    assert!(
        fixture.app.world().get::<ExtractProgress>(worker).is_none(),
        "the Worker stops extracting"
    );
    let stock = deposit_amount(&fixture, deposit);
    fixture.run(60);
    assert_eq!(deposit_amount(&fixture, deposit), stock);
}
