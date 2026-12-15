//! Planned Production Facility behavior: recovery and expansion under saturation.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::battle_statistics::BattleCounters;
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Cargo, FundedProduction, GatherPlugin, HaulPlugin, HaulerAssignment, InteractionRegion,
        LogisticsReservation, Nanobot, OwnerSwarm, PlannedKind, PlannedStructure,
        ProductionFacility, SwarmId, SwarmMember, completed_visual_color, planned_visual_color,
    },
    resources::{ResourceKind, Stockpile, StockpileRole},
    terrain::RockFormation,
};

#[path = "../common/mod.rs"]
mod common;

fn paint(app: &mut App, cell: IVec2, kind: IntentKind) {
    assert!(
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(cell, kind, SwarmId::PLAYER)
    );
}

fn production_plans(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    world
        .query::<(Entity, &PlannedStructure)>()
        .iter(world)
        .filter_map(|(entity, planned)| {
            (planned.kind == PlannedKind::ProductionFacility).then_some(entity)
        })
        .collect()
}

#[test]
fn zero_facilities_recovers_one_owned_plan_after_the_recovery_delay() {
    let mut app = common::sim_app_with_production_planned();
    let (_, shipped) = top_down_2d_rts_prototype_nano_swarm::tuning::TuningStore::load(
        top_down_2d_rts_prototype_nano_swarm::tuning::TuningStore::default_path(),
    )
    .unwrap();
    app.insert_resource(shipped);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    paint(&mut app, IVec2::ZERO, IntentKind::Build);
    paint(&mut app, IVec2::X, IntentKind::Build);
    // A claim asks for Defenders.
    paint(&mut app, IVec2::ZERO, IntentKind::Defend);

    for _ in 0..Tuning::default().production.pressure_ticks - 1 {
        app.update();
    }
    assert!(production_plans(&mut app).is_empty());

    for _ in 0..101 {
        app.update();
        if !production_plans(&mut app).is_empty() {
            break;
        }
    }
    let plans = production_plans(&mut app);
    assert_eq!(plans.len(), 1, "pending capacity prevents duplicate plans");
    let plan = app.world().entity(plans[0]);
    assert_eq!(
        plan.get::<PlannedStructure>().unwrap().minerals_needed(),
        60
    );
    assert_eq!(plan.get::<OwnerSwarm>().map(|owner| owner.0), Some(swarm));
    assert_eq!(
        plan.get::<Sprite>().expect("planned visual").color,
        planned_visual_color(),
    );
    assert!(plan.get::<ProductionFacility>().is_none());
}

#[test]
fn demand_without_an_owned_build_zone_creates_no_facility_plan() {
    let mut app = common::sim_app_with_production_planned();
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint(&mut app, IVec2::ZERO, IntentKind::Gather);
    common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: common::cell_world_center(IVec2::ZERO),
            amount: 100,
            capacity: 100,
            radius: 32.0,
        },
    );

    for _ in 0..Tuning::default().production.pressure_ticks + 100 {
        app.update();
    }
    assert!(production_plans(&mut app).is_empty());
}

#[test]
fn worker_promotes_an_owned_plan_to_an_idle_unfunded_facility() {
    let mut app = common::sim_app_with_production_planned();
    app.init_resource::<BattleCounters>();
    let cell = IVec2::ZERO;
    let plan = common::spawn_planned_production_facility_at_cell(&mut app, cell);
    let owner = app.world().get::<OwnerSwarm>(plan).copied().unwrap();
    let center = common::cell_world_center(cell);
    common::spawn_worker_at(&mut app, center + Vec2::X * 72.0);

    for _ in 0..Tuning::default().construction.work_ticks + 250 {
        app.update();
        if app.world().get::<PlannedStructure>(plan).is_none() {
            break;
        }
    }

    let entity = app.world().entity(plan);
    assert!(entity.get::<PlannedStructure>().is_none());
    assert_eq!(
        entity.get::<OwnerSwarm>().map(|owner| owner.0),
        Some(owner.0)
    );
    let facility = entity
        .get::<ProductionFacility>()
        .expect("completed plan becomes a facility");
    assert_eq!(facility.current_target, None);
    assert_eq!(facility.input_amount, 0);
    assert_eq!(
        entity.get::<Sprite>().expect("completed visual").color,
        completed_visual_color(),
    );
    assert_eq!(
        app.world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .structures_built,
        1
    );
}

const CYCLE_TICKS: u32 = 90;
const CYCLE_COST: u32 = 2;
const WINDOW_TICKS: u32 = 20 * top_down_2d_rts_prototype_nano_swarm::SIMULATION_HZ as u32;
const BUILD_CELL: IVec2 = IVec2::X;

struct Expansion {
    app: App,
    owner: Entity,
    facility: Entity,
    funding: u32,
    source: Entity,
    hauler: Entity,
    worker: Entity,
}

impl Expansion {
    fn new(funding: u32) -> Self {
        let mut app = common::sim_app_with_production_planned();
        app.add_plugins((GatherPlugin, HaulPlugin));
        app.init_resource::<BattleCounters>();
        app.insert_resource(IntentGrid::new(12, 12));
        {
            let mut tuning = app.world_mut().resource_mut::<Tuning>();
            tuning.production.cost_per_bot = CYCLE_COST;
            tuning.production.defender_cost = CYCLE_COST;
            tuning.production.ticks_per_bot = CYCLE_TICKS;
            tuning.production.defender_ticks = CYCLE_TICKS;
            tuning.logistics.worker_carry_capacity = 100;
            tuning.logistics.hauler_carry_capacity = 100;
            tuning.logistics.hauler_transfer_per_pulse = 100;
            tuning.logistics.material_work_ticks = 200;
            tuning.charge.drain_per_tick = 0.0;
            // Four back-to-back starts saturate a facility.
            tuning.production.saturation_seconds = 4.5;
        }
        let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        // The hopper fills when the test starts production.
        let facility = common::spawn_facility_at(&mut app, owner, Vec2::new(-396.0, 252.0));
        {
            let mut state = app
                .world_mut()
                .get_mut::<ProductionFacility>(facility)
                .unwrap();
            state.input_capacity = funding;
            state.input_amount = 0;
        }
        let source = common::spawn_owned_source(&mut app, owner, Vec2::new(396.0, 252.0), 0, 100);
        let hauler = common::spawn_hauler_at(&mut app, Vec2::new(300.0, 252.0));
        // A live builder leaves room for every proposed facility to be physically built.
        let worker = common::spawn_worker_at(&mut app, Vec2::new(612.0, 252.0));
        Self {
            app,
            owner,
            facility,
            funding,
            source,
            hauler,
            worker,
        }
    }

    fn start(&mut self) {
        self.set_funding(self.facility, self.funding);
    }

    fn advance(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.app.update();
        }
    }

    fn dropoff(&mut self, source: Entity, amount: u32) {
        let transform = *self.app.world().get::<Transform>(source).unwrap();
        let center = transform.translation.truncate();
        let deposit = common::spawn_deposit(
            &mut self.app,
            common::DepositFixture {
                world_pos: center - 144.0 * Vec2::Y,
                amount: 1000,
                capacity: 1000,
                radius: 32.0,
            },
        );
        let work_position =
            InteractionRegion::structure(&transform).approach(center + Vec2::Y * 100.0);
        let owner = self.app.world().get::<OwnerSwarm>(source).unwrap().0;
        let swarm = *self.app.world().get::<SwarmId>(owner).unwrap();
        let worker = common::spawn_worker_at(&mut self.app, work_position);
        self.app
            .world_mut()
            .entity_mut(worker)
            .insert(SwarmMember(swarm));
        let existing = self.app.world().get::<Stockpile>(source).unwrap().amount;
        common::prepare_mineral_dropoff(&mut self.app, worker, deposit, source, amount);
        self.advance(1);
        assert_eq!(
            self.app.world().get::<Stockpile>(source).unwrap().amount,
            existing + amount
        );
        assert!(self.app.world().get::<Cargo>(worker).is_none());
        self.app.world_mut().despawn(deposit);
    }

    fn demand(&mut self) {
        paint(&mut self.app, BUILD_CELL, IntentKind::Build);
        self.free_work_positions(SwarmId::PLAYER);
        self.paint_defend(SwarmId::PLAYER, -2..=0);
        self.start();
    }

    fn free_work_positions(&mut self, swarm: SwarmId) {
        let cell = if swarm.is_player() {
            let grid = self.app.world().resource::<IntentGrid>();
            if grid.width() == 4 {
                IVec2::new(-2, -2)
            } else {
                IVec2::new(5, 0)
            }
        } else {
            IVec2::new(5, 5)
        };
        if !self
            .app
            .world_mut()
            .resource_mut::<IntentGrid>()
            .paint(cell, IntentKind::Gather, swarm)
        {
            return;
        }
        // The synthetic drop-offs provide the measured supply; a distant
        // deposit leaves room to expand without subsidizing those Sources.
        common::spawn_deposit(
            &mut self.app,
            common::DepositFixture {
                world_pos: common::cell_world_center(cell),
                amount: 1_000,
                capacity: 1_000,
                radius: 32.0,
            },
        );
    }

    fn paint_defend(&mut self, swarm: SwarmId, rows: std::ops::RangeInclusive<i32>) {
        for x in -4..=4 {
            for y in rows.clone() {
                self.app.world_mut().resource_mut::<IntentGrid>().paint(
                    IVec2::new(x, y),
                    IntentKind::Defend,
                    swarm,
                );
            }
        }
    }

    fn set_funding(&mut self, facility: Entity, funding: u32) {
        let mut state = self
            .app
            .world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap();
        state.input_amount = funding;
    }

    fn observe_supply(&mut self, amount: u32) {
        self.advance(WINDOW_TICKS - 1);
        self.dropoff(self.source, amount);
    }

    fn births(&self) -> u64 {
        self.app
            .world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .births
    }

    fn add_facility(&mut self, position: Vec2, funding: u32) -> Entity {
        let facility = common::spawn_facility_at(&mut self.app, self.owner, position);
        self.set_funding(facility, funding);
        facility
    }

    fn add_source(&mut self, position: Vec2, owner: Entity) -> Entity {
        common::spawn_owned_source(&mut self.app, owner, position, 0, 100)
    }

    fn empty_source(&mut self, source: Entity) {
        self.app
            .world_mut()
            .get_mut::<Stockpile>(source)
            .unwrap()
            .amount = 0;
    }

    fn place_one(&mut self, owner: Entity) -> Entity {
        for _ in 0..150 {
            self.advance(1);
            let plans = production_plans(&mut self.app);
            if let Some(&plan) = plans
                .iter()
                .find(|&&plan| self.app.world().get::<OwnerSwarm>(plan).unwrap().0 == owner)
            {
                assert_eq!(
                    plans
                        .iter()
                        .filter(
                            |&&plan| self.app.world().get::<OwnerSwarm>(plan).unwrap().0 == owner
                        )
                        .count(),
                    1
                );
                return plan;
            }
        }
        let world = self.app.world_mut();
        let facilities = world
            .query::<(&ProductionFacility, &OwnerSwarm)>()
            .iter(world)
            .filter(|(_, facility_owner)| facility_owner.0 == owner)
            .map(|(facility, _)| facility.clone())
            .collect::<Vec<_>>();
        panic!("the funded facilities and supply did not authorize expansion: {facilities:?}");
    }

    fn put(&mut self, cell: IVec2, kind: IntentKind, swarm: SwarmId, painted: bool) {
        let mut grid = self.app.world_mut().resource_mut::<IntentGrid>();
        assert!(if painted {
            grid.paint(cell, kind, swarm)
        } else {
            grid.erase(cell, kind, swarm)
        });
    }

    fn assert_no_plan(&mut self) {
        assert!(production_plans(&mut self.app).is_empty());
    }

    fn set_cycle_ticks(&mut self, ticks: u32) {
        let mut tuning = self.app.world_mut().resource_mut::<Tuning>();
        tuning.production.ticks_per_bot = ticks;
        tuning.production.defender_ticks = ticks;
    }

    fn move_to(&mut self, entity: Entity, position: Vec2) {
        self.app
            .world_mut()
            .get_mut::<Transform>(entity)
            .unwrap()
            .translation = position.extend(0.0);
    }

    fn facility(&self) -> &ProductionFacility {
        self.app
            .world()
            .get::<ProductionFacility>(self.facility)
            .unwrap()
    }
}

#[test]
fn one_funded_cycle_followed_by_starvation_cannot_expand() {
    let mut game = Expansion::new(CYCLE_COST);
    game.advance(WINDOW_TICKS - 1);
    game.dropoff(game.source, 80);
    game.demand();

    game.advance(1);
    assert!(game.facility().current_target.is_some());
    assert_eq!(game.facility().input_amount, 0);
    game.advance(CYCLE_TICKS / 2 + 30);
    assert!(
        production_plans(&mut game.app).is_empty(),
        "one long funded cycle cannot authorize expansion",
    );

    game.advance(CYCLE_TICKS);
    assert!(game.facility().current_target.is_none());
    assert_eq!(game.facility().input_amount, 0);
    assert!(production_plans(&mut game.app).is_empty());
}

#[test]
fn staggered_facilities_qualify_only_after_both_fund_the_fourth_start() {
    let mut game = Expansion::new(100);
    let second = game.add_facility(Vec2::new(-684.0, 252.0), 0);
    game.observe_supply(100);
    game.demand();
    game.advance(13);
    assert_eq!(game.facility().progress, 13);
    game.set_funding(second, 80);
    game.advance(3 * CYCLE_TICKS);
    assert_eq!(game.births(), 6);
    assert!(
        game.app
            .world()
            .get::<ProductionFacility>(second)
            .unwrap()
            .current_target
            .is_none()
    );
    game.assert_no_plan();

    let plan = game.place_one(game.owner);
    let second = game.app.world().get::<ProductionFacility>(second).unwrap();
    assert!(second.current_target.is_some());
    assert_eq!(second.input_amount, 80 - 4 * CYCLE_COST);
    assert_eq!(
        game.app.world().get::<PlannedStructure>(plan).unwrap().cell,
        BUILD_CELL
    );
}

#[test]
fn one_facility_missing_its_fourth_start_defers_the_swarm() {
    let mut game = Expansion::new(100);
    let second = game.add_facility(Vec2::new(-684.0, 252.0), 3 * CYCLE_COST);
    game.observe_supply(100);
    game.demand();
    game.advance(3 * CYCLE_TICKS);
    assert_eq!(game.births(), 6);
    game.advance(7);
    assert!(game.facility().current_target.is_some());
    let second = game.app.world().get::<ProductionFacility>(second).unwrap();
    assert_eq!(second.input_amount, 0);
    assert!(second.current_target.is_none());
    game.assert_no_plan();
}

#[test]
fn an_exit_block_restarts_the_funded_streak() {
    let mut game = Expansion::new(100);
    game.observe_supply(80);
    game.demand();
    game.advance(3 * CYCLE_TICKS - 1);
    assert_eq!(game.births(), 2);
    let center = game
        .app
        .world()
        .get::<Transform>(game.facility)
        .unwrap()
        .translation;
    let mut blockers = Vec::new();
    for y in -1..=1 {
        for x in -1..=1 {
            if (x, y) != (0, 0) {
                let position = center + Vec3::new(x as f32, y as f32, 0.0) * 72.0;
                blockers.push(
                    game.app
                        .world_mut()
                        .spawn((Nanobot {}, Transform::from_translation(position)))
                        .id(),
                );
            }
        }
    }
    game.advance(5);
    assert_eq!(game.births(), 2, "the third funded output is retained");
    assert!(game.facility().finished_at.is_some());
    game.assert_no_plan();
    for blocker in blockers {
        game.app.world_mut().despawn(blocker);
    }
    game.advance(1);
    assert_eq!(game.births(), 3);
    game.advance(3 * CYCLE_TICKS);
    assert_eq!(game.births(), 6);
    game.assert_no_plan();

    game.place_one(game.owner);
    assert!(game.facility().current_target.is_some());
}

#[test]
fn covered_demand_breaks_saturation_even_with_minerals() {
    let mut game = Expansion::new(100);
    game.observe_supply(80);
    // A claim asks for one Defender.
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_size = 1;
    paint(&mut game.app, BUILD_CELL, IntentKind::Build);
    paint(&mut game.app, BUILD_CELL, IntentKind::Defend);
    game.start();
    game.advance(3 * CYCLE_TICKS + 10);
    assert_eq!(game.births(), 1);
    assert_eq!(game.facility().current_target, None);
    assert!(game.facility().input_amount > 0);
    game.assert_no_plan();
}

#[test]
fn saturated_production_with_supply_still_needs_free_work_positions_to_expand() {
    let mut game = Expansion::new(100);
    game.observe_supply(80);
    paint(&mut game.app, BUILD_CELL, IntentKind::Build);
    game.paint_defend(SwarmId::PLAYER, -2..=0);
    game.start();
    game.advance(4 * CYCLE_TICKS + 100);
    assert!(game.births() >= 4);
    game.assert_no_plan();
}

#[test]
fn expansion_requires_a_complete_window_even_after_the_fourth_start() {
    let mut game = Expansion::new(100);
    let cycle_ticks = 300;
    game.set_cycle_ticks(cycle_ticks);
    game.demand();
    game.advance(3 * cycle_ticks + 6);
    assert!(game.facility().current_target.is_some());
    game.dropoff(game.source, 80);
    game.advance(WINDOW_TICKS - 3 * cycle_ticks - 8);
    game.assert_no_plan();

    game.place_one(game.owner);
}

#[test]
fn worker_dropoffs_expire_after_the_window() {
    let mut game = Expansion::new(100);
    game.dropoff(game.source, 80);
    game.advance(WINDOW_TICKS);
    game.demand();
    game.advance(3 * CYCLE_TICKS + 30);
    assert!(game.births() >= 3);
    assert!(game.facility().current_target.is_some());
    game.assert_no_plan();
}

#[test]
fn existing_facilities_take_their_full_share_of_replenishment() {
    let mut game = Expansion::new(100);
    let second = game.add_facility(Vec2::new(-684.0, 252.0), 0);
    game.observe_supply(70);
    game.demand();
    game.set_funding(second, 80);
    game.advance(3 * CYCLE_TICKS + 20);
    assert_eq!(game.births(), 6);
    game.assert_no_plan();
}

#[test]
fn defender_charge_upkeep_takes_its_share_of_replenishment() {
    let mut game = Expansion::new(100);
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .charge
        .drain_per_tick = 0.03;
    let cell = IVec2::new(0, -1);
    let charger = common::spawn_charger(
        &mut game.app,
        common::ChargerFixture {
            cell,
            ticks_since_maintained: 0,
        },
    );
    game.app
        .world_mut()
        .entity_mut(charger)
        .insert(OwnerSwarm(game.owner));
    let defender = common::spawn_defender_at(&mut game.app, Vec2::new(500.0, -160.0));
    // Keep the Swarm out of demand until a full window has been observed.
    game.observe_supply(80);
    game.demand();
    game.advance(3 * CYCLE_TICKS + 25);
    assert_eq!(game.births(), 3);
    assert!(game.app.world().get_entity(defender).is_ok());
    game.assert_no_plan();
}

#[test]
fn a_busy_hauler_still_counts_toward_expansion() {
    let mut game = Expansion::new(100);
    let far_pickup = game.add_source(Vec2::new(-2280.0, 1536.0), game.owner);
    game.app
        .world_mut()
        .get_mut::<Stockpile>(far_pickup)
        .unwrap()
        .amount = 100;
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .bot_speed = 0.05;
    game.app.world_mut().entity_mut(game.hauler).insert((
        HaulerAssignment {
            source: far_pickup,
            sink: game.facility,
            pickup_role: StockpileRole::Source,
        },
        LogisticsReservation::new(far_pickup, game.facility, ResourceKind::Minerals, 30),
    ));
    game.observe_supply(80);
    game.demand();
    game.advance(3 * CYCLE_TICKS);
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .bot_speed = 5.0;
    game.advance(20);
    assert_eq!(game.births(), 3);
    assert!(
        game.app
            .world()
            .get::<HaulerAssignment>(game.hauler)
            .is_some()
    );
    // The Haul Quota adds Haulers once the new facility raises Spending
    // Capacity, so Haulers busy now do not hold expansion back.
    game.place_one(game.owner);
}

#[test]
fn adequate_supply_elsewhere_cannot_replace_site_reachable_spare_replenishment() {
    let mut game = Expansion::new(100);
    game.set_cycle_ticks(120);
    game.app.insert_resource(IntentGrid::new(12, 2));
    game.app
        .world_mut()
        .get_mut::<Transform>(game.facility)
        .unwrap()
        .translation
        .x = 108.0;
    game.app.world_mut().spawn((
        RockFormation::Rectangle {
            half: Vec2::new(18.0, 512.0),
        },
        Transform::from_xyz(0.0, 0.0, 0.0),
    ));
    let disconnected = game.add_source(Vec2::new(-396.0, 252.0), game.owner);
    game.observe_supply(20);
    game.dropoff(disconnected, 60);
    game.demand();
    game.advance(3 * 120 + 20);
    assert_eq!(game.births(), 3);
    game.assert_no_plan();

    game.app.insert_resource(
        top_down_2d_rts_prototype_nano_swarm::navigation_runtime::NavigationBudget(98_304),
    );
    game.dropoff(game.source, 20);
    game.place_one(game.owner);
}

#[test]
fn a_long_haul_needs_both_travel_legs_and_the_search_tries_other_sites() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::find_build_zone_placement;

    let mut game = Expansion::new(100);
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .hauler_carry_capacity = 20;
    let far = IVec2::new(4, 0);
    let first = find_build_zone_placement(
        &[far, BUILD_CELL],
        &[],
        PlannedKind::ProductionFacility.footprint_half_extent(),
        27,
    )
    .unwrap();
    assert_eq!(
        first.0, far,
        "the more distant site must be considered first"
    );
    game.observe_supply(80);
    game.empty_source(game.source);
    game.put(far, IntentKind::Build, SwarmId::PLAYER, true);
    game.free_work_positions(SwarmId::PLAYER);
    game.paint_defend(SwarmId::PLAYER, -2..=0);
    game.start();
    game.advance(3 * CYCLE_TICKS + 30);
    assert_eq!(game.births(), 3);
    game.assert_no_plan();

    game.put(BUILD_CELL, IntentKind::Build, SwarmId::PLAYER, true);
    let plan = game.place_one(game.owner);
    assert_eq!(
        game.app.world().get::<PlannedStructure>(plan).unwrap().cell,
        BUILD_CELL
    );
}

#[test]
fn separate_sources_and_haulers_share_one_exact_mineral_budget() {
    for haulers in [1, 2] {
        let mut game = Expansion::new(100);
        game.set_cycle_ticks(120);
        {
            let mut tuning = game.app.world_mut().resource_mut::<Tuning>();
            tuning.logistics.hauler_carry_capacity = 10;
            tuning.logistics.material_work_ticks = 400;
        }
        if haulers == 2 {
            common::spawn_hauler_at(&mut game.app, Vec2::new(500.0, 120.0));
        }
        let north = game.add_source(Vec2::new(396.0, 396.0), game.owner);
        let south = game.add_source(Vec2::new(396.0, 108.0), game.owner);
        game.observe_supply(18);
        game.empty_source(game.source);
        game.dropoff(north, 11);
        game.empty_source(north);
        game.dropoff(south, 11);
        game.empty_source(south);
        game.demand();
        game.advance(3 * 120 + 20);
        if haulers == 1 {
            game.assert_no_plan();
        } else {
            let plan = game.place_one(game.owner);
            assert_eq!(
                game.app.world().get::<PlannedStructure>(plan).unwrap().cell,
                BUILD_CELL
            );
        }
    }
}

#[test]
fn expansion_requires_the_current_tuned_mineral_rate() {
    let mut game = Expansion::new(100);
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .production
        .defender_cost *= 2;
    game.observe_supply(80);
    game.demand();
    game.advance(3 * CYCLE_TICKS + 20);
    assert_eq!(game.births(), 3);
    assert!(game.facility().current_target.is_some());
    game.assert_no_plan();
}

#[test]
fn a_small_hopper_limits_the_rate_of_hauler_unloading() {
    let mut game = Expansion::new(100);
    game.move_to(game.source, Vec2::new(36.0, 252.0));
    {
        let mut tuning = game.app.world_mut().resource_mut::<Tuning>();
        tuning.production.cost_per_bot = 10;
        tuning.production.defender_cost = 10;
        tuning.production.ticks_per_bot = 120;
        tuning.production.defender_ticks = 120;
        tuning.production.input_capacity = 10;
    }
    game.app
        .world_mut()
        .get_mut::<Stockpile>(game.source)
        .unwrap()
        .capacity = 220;
    game.observe_supply(100);
    game.dropoff(game.source, 100);
    game.dropoff(game.source, 20);
    game.empty_source(game.source);
    game.demand();
    game.advance(3 * 120 + 30);
    assert_eq!(game.births(), 3);
    assert!(game.facility().current_target.is_some());
    game.assert_no_plan();

    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .material_work_ticks = 60;
    game.advance(150);
    assert!(
        production_plans(&mut game.app).is_empty(),
        "the nine production starts needed to make room outlast the transfer pulses"
    );

    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .production
        .input_capacity = 100;
    game.place_one(game.owner);
}

#[test]
fn a_candidate_cannot_count_a_hauler_cut_off_by_the_completed_footprint() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::find_build_zone_placement, navigation_runtime::NavigationBudget,
    };

    let mut game = Expansion::new(100);
    game.app.insert_resource(IntentGrid::new(4, 4));
    game.app.insert_resource(NavigationBudget(98_304));
    let (_, first) = find_build_zone_placement(
        &[BUILD_CELL],
        &[],
        PlannedKind::ProductionFacility.footprint_half_extent(),
        27,
    )
    .unwrap();
    let map_edge = 4.0 * top_down_2d_rts_prototype_nano_swarm::ZONE_BLOCK_SIZE;
    // The first footprint leaves two 32-unit openings, too narrow for a Hauler.
    for (low, high) in [(-map_edge, first.x - 140.0), (first.x + 140.0, map_edge)] {
        game.app.world_mut().spawn((
            RockFormation::Rectangle {
                half: Vec2::new((high - low) * 0.5, 48.0),
            },
            Transform::from_xyz((low + high) * 0.5, first.y, 0.0),
        ));
    }
    game.move_to(game.facility, first + Vec2::new(-350.0, -335.0));
    game.move_to(game.source, first - Vec2::Y * 315.0);
    game.move_to(game.worker, first + Vec2::new(-160.0, -220.0));
    game.move_to(game.hauler, first + Vec2::Y * 270.0);
    game.observe_supply(80);
    game.empty_source(game.source);
    game.demand();
    game.advance(3 * CYCLE_TICKS + 150);
    game.assert_no_plan();

    game.move_to(game.hauler, first + Vec2::new(100.0, -270.0));
    let plan = game.place_one(game.owner);
    let site = game
        .app
        .world()
        .get::<Transform>(plan)
        .unwrap()
        .translation
        .truncate();
    assert_eq!(site, first, "the same site qualifies with pickup access");
}

#[test]
fn a_shorter_approach_can_make_the_first_footprint_viable() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::find_build_zone_placement, navigation_runtime::NavigationBudget,
    };

    let mut game = Expansion::new(100);
    game.app.insert_resource(NavigationBudget(98_304));
    let (_, first) = find_build_zone_placement(
        &[BUILD_CELL],
        &[],
        PlannedKind::ProductionFacility.footprint_half_extent(),
        27,
    )
    .unwrap();
    {
        let mut tuning = game.app.world_mut().resource_mut::<Tuning>();
        tuning.logistics.hauler_carry_capacity = 10;
        tuning.logistics.material_work_ticks = 20;
        tuning.logistics.bot_speed = 2.15;
    }
    game.move_to(game.source, first - Vec2::X * 620.0);
    game.move_to(game.hauler, first - Vec2::X * 520.0);
    // The preferred approach must detour around the rock. An approach toward
    // the end of the same face can travel directly and meet the rate.
    game.app.world_mut().spawn((
        RockFormation::Rectangle {
            half: Vec2::new(10.0, 48.0),
        },
        Transform::from_translation((first - Vec2::X * 230.0).extend(0.0)),
    ));
    game.observe_supply(80);
    game.empty_source(game.source);
    game.demand();
    game.advance(3 * CYCLE_TICKS);
    let plan = game.place_one(game.owner);
    let site = game
        .app
        .world()
        .get::<Transform>(plan)
        .unwrap()
        .translation
        .truncate();
    assert_eq!(site, first);
}

#[test]
fn swarms_need_their_own_supply_and_each_hold_one_commitment() {
    let mut game = Expansion::new(100);
    let enemy = SwarmId(2);
    let enemy_owner = common::spawn_swarm_at(&mut game.app, Vec2::new(-1000.0, 900.0));
    game.app.world_mut().entity_mut(enemy_owner).insert(enemy);
    common::spawn_facility_at(&mut game.app, enemy_owner, Vec2::new(-1260.0, 900.0));
    let enemy_source = game.add_source(Vec2::new(-900.0, 900.0), enemy_owner);
    let hauler = common::spawn_hauler_at(&mut game.app, Vec2::new(-900.0, 780.0));
    let worker = common::spawn_worker_at(&mut game.app, Vec2::new(-900.0, 1150.0));
    for bot in [hauler, worker] {
        game.app
            .world_mut()
            .entity_mut(bot)
            .insert(SwarmMember(enemy));
    }
    game.observe_supply(80);
    game.demand();
    let enemy_cell = IVec2::new(-2, 2);
    game.put(enemy_cell, IntentKind::Build, enemy, true);
    game.free_work_positions(enemy);
    game.paint_defend(enemy, 2..=4);
    game.advance(3 * CYCLE_TICKS);
    let player_plan = game.place_one(game.owner);
    assert_eq!(production_plans(&mut game.app), [player_plan]);

    game.dropoff(enemy_source, 80);
    let enemy_plan = game.place_one(enemy_owner);
    assert_eq!(
        game.app
            .world()
            .get::<PlannedStructure>(enemy_plan)
            .unwrap()
            .cell,
        enemy_cell
    );
    game.advance(50);
    let plans = production_plans(&mut game.app);
    assert_eq!(plans.len(), 2);
    assert!(plans.contains(&player_plan) && plans.contains(&enemy_plan));
}

#[test]
fn expansion_that_loses_supply_still_finishes_construction() {
    let mut game = Expansion::new(100);
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .construction
        .work_ticks = 10;
    game.observe_supply(80);
    game.demand();
    game.advance(3 * CYCLE_TICKS);
    let plan = game.place_one(game.owner);
    game.app.world_mut().despawn(game.source);
    game.put(IVec2::new(5, 0), IntentKind::Gather, SwarmId::PLAYER, false);
    for _ in 0..400 {
        game.advance(1);
        if game.app.world().get::<ProductionFacility>(plan).is_some() {
            break;
        }
    }
    assert_eq!(
        game.app.world().get::<OwnerSwarm>(plan).unwrap().0,
        game.owner
    );
    assert!(game.app.world().get::<ProductionFacility>(plan).is_some());
    game.assert_no_plan();
}

#[test]
fn saturated_production_plans_funds_and_builds_a_sixty_mineral_facility() {
    let mut game = Expansion::new(100);
    {
        let mut tuning = game.app.world_mut().resource_mut::<Tuning>();
        tuning.construction.production_facility_cost = 60;
        tuning.construction.work_ticks = 60;
        // Seed replenishment in one Worker drop-off, then let Haulers fund
        // the plan in normal 10-mineral loads.
        tuning.logistics.hauler_carry_capacity = 10;
        tuning.logistics.material_work_ticks = 6;
    }
    game.observe_supply(100);
    game.demand();
    game.advance(3 * CYCLE_TICKS);
    let plan = game.place_one(game.owner);
    let world = game.app.world();
    assert_eq!(
        world
            .get::<PlannedStructure>(plan)
            .unwrap()
            .minerals_needed(),
        60
    );
    assert!(game.births() >= 3);
    let site = world.get::<Transform>(plan).unwrap().translation.truncate();
    common::spawn_worker_at(&mut game.app, site + Vec2::Y * 150.0);

    let mut saw_delivery = false;
    let mut saw_builder = false;
    let mut hauler_jobs = game.app.world_mut().query::<&HaulerAssignment>();
    for _ in 0..2_400 {
        game.advance(1);
        let world = game.app.world();
        saw_delivery |= hauler_jobs.iter(world).any(|job| job.sink == plan);
        saw_builder |= world
            .get::<PlannedStructure>(plan)
            .is_some_and(|state| state.active_worker().is_some());
        if world.get::<ProductionFacility>(plan).is_some() {
            break;
        }
    }
    let world = game.app.world();
    assert!(
        saw_delivery,
        "a Hauler must take the Build Cost delivery: source={:?}, original Hauler={:?}, cargo={:?}, plan={:?}",
        world.get::<Stockpile>(game.source),
        world.get::<HaulerAssignment>(game.hauler),
        world.get::<Cargo>(game.hauler),
        world.get::<PlannedStructure>(plan)
    );
    assert!(saw_builder, "a Worker must build the funded plan");
    assert!(world.get::<ProductionFacility>(plan).is_some());
    assert_eq!(world.get::<OwnerSwarm>(plan).unwrap().0, game.owner);
    assert_eq!(
        world
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .construction_minerals_spent,
        60
    );
}

#[test]
fn cancelled_expansion_earns_fresh_cycles_and_retains_recent_supply_evidence() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::StructureClearing;

    let mut game = Expansion::new(100);
    game.observe_supply(80);
    game.demand();
    game.advance(3 * CYCLE_TICKS);
    let first = game.place_one(game.owner);
    game.advance(CYCLE_TICKS);
    assert!(game.app.world().get::<PlannedStructure>(first).is_some());
    assert!(game.facility().current_target.is_some());
    assert_eq!(
        game.app
            .world()
            .get::<FundedProduction>(game.facility)
            .unwrap()
            .starts(),
        0,
        "a pending plan keeps the funded streak cleared"
    );
    let spot = game
        .app
        .world()
        .get::<Transform>(first)
        .unwrap()
        .translation
        .truncate();
    let builder_position = spot + 72.0 * Vec2::Y;
    game.app.world_mut().entity_mut(first).insert((
        PlannedStructure::new(PlannedKind::ProductionFacility, BUILD_CELL).with_work_remaining(0),
        StructureClearing::awaiting_validation(builder_position),
    ));
    common::spawn_structure_at(&mut game.app, builder_position);
    for _ in 0..100 {
        game.advance(1);
        if game.app.world().get_entity(first).is_err() {
            break;
        }
    }
    assert!(game.app.world().get_entity(first).is_err());

    game.advance(3 * CYCLE_TICKS);
    game.assert_no_plan();
    let second = game.place_one(game.owner);
    assert_ne!(first, second);
}

#[test]
fn a_completed_expansion_requalifies_both_facilities_with_rolling_supply() {
    let mut game = Expansion::new(100);
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .construction
        .work_ticks = 10;
    game.observe_supply(100);
    // This fixture exercises the fresh saturation interval after expansion.
    // Leave Work Positions for a second expansion even as builders return.
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .deposit_work_positions = 8;
    game.demand();
    game.advance(3 * CYCLE_TICKS);
    let first = game.place_one(game.owner);
    let site = game
        .app
        .world()
        .get::<Transform>(first)
        .unwrap()
        .translation
        .truncate();
    common::spawn_worker_at(&mut game.app, site + Vec2::Y * 150.0);
    for _ in 0..350 {
        game.advance(1);
        if game.app.world().get::<ProductionFacility>(first).is_some() {
            break;
        }
    }
    assert!(game.app.world().get::<ProductionFacility>(first).is_some());
    common::fill_facility_input(&mut game.app, first);
    game.put(IVec2::ZERO, IntentKind::Build, SwarmId::PLAYER, true);
    game.app.insert_resource(
        top_down_2d_rts_prototype_nano_swarm::navigation_runtime::NavigationBudget(98_304),
    );

    game.advance(3 * CYCLE_TICKS);
    game.assert_no_plan();
    let second = game.place_one(game.owner);
    assert_ne!(first, second);
    assert!(game.app.world().get::<ProductionFacility>(first).is_some());
}

#[test]
fn an_earlier_candidate_can_qualify_through_a_budgeted_detour() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::find_build_zone_placement;

    let mut game = Expansion::new(100);
    let far = IVec2::new(4, 0);
    let first = find_build_zone_placement(
        &[far, BUILD_CELL],
        &[],
        PlannedKind::ProductionFacility.footprint_half_extent(),
        27,
    )
    .unwrap();
    assert_eq!(first.0, far);
    game.app.world_mut().spawn((
        RockFormation::Rectangle {
            half: Vec2::new(36.0, 400.0),
        },
        Transform::from_xyz(1400.0, 252.0, 0.0),
    ));
    game.observe_supply(80);
    game.free_work_positions(SwarmId::PLAYER);
    game.paint_defend(SwarmId::PLAYER, -2..=0);
    game.put(far, IntentKind::Build, SwarmId::PLAYER, true);
    game.put(BUILD_CELL, IntentKind::Build, SwarmId::PLAYER, true);
    game.start();
    game.advance(3 * CYCLE_TICKS);
    let plan = game.place_one(game.owner);
    assert_eq!(
        game.app.world().get::<PlannedStructure>(plan).unwrap().cell,
        far
    );
}

/// Paint Gather on a deposit beside the Source and give the Source room for
/// five more loads. Workers extract `per_pulse` minerals per pulse there, too
/// slowly to drop off a load within these tests.
fn gather_beside_the_source(game: &mut Expansion, per_pulse: u32) {
    {
        let mut tuning = game.app.world_mut().resource_mut::<Tuning>();
        tuning.logistics.worker_extract_per_pulse = per_pulse;
        tuning.production.gather_rate_fallback = per_pulse as f32
            * top_down_2d_rts_prototype_nano_swarm::SIMULATION_HZ as f32
            / tuning.logistics.material_work_ticks as f32;
    }
    game.app
        .world_mut()
        .get_mut::<Stockpile>(game.source)
        .unwrap()
        .capacity = 500;
    let source = game
        .app
        .world()
        .get::<Transform>(game.source)
        .unwrap()
        .translation
        .truncate();
    common::spawn_deposit(
        &mut game.app,
        common::DepositFixture {
            world_pos: source - 144.0 * Vec2::Y,
            amount: 100_000,
            capacity: 100_000,
            radius: 32.0,
        },
    );
    paint(&mut game.app, IVec2::ZERO, IntentKind::Gather);
}

#[test]
fn free_work_positions_supply_an_expansion_without_recent_gathering() {
    for gathered in [false, true] {
        let mut game = Expansion::new(100);
        paint(&mut game.app, BUILD_CELL, IntentKind::Build);
        game.paint_defend(SwarmId::PLAYER, -2..=0);
        if gathered {
            gather_beside_the_source(&mut game, 20);
        }
        game.start();
        game.advance(WINDOW_TICKS);
        assert!(game.births() >= 4, "the facility is saturated");
        if gathered {
            let plan = game.place_one(game.owner);
            assert_eq!(
                game.app.world().get::<PlannedStructure>(plan).unwrap().cell,
                BUILD_CELL
            );
        } else {
            game.advance(150);
            game.assert_no_plan();
        }
    }
}

#[test]
fn deposits_too_slow_to_supply_a_facility_plan_none() {
    let mut game = Expansion::new(100);
    paint(&mut game.app, BUILD_CELL, IntentKind::Build);
    game.paint_defend(SwarmId::PLAYER, -2..=0);
    // Two Work Positions at 0.3 minerals per Worker-second cannot feed both facilities.
    gather_beside_the_source(&mut game, 1);
    game.start();
    game.advance(WINDOW_TICKS + 150);
    assert!(game.births() >= 4, "the facility is saturated");
    game.assert_no_plan();
}
