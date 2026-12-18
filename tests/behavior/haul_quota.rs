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
            tuning.production.cost_per_bot = 5;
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
fn a_hauler_draws_from_the_nearer_stocked_source_the_estimate_prices() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{HaulerAssignment, PopulationDemandPlugin};
    let mut stand = Stand::with_app(common::sim_app_with_gather_haul());
    stand.app.add_plugins(PopulationDemandPlugin);
    stand.facility(FACILITY_X, Some(NanobotType::Defender));
    let near = stand.source(stand.source_x(FACILITY_X, 1.0), 10_000);
    let far = stand.source(stand.source_x(FACILITY_X, 10.0), 30_000);
    let hauler = common::spawn_hauler_at(&mut stand.app, Vec2::new(FACILITY_X, 1_000.0));

    let mut chosen = None;
    for _ in 0..600 {
        stand.app.update();
        chosen = stand
            .app
            .world()
            .get::<HaulerAssignment>(hauler)
            .map(|assignment| assignment.source);
        if chosen.is_some() {
            break;
        }
    }

    assert_eq!(chosen, Some(near), "not the far Source {far:?}");
}

#[test]
fn the_swarm_builds_defenders_among_the_haulers_the_far_stock_asks_for() {
    // Where units can leave the facilities.
    let facility_x = 6_000.0;
    let mut stand = Stand::with_app(common::sim_app_with_production());
    {
        let mut tuning = stand.app.world_mut().resource_mut::<Tuning>();
        tuning.production.defender_cost = 10;
        tuning.production.defender_ticks = 180;
        tuning.production.input_capacity = 80;
        tuning.logistics.haul_slack = 1.2;
    }
    stand
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 1_000);
    let facilities = (0..4)
        .map(|_| {
            common::spawn_facility_with_hopper(
                &mut stand.app,
                stand.swarm,
                Vec2::new(facility_x, 0.0),
                0,
            )
        })
        .collect::<Vec<_>>();
    stand.source(stand.source_x(facility_x, 10.0), 270);
    let count = |stand: &mut Stand, kind: NanobotType| {
        let world = stand.app.world_mut();
        world
            .query::<&NanobotType>()
            .iter(world)
            .filter(|bot| **bot == kind)
            .count()
    };
    // The window's estimate arrives while the empty facilities build nothing.
    for _ in 0..HAUL_WINDOW_TICKS + 12 {
        stand.app.update();
    }
    assert_eq!(count(&mut stand, NanobotType::Hauler), 0);

    // Funded facilities build the Haulers the quota asks for and then
    // Defenders, within a few production cycles.
    for _ in 0..3 * 180 + 60 {
        for &facility in &facilities {
            common::fill_facility_input(&mut stand.app, facility);
        }
        stand.app.update();
    }

    assert!(
        count(&mut stand, NanobotType::Hauler) <= 6,
        "Haulers up to the quota: {} (demand {})",
        count(&mut stand, NanobotType::Hauler),
        stand
            .app
            .world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Hauler)
    );
    assert!(
        count(&mut stand, NanobotType::Defender) > 0,
        "Defenders within three cycles"
    );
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
    run(&mut stand, 2 * HAUL_WINDOW_TICKS as u32 + 60);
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
