//! The Haul Quota prices each flow by the route its minerals really take, from
//! the Stockpiles that hold them, and sizes it for what the facilities can
//! spend while stock stands above the Reserve Target.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        DefenderTargets, HAUL_WINDOW_TICKS, HaulEconomy, HaulQuotas, InteractionRegion,
        NanobotType, OwnerSwarm, PopulationDemand, ProductionFacility, SwarmId, hauler_demand,
        round_trip_ticks,
    },
    resources::Stockpile,
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const CELL: f32 = 512.0;
/// Minerals a second one facility making Defenders spends.
const FLOW: f32 = 3.6;
/// Where the facility under test stands, far enough along the map for a
/// Source Stockpile twenty cells before it and another facility ten cells
/// beyond that.
const FACILITY_X: f32 = 12_000.0;

/// A swarm whose facilities make Defenders at 3.6 minerals a second each.
struct Stand {
    app: App,
    swarm: Entity,
}

impl Stand {
    fn new() -> Self {
        Self::with_app(common::sim_app_with_population_demand())
    }

    fn with_app(mut app: App) -> Self {
        app.insert_resource(ClaimGrid::new(48, 48));
        {
            let mut tuning = app.world_mut().resource_mut::<Tuning>();
            tuning.production.defender_cost = 6;
            tuning.production.defender_ticks = 100;
            tuning.production.cost_per_bot = 6;
            tuning.production.ticks_per_bot = 100;
            tuning.production.input_capacity = 10;
            tuning.logistics.hauler_carry_capacity = 10;
            tuning.logistics.hauler_transfer_per_pulse = 2;
            tuning.logistics.material_work_ticks = 24;
            tuning.logistics.bot_speed = 5.0;
            tuning.logistics.haul_slack = 1.0;
        }
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        Self { app, swarm }
    }

    /// The length of a Hauler's route from a Source Stockpile at `source_x`
    /// to a facility at `facility_x`.
    fn route(&self, source_x: f32, facility_x: f32) -> f32 {
        let terminal = Transform::from_xyz(facility_x, 0.0, 0.0);
        let source = Transform::from_xyz(source_x, 0.0, 0.0);
        let dropoff =
            InteractionRegion::structure(&terminal).approach(source.translation.truncate());
        let pickup = InteractionRegion::structure(&source).approach(dropoff);
        pickup.distance(dropoff)
    }

    /// The x of a Source Stockpile whose route to a facility at `facility_x`
    /// is `cells` cells long, on the near side of it.
    fn source_x(&self, facility_x: f32, cells: f32) -> f32 {
        let guess = facility_x - cells * CELL;
        let x = guess + (self.route(guess, facility_x) - cells * CELL);
        assert!((self.route(x, facility_x) - cells * CELL).abs() < 0.5);
        x
    }

    fn facility(&mut self, x: f32, target: Option<NanobotType>) -> Entity {
        let mut facility = ProductionFacility::with_tuning(self.app.world().resource::<Tuning>());
        facility.current_target = target;
        self.app
            .world_mut()
            .spawn((
                facility,
                OwnerSwarm(self.swarm),
                Transform::from_xyz(x, 0.0, 0.0),
            ))
            .id()
    }

    fn source(&mut self, x: f32, stock: u32) -> Entity {
        common::spawn_owned_source(
            &mut self.app,
            self.swarm,
            Vec2::new(x, 0.0),
            stock,
            1_000_000,
        )
    }

    /// Run through one measuring window and return the swarm's Haul Quota.
    fn window(&mut self) -> (HaulEconomy, u32) {
        for _ in 0..=HAUL_WINDOW_TICKS + 12 {
            self.app.update();
        }
        let economy = self
            .app
            .world()
            .resource::<HaulQuotas>()
            .economy(SwarmId::PLAYER)
            .expect("a window has finished");
        let demand = self
            .app
            .world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Hauler);
        (economy, demand)
    }

    fn haulers_for(&self, flows: &[(f32, f32)]) -> u32 {
        hauler_demand(
            &self.app.world().resource::<Tuning>().logistics,
            flows.iter().copied(),
        )
    }
}

#[test]
fn stock_far_away_is_priced_by_its_own_route_not_the_nearest_empty_source() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    let near = stand.source_x(FACILITY_X, 1.0);
    let far = stand.source_x(FACILITY_X, 10.0);
    stand.source(near, 0);
    stand.source(far, 100_000);
    let expected = stand.haulers_for(&[(FLOW, 10.0 * CELL)]);
    assert_eq!(expected, 14);

    let (economy, demand) = stand.window();

    assert_eq!(economy.haul_quota, expected, "{economy:?}");
    assert_eq!(demand, expected);
}

#[test]
fn stock_beside_the_facility_keeps_the_short_route() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    let near = stand.source_x(FACILITY_X, 1.0);
    let far = stand.source_x(FACILITY_X, 10.0);
    stand.source(near, 100_000);
    stand.source(far, 0);
    let expected = stand.haulers_for(&[(FLOW, CELL)]);

    let (economy, _) = stand.window();

    assert_eq!(economy.haul_quota, expected, "{economy:?}");
}

#[test]
fn a_swarm_without_stock_prices_the_route_from_its_nearest_source() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    let near = stand.source_x(FACILITY_X, 1.0);
    let far = stand.source_x(FACILITY_X, 10.0);
    stand.source(near, 0);
    stand.source(far, 0);

    let (economy, _) = stand.window();

    assert_eq!(economy.target_flow, 0.0, "nothing to deliver: {economy:?}");
    assert_eq!(economy.round_trip_ticks, 0.0);
}

#[test]
fn unmet_demand_with_stock_above_the_reserve_sizes_haulers_for_spending_capacity() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    // The Reserve Target is ten seconds of spending: 36 minerals. Four above
    // it, spread over ten seconds, is 0.4 a second.
    stand.source(stand.source_x(FACILITY_X, 1.0), 40);
    let expected = stand.haulers_for(&[(FLOW, CELL)]);
    assert_eq!(expected, 3);

    let (economy, _) = stand.window();

    assert!((economy.target_flow - FLOW).abs() < 0.01, "{economy:?}");
    assert_eq!(economy.haul_quota, expected, "{economy:?}");
}

#[test]
fn stock_at_the_reserve_asks_for_no_more_than_income_needs() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    stand.source(stand.source_x(FACILITY_X, 1.0), 36);

    let (economy, _) = stand.window();

    // Nothing gathers here, so income is nil.
    assert_eq!(economy.target_flow, 0.0, "{economy:?}");
    assert_eq!(economy.haul_quota, 0);
}

#[test]
fn met_demand_asks_for_no_haulers() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, None);
    stand.source(stand.source_x(FACILITY_X, 2.0), 100_000);

    let (economy, _) = stand.window();

    assert_eq!(economy.target_flow, 0.0, "{economy:?}");
    assert_eq!(economy.haul_quota, 0);
}

#[test]
fn drawing_the_stock_down_to_the_reserve_brings_the_demand_back_down() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    let far = stand.source(stand.source_x(FACILITY_X, 10.0), 100_000);
    let (_, stocked) = stand.window();
    assert_eq!(stocked, 14);

    stand
        .app
        .world_mut()
        .get_mut::<Stockpile>(far)
        .unwrap()
        .amount = 36;
    let (economy, drawn_down) = stand.window();

    assert_eq!(economy.target_flow, 0.0, "{economy:?}");
    assert_eq!(economy.haul_quota, 0);
    // Only the minerals the facility is owed ask for Haulers now.
    assert!(drawn_down < stocked / 2, "{drawn_down} Haulers");
}

#[test]
fn each_facility_is_priced_by_the_route_from_the_stock_it_can_reach() {
    let mut stand = Stand::new();
    // Facility A stands two cells from the only stocked Source; facility B
    // stands ten cells from it, with an empty Source of its own beside it.
    let source_x = stand.source_x(FACILITY_X, 2.0);
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    stand.source(source_x, 100_000);
    let guess = source_x - 10.0 * CELL;
    let far_facility = guess + (stand.route(source_x, guess) - 10.0 * CELL);
    assert!((stand.route(source_x, far_facility) - 10.0 * CELL).abs() < 0.5);
    stand.facility(far_facility, Some(NanobotType::Defender));
    stand.source(stand.source_x(far_facility, 1.0), 0);
    let expected = stand.haulers_for(&[(FLOW, 2.0 * CELL), (FLOW, 10.0 * CELL)]);
    assert_eq!(expected, 18);

    let (economy, demand) = stand.window();

    assert!(
        (economy.target_flow - 2.0 * FLOW).abs() < 0.01,
        "{economy:?}"
    );
    assert_eq!(economy.haul_quota, expected, "{economy:?}");
    assert_eq!(demand, expected);
}

#[test]
fn stock_in_two_places_is_priced_by_each_route_in_proportion_to_the_stock() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    stand.source(stand.source_x(FACILITY_X, 1.0), 100);
    stand.source(stand.source_x(FACILITY_X, 10.0), 300);
    let logistics = stand.app.world().resource::<Tuning>().logistics.clone();
    let expected = 0.25 * round_trip_ticks(&logistics, CELL)
        + 0.75 * round_trip_ticks(&logistics, 10.0 * CELL);

    let (economy, _) = stand.window();

    // The near Source stands in the way a little.
    let error = (economy.round_trip_ticks - expected).abs() / expected;
    assert!(error < 0.03, "{expected} ticks expected: {economy:?}");
}

#[test]
fn minerals_drawn_from_a_sink_also_travel_the_leg_that_fills_it() {
    let mut stand = Stand::new();
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    let sink_x = stand.source_x(FACILITY_X, 1.0);
    let source_x = stand.source_x(sink_x, 10.0);
    let sink = common::spawn_sink_stockpile(&mut stand.app, Vec2::new(sink_x, 0.0), 100, 1_000_000);
    stand
        .app
        .world_mut()
        .entity_mut(sink)
        .insert(OwnerSwarm(stand.swarm));
    stand.source(source_x, 100);
    let half = FLOW / 2.0;
    let expected = stand.haulers_for(&[
        (half, stand.route(sink_x, FACILITY_X)),
        (half, stand.route(source_x, FACILITY_X)),
        (half, stand.route(source_x, sink_x)),
    ]);

    let (economy, _) = stand.window();

    assert_eq!(economy.haul_quota, expected, "{economy:?}");
}

#[test]
fn the_swarm_builds_haulers_for_far_stock_and_none_once_the_stock_is_drawn_down() {
    // Where Defenders can leave the facility.
    let facility_x = 6_000.0;
    let mut stand = Stand::with_app(common::sim_app_with_production());
    let facility =
        common::spawn_facility_at(&mut stand.app, stand.swarm, Vec2::new(facility_x, 0.0));
    let far = stand.source(stand.source_x(facility_x, 10.0), 100_000);
    // An army the facility never finishes.
    stand
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 1_000);
    let count = |stand: &mut Stand, kind: NanobotType| {
        let world = stand.app.world_mut();
        world
            .query::<(Entity, &NanobotType)>()
            .iter(world)
            .filter(|(_, bot)| **bot == kind)
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>()
    };
    let run = |stand: &mut Stand, ticks: u32| {
        for _ in 0..ticks {
            common::fill_facility_input(&mut stand.app, facility);
            stand.app.update();
        }
    };

    // The far stock asks for the Haulers its long route needs, and the
    // facility builds them.
    run(&mut stand, 4_000);
    let haulers = count(&mut stand, NanobotType::Hauler).len();
    assert!((14..=16).contains(&haulers), "{haulers} Haulers");

    // The stock is drawn down to the reserve and three Haulers die.
    stand
        .app
        .world_mut()
        .get_mut::<Stockpile>(far)
        .unwrap()
        .amount = 36;
    run(&mut stand, HAUL_WINDOW_TICKS as u32 + 60);
    for hauler in count(&mut stand, NanobotType::Hauler).into_iter().take(3) {
        stand.app.world_mut().despawn(hauler);
    }
    let defenders = count(&mut stand, NanobotType::Defender).len();
    run(&mut stand, 1_200);

    assert_eq!(count(&mut stand, NanobotType::Hauler).len(), haulers - 3);
    assert!(
        count(&mut stand, NanobotType::Defender).len() > defenders,
        "the facility kept producing"
    );
}
