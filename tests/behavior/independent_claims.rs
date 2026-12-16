//! Independent Build orders share physical space without sharing ownership.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        OwnerSwarm, PlannedKind, PlannedStructure, PlannedStructureClaim, PlannedStructureProgress,
        ProductionFacility, Swarm, SwarmId, SwarmMember,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

/// Claim a rocky cell for each of `swarms`, so each asks for Defenders and no
/// facility can stand in the cell.
fn claim_for_defender_demand(app: &mut App, swarms: &[SwarmId]) {
    let cell = IVec2::new(0, 3);
    common::spawn_rock_rectangle(app, common::cell_world_center(cell), Vec2::splat(256.0));
    for &swarm in swarms {
        common::claim_cells(app, swarm, [cell]);
    }
}

#[test]
fn overlapping_build_orders_construct_separate_owned_facilities() {
    let mut app = common::sim_app_with_production_planned();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let enemy = app
        .world_mut()
        .spawn((Swarm {}, SwarmId(7), Transform::default()))
        .id();
    let player_worker = common::spawn_worker_at(&mut app, Vec2::new(-512.0, -512.0));
    let enemy_worker = common::spawn_worker_at(&mut app, Vec2::new(-512.0, 512.0));
    app.world_mut()
        .entity_mut(enemy_worker)
        .insert(SwarmMember::new(SwarmId(7)));
    claim_for_defender_demand(&mut app, &[SwarmId::PLAYER, SwarmId(7)]);
    // One Build cell holds a single 3x3 facility, so the orders share two cells.
    for cell in [IVec2::new(2, 0), IVec2::new(3, 0)] {
        for swarm in [SwarmId::PLAYER, SwarmId(7)] {
            app.world_mut()
                .resource_mut::<ClaimGrid>()
                .claim(cell, swarm);
        }
    }

    for _ in 0..Tuning::default().production.pressure_ticks + 100 {
        app.update();
    }
    let plans = app
        .world_mut()
        .query::<(Entity, &PlannedStructure, &OwnerSwarm, &Transform)>()
        .iter(app.world())
        .filter(|(_, plan, _, _)| plan.kind == PlannedKind::ProductionFacility)
        .map(|(entity, plan, owner, transform)| {
            (entity, owner.0, transform.translation.truncate(), plan.cell)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        plans.len(),
        2,
        "both swarms need their own facility reservation"
    );
    assert!(plans.iter().any(|(_, owner, _, _)| *owner == player));
    assert!(plans.iter().any(|(_, owner, _, _)| *owner == enemy));
    let separation = (plans[0].2 - plans[1].2).abs();
    let side = 2.0 * PlannedKind::ProductionFacility.footprint_half_extent();
    assert!(
        separation.x >= side || separation.y >= side,
        "reservations must occupy separate physical space"
    );

    for (plan, owner, center, cell) in &plans {
        let worker = if *owner == player {
            player_worker
        } else {
            enemy_worker
        };
        app.world_mut().entity_mut(worker).insert((
            Transform::from_translation(center.extend(0.0)),
            PlannedStructureClaim {
                target: *plan,
                cell: *cell,
            },
            PlannedStructureProgress {
                target: *plan,
                cell: *cell,
            },
        ));
    }
    for _ in 0..(Tuning::default().construction.work_ticks as usize + 500) {
        app.update();
        if plans
            .iter()
            .all(|(entity, _, _, _)| app.world().get::<ProductionFacility>(*entity).is_some())
        {
            break;
        }
    }
    for (entity, owner, _, _) in plans {
        assert!(
            app.world().get::<ProductionFacility>(entity).is_some(),
            "each swarm's Worker must finish its own reservation"
        );
        assert_eq!(
            app.world().get::<OwnerSwarm>(entity).unwrap().0,
            owner,
            "overlapping paint must preserve structure ownership through construction"
        );
    }
}

#[test]
fn enemy_only_build_does_not_supply_player_construction() {
    let mut app = common::sim_app_with_production();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::spawn_worker_at(&mut app, Vec2::new(-256.0, -256.0));
    claim_for_defender_demand(&mut app, &[SwarmId::PLAYER, SwarmId(7)]);
    let cell = IVec2::new(2, 0);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(cell, SwarmId(7));

    for _ in 0..Tuning::default().production.pressure_ticks + 100 {
        app.update();
    }
    assert_eq!(
        app.world_mut()
            .query::<&PlannedStructure>()
            .iter(app.world())
            .count(),
        0
    );

    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(cell, SwarmId::PLAYER);
    for _ in 0..100 {
        app.update();
    }
    let plans = app
        .world_mut()
        .query::<(&PlannedStructure, &OwnerSwarm)>()
        .iter(app.world())
        .filter(|(plan, _)| plan.kind == PlannedKind::ProductionFacility)
        .map(|(_, owner)| owner.0)
        .collect::<Vec<_>>();
    assert_eq!(
        plans,
        vec![player],
        "adding the player's own order enables its construction on enemy-painted space"
    );
    assert!(
        app.world()
            .resource::<ClaimGrid>()
            .cell(cell)
            .unwrap()
            .is_claimed_by(SwarmId(7))
    );
}

#[test]
fn enemy_facility_blocks_its_footprint_but_not_the_rest_of_shared_build_zone() {
    let mut app = common::sim_app_with_production();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let enemy = app
        .world_mut()
        .spawn((Swarm {}, SwarmId(7), Transform::default()))
        .id();
    common::spawn_worker_at(&mut app, Vec2::new(-256.0, -256.0));
    claim_for_defender_demand(&mut app, &[SwarmId::PLAYER, SwarmId(7)]);
    let cell = IVec2::new(2, 0);
    for shared in [cell, IVec2::new(3, 0)] {
        for swarm in [SwarmId::PLAYER, SwarmId(7)] {
            app.world_mut()
                .resource_mut::<ClaimGrid>()
                .claim(shared, swarm);
        }
    }
    let enemy_facility =
        common::spawn_facility_at(&mut app, enemy, common::cell_world_center(cell));
    let footprint = PlannedKind::ProductionFacility
        .footprint_transform(common::cell_world_center(cell).extend(0.0));
    app.world_mut().entity_mut(enemy_facility).insert(footprint);
    let occupied = app
        .world()
        .get::<Transform>(enemy_facility)
        .unwrap()
        .translation
        .truncate();

    for _ in 0..Tuning::default().production.pressure_ticks + 100 {
        app.update();
    }

    let plans = app
        .world_mut()
        .query::<(&PlannedStructure, &OwnerSwarm, &Transform)>()
        .iter(app.world())
        .filter(|(plan, _, _)| plan.kind == PlannedKind::ProductionFacility)
        .map(|(_, owner, transform)| (owner.0, transform.translation.truncate()))
        .collect::<Vec<_>>();
    assert_eq!(
        plans.len(),
        1,
        "the free part of the shared Build Zone must remain available"
    );
    assert_eq!(plans[0].0, player);
    let separation = (plans[0].1 - occupied).abs();
    let side = 2.0 * PlannedKind::ProductionFacility.footprint_half_extent();
    assert!(
        separation.x >= side || separation.y >= side,
        "the new reservation must not overlap the enemy facility footprint"
    );
    assert_eq!(
        app.world().get::<OwnerSwarm>(enemy_facility).unwrap().0,
        enemy
    );
}
