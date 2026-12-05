#[path = "../common/mod.rs"]
mod common;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::nanobot::*;

#[test]
fn maintenance_suspends_when_displaced_and_resumes_outside_scaled_rotated_structure() {
    let mut app = common::sim_app();
    app.add_systems(
        Update,
        (
            worker_maintenance_arrive_system,
            worker_maintenance_work_system,
        )
            .chain(),
    );
    let target = common::spawn_structure_at(&mut app, Vec2::ZERO);
    app.world_mut().entity_mut(target).insert(
        Transform::from_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::new(2.0, 1.0, 1.0)),
    );
    app.world_mut().get_mut::<Structure>(target).unwrap().health = 20;
    let worker = common::spawn_worker_at(&mut app, Vec2::new(0.0, 100.0));
    app.world_mut()
        .entity_mut(worker)
        .insert(MaintenanceAssignment {
            cell: IVec2::ZERO,
            target,
        });
    app.update();
    assert_eq!(app.world().get::<Structure>(target).unwrap().health, 22);
    app.world_mut()
        .get_mut::<Transform>(worker)
        .unwrap()
        .translation
        .y = 140.0;
    app.update();
    assert_eq!(
        app.world().get::<Structure>(target).unwrap().health,
        22,
        "displaced worker must not repair remotely"
    );
    for _ in 0..40 {
        app.update();
        if app.world().get::<Structure>(target).unwrap().health > 22 {
            break;
        }
    }
    assert!(app.world().get::<Structure>(target).unwrap().health > 22);
    let position = app.world().get::<Transform>(worker).unwrap().translation;
    assert!(
        (98.0..=102.01).contains(&position.y),
        "body needs 34 units beyond the 64-unit rotated half extent: {position}"
    );
}

#[test]
fn gathering_preserves_cargo_on_displacement_then_unloads_outside_owned_scaled_stockpile() {
    use top_down_2d_rts_prototype_nano_swarm::resources::{ResourceDeposit, Stockpile};
    for swarm_id in [SwarmId::PLAYER, SwarmId(7)] {
        let mut app = common::sim_app();
        app.add_systems(
            Update,
            (
                worker_gather_arrive_system,
                worker_gather_extract_system,
                worker_gather_carry_assign_system,
                worker_gather_delivery_system,
            )
                .chain(),
        );
        let owner = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        app.world_mut().entity_mut(owner).insert(swarm_id);
        let deposit = common::spawn_deposit(
            &mut app,
            common::DepositFixture {
                world_pos: Vec2::ZERO,
                amount: 20,
                capacity: 20,
                radius: 64.0,
            },
        );
        let stockpile = common::spawn_stockpile(&mut app, Vec2::new(240.0, 0.0), 0, 20);
        app.world_mut().entity_mut(stockpile).insert((
            OwnerSwarm(owner),
            Transform::from_xyz(240.0, 0.0, 0.0).with_scale(Vec3::new(2.0, 1.0, 1.0)),
        ));
        let worker = common::spawn_worker_at(&mut app, Vec2::new(100.0, 0.0));
        app.world_mut().entity_mut(worker).insert((
            SwarmMember(swarm_id),
            GatherAssignment::new(IVec2::ZERO, deposit),
        ));
        for _ in 0..2_000 {
            app.update();
            if app
                .world()
                .get::<Cargo>(worker)
                .is_some_and(|cargo| cargo.amount == 1)
            {
                break;
            }
        }
        assert_eq!(
            app.world().get::<ResourceDeposit>(deposit).unwrap().amount,
            19
        );
        assert_eq!(app.world().get::<Cargo>(worker).unwrap().amount, 1);
        app.world_mut()
            .get_mut::<Transform>(worker)
            .unwrap()
            .translation
            .x = 140.0;
        app.update();
        assert_eq!(
            app.world().get::<ResourceDeposit>(deposit).unwrap().amount,
            19,
            "no remote extraction"
        );
        assert_eq!(
            app.world().get::<Cargo>(worker).unwrap().amount,
            1,
            "displacement retains cargo"
        );
        for _ in 0..2_000 {
            app.update();
            if app.world().get::<ExtractProgress>(worker).is_some() {
                let position = app
                    .world()
                    .get::<Transform>(worker)
                    .unwrap()
                    .translation
                    .truncate();
                assert!(
                    position.length() >= 98.0 - 0.01,
                    "body remains outside deposit: {position}"
                );
            }
            if app.world().get::<Stockpile>(stockpile).unwrap().amount == 4 {
                break;
            }
        }
        assert_eq!(app.world().get::<Stockpile>(stockpile).unwrap().amount, 4);
        assert_eq!(
            app.world().get::<ResourceDeposit>(deposit).unwrap().amount,
            16
        );
        let position = app.world().get::<Transform>(worker).unwrap().translation;
        assert!(
            (138.0..=142.01).contains(&position.x),
            "worker delivers beyond scaled left edge with body clearance: {position}"
        );
    }
}

#[test]
fn construction_pauses_after_displacement_and_finishes_from_exterior() {
    let mut app = common::sim_app();
    app.init_resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::construction_access::CancelledSites>();
    app.add_systems(
        Update,
        (
            worker_planned_structure_arrive_system,
            worker_planned_structure_work_system,
            top_down_2d_rts_prototype_nano_swarm::nanobot::structure_lifecycle::clear_finished_structures_system,
        )
            .chain(),
    );
    let target = common::spawn_planned_structure_at_cell(&mut app, IVec2::ZERO);
    app.world_mut()
        .entity_mut(target)
        .insert(Transform::from_scale(Vec3::new(2.0, 1.0, 1.0)));
    {
        let mut state = app.world_mut().get_mut::<PlannedStructure>(target).unwrap();
        *state = state.with_work_remaining(4);
    }
    let worker = common::spawn_worker_at(&mut app, Vec2::new(100.0, 0.0));
    app.world_mut()
        .entity_mut(worker)
        .insert(PlannedStructureClaim {
            cell: IVec2::ZERO,
            target,
        });
    assert!(
        app.world_mut()
            .get_mut::<PlannedStructure>(target)
            .unwrap()
            .try_claim(worker)
    );
    app.update();
    assert_eq!(
        app.world()
            .get::<PlannedStructure>(target)
            .unwrap()
            .available_work(),
        3
    );
    app.world_mut()
        .get_mut::<Transform>(worker)
        .unwrap()
        .translation
        .x = 140.0;
    app.update();
    assert_eq!(
        app.world()
            .get::<PlannedStructure>(target)
            .unwrap()
            .available_work(),
        3
    );
    for _ in 0..60 {
        app.update();
        if app.world().get::<PlannedStructure>(target).is_none() {
            break;
        }
    }
    assert!(
        app.world().get::<PlannedStructure>(target).is_none(),
        "exterior worker completes construction"
    );
    let position = app.world().get::<Transform>(worker).unwrap().translation;
    assert!(
        (98.0..=102.01).contains(&position.x),
        "completed footprint must not contain worker body: {position}"
    );
}
