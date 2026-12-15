//! The territory snapshot: each swarm's Held Cells by allocation region, and
//! the living hostiles in them as Threats. Paint alone makes no Threat.

use std::collections::HashMap;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        AllocationRegion, Health, OwnerSwarm, Structure, StructureKind, Swarm, SwarmId,
        SwarmMember, TerritorySnapshot, ThreatKind, VelocityComponent,
    },
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(7);

fn hostile_worker(app: &mut App, position: Vec2) -> Entity {
    let worker = common::spawn_worker_at(app, position);
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember::new(OPPONENT))
        .remove::<VelocityComponent>();
    worker
}

#[test]
fn the_snapshot_lists_each_swarms_held_cells_by_region_and_not_its_paint() {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(IntentGrid::new(32, 32));
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.world_mut().spawn((Swarm {}, OPPONENT));
    let line = (0..=8).map(|x| IVec2::new(x, 0)).collect::<Vec<_>>();
    common::hold_cells(&mut app, player, &line);
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        for kind in [IntentKind::Gather, IntentKind::Build, IntentKind::Defend] {
            grid.paint(IVec2::new(0, 1), kind, SwarmId::PLAYER);
        }
        grid.paint(IVec2::ZERO, IntentKind::Gather, OPPONENT);
    }

    app.update();
    app.update();

    let snapshot = app.world().resource::<TerritorySnapshot>();
    assert_eq!(
        snapshot.regions(SwarmId::PLAYER).collect::<Vec<_>>(),
        vec![
            AllocationRegion::for_cell(IVec2::ZERO),
            AllocationRegion::for_cell(IVec2::new(8, 0)),
        ],
    );
    assert_eq!(
        snapshot.held_cells_in_region(SwarmId::PLAYER, AllocationRegion::for_cell(IVec2::ZERO)),
        &line[..8],
    );
    assert_eq!(
        snapshot.held_cells_in_region(
            SwarmId::PLAYER,
            AllocationRegion::for_cell(IVec2::new(8, 0)),
        ),
        &[IVec2::new(8, 0)],
    );
    assert_eq!(snapshot.regions(OPPONENT).count(), 0, "paint holds nothing");
}

#[test]
fn living_hostiles_in_held_cells_cut_off_or_not_are_threats_and_hostiles_on_paint_are_not() {
    let mut app = common::sim_app_with_held_ground();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_swarm = app.world_mut().spawn((Swarm {}, OPPONENT)).id();
    let cut_off = IVec2::new(2, 0);
    let mut held = common::hold_cells(&mut app, player, &[IVec2::ZERO, IVec2::X, cut_off]);
    app.update();
    held.release(&mut app, IVec2::X);
    let painted = IVec2::Y;
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(painted, IntentKind::Defend, SwarmId::PLAYER);
        grid.paint(painted, IntentKind::Gather, SwarmId::PLAYER);
    }
    app.update();

    let hostile_nanobot = hostile_worker(&mut app, Vec2::new(64.0, 64.0));
    let hostile_structure = app
        .world_mut()
        .spawn((
            Structure::new(StructureKind::Basic),
            OwnerSwarm(opponent_swarm),
            Transform::from_xyz(128.0, 128.0, 0.0),
        ))
        .id();
    common::spawn_defender_at(&mut app, Vec2::new(192.0, 192.0));
    let in_cut_off_cell = hostile_worker(&mut app, common::cell_world_center(cut_off));
    hostile_worker(&mut app, common::cell_world_center(painted));
    let dead_hostile = common::spawn_defender_at(&mut app, Vec2::new(256.0, 256.0));
    app.world_mut()
        .entity_mut(dead_hostile)
        .insert(SwarmMember::new(OPPONENT));
    app.world_mut()
        .entity_mut(dead_hostile)
        .get_mut::<Health>()
        .unwrap()
        .current = 0;

    app.update();

    let first_projection = {
        let snapshot = app.world().resource::<TerritorySnapshot>();
        assert_eq!(snapshot.threat_count(SwarmId::PLAYER), 3);
        let threats =
            snapshot.threats_in_region(SwarmId::PLAYER, AllocationRegion::for_cell(IVec2::ZERO));
        let by_entity = threats
            .iter()
            .map(|threat| (threat.entity, threat.kind))
            .collect::<HashMap<_, _>>();
        assert_eq!(
            by_entity,
            HashMap::from([
                (hostile_nanobot, ThreatKind::OtherNanobot),
                (hostile_structure, ThreatKind::Structure),
                (in_cut_off_cell, ThreatKind::OtherNanobot),
            ]),
            "the hostile in the claimed but unheld cell is no Threat"
        );
        threats.to_vec()
    };

    app.update();

    assert_eq!(
        app.world()
            .resource::<TerritorySnapshot>()
            .threats_in_region(SwarmId::PLAYER, AllocationRegion::for_cell(IVec2::ZERO)),
        first_projection,
        "unchanged physical state must reproduce the same stable projection",
    );
}
