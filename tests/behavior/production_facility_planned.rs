//! Planned Production Facility behavior: recovery, and expansion where it pays.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::battle_statistics::BattleCounters;
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        Cargo, GatherPlugin, HAUL_WINDOW_TICKS, HaulQuotas, InteractionRegion, NanobotType,
        OwnerSwarm, PlannedKind, PlannedStructure, PopulationDemand, ProductionFacility, SwarmId,
        SwarmMember, completed_visual_color, planned_visual_color,
    },
    resources::Stockpile,
};

#[path = "../common/mod.rs"]
mod common;

fn paint(app: &mut App, cell: IVec2) {
    assert!(
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(cell, SwarmId::PLAYER)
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
    paint(&mut app, IVec2::ZERO);
    paint(&mut app, IVec2::X);
    // A claim asks for Defenders.
    paint(&mut app, IVec2::ZERO);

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
    paint(&mut app, IVec2::ZERO);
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

/// Cells of 512 units from `a` to `b` along a row.
fn cell_x(cells: i32) -> Vec2 {
    common::cell_world_center(IVec2::new(cells, 0))
}

const FACILITY_CELL: i32 = -12;

/// A swarm with one producing facility at the west edge and Source
/// Stockpiles with room for the plan's facility at the cells given, each on
/// claimed ground, a Worker at hand to build.
struct Expansion {
    app: App,
    owner: Entity,
    facility: Entity,
    sources: Vec<Entity>,
}

impl Expansion {
    fn new(source_cells: &[IVec2]) -> Self {
        let mut app = common::sim_app_with_production_planned();
        app.add_plugins(GatherPlugin);
        app.init_resource::<BattleCounters>();
        app.insert_resource(ClaimGrid::new(48, 48));
        {
            let mut tuning = app.world_mut().resource_mut::<Tuning>();
            // 3.6 minerals a second per producing facility, over the shipped
            // logistics.
            tuning.production.cost_per_bot = 6;
            tuning.production.ticks_per_bot = 100;
            tuning.production.input_capacity = 10;
            tuning.logistics.worker_carry_capacity = 100;
            tuning.logistics.hauler_carry_capacity = 10;
            tuning.logistics.hauler_transfer_per_pulse = 2;
            tuning.logistics.material_work_ticks = 24;
            tuning.logistics.bot_speed = 5.0;
            tuning.logistics.haul_slack = 1.0;
            tuning.construction.production_facility_cost = 60;
        }
        let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        let facility = common::spawn_facility_at(&mut app, owner, cell_x(FACILITY_CELL));
        let mut game = Self {
            app,
            owner,
            facility,
            sources: Vec::new(),
        };
        // Cells around each Source are the swarm's own, with a Worker to build.
        for &cell in source_cells {
            let source = common::spawn_owned_source(
                &mut game.app,
                owner,
                common::cell_world_center(cell),
                0,
                100,
            );
            game.sources.push(source);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    paint(&mut game.app, cell + IVec2::new(dx, dy));
                }
            }
            common::spawn_worker_at(
                &mut game.app,
                common::cell_world_center(cell) + Vec2::new(0.0, 700.0),
            );
        }
        paint(&mut game.app, IVec2::new(FACILITY_CELL, 0));
        game
    }

    /// Run `ticks` ticks with the facility producing throughout.
    fn advance(&mut self, ticks: u32) {
        for _ in 0..ticks {
            let mut facility = self
                .app
                .world_mut()
                .get_mut::<ProductionFacility>(self.facility)
                .unwrap();
            facility.current_target = Some(NanobotType::Worker);
            facility.progress = 0;
            self.app.update();
        }
    }

    /// Workers drop `amount` minerals at `source` this tick.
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
        let worker = common::spawn_worker_at(&mut self.app, work_position);
        self.app
            .world_mut()
            .entity_mut(worker)
            .insert(SwarmMember(SwarmId::PLAYER));
        let existing = self.app.world().get::<Stockpile>(source).unwrap().amount;
        common::prepare_mineral_dropoff(&mut self.app, worker, deposit, source, amount);
        // One pulse unloads the whole load.
        let pulse = {
            let mut tuning = self.app.world_mut().resource_mut::<Tuning>();
            std::mem::replace(&mut tuning.logistics.hauler_transfer_per_pulse, 1_000)
        };
        self.advance(1);
        self.app
            .world_mut()
            .resource_mut::<Tuning>()
            .logistics
            .hauler_transfer_per_pulse = pulse;
        assert_eq!(
            self.app.world().get::<Stockpile>(source).unwrap().amount,
            existing + amount
        );
        assert!(self.app.world().get::<Cargo>(worker).is_none());
        self.app.world_mut().despawn(deposit);
    }

    /// 3.6 minerals a second at `source` for the next 20 seconds: a producing
    /// facility's spending.
    fn flow_at(&mut self, source: Entity) {
        self.dropoff(source, 72);
    }

    /// 3.6 minerals a second at each of `sources` for the next 20 seconds,
    /// before any of them can be judged on its own.
    fn flows_at(&mut self, sources: &[Entity]) {
        let margin = |game: &mut Self, margin| {
            game.app
                .world_mut()
                .resource_mut::<Tuning>()
                .production
                .facility_margin = margin;
        };
        let shipped = self
            .app
            .world()
            .resource::<Tuning>()
            .production
            .facility_margin;
        margin(self, f32::MAX);
        for &source in sources {
            self.flow_at(source);
        }
        margin(self, shipped);
    }

    /// The first facility plan within `ticks` ticks.
    fn plan_within(&mut self, ticks: u32) -> Option<Entity> {
        for _ in 0..ticks {
            self.advance(1);
            if let Some(&plan) = production_plans(&mut self.app).first() {
                return Some(plan);
            }
        }
        None
    }

    fn distance_to(&self, plan: Entity, source: Entity) -> f32 {
        let at = |entity| {
            self.app
                .world()
                .get::<Transform>(entity)
                .unwrap()
                .translation
                .truncate()
        };
        at(plan).distance(at(source))
    }
}

#[test]
fn a_deposit_far_from_the_only_facility_gets_one_beside_its_source_once_the_saving_reaches_the_margin()
 {
    // Twenty cells of route: the Haulers a facility beside the Source would
    // save cost far more than its Build Cost.
    let mut game = Expansion::new(&[IVec2::new(8, 0)]);
    let source = game.sources[0];
    game.flow_at(source);
    let plan = game
        .plan_within(120)
        .expect("the saving repays the facility");
    assert!(
        game.distance_to(plan, source) < 2.0 * 512.0,
        "beside the Source Stockpile"
    );
    assert_eq!(
        game.app.world().get::<OwnerSwarm>(plan).unwrap().0,
        game.owner
    );

    // The same flow over three cells saves too few Haulers.
    let mut game = Expansion::new(&[IVec2::new(-9, 0)]);
    let source = game.sources[0];
    game.flow_at(source);
    assert!(
        game.plan_within(300).is_none(),
        "the saving is below the margin"
    );

    // A higher margin asks for a larger saving over the same route.
    let mut game = Expansion::new(&[IVec2::new(8, 0)]);
    game.app
        .world_mut()
        .resource_mut::<Tuning>()
        .production
        .facility_margin = 4.0;
    let source = game.sources[0];
    game.flow_at(source);
    assert!(game.plan_within(300).is_none(), "below the raised margin");
}

#[test]
fn of_two_qualifying_deposits_the_larger_saving_wins_in_either_order_of_spawning() {
    for far_first in [true, false] {
        let (far, near) = (IVec2::new(8, 0), IVec2::new(4, 6));
        let cells = if far_first { [far, near] } else { [near, far] };
        let mut game = Expansion::new(&cells);
        let (far_source, near_source) = if far_first {
            (game.sources[0], game.sources[1])
        } else {
            (game.sources[1], game.sources[0])
        };
        game.flows_at(&[near_source, far_source]);
        let plan = game.plan_within(120).expect("both deposits qualify");
        assert!(
            game.distance_to(plan, far_source) < game.distance_to(plan, near_source),
            "the facility goes beside the Source that saves more (far first: {far_first})"
        );
    }
}

#[test]
fn equal_savings_go_to_the_lower_row() {
    let (low, high) = (IVec2::new(8, -3), IVec2::new(8, 3));
    for order in [[low, high], [high, low]] {
        let mut game = Expansion::new(&order);
        let at = |cell: IVec2| game.sources[order.iter().position(|&c| c == cell).unwrap()];
        let (low_source, high_source) = (at(low), at(high));
        game.flows_at(&[low_source, high_source]);
        let plan = game.plan_within(120).expect("both deposits qualify");
        assert!(
            game.distance_to(plan, low_source) < game.distance_to(plan, high_source),
            "order {order:?}"
        );
    }
}

/// Workers gather beside the Source of `game` at full rate, so that income
/// exceeds a producing facility's spending.
fn gather_beside(game: &mut Expansion, source: Entity, workers: usize) -> Vec<Entity> {
    let center = game
        .app
        .world()
        .get::<Transform>(source)
        .unwrap()
        .translation
        .truncate();
    game.app
        .world_mut()
        .get_mut::<Stockpile>(source)
        .unwrap()
        .capacity = 10_000;
    common::spawn_deposit(
        &mut game.app,
        common::DepositFixture {
            world_pos: center - 144.0 * Vec2::Y,
            amount: 1_000_000,
            capacity: 1_000_000,
            radius: 32.0,
        },
    );
    (0..workers)
        .map(|index| {
            common::spawn_worker_at(
                &mut game.app,
                center - Vec2::new(-200.0 + 90.0 * index as f32, 144.0),
            )
        })
        .collect()
}

fn windows_over_capacity(game: &Expansion) -> u32 {
    game.app
        .world()
        .resource::<HaulQuotas>()
        .economy(SwarmId::PLAYER)
        .map_or(0, |economy| economy.windows_over_capacity)
}

#[test]
fn income_above_spending_for_two_windows_plans_a_facility_and_for_one_does_not() {
    // The Source is beside the only facility, so no Hauler is saved.
    for windows in [1, 2] {
        let mut game = Expansion::new(&[IVec2::new(FACILITY_CELL + 1, 0)]);
        let source = game.sources[0];
        let workers = gather_beside(&mut game, source, 4);
        game.advance(HAUL_WINDOW_TICKS as u32 * windows - 100);
        assert!(production_plans(&mut game.app).is_empty());
        let mut over = 0;
        for _ in 0..HAUL_WINDOW_TICKS as u32 * 3 {
            game.advance(1);
            over = over.max(windows_over_capacity(&game));
            if over == windows {
                // Gathering stops once the wanted windows are over.
                for &worker in &workers {
                    game.app.world_mut().despawn(worker);
                }
            }
            if !production_plans(&mut game.app).is_empty() {
                break;
            }
        }
        assert_eq!(
            !production_plans(&mut game.app).is_empty(),
            windows == 2,
            "{windows} window(s) of income above spending"
        );
    }
}

#[test]
fn income_above_spending_plans_no_facility_while_the_population_is_complete() {
    let mut game = Expansion::new(&[IVec2::new(FACILITY_CELL + 1, 0)]);
    let source = game.sources[0];
    gather_beside(&mut game, source, 4);
    for _ in 0..HAUL_WINDOW_TICKS as u32 * 4 {
        // Bring every type up to what the swarm wants.
        let wanted: Vec<(NanobotType, u32)> = {
            let demand = game.app.world().resource::<PopulationDemand>();
            NanobotType::ALL
                .iter()
                .map(|&kind| (kind, demand.desired_for(SwarmId::PLAYER, kind)))
                .collect()
        };
        for (kind, wanted) in wanted {
            let have = {
                let world = game.app.world_mut();
                world
                    .query::<(&NanobotType, &SwarmMember)>()
                    .iter(world)
                    .filter(|(bot, member)| **bot == kind && member.0 == SwarmId::PLAYER)
                    .count() as u32
            };
            for _ in have..wanted {
                let at = Vec2::new(-3000.0, 3000.0);
                match kind {
                    NanobotType::Worker => common::spawn_worker_at(&mut game.app, at),
                    NanobotType::Hauler => common::spawn_hauler_at(&mut game.app, at),
                    NanobotType::Defender => common::spawn_defender_at(&mut game.app, at),
                };
            }
        }
        game.advance(1);
    }
    assert!(windows_over_capacity(&game) >= 2, "income outruns spending");
    assert!(production_plans(&mut game.app).is_empty());
}

#[test]
fn a_swarm_holds_one_expansion_commitment_at_a_time() {
    let mut game = Expansion::new(&[IVec2::new(8, 0), IVec2::new(8, 4)]);
    let sources = game.sources.clone();
    game.flows_at(&sources);
    game.plan_within(120).expect("an expansion");
    game.advance(300);
    assert_eq!(production_plans(&mut game.app).len(), 1);
}

#[test]
fn a_window_in_progress_when_an_expansion_completes_is_not_counted_toward_the_capacity_rule() {
    let mut game = Expansion::new(&[IVec2::new(FACILITY_CELL + 1, 0)]);
    let source = game.sources[0];
    gather_beside(&mut game, source, 4);
    while windows_over_capacity(&game) < 1 {
        game.advance(1);
        assert!(game.app.world().resource::<Time<Fixed>>().elapsed_secs() < 120.0);
    }
    // The next window is half over when the swarm's expansion completes.
    game.advance(HAUL_WINDOW_TICKS as u32 / 2);
    game.app
        .world_mut()
        .resource_mut::<HaulQuotas>()
        .restart_capacity_windows(SwarmId::PLAYER);
    game.advance(12);
    assert_eq!(windows_over_capacity(&game), 0);

    // The window that was in progress ends here; it counts for nothing.
    game.advance(HAUL_WINDOW_TICKS as u32 / 2);
    assert_eq!(windows_over_capacity(&game), 0, "the straddling window");
    assert!(production_plans(&mut game.app).is_empty());

    // The first window counted is a whole one after the completion.
    game.advance(HAUL_WINDOW_TICKS as u32 / 2 + 12);
    assert_eq!(windows_over_capacity(&game), 1);
}

/// A swarm with no operational facility, claiming `cells` in order, with
/// Source Stockpiles holding `stocks` at `sources`, and a Worker.
fn recovering_swarm(cells: &[IVec2], sources: &[(IVec2, u32)]) -> App {
    let mut app = common::sim_app_with_production_planned();
    app.insert_resource(ClaimGrid::new(48, 48));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    for &cell in cells {
        paint(&mut app, cell);
    }
    for &(cell, stock) in sources {
        common::spawn_owned_source(&mut app, swarm, common::cell_world_center(cell), stock, 100);
    }
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    app
}

fn first_plan_at(app: &mut App) -> Vec2 {
    for _ in 0..Tuning::default().production.pressure_ticks + 400 {
        app.update();
        if let Some(&plan) = production_plans(app).first() {
            return app
                .world()
                .get::<Transform>(plan)
                .unwrap()
                .translation
                .truncate();
        }
    }
    panic!("no facility was planned");
}

#[test]
fn recovery_plans_beside_the_richest_source_stockpile_on_live_ground() {
    let (poor, rich) = (IVec2::new(1, 0), IVec2::new(1, 3));
    let mut cells = Vec::new();
    for center in [poor, rich] {
        for dx in -1..=1 {
            for dy in -1..=1 {
                cells.push(center + IVec2::new(dx, dy));
            }
        }
    }
    for order in [[(poor, 10), (rich, 50)], [(rich, 50), (poor, 10)]] {
        let mut app = recovering_swarm(&cells, &order);
        let at = first_plan_at(&mut app);
        assert!(
            at.distance(common::cell_world_center(rich))
                < at.distance(common::cell_world_center(poor)),
            "beside the Source Stockpile holding 50, not the one holding 10 ({order:?})"
        );
    }
}

#[test]
fn recovery_without_a_source_stockpile_plans_at_the_earliest_claimed_live_cell() {
    let (first, second) = (IVec2::new(3, 3), IVec2::new(-3, -3));
    for order in [[first, second], [second, first]] {
        let mut cells = Vec::new();
        for center in order {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    cells.push(center + IVec2::new(dx, dy));
                }
            }
        }
        let mut app = recovering_swarm(&cells, &[]);
        let at = first_plan_at(&mut app);
        let earliest = order[0];
        let other = order[1];
        assert!(
            at.distance(common::cell_world_center(earliest))
                < at.distance(common::cell_world_center(other)),
            "in the cell claimed first ({order:?})"
        );
    }
}

#[test]
fn a_deposit_no_route_joins_to_a_facility_gets_one_beside_its_source() {
    let mut game = Expansion::new(&[IVec2::new(8, 0)]);
    // The Source stands in a ring of rock: no route leaves it.
    let center = common::cell_world_center(IVec2::new(8, 0));
    for (offset, half) in [
        (Vec2::new(0.0, 1_000.0), Vec2::new(1_100.0, 60.0)),
        (Vec2::new(0.0, -1_000.0), Vec2::new(1_100.0, 60.0)),
        (Vec2::new(1_000.0, 0.0), Vec2::new(60.0, 1_100.0)),
        (Vec2::new(-1_000.0, 0.0), Vec2::new(60.0, 1_100.0)),
    ] {
        common::spawn_rock_rectangle(&mut game.app, center + offset, half);
    }
    let source = game.sources[0];
    game.flow_at(source);
    let plan = game
        .plan_within(600)
        .expect("a flow no route carries is wholly saved by a facility beside it");
    assert!(game.distance_to(plan, source) < 2.0 * 512.0);
}
