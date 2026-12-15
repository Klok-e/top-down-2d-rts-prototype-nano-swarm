//! Automatic placement uses the same access and retry policy as completion.
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        OwnerSwarm, PlannedKind, PlannedStructure, Swarm, SwarmId,
        construction_access::ConstructionAccess,
    },
    navigation::AccessStatus,
};
#[path = "../common/mod.rs"]
mod common;

#[test]
fn construction_access_allows_closing_an_enemy_only_connection() {
    let mut app = common::minimal_app();
    app.insert_resource(IntentGrid::new(2, 2));
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let enemy = app.world_mut().spawn((Swarm {}, SwarmId(2))).id();
    common::spawn_worker_at(&mut app, Vec2::new(108.0, 108.0));
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Build,
        SwarmId::PLAYER,
    );
    // The sole passage connects enemy Stockpiles; no friendly endpoint depends on it.
    for (center, half) in [
        (Vec2::new(252.0, -166.0), Vec2::new(36.0, 346.0)),
        (Vec2::new(252.0, 418.0), Vec2::new(36.0, 94.0)),
        (Vec2::new(36.0, 252.0), Vec2::splat(36.0)),
        (Vec2::new(468.0, 252.0), Vec2::splat(36.0)),
    ] {
        let entity = common::spawn_stockpile(&mut app, center, 0, 20);
        app.world_mut().entity_mut(entity).insert((
            Transform::from_translation(center.extend(0.0)).with_scale((half / 32.0).extend(1.0)),
            OwnerSwarm(enemy),
        ));
    }
    for _ in 0..150 {
        app.update();
        match app
            .world_mut()
            .run_system_once(|access: ConstructionAccess, grid: Res<IntentGrid>| {
                access.placement_status(
                    &access.snapshot(),
                    &grid,
                    SwarmId::PLAYER,
                    PlannedKind::PowerStation,
                    Vec2::new(252.0, 252.0),
                )
            })
            .unwrap()
        {
            AccessStatus::Accepted => return,
            AccessStatus::Pending => {}
            AccessStatus::Rejected => {
                panic!("closing a passage used only by enemy Stockpiles was rejected");
            }
        }
    }
    panic!("closing a passage used only by enemy Stockpiles must remain permissible");
}

#[test]
fn one_swarms_pending_site_does_not_mask_another_swarms_rejected_site() {
    let mut app = common::minimal_app();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::spawn_worker_at(&mut app, Vec2::splat(108.0));
    let blocker = common::spawn_stockpile(&mut app, Vec2::new(396.0, 252.0), 0, 20);
    app.world_mut()
        .entity_mut(blocker)
        .insert(OwnerSwarm(player));
    app.update();
    let (pending, rejected) = app
        .world_mut()
        .run_system_once(|access: ConstructionAccess, grid: Res<IntentGrid>| {
            let layout = access.snapshot();
            let status = |swarm, position| {
                access.placement_status(&layout, &grid, swarm, PlannedKind::PowerStation, position)
            };
            (
                status(SwarmId::PLAYER, Vec2::splat(252.0)),
                status(SwarmId(2), Vec2::new(396.0, 252.0)),
            )
        })
        .unwrap();
    assert_eq!(pending, AccessStatus::Pending);
    assert_eq!(rejected, AccessStatus::Rejected);
}

fn assert_planner_waits_for_builder(kind: PlannedKind) {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        GatherAssignment, PopulationDemandPlugin, PowerPlugin, ProductionPressure, Structure,
        StructureKind, SwarmMember, production_facility_auto_creation_system,
        sink_stockpile_demand_system, source_stockpile_demand_system,
    };
    for swarm in [SwarmId::PLAYER, SwarmId(2)] {
        let mut app = common::sim_app();
        app.insert_resource(IntentGrid::new(2, 2));
        let owner = common::spawn_swarm_at(&mut app, Vec2::new(108.0, 108.0));
        app.world_mut().entity_mut(owner).insert(swarm);
        let worker = common::spawn_worker_at(&mut app, Vec2::new(-180.0, 108.0));
        app.world_mut()
            .entity_mut(worker)
            .insert(SwarmMember(swarm));
        let wall_owner = app.world_mut().spawn((Swarm {}, SwarmId(3))).id();
        let wall = common::spawn_stockpile(&mut app, Vec2::new(-36.0, 0.0), 0, 20);
        app.world_mut().entity_mut(wall).insert((
            Transform::from_xyz(-36.0, 0.0, 0.0).with_scale(Vec3::new(1.125, 16.0, 1.0)),
            OwnerSwarm(wall_owner),
        ));
        let intent = match kind {
            PlannedKind::SourceStockpile => IntentKind::Gather,
            _ => IntentKind::Build,
        };
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(IVec2::ZERO, intent, swarm);
        match kind {
            PlannedKind::SourceStockpile => {
                let deposit = common::spawn_deposit(
                    &mut app,
                    common::DepositFixture {
                        world_pos: Vec2::new(252.0, 252.0),
                        amount: 100,
                        capacity: 100,
                        radius: 32.0,
                    },
                );
                app.world_mut()
                    .entity_mut(worker)
                    .insert(GatherAssignment::new(IVec2::ZERO, deposit));
                app.add_systems(Update, source_stockpile_demand_system);
            }
            PlannedKind::SinkStockpile => {
                common::spawn_facility_at(&mut app, owner, Vec2::new(396.0, 252.0));
                app.add_systems(Update, sink_stockpile_demand_system);
            }
            PlannedKind::ProductionFacility => {
                // The claim asks for Defenders.
                app.world_mut().resource_mut::<IntentGrid>().paint(
                    IVec2::ZERO,
                    IntentKind::Defend,
                    swarm,
                );
                app.add_plugins(PopulationDemandPlugin)
                    .init_resource::<ProductionPressure>()
                    .add_systems(Update, production_facility_auto_creation_system);
            }
            PlannedKind::PowerStation => {
                // A facility on live ground that no Filament can join plans a
                // station beside it; the Root holds the cell.
                let facility = common::spawn_facility_at(&mut app, owner, Vec2::splat(252.0));
                app.world_mut()
                    .entity_mut(facility)
                    .insert(Structure::new(StructureKind::Basic));
                common::spawn_root(&mut app, owner, Vec2::splat(468.0));
                app.add_plugins(PowerPlugin);
            }
            PlannedKind::Filament => unreachable!("Filaments never block movement"),
        }
        // The only Worker is west of a full-height wall; all painted sites
        // and demand are east of it. Deferred search must settle without a plan.
        for _ in 0..500 {
            app.update();
            assert_eq!(
                app.world_mut()
                    .query::<&PlannedStructure>()
                    .iter(app.world())
                    .count(),
                0,
                "{kind:?} must wait for a reachable builder in {swarm:?}"
            );
        }
        app.world_mut().despawn(wall);
        for _ in 0..200 {
            app.update();
            if app
                .world_mut()
                .query::<&PlannedStructure>()
                .iter(app.world())
                .next()
                .is_some()
            {
                break;
            }
        }
        let (plan, plan_owner, transform) = app
            .world_mut()
            .query::<(&PlannedStructure, &OwnerSwarm, &Transform)>()
            .single(app.world())
            .expect("opening builder access must unblock planning");
        assert_eq!(plan.kind, kind);
        assert_eq!(plan_owner.0, owner);
        assert!((36.0..=468.0).contains(&transform.translation.x));
        assert!((36.0..=468.0).contains(&transform.translation.y));
        for coordinate in [transform.translation.x, transform.translation.y] {
            assert!(((coordinate - 36.0) / 72.0).fract().abs() < 0.001);
        }
    }
}

#[test]
fn source_planner_waits_for_builder_access_for_both_swarms() {
    assert_planner_waits_for_builder(PlannedKind::SourceStockpile);
}

#[test]
fn sink_planner_waits_for_builder_access_for_both_swarms() {
    assert_planner_waits_for_builder(PlannedKind::SinkStockpile);
}

#[test]
fn production_planner_waits_for_builder_access_for_both_swarms() {
    assert_planner_waits_for_builder(PlannedKind::ProductionFacility);
}

#[test]
fn power_station_planner_waits_for_builder_access_for_both_swarms() {
    assert_planner_waits_for_builder(PlannedKind::PowerStation);
}
