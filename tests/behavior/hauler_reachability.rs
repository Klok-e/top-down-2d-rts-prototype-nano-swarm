//! Behavior tests for Hauler assignment over unreachable pickups.

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{HaulerAssignment, OwnerSwarm},
};

#[path = "../common/mod.rs"]
mod common;

fn build_app() -> App {
    common::sim_app_with_gather_haul()
}

fn own_for_player(app: &mut App, entities: &[Entity]) {
    let swarm = common::spawn_swarm_at(app, Vec2::ZERO);
    for entity in entities {
        app.world_mut()
            .entity_mut(*entity)
            .insert(OwnerSwarm(swarm));
    }
}

#[test]
fn unreachable_pickup_does_not_commit_a_hauler_or_reserve_minerals() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::LogisticsReservation, resources::Stockpile,
    };
    let mut app = build_app();
    app.insert_resource(ClaimGrid::new(4, 2));
    let source = common::spawn_stockpile(&mut app, Vec2::new(512.0, 0.0), 100, 100);
    let sink = common::spawn_sink_stockpile(&mut app, Vec2::new(768.0, 0.0), 0, 100);
    own_for_player(&mut app, &[source, sink]);
    let wall = common::spawn_stockpile(&mut app, Vec2::new(256.0, 0.0), 0, 100);
    app.world_mut()
        .entity_mut(wall)
        .insert(Transform::from_xyz(256.0, 0.0, 0.0).with_scale(Vec3::new(1.0, 64.0, 1.0)));
    let hauler = common::spawn_hauler_at(&mut app, Vec2::ZERO);

    app.update();

    assert!(
        app.world()
            .entity(hauler)
            .get::<HaulerAssignment>()
            .is_none()
    );
    assert!(
        app.world()
            .entity(hauler)
            .get::<LogisticsReservation>()
            .is_none()
    );
    assert_eq!(
        app.world()
            .entity(source)
            .get::<Stockpile>()
            .unwrap()
            .amount,
        100
    );
}
