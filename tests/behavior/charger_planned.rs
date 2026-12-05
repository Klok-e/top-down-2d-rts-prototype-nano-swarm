//! Integration tests for issue #28: Migrate Chargers to
//! Planned Structures.
//!
//! Each test isolates one behaviour so a failure points at a
//! single contract:
//!
//!   1. Unserved low Charge creates a Planned Charger
//!      instead of an instant completed Charger.
//!   2. The plan uses the planned visual color so the
//!      player can tell the structure is not yet built.
//!   3. The plan is owned by the swarm that painted the
//!      Defend cell, satisfying the "owned-space
//!      constraints suitable for defense support"
//!      half of the acceptance.
//!   4. A Worker claims the planned Charger; only one
//!      worker holds the claim.
//!   5. A Worker builds the planned Charger to
//!      completion; the plan promotes to an empty Charger
//!      without minting minerals.
//!   6. A completed Charger provides charge resupply
//!      through the existing Charger behavior (rotation,
//!      refill, release).
//!   7. Charger logistics support through physical
//!      resources remains intact after completion: a
//!      Hauler can deliver minerals to a completed
//!      charger.
//!   8. Pending capacity prevents duplicate plans across
//!      repeated demand ticks.
//!   9. `PlannedKind::ALL` and `PlannedKind::COUNT`
//!      include the new Charger variant.

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    battle_statistics::BattleCounters,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        BUILDING_FOOTPRINT_PADDING, BUILDING_FOOTPRINT_RADIUS, Cargo, Charge, ChargePlugin,
        Charger, ChargerAssignment, ChargerProgress, ChargerServiceReservation,
        EmptyChargeProgress, HaulerAssignment, Health, InteractionRegion, LogisticsReservation,
        MaintenancePlugin, MaterialWorkProgress, NanobotSimulationSet, OwnerSwarm, PlannedKind,
        PlannedStructure, PlannedStructureClaim, Swarm, SwarmId, SwarmMember,
        charger_auto_creation_system, completed_visual_color, defender_charger_work_system,
        hauler_delivery_system, move_velocity_system, planned_visual_color,
    },
    navigation::Navigation,
    navigation_runtime::NavigationBudget,
    resources::{ResourceKind, ResourceLedger, StockpileRole},
};

#[path = "../common/mod.rs"]
mod common;

fn build_app() -> App {
    common::sim_app_with_charge_planned()
}

fn planning_app() -> App {
    let mut app = common::minimal_app();
    app.add_plugins(ChargePlugin);
    app
}

fn paint_defend_owned(app: &mut App, cell: IVec2) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    assert!(grid.paint(cell, IntentKind::Defend, SwarmId::PLAYER));
}

fn planned_charger_count(world: &mut World) -> usize {
    let mut q = world.query::<&PlannedStructure>();
    q.iter(world)
        .filter(|p| p.kind == PlannedKind::Charger)
        .count()
}

fn charger_count(world: &mut World) -> usize {
    let mut q = world.query::<&Charger>();
    q.iter(world).count()
}

#[test]
fn unassigned_low_charge_defender_creates_planned_charger() {
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::new(0, 0);
    paint_defend_owned(&mut app, cell);
    common::spawn_charger_supply(
        &mut app,
        swarm,
        common::cell_world_center(cell) + 220.0 * Vec2::X,
    );
    let defender = common::spawn_defender_at(&mut app, common::cell_world_center(cell));
    app.world_mut()
        .entity_mut(defender)
        .get_mut::<Charge>()
        .expect("Defender has Charge")
        .current = Tuning::default().charge.low_threshold;

    for _ in 0..100 {
        app.update();
        if planned_charger_count(app.world_mut()) >= 1 {
            break;
        }
    }

    assert_eq!(
        planned_charger_count(app.world_mut()),
        1,
        "an unassigned low-Charge Defender must create a Planned Charger"
    );
    assert_eq!(
        charger_count(app.world_mut()),
        0,
        "no completed Charger must exist before a Worker builds the plan"
    );
}

#[test]
fn site_reviews_are_counted_as_pending_until_access_is_decided() {
    let mut app = planning_app();
    app.init_resource::<BattleCounters>();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    paint_defend_owned(&mut app, IVec2::ZERO);
    let center = common::cell_world_center(IVec2::ZERO);
    common::spawn_charger_supply(&mut app, swarm, center + 220.0 * Vec2::X);
    let defender = common::spawn_defender_at(&mut app, center);
    app.world_mut().get_mut::<Charge>(defender).unwrap().current =
        Tuning::default().charge.low_threshold;

    let mut pending = 0;
    for _ in 0..100 {
        app.update();
        let totals = app
            .world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER);
        if planned_charger_count(app.world_mut()) == 1 {
            assert_eq!(totals.charger_site_reviews_decided, 1);
            assert!(pending > 0, "the access check takes more than one review");
            assert_eq!(totals.charger_site_reviews_pending, pending);
            return;
        }
        assert_eq!(totals.charger_site_reviews_decided, 0);
        pending = totals.charger_site_reviews_pending;
    }
    panic!("no Charger was planned");
}

#[test]
fn full_charge_defender_does_not_create_planned_charger() {
    let mut app = planning_app();
    let _swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    paint_defend_owned(&mut app, cell);
    let _defender = common::spawn_defender_in_cell(&mut app, cell);

    app.update();

    assert_eq!(
        planned_charger_count(app.world_mut()),
        0,
        "a full-Charge Defender must not create Charger capacity",
    );
}

#[test]
fn existing_rotations_and_stocked_minerals_limit_timely_service() {
    let mut app = planning_app();
    let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    let remote = IVec2::new(1, 0);
    paint_defend_owned(&mut app, cell);
    paint_defend_owned(&mut app, remote);
    let home_charger = common::spawn_operational_charger_at(&mut app, cell, 2);
    let busy_charger = common::spawn_operational_charger_at(&mut app, remote, 120);
    for charger in [home_charger, busy_charger] {
        app.world_mut()
            .entity_mut(charger)
            .insert(OwnerSwarm(owner));
    }
    let nearby = common::cell_world_center(cell);
    let far = common::cell_world_center(remote);
    let candidates = [
        common::spawn_defender_at(&mut app, nearby + 85.0 * Vec2::X),
        common::spawn_defender_at(&mut app, nearby - 85.0 * Vec2::X),
    ];
    let rotating = [
        common::spawn_defender_at(&mut app, far + 90.0 * Vec2::X),
        common::spawn_defender_at(&mut app, far - 90.0 * Vec2::X),
    ];
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.drain_per_tick = 0.001;
        tuning.charge.low_threshold = 0.2;
        tuning.charge.pulse_interval_ticks = 50;
        tuning.charge.per_pulse = 0.06;
    }
    app.update();
    for defender in rotating {
        let mut entity = app.world_mut().entity_mut(defender);
        entity.get_mut::<Charge>().unwrap().current = 0.2;
        entity.insert(ChargerAssignment {
            charger: busy_charger,
        });
    }
    for entity in candidates {
        *app.world_mut().get_mut::<Charge>(entity).unwrap() = Charge {
            current: 0.24,
            max: 1.0,
        };
    }
    let forecast = |app: &mut App| forecast_for(app, &candidates);
    assert!(
        forecast(&mut app).is_empty(),
        "both swarm-wide rotation places are occupied past the deadline"
    );
    for defender in rotating {
        app.world_mut()
            .entity_mut(defender)
            .remove::<ChargerAssignment>();
        app.world_mut().get_mut::<Charge>(defender).unwrap().current = 1.;
    }
    app.world_mut()
        .entity_mut(busy_charger)
        .get_mut::<Charger>()
        .unwrap()
        .amount = 0;
    assert_eq!(
        forecast(&mut app).len(),
        1,
        "two free rotation places share only one stocked pulse"
    );
}

fn forecast_for(app: &mut App, defenders: &[Entity]) -> Vec<Entity> {
    use bevy::ecs::system::RunSystemOnce;
    use top_down_2d_rts_prototype_nano_swarm::nanobot::charger_service::ChargerService;
    let snapshot = defenders.to_vec();
    app.world_mut()
        .run_system_once(move |service: ChargerService, grid: Res<IntentGrid>| {
            service.timely_defenders(SwarmId::PLAYER, &grid, &snapshot, || true)
        })
        .unwrap()
}

fn stocked_rotation_fixture(stock: u32) -> (App, Entity, Vec2) {
    let mut app = planning_app();
    let charger = common::spawn_projected_charger(
        &mut app,
        common::ProjectedChargerFixture {
            cell: IVec2::ZERO,
            amount: stock,
            ticks_since_maintained: 0,
            owner: SwarmId::PLAYER,
            defend_paint_owner: SwarmId::PLAYER,
        },
    );
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.charge.low_threshold = 60.;
        tuning.charge.max_charge = 360.;
        tuning.charge.per_pulse = 360.;
        tuning.charge.pulse_interval_ticks = 120;
        tuning.charge.drain_per_tick = 0.1;
        tuning.charge.material_per_pulse = 2;
    }
    app.update();
    let center = common::cell_world_center(IVec2::ZERO);
    let position = top_down_2d_rts_prototype_nano_swarm::nanobot::InteractionRegion::structure(
        app.world().get::<Transform>(charger).unwrap(),
    )
    .approach(center + Vec2::Y * 50.);
    (app, charger, position)
}

fn blocked_priority_rotation_fixture() -> (App, Entity, Entity, Vec2) {
    let (mut app, charger, ready) = stocked_rotation_fixture(8);
    app.insert_resource(IntentGrid::new(2, 2));
    paint_defend_owned(&mut app, IVec2::ZERO);
    common::spawn_rock_rectangle(&mut app, Vec2::ZERO, Vec2::new(40., 600.));
    let priority = common::spawn_defender_at(&mut app, Vec2::new(-128., ready.y));
    *app.world_mut().get_mut::<Charge>(priority).unwrap() = Charge {
        current: 5.,
        max: 360.,
    };
    app.world_mut().run_schedule(FixedFirst);
    (app, charger, priority, ready)
}

#[test]
fn unreachable_priority_defender_yields_live_and_forecast_rotation() {
    let (mut app, charger, priority, ready) = blocked_priority_rotation_fixture();
    let reachable = common::spawn_defender_at(&mut app, ready);
    *app.world_mut().get_mut::<Charge>(reachable).unwrap() = Charge {
        current: 30.,
        max: 360.,
    };

    assert_eq!(forecast_for(&mut app, &[priority, reachable]), [reachable]);
    for _ in 0..60 {
        app.update();
        if app.world().get::<ChargerAssignment>(reachable).is_some() {
            break;
        }
    }
    assert!(app.world().get::<ChargerAssignment>(priority).is_none());
    assert_eq!(
        app.world()
            .get::<ChargerAssignment>(reachable)
            .unwrap()
            .charger,
        charger
    );
}

#[test]
fn pending_priority_defender_holds_only_one_live_rotation_slot() {
    let (mut app, charger, priority, ready) = blocked_priority_rotation_fixture();
    app.insert_resource(NavigationBudget(0));
    let first = common::spawn_defender_at(&mut app, ready);
    let second = common::spawn_defender_at(&mut app, ready);
    let on_duty = common::spawn_defender_at(&mut app, ready);
    for (defender, current) in [(first, 30.), (second, 35.), (on_duty, 360.)] {
        *app.world_mut().get_mut::<Charge>(defender).unwrap() = Charge { current, max: 360. };
    }

    app.update();
    app.update();
    assert!(
        app.world()
            .resource::<Navigation>()
            .segment_clear(ready, ready)
    );
    assert!(app.world().get::<ChargerAssignment>(priority).is_none());
    assert_eq!(
        app.world().get::<ChargerAssignment>(first).unwrap().charger,
        charger
    );
    assert!(app.world().get::<ChargerAssignment>(second).is_none());
}

#[test]
fn stocked_service_accounts_for_the_rear_defender_reaching_low_first() {
    let (mut app, charger, position) = stocked_rotation_fixture(2);
    let edge = common::spawn_defender_at(&mut app, position);
    let rear = common::spawn_defender_at(&mut app, position);
    for (defender, current) in [(edge, 61.), (rear, 60.5)] {
        *app.world_mut().get_mut::<Charge>(defender).unwrap() = Charge { current, max: 360. };
    }
    assert!(forecast_for(&mut app, &[edge]).is_empty());
    assert_eq!(forecast_for(&mut app, &[rear]), [rear]);
    for _ in 0..12 {
        app.update();
    }
    assert_eq!(
        app.world().get::<ChargerAssignment>(rear).unwrap().charger,
        charger
    );
    assert!(app.world().get::<ChargerAssignment>(edge).is_none());
}

#[test]
fn stocked_service_reserves_only_the_final_pulse_of_an_empty_active_defender() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::ChargerPulseProgress;
    let (mut app, charger, position) = stocked_rotation_fixture(4);
    let active = common::spawn_defender_at(&mut app, position);
    let waiting = common::spawn_defender_at(&mut app, position);
    app.world_mut().entity_mut(active).insert((
        Charge {
            current: 0.,
            max: 360.,
        },
        ChargerAssignment { charger },
        ChargerProgress { charger },
        ChargerPulseProgress { ticks_elapsed: 119 },
    ));
    *app.world_mut().get_mut::<Charge>(waiting).unwrap() = Charge {
        current: 60.,
        max: 360.,
    };
    assert_eq!(forecast_for(&mut app, &[waiting]), [waiting]);
    app.update();
    assert_eq!(app.world().get::<Charge>(active).unwrap().current, 360.);
    assert_eq!(app.world().get::<Charger>(charger).unwrap().amount, 2);
}

fn book_charging_defender(app: &mut App, charger: Entity, position: Vec2, elapsed: u16) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::ChargerPulseProgress;
    let entity = common::spawn_defender_at(app, position);
    app.world_mut().entity_mut(entity).insert((
        Charge {
            current: 0.,
            max: 360.,
        },
        ChargerAssignment { charger },
        ChargerProgress { charger },
        ChargerPulseProgress {
            ticks_elapsed: elapsed,
        },
    ));
    entity
}

#[test]
fn booked_rotation_releases_the_global_slot_when_its_charger_runs_dry() {
    let (mut app, charger, position) = stocked_rotation_fixture(1);
    app.world_mut().resource_mut::<Tuning>().charge.per_pulse = 80.;
    let owner = app.world().get::<OwnerSwarm>(charger).unwrap().0;
    let remote = IVec2::X;
    let alternate = common::spawn_defended_charger(&mut app, owner, SwarmId::PLAYER, remote);
    let at_alternate =
        position + common::cell_world_center(remote) - common::cell_world_center(IVec2::ZERO);
    let active = book_charging_defender(&mut app, charger, position, 119);
    let waiting = common::spawn_defender_at(&mut app, at_alternate);
    app.world_mut().get_mut::<Charge>(waiting).unwrap().current = 30.;

    let forecast = forecast_for(&mut app, &[waiting]);
    app.update();
    assert_eq!(app.world().get::<Charger>(charger).unwrap().amount, 0);
    assert!(app.world().get::<ChargerAssignment>(active).is_none());
    app.update();
    assert_eq!(
        app.world()
            .get::<ChargerAssignment>(waiting)
            .unwrap()
            .charger,
        alternate
    );
    assert_eq!(forecast, [waiting]);
}

#[test]
fn traveller_keeps_its_slot_until_arrival_checks_the_dry_charger() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::WorkBlocked;
    let (mut app, charger, position) = stocked_rotation_fixture(1);
    let owner = app.world().get::<OwnerSwarm>(charger).unwrap().0;
    let alternate = common::spawn_defended_charger(&mut app, owner, SwarmId::PLAYER, IVec2::X);
    let approach =
        position + common::cell_world_center(IVec2::X) - common::cell_world_center(IVec2::ZERO);
    book_charging_defender(&mut app, charger, position, 119);
    let traveller = common::spawn_defender_at(&mut app, position);
    app.world_mut().entity_mut(traveller).insert((
        ChargerAssignment { charger },
        WorkBlocked,
        Charge {
            current: 360.,
            max: 360.,
        },
    ));
    let contenders = [12.23, 12.27].map(|current| {
        let entity = common::spawn_defender_at(&mut app, approach);
        app.world_mut()
            .entity_mut(entity)
            .insert(Charge { current, max: 360. });
        entity
    });

    let forecast = forecast_for(&mut app, &contenders);
    app.update();
    assert_eq!(app.world().get::<Charger>(charger).unwrap().amount, 0);
    assert!(app.world().get::<ChargerAssignment>(traveller).is_some());
    app.update();
    assert_eq!(
        app.world()
            .get::<ChargerAssignment>(contenders[0])
            .unwrap()
            .charger,
        alternate
    );
    assert!(app.world().get::<ChargerAssignment>(traveller).is_none());
    assert!(
        app.world()
            .get::<ChargerAssignment>(contenders[1])
            .is_none()
    );
    app.update();
    assert_eq!(
        app.world()
            .get::<ChargerAssignment>(contenders[1])
            .unwrap()
            .charger,
        alternate
    );
    assert_eq!(forecast, [contenders[0]]);
}

#[test]
fn stranded_defender_takes_the_alternate_charger_before_a_later_low_defender() {
    let (mut app, charger, position) = stocked_rotation_fixture(1);
    let owner = app.world().get::<OwnerSwarm>(charger).unwrap().0;
    let alternate = common::spawn_defended_charger(&mut app, owner, SwarmId::PLAYER, IVec2::X);
    app.world_mut()
        .get_mut::<Charger>(alternate)
        .unwrap()
        .amount = 1;
    let approach =
        position + common::cell_world_center(IVec2::X) - common::cell_world_center(IVec2::ZERO);
    book_charging_defender(&mut app, charger, position, 119);
    let stranded = common::spawn_defender_at(&mut app, approach);
    app.world_mut().entity_mut(stranded).insert((
        ChargerAssignment { charger },
        Charge {
            current: 20.,
            max: 360.,
        },
    ));
    let target = common::spawn_defender_at(&mut app, approach);
    app.world_mut().entity_mut(target).insert(Charge {
        current: 100.,
        max: 360.,
    });
    let reserve = common::spawn_defender_at(&mut app, approach);
    app.world_mut().entity_mut(reserve).insert(Charge {
        current: 360.,
        max: 360.,
    });
    let forecast = forecast_for(&mut app, &[target]);
    let rescued = forecast_for(&mut app, &[stranded]);

    app.update();
    app.update();
    app.update();
    assert_eq!(
        app.world()
            .get::<ChargerAssignment>(stranded)
            .unwrap()
            .charger,
        alternate
    );
    assert_eq!(rescued, [stranded]);
    assert!(
        forecast.is_empty(),
        "the earlier rotation spends the only remaining mineral"
    );
}

#[test]
fn interrupted_charger_travel_rebooks_from_the_release_position() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{InteractionRegion, RemainingTravel};

    let mut app = common::sim_app_with_movement();
    app.add_plugins(ChargePlugin);
    let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let origin_cell = IVec2::ZERO;
    let alternate_cell = IVec2::X;
    let destination_cell = 2 * IVec2::X;
    let [origin_site, alternate, destination] = [origin_cell, alternate_cell, destination_cell]
        .map(|cell| {
            let charger = common::spawn_defended_charger(&mut app, owner, SwarmId::PLAYER, cell);
            app.world_mut().get_mut::<Charger>(charger).unwrap().amount = 1;
            charger
        });
    app.world_mut()
        .get_mut::<Transform>(alternate)
        .unwrap()
        .translation
        .y += 180.;
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.logistics.bot_speed = 5.;
        tuning.charge.low_threshold = 14.;
        tuning.charge.drain_per_tick = 0.1;
        tuning.charge.pulse_interval_ticks = 120;
        tuning.charge.per_pulse = 360.;
        tuning.charge.material_per_pulse = 1;
        tuning.charge.max_defenders_per_charger = 1;
    }
    app.update();

    let origin = common::cell_world_center(origin_cell);
    let target_position =
        InteractionRegion::structure(app.world().get::<Transform>(origin_site).unwrap())
            .approach(origin + Vec2::Y * 100.);
    let trip_start = origin + Vec2::splat(80.);
    let destination_region =
        InteractionRegion::structure(app.world().get::<Transform>(destination).unwrap());
    let booked_position =
        destination_region.approach(common::cell_world_center(destination_cell) + Vec2::Y * 100.);
    book_charging_defender(&mut app, destination, booked_position, 50);
    let traveller = common::spawn_defender_at(&mut app, trip_start);
    app.world_mut().entity_mut(traveller).insert((
        ChargerAssignment {
            charger: destination,
        },
        destination_region.movement_from(trip_start),
        Charge {
            current: 13.,
            max: 360.,
        },
    ));
    let target = common::spawn_defender_at(&mut app, target_position);
    app.world_mut().entity_mut(target).insert(Charge {
        current: 24.,
        max: 360.,
    });
    let reserve = common::spawn_defender_at(&mut app, origin - Vec2::Y * 100.);
    app.world_mut().entity_mut(reserve).insert(Charge {
        current: 360.,
        max: 360.,
    });

    // Take the forecast while the traveller is still nearer the origin Charger.
    for _ in 0..10 {
        app.update();
    }
    assert!(app.world().get::<RemainingTravel>(traveller).is_some());
    let forecast = forecast_for(&mut app, &[target]);

    for _ in 0..62 {
        app.update();
    }
    assert_eq!(app.world().get::<Charger>(destination).unwrap().amount, 0);
    assert_eq!(
        app.world()
            .get::<ChargerAssignment>(traveller)
            .unwrap()
            .charger,
        alternate
    );
    for _ in 0..150 {
        app.update();
    }
    assert_eq!(app.world().get::<Charger>(origin_site).unwrap().amount, 0);
    assert!(app.world().get::<Charge>(target).unwrap().current > 300.);
    assert_eq!(forecast, [target]);
}

fn spawn_expiring_defender(app: &mut App, position: Vec2) -> Entity {
    let entity = common::spawn_defender_at(app, position);
    let elapsed = app
        .world()
        .resource::<Tuning>()
        .charge
        .empty_damage_interval_ticks
        - 1;
    app.world_mut().entity_mut(entity).insert((
        Charge {
            current: 0.,
            max: 360.,
        },
        Health { current: 1, max: 1 },
        EmptyChargeProgress {
            ticks_elapsed: elapsed,
        },
    ));
    entity
}

#[test]
fn valid_admission_protects_an_empty_defender_until_its_first_pulse() {
    use bevy::ecs::system::RunSystemOnce;

    let (mut app, charger, position) = stocked_rotation_fixture(0);
    let transform = *app.world().get::<Transform>(charger).unwrap();
    let center = transform.translation.truncate();
    let region = InteractionRegion::structure(&transform);
    let expired = spawn_expiring_defender(&mut app, region.approach(center - Vec2::Y * 100.));
    let rescued = spawn_expiring_defender(&mut app, position);
    for (defender, offset) in [(expired, 1), (rescued, 2)] {
        app.world_mut()
            .get_mut::<EmptyChargeProgress>(defender)
            .unwrap()
            .ticks_elapsed -= offset;
    }
    app.add_systems(
        FixedUpdate,
        (
            move_velocity_system.in_set(NanobotSimulationSet::Movement),
            hauler_delivery_system.after(defender_charger_work_system),
        ),
    );
    let hauler = common::spawn_hauler_at(&mut app, region.approach(center + Vec2::X * 100.));
    let interval = app
        .world()
        .resource::<Tuning>()
        .logistics
        .material_work_ticks;
    app.world_mut().entity_mut(hauler).insert((
        Cargo {
            kind: ResourceKind::Minerals,
            amount: 4,
        },
        HaulerAssignment {
            source: Entity::PLACEHOLDER,
            sink: charger,
            pickup_role: StockpileRole::Source,
        },
        LogisticsReservation {
            source_remaining: 0,
            ..LogisticsReservation::new(Entity::PLACEHOLDER, charger, ResourceKind::Minerals, 4)
        },
        MaterialWorkProgress {
            ticks_elapsed: interval - 1,
        },
    ));

    app.world_mut()
        .run_system_once(charger_auto_creation_system)
        .unwrap();
    assert_eq!(
        app.world()
            .get::<ChargerServiceReservation>(charger)
            .unwrap()
            .defenders(),
        [rescued.to_bits()]
    );

    app.update();
    assert!(app.world().get::<Charger>(charger).unwrap().amount > 0);
    assert_eq!(app.world().get::<Health>(expired).unwrap().current, 1);
    assert!(app.world().get::<ChargerAssignment>(expired).is_none());
    assert!(app.world().get::<ChargerAssignment>(rescued).is_none());

    app.update();
    assert_eq!(app.world().get::<Health>(expired).unwrap().current, 0);
    assert!(app.world().get::<ChargerAssignment>(expired).is_none());
    assert_eq!(
        app.world()
            .get::<ChargerAssignment>(rescued)
            .unwrap()
            .charger,
        charger
    );
    assert_eq!(app.world().get::<Charge>(rescued).unwrap().current, 0.);

    for _ in 0..130 {
        app.update();
        if app.world().get::<Charge>(rescued).unwrap().current > 0. {
            break;
        }
    }
    assert_eq!(app.world().get::<Health>(rescued).unwrap().current, 1);
    assert!(app.world().get::<Charge>(rescued).unwrap().current > 0.);
}

#[test]
fn delayed_supply_skips_expiring_defender_before_capping_reservations() {
    let mut app = planning_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    let center = common::cell_world_center(cell);
    paint_defend_owned(&mut app, cell);
    common::spawn_worker_at(&mut app, center + Vec2::Y * 150.);
    common::spawn_charger_supply(&mut app, swarm, center + Vec2::X * 210.);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.construction.work_ticks = 300;
        tuning.logistics.material_work_ticks = 8;
        tuning.charge.max_charge = 360.;
        tuning.charge.low_threshold = 60.;
        tuning.charge.drain_per_tick = 0.1;
        tuning.charge.per_pulse = 360.;
    }

    let expiring = common::spawn_defender_at(&mut app, center);
    *app.world_mut().get_mut::<Charge>(expiring).unwrap() = Charge {
        current: 20.,
        max: 360.,
    };
    app.world_mut().get_mut::<Health>(expiring).unwrap().current = 1;
    for _ in 0..60 {
        app.update();
    }
    assert_eq!(app.world().get::<Health>(expiring).unwrap().current, 1);
    assert_eq!(planned_charger_count(app.world_mut()), 0);

    let survivor = common::spawn_defender_at(&mut app, center);
    *app.world_mut().get_mut::<Charge>(survivor).unwrap() = Charge {
        current: 21.,
        max: 360.,
    };
    for _ in 0..60 {
        app.update();
        if planned_charger_count(app.world_mut()) > 0 {
            break;
        }
    }
    assert_eq!(app.world().get::<Health>(expiring).unwrap().current, 1);
    assert_eq!(planned_charger_count(app.world_mut()), 1);
}

#[test]
fn expired_contender_leaves_the_next_booked_slot_to_a_living_defender() {
    let (mut app, charger, position) = stocked_rotation_fixture(4);
    book_charging_defender(&mut app, charger, position, 119);
    let expired = spawn_expiring_defender(&mut app, position);
    let waiting = common::spawn_defender_at(&mut app, position);
    app.world_mut().get_mut::<Charge>(waiting).unwrap().current = 20.;

    let forecast = forecast_for(&mut app, &[waiting]);
    app.update();
    assert_eq!(app.world().get::<Health>(expired).unwrap().current, 0);
    app.update();
    assert!(app.world().get::<ChargerAssignment>(waiting).is_some());
    assert_eq!(forecast, [waiting]);
}

#[test]
fn empty_charge_casualty_shrinks_the_global_cap_before_readmission() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::WorkBlocked;
    let (mut app, charger, position) = stocked_rotation_fixture(100);
    let blocked = book_charging_defender(&mut app, charger, position, 0);
    app.world_mut().entity_mut(blocked).insert(WorkBlocked);
    book_charging_defender(&mut app, charger, position, 119);
    let expired = spawn_expiring_defender(&mut app, position);
    let waiting = common::spawn_defender_at(&mut app, position);
    app.world_mut().get_mut::<Charge>(waiting).unwrap().current = 30.;

    let forecast = forecast_for(&mut app, &[waiting]);
    app.update();
    assert_eq!(app.world().get::<Health>(expired).unwrap().current, 0);
    app.update();
    assert!(app.world().get::<ChargerAssignment>(waiting).is_none());
    assert!(
        forecast.is_empty(),
        "the remaining active rotation occupies the only slot"
    );
}

#[test]
fn planned_service_accounts_for_two_pulses_spent_before_the_far_defender_arrives() {
    let (mut app, charger, near) = stocked_rotation_fixture(4);
    let owner = app.world().get::<OwnerSwarm>(charger).unwrap().0;
    let far = common::cell_world_center(IVec2::X);
    paint_defend_owned(&mut app, IVec2::X);
    common::spawn_worker_at(&mut app, far + Vec2::Y * 150.);
    common::spawn_charger_supply(&mut app, owner, far + Vec2::X * 210.);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.construction.work_ticks = 240;
        tuning.logistics.material_work_ticks = 24;
        tuning.charge.pulse_interval_ticks = 12;
        tuning.charge.per_pulse = 80.;
    }
    for (index, position) in [near, far, near, far].into_iter().enumerate() {
        let entity = common::spawn_defender_at(&mut app, position);
        app.world_mut().entity_mut(entity).insert(Charge {
            current: if index < 2 { 70. } else { 360. },
            max: 360.,
        });
    }
    for _ in 0..70 {
        app.update();
    }
    assert_eq!(app.world().get::<Charger>(charger).unwrap().amount, 4);
    assert_eq!(
        planned_charger_count(app.world_mut()),
        1,
        "the far Defender needs another site before either rotation starts"
    );
}

#[test]
fn stocked_charger_behind_a_long_detour_leaves_local_service_demand() {
    use top_down_2d_rts_prototype_nano_swarm::terrain::RockFormation;

    let mut app = planning_app();
    app.insert_resource(IntentGrid::new(16, 16));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let local = IVec2::NEG_X;
    let remote = IVec2::ZERO;
    paint_defend_owned(&mut app, local);
    paint_defend_owned(&mut app, remote);
    app.world_mut().spawn((
        RockFormation::Rectangle {
            half: Vec2::new(44.0, 1_900.0),
        },
        Transform::from_xyz(0.0, 256.0, 0.0),
    ));
    let defender = common::spawn_defender_in_cell(&mut app, local);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.construction.work_ticks = 300;
        tuning.logistics.material_work_ticks = 24;
        tuning.charge.low_threshold = 60.0;
        tuning.charge.drain_per_tick = 0.1;
        tuning.charge.per_pulse = 360.0;
        tuning.charge.max_charge = 360.0;
    }
    *app.world_mut().get_mut::<Charge>(defender).unwrap() = Charge {
        current: 86.0,
        max: 360.0,
    };
    let charger = common::spawn_operational_charger_at(&mut app, remote, 12);
    app.world_mut()
        .entity_mut(charger)
        .insert(OwnerSwarm(swarm));
    let center = common::cell_world_center(local);
    common::spawn_worker_at(&mut app, center + Vec2::Y * 150.0);
    common::spawn_charger_supply(&mut app, swarm, center - Vec2::X * 180.0);

    for _ in 0..220 {
        app.update();
        if planned_charger_count(app.world_mut()) > 0 {
            break;
        }
    }
    assert!(app.world().get::<Charge>(defender).unwrap().current > 60.0,);
    let world = app.world_mut();
    let plan = world
        .query::<&PlannedStructure>()
        .iter(world)
        .find(|plan| plan.kind == PlannedKind::Charger)
        .expect("a Charger that misses the Defender's deadline leaves demand for local capacity");
    assert_eq!(plan.cell, local);
}

#[test]
fn stalled_charger_reservation_allows_one_replacement_and_preserves_paint() {
    let mut app = planning_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    paint_defend_owned(&mut app, cell);
    let center = common::cell_world_center(cell);
    common::spawn_worker_at(&mut app, center + Vec2::Y * 150.0);
    common::spawn_charger_supply(&mut app, swarm, center + Vec2::X * 210.0);
    let defender = common::spawn_defender_in_cell(&mut app, cell);
    let original = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut()
        .entity_mut(original)
        .insert(OwnerSwarm(swarm));
    let tick = |app: &mut App| {
        app.world_mut().get_mut::<Charge>(defender).unwrap().current = 0.6;
        app.update();
    };

    for _ in 0..720 {
        tick(&mut app);
    }
    assert_eq!(
        planned_charger_count(app.world_mut()),
        1,
        "construction still has its grace window"
    );
    for _ in 0..1_700 {
        tick(&mut app);
    }
    assert_eq!(
        planned_charger_count(app.world_mut()),
        2,
        "one replacement must cover a plausible recovery without creating another when it stalls"
    );
    assert!(app.world().get::<PlannedStructure>(original).is_some());
    assert!(
        app.world()
            .resource::<IntentGrid>()
            .cell(cell)
            .unwrap()
            .has_owned(IntentKind::Defend, SwarmId::PLAYER,)
    );
}

#[test]
fn pending_capacity_beyond_rotation_cap_suppresses_another_plan() {
    let mut app = planning_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    paint_defend_owned(&mut app, cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    common::spawn_worker_at(&mut app, Vec2::new(120.0, 252.0));
    common::spawn_charger_supply(&mut app, swarm, Vec2::new(450.0, 252.0));
    for _ in 0..4 {
        let defender = common::spawn_defender_at(&mut app, common::cell_world_center(cell));
        app.world_mut()
            .entity_mut(defender)
            .get_mut::<Charge>()
            .expect("Defender has Charge")
            .current = Tuning::default().charge.low_threshold;
    }

    for _ in 0..100 {
        app.update();
    }

    assert_eq!(
        planned_charger_count(app.world_mut()),
        1,
        "two simultaneous rotation slots fit within one pending three-user Charger",
    );
}

#[test]
fn pending_reservation_publishes_only_the_remaining_rotation_slots() {
    let mut app = planning_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    let center = common::cell_world_center(cell);
    paint_defend_owned(&mut app, cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert((
        OwnerSwarm(swarm),
        PlannedStructure::new(PlannedKind::Charger, cell).with_work_budget(300),
    ));
    common::spawn_worker_at(&mut app, center - Vec2::X * 150.0);
    common::spawn_charger_supply(&mut app, swarm, center + Vec2::X * 300.0);
    app.world_mut()
        .resource_mut::<Tuning>()
        .logistics
        .material_work_ticks = 8;
    let second = common::spawn_defender_at(&mut app, center);
    let priority = common::spawn_defender_at(&mut app, center);
    let casualty = common::spawn_defender_at(&mut app, center);
    common::spawn_defender_at(&mut app, center);
    for (entity, charge) in [(second, 0.4), (priority, 0.3)] {
        app.world_mut().get_mut::<Charge>(entity).unwrap().current = charge;
    }
    for _ in 0..20 {
        app.update();
    }
    let advertised = |world: &World| {
        world
            .get::<ChargerServiceReservation>(plan)
            .unwrap()
            .defenders()
            .to_vec()
    };
    assert_eq!(advertised(app.world()).len(), 2);

    app.insert_resource(NavigationBudget(0));
    common::spawn_rock_rectangle(&mut app, center + Vec2::X * 135.0, Vec2::new(12.0, 450.0));
    app.world_mut().get_mut::<Health>(casualty).unwrap().current = 0;
    for _ in 0..20 {
        app.update();
    }
    assert!(app.world().resource::<Navigation>().work().pending > 0);
    assert_eq!(advertised(app.world()), [priority.to_bits()]);
}

#[test]
fn rotation_cap_limits_pending_charger_capacity() {
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    paint_defend_owned(&mut app, cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    common::spawn_charger_supply(&mut app, swarm, Vec2::new(450.0, 252.0));
    for _ in 0..8 {
        let defender = common::spawn_defender_in_cell(&mut app, cell);
        app.world_mut()
            .entity_mut(defender)
            .get_mut::<Charge>()
            .expect("Defender has Charge")
            .current = Tuning::default().charge.low_threshold;
    }

    for _ in 0..240 {
        app.update();
        if planned_charger_count(app.world_mut()) >= 2 {
            break;
        }
    }

    assert_eq!(
        planned_charger_count(app.world_mut()),
        2,
        "four simultaneous rotation slots need two three-user Chargers, not capacity for all eight low-Charge Defenders",
    );
}

#[test]
fn supplied_charger_avoids_a_deposit_in_owned_defend_paint() {
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let initial_cell = IVec2::ZERO;
    let nearest_cell = IVec2::new(3, 0);
    paint_defend_owned(&mut app, initial_cell);
    paint_defend_owned(&mut app, nearest_cell);
    let defender = common::spawn_defender_in_cell(&mut app, initial_cell);
    let nearest_center = common::cell_world_center(nearest_cell);
    app.world_mut()
        .entity_mut(defender)
        .insert(Transform::from_translation(nearest_center.extend(0.0)))
        .get_mut::<Charge>()
        .expect("Defender has Charge")
        .current = Tuning::default().charge.low_threshold;
    common::spawn_charger_supply(&mut app, swarm, nearest_center + 220.0 * Vec2::X);
    let deposit_radius = 32.0;
    common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: nearest_center,
            amount: 20,
            capacity: 20,
            radius: deposit_radius,
        },
    );

    for _ in 0..100 {
        app.update();
        if planned_charger_count(app.world_mut()) >= 1 {
            break;
        }
    }

    let world = app.world_mut();
    let (planned, transform) = world
        .query::<(&PlannedStructure, &Transform)>()
        .iter(world)
        .find(|(planned, _)| planned.kind == PlannedKind::Charger)
        .expect("low-Charge Defender creates a Charger plan");
    assert_eq!(
        planned.cell, nearest_cell,
        "the nearby Defend cell is supplyable and avoids the deposit",
    );
    assert!(
        transform.translation.truncate().distance(nearest_center)
            >= deposit_radius + BUILDING_FOOTPRINT_RADIUS + BUILDING_FOOTPRINT_PADDING,
        "planned Charger must not overlap the Resource Deposit",
    );
}

#[test]
fn newly_planned_charger_waits_for_next_regional_allocation_pass() {
    let mut app = build_app();
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ZERO;
    paint_defend_owned(&mut app, cell);
    common::spawn_charger_supply(
        &mut app,
        swarm,
        common::cell_world_center(cell) + 220.0 * Vec2::X,
    );
    let _defender = common::spawn_low_charge_defender_in_cell(&mut app, cell);
    let worker = common::spawn_worker_at(&mut app, common::cell_world_center(cell));

    // Charger demand runs after the current allocation acquisition, so the
    // newly created plan cannot be claimed until the next projection pass.
    for _ in 0..100 {
        app.update();
        if planned_charger_count(app.world_mut()) >= 1 {
            break;
        }
    }
    let plan = {
        let world = app.world_mut();
        world
            .query::<(Entity, &PlannedStructure)>()
            .iter(world)
            .find_map(|(entity, planned)| (planned.kind == PlannedKind::Charger).then_some(entity))
            .expect("unserved low Charge must create a planned Charger")
    };
    assert!(
        app.world()
            .entity(worker)
            .get::<PlannedStructureClaim>()
            .is_none(),
        "the new plan must not be claimed during the creation tick"
    );

    for _ in 0..20 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(plan)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    assert_eq!(
        app.world()
            .entity(plan)
            .get::<PlannedStructure>()
            .unwrap()
            .active_worker(),
        Some(worker),
        "regional acquisition must claim the plan once its budgeted route resolves"
    );
    assert_eq!(
        app.world()
            .entity(worker)
            .get::<PlannedStructureClaim>()
            .unwrap()
            .target,
        plan,
    );
}

#[test]
fn planned_charger_uses_planned_visual_color() {
    // Acceptance: "Planned Structures are visibly distinct
    // from completed structures" (issue #21's visual
    // contract carries over to the new Charger kind). A
    // freshly planned Charger must use the planned visual
    // color so the player can tell it is not yet built.
    let mut app = build_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::new(0, 0);
    paint_defend_owned(&mut app, cell);
    common::spawn_charger_supply(
        &mut app,
        swarm,
        common::cell_world_center(cell) + 220.0 * Vec2::X,
    );
    let _defender = common::spawn_low_charge_defender_in_cell(&mut app, cell);

    for _ in 0..100 {
        app.update();
        if planned_charger_count(app.world_mut()) >= 1 {
            break;
        }
    }

    let world = app.world_mut();
    let mut q = world.query::<(&PlannedStructure, &Sprite)>();
    let (planned, sprite) = q
        .iter(world)
        .find(|(p, _)| p.kind == PlannedKind::Charger)
        .expect("Planned Charger must exist");
    assert_eq!(planned.cell, cell);
    assert_eq!(
        sprite.color,
        planned_visual_color(),
        "Planned Charger must use the planned visual color"
    );
}

#[test]
fn planned_charger_is_owned_by_swarm_that_painted_defend_cell() {
    // Acceptance: "Planned Charger placement follows
    // owned-space constraints suitable for defense
    // support." The plan is stamped with the
    // `OwnerSwarm` of the swarm that painted the Defend
    // cell. Player-painted cells produce player-owned plans.
    let mut app = build_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::new(0, 0);
    paint_defend_owned(&mut app, cell);
    common::spawn_charger_supply(
        &mut app,
        swarm,
        common::cell_world_center(cell) + 220.0 * Vec2::X,
    );
    let _defender = common::spawn_low_charge_defender_in_cell(&mut app, cell);

    for _ in 0..100 {
        app.update();
        if planned_charger_count(app.world_mut()) >= 1 {
            break;
        }
    }

    let world = app.world_mut();
    let mut q = world.query::<(&PlannedStructure, &OwnerSwarm)>();
    let (planned, owner) = q
        .iter(world)
        .find(|(p, _)| p.kind == PlannedKind::Charger)
        .expect("Planned Charger must exist");
    assert_eq!(planned.kind, PlannedKind::Charger);
    assert_eq!(
        owner.0, swarm,
        "Planned Charger must be owned by the swarm that painted the Defend cell"
    );
}

#[test]
fn forecast_plans_for_each_swarm_only_in_its_owned_defend_paint() {
    let mut app = planning_app();
    common::spawn_worker_at(&mut app, Vec2::new(-1024.0, -1024.0));
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_id = SwarmId(11);
    let opponent_builder = common::spawn_worker_at(&mut app, Vec2::new(1024.0, -1024.0));
    app.world_mut()
        .entity_mut(opponent_builder)
        .insert(SwarmMember::new(opponent_id));
    let opponent = app
        .world_mut()
        .spawn((Swarm {}, opponent_id, Transform::default()))
        .id();
    let player_cell = IVec2::new(-1, 0);
    let opponent_cell = IVec2::new(1, 0);
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(player_cell, IntentKind::Defend, SwarmId::PLAYER);
        grid.paint(opponent_cell, IntentKind::Defend, opponent_id);
    }
    for (owner, cell) in [(player, player_cell), (opponent, opponent_cell)] {
        common::spawn_charger_supply(
            &mut app,
            owner,
            common::cell_world_center(cell) + 220.0 * Vec2::X,
        );
    }
    let tuning = Tuning::default();
    let horizon = tuning.construction.work_ticks + 600;
    let forecast_charge =
        tuning.charge.low_threshold + tuning.charge.drain_per_tick * horizon as f32;
    let player_defender =
        common::spawn_defender_at(&mut app, common::cell_world_center(player_cell));
    app.world_mut()
        .entity_mut(player_defender)
        .get_mut::<Charge>()
        .expect("player Defender has Charge")
        .current = forecast_charge;
    let opponent_defender =
        common::spawn_defender_at(&mut app, common::cell_world_center(opponent_cell));
    app.world_mut()
        .entity_mut(opponent_defender)
        .insert(SwarmMember::new(opponent_id));
    app.world_mut()
        .entity_mut(opponent_defender)
        .get_mut::<Charge>()
        .expect("opponent Defender has Charge")
        .current = forecast_charge;

    for _ in 0..240 {
        app.update();
        if planned_charger_count(app.world_mut()) >= 2 {
            break;
        }
    }

    let world = app.world_mut();
    let placements = world
        .query::<(&PlannedStructure, &OwnerSwarm)>()
        .iter(world)
        .filter_map(|(planned, owner)| {
            (planned.kind == PlannedKind::Charger).then_some((owner.0, planned.cell))
        })
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        placements,
        std::collections::HashSet::from([(player, player_cell), (opponent, opponent_cell)])
    );
}

#[test]
fn no_planned_charger_without_demand() {
    // Defend paint alone does not create Charger service need.
    let mut app = build_app();
    let _swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::new(0, 0);
    paint_defend_owned(&mut app, cell);
    // No low-Charge Defender exists.

    app.update();

    assert_eq!(
        planned_charger_count(app.world_mut()),
        0,
        "no Planned Charger must emerge without low-Charge service need"
    );
    assert_eq!(
        charger_count(app.world_mut()),
        0,
        "no Charger must emerge without low-Charge service need"
    );
}

#[test]
fn idle_worker_claims_planned_charger() {
    // Acceptance: "One Worker builds the Planned Charger
    // to completion." The "claim" half of the contract:
    // an idle Worker at the planned cell receives a
    // `PlannedStructureClaim` aimed at the plan, and the
    // plan records the worker as its `active_worker`.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let cell_center = common::cell_world_center(cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    let worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);

    for _ in 0..20 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(plan)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    let world = app.world();
    let claim = world
        .entity(worker)
        .get::<PlannedStructureClaim>()
        .expect("idle worker must claim the planned Charger");
    assert_eq!(claim.target, plan);
    let planned = world.entity(plan).get::<PlannedStructure>().unwrap();
    assert_eq!(
        planned.active_worker(),
        Some(worker),
        "planned Charger must record the worker as active_worker"
    );
}

#[test]
fn only_one_worker_claims_a_planned_charger() {
    // "Other Workers do not work on an already claimed
    // Planned Structure" (issue #21's reservation
    // contract carries over to the new Charger kind).
    // Two idle workers, one planned Charger: exactly one
    // worker holds the claim.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let cell_center = common::cell_world_center(cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    let worker_a = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    let worker_b = common::spawn_worker_at(&mut app, cell_center - Vec2::X * 68.0);

    for _ in 0..20 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(plan)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    let world = app.world();
    let planned = world.entity(plan).get::<PlannedStructure>().unwrap();
    let active = planned
        .active_worker()
        .expect("planned Charger must be claimed");
    assert!(
        active == worker_a || active == worker_b,
        "active worker must be one of the two idle workers"
    );
    let claim_count = (world
        .entity(worker_a)
        .get::<PlannedStructureClaim>()
        .is_some() as u32)
        + (world
            .entity(worker_b)
            .get::<PlannedStructureClaim>()
            .is_some() as u32);
    assert_eq!(
        claim_count, 1,
        "exactly one worker must hold the planned Charger claim; got {claim_count}"
    );
}

#[test]
fn worker_builds_planned_charger_to_completion() {
    // Acceptance: "One Worker builds the Planned Charger
    // to completion." A Worker at the cell claims the
    // plan, spends `Tuning::default().construction.work_ticks` ticks of
    // worker time, and the plan promotes to an empty
    // `Charger`. The visual flips to the completed color.
    // `OwnerSwarm` remains through promotion.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let cell_center = common::cell_world_center(cell);
    let swarm = common::spawn_swarm_at(&mut app, cell_center);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    // OwnerSwarm is normally stamped by the auto-creation
    // system; for this test-driven flow we stamp it
    // ourselves so the promotion path's preservation
    // contract is exercised.
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    let _worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    let ledger_before = app
        .world()
        .resource::<ResourceLedger>()
        .total_for(SwarmId::PLAYER, ResourceKind::Minerals);

    // Allow queued access validation after the Worker finishes construction.
    let build_ticks = 1 + Tuning::default().construction.work_ticks as usize + 1;
    for _ in 0..build_ticks + 100 {
        app.update();
        if app.world().get::<PlannedStructure>(plan).is_none() {
            break;
        }
    }

    let world = app.world();
    // The plan is gone, replaced by a real Charger.
    assert!(
        world.entity(plan).get::<PlannedStructure>().is_none(),
        "PlannedStructure must be removed on completion"
    );
    let charger = world
        .entity(plan)
        .get::<Charger>()
        .expect("completion must replace PlannedStructure with a Charger");
    assert_eq!(
        charger.cell, cell,
        "completed Charger must record the plan's cell"
    );
    assert_eq!(charger.amount, 0, "completed Charger must start empty");
    assert!(
        !charger.has_supply(),
        "empty completed Charger cannot supply charge"
    );
    assert_eq!(
        world
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        ledger_before,
        "Charger completion must not seed the resource ledger",
    );
    // Visual flipped to the completed color.
    let sprite = world
        .entity(plan)
        .get::<Sprite>()
        .expect("completed Charger must carry a Sprite");
    assert_eq!(
        sprite.color,
        completed_visual_color(),
        "completed Charger must use the completed visual color"
    );
    // OwnerSwarm is preserved through the promotion so
    // the completed charger keeps the swarm that painted
    // the Defend cell.
    let owner = world
        .entity(plan)
        .get::<OwnerSwarm>()
        .expect("OwnerSwarm must be preserved on Charger promotion");
    assert_eq!(
        owner.0, swarm,
        "completed Charger must keep the plan's OwnerSwarm"
    );
}

#[test]
fn completed_planned_charger_provides_charge_to_defenders() {
    // Acceptance: "Completed Chargers provide charge
    // resupply through existing Charger behavior." A
    // Planned Charger is built by a Worker, then a
    // low-charge Defender in the same cell rotates to the completed Charger,
    // refills its charge, and returns to current allocation. The end-to-end
    // sustain loop runs through the existing charge
    // systems (rotation, arrive, work) without any new
    // wiring.
    let mut app = build_app();
    app.add_plugins(MaintenancePlugin);
    let cell = IVec2::new(0, 0);
    let cell_center = common::cell_world_center(cell);
    let swarm = common::spawn_swarm_at(&mut app, cell_center);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    let _worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    let defender = common::spawn_defender_at(&mut app, cell_center - Vec2::X * 68.0);
    // The test-driven flow bypasses automatic planning, so paint the Defend
    // cell directly to make the completed Charger operational.
    paint_defend_owned(&mut app, cell);

    // Build the plan first. 1 tick claim+arrive,
    // Tuning::default().construction.work_ticks ticks of work, +1 for
    // the promotion tick.
    let build_ticks = 1 + Tuning::default().construction.work_ticks as usize + 1;
    for _ in 0..build_ticks + 100 {
        app.update();
        if app.world().get::<PlannedStructure>(plan).is_none() {
            break;
        }
    }
    // Completed chargers begin empty. Top up this focused charge-loop
    // fixture directly; logistics delivery is covered below.
    {
        let w = &mut app.world_mut();
        let mut q = w.query::<&mut Charger>();
        let mut charger = q.single_mut(w).expect("completed Charger must exist");
        charger.amount = charger.capacity;
    }
    // The charger is now a real Charger. Find its entity
    // by querying for `(Entity, &Charger)` so the query
    // state yields the entity handle directly.
    let charger_entity = {
        let world = app.world_mut();
        let mut q = world.query::<(Entity, &Charger)>();
        q.iter(world)
            .next()
            .map(|(e, _)| e)
            .expect("completed Charger entity must exist")
    };

    // Put the Defender into a low-Charge state so the rotation chain picks it up.
    {
        let w = &mut app.world_mut();
        let mut entity = w.entity_mut(defender);
        let mut c = entity.get_mut::<Charge>().expect("defender has Charge");
        c.current = Tuning::default().charge.low_threshold;
    }

    // Drive through the shipped 150-tick recharge pulses and re-entry.
    let mut charging_started = false;
    for _ in 0..7_000 {
        app.update();
        charging_started |= app.world().get::<ChargerAssignment>(defender).is_some();
        if charging_started && app.world().get::<ChargerAssignment>(defender).is_none() {
            break;
        }
    }

    // The Defender has left Charger duty with Charge above the rotation threshold.
    let world = app.world();
    assert!(
        world.entity(defender).get::<ChargerAssignment>().is_none(),
        "ChargerAssignment must be cleared after charging"
    );
    assert!(
        world.entity(defender).get::<ChargerProgress>().is_none(),
        "ChargerProgress must be cleared after charging"
    );
    let charge = world
        .entity(defender)
        .get::<Charge>()
        .expect("defender still has Charge")
        .current;
    assert!(
        charge >= Tuning::default().charge.low_threshold,
        "defender's charge must be at or above the rotation threshold after charging; got {charge}"
    );
    // The defender must reach the completed Charger before
    // the empty-charge health loss collapses them. The
    // health-loss system is gated on ChargerAssignment /
    // ChargerProgress absence, so a charging defender is
    // safe; we still assert full health to pin the
    // "planned-then-built charger behaves identically to a
    // directly-seeded one" cross-check.
    let health = world
        .entity(defender)
        .get::<Health>()
        .expect("defender still alive")
        .current;
    assert_eq!(
        health,
        Tuning::default().combat.nanobot_max_health,
        "defender must reach the completed Charger before health loss collapses them"
    );
    // The charger has been drained by the per-tick rate
    // while the defender was charging. The exact amount is
    // not pinned (it depends on how long the defender spent
    // charging), but the buffer must not be empty.
    let c = world.entity(charger_entity).get::<Charger>().unwrap();
    assert!(c.has_supply(), "charger must still have material on hand");
}

#[test]
fn hauler_delivers_to_completed_planned_charger() {
    // Acceptance: "Charger logistics support through
    // physical resources remains intact after
    // completion." A Hauler can deliver minerals to a
    // completed Charger that was originally planned and
    // built by a Worker. The logistics chain does not
    // care whether the charger was seeded directly or
    // promoted from a plan.
    let mut app = build_app();
    let cell = IVec2::new(2, 0);
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell_center = common::cell_world_center(cell);
    let plan = common::spawn_planned_charger_at_cell(&mut app, cell);
    app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
    let _worker = common::spawn_worker_at(&mut app, cell_center + Vec2::X * 68.0);
    // Terminal legs source only from same-swarm Sink stockpiles.
    let source_pos = Vec2::new(120.0, 0.0);
    let source = common::spawn_sink_stockpile(&mut app, source_pos, 1000, 1000);
    app.world_mut().entity_mut(source).insert(OwnerSwarm(swarm));
    let _hauler = common::spawn_hauler_at(&mut app, source_pos + Vec2::X * 68.0);

    // Build the plan first.
    let build_ticks = 1 + Tuning::default().construction.work_ticks as usize + 1;
    for _ in 0..build_ticks {
        app.update();
    }

    // Drive enough ticks for the hauler to walk to the
    // deposit, load, walk to the charger, and deliver.
    // The distance is ~120 world units; at bot_speed
    // 5.0 the hauler needs ~25 ticks for the one-way
    // trip. 500 is a safe margin.
    for _ in 0..4_000 {
        app.update();
    }

    let world = app.world_mut();
    let amount = {
        let mut q = world.query::<&Charger>();
        let charger = q.iter(world).next().expect("completed Charger must exist");
        charger.amount
    };
    assert!(
        amount > 0,
        "hauler must deliver minerals to initially empty completed Charger; got {amount}"
    );
}
