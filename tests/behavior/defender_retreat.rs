//! Rout: an outmatched Defender retreats to the nearest safe Held Cell, or
//! with no Held Cell to the nearest safe cell with one of its swarm's
//! completed structures, and rejoins defence once clear.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        DefenderResponse, DefenderRout, DirectMovementComponent, Health, HeldGroundBuff, SwarmId,
        SwarmMember, VelocityComponent, world_to_cell,
    },
    navigation::Obstacle,
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);

fn position(app: &App, entity: Entity) -> Vec2 {
    app.world()
        .get::<Transform>(entity)
        .unwrap()
        .translation
        .truncate()
}

fn move_hostile(app: &mut App, entity: Entity, position: Vec2) {
    app.world_mut()
        .get_mut::<Transform>(entity)
        .unwrap()
        .translation = position.extend(0.0);
}

/// Send `hostile` out in a Wave, so a Defender off its Held Cells acts on it.
fn out_in_a_wave(app: &mut App, hostile: Entity) {
    app.world_mut().entity_mut(hostile).insert(
        top_down_2d_rts_prototype_nano_swarm::nanobot::WaveMember {
            muster: IVec2::new(-5, -5),
            returning_to: None,
        },
    );
}

/// An app in which the player holds `cells`, the first with its Root.
fn held_app(cells: &[IVec2]) -> App {
    let mut app = common::sim_app_with_held_ground();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::hold_cells(&mut app, player, cells);
    app.update();
    app
}

/// An app in which the player holds `cells`, published once, with no
/// systems that recompute held ground or the Held Ground buff, so a test sets
/// each buff itself.
fn fixed_ground_app(cells: &[IVec2]) -> App {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround;
    let ground = held_app(cells).world().resource::<HeldGround>().clone();
    let mut app = common::sim_app();
    app.insert_resource(ground);
    app
}

#[test]
fn rout_confirmation_restarts_when_local_strength_recovers() {
    let cell = IVec2::ONE;
    let retreat_cell = cell - IVec2::X;
    let mut app = fixed_ground_app(&[retreat_cell, cell]);
    let center = common::cell_world_center(cell);
    let hostile =
        common::spawn_stationary_defender_at(&mut app, center + Vec2::X * 160.0, OPPONENT);
    app.world_mut().entity_mut(hostile).insert(HeldGroundBuff);
    let defender = common::spawn_defender_at(&mut app, center);
    app.world_mut()
        .entity_mut(defender)
        .insert((
            Health {
                current: 40,
                max: 100,
            },
            HeldGroundBuff,
            DefenderResponse { target: hostile },
        ))
        .remove::<VelocityComponent>();
    let confirm = 4;
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .rout_confirm_ticks = confirm;

    for _ in 0..confirm {
        app.update();
        assert!(app.world().get::<DefenderRout>(defender).is_none());
    }
    app.world_mut().get_mut::<Health>(defender).unwrap().current = 30;

    for _ in 0..confirm - 1 {
        app.update();
        assert!(app.world().get::<DefenderRout>(defender).is_none());
    }
    app.world_mut()
        .entity_mut(hostile)
        .remove::<HeldGroundBuff>();
    app.update();
    assert!(app.world().get::<DefenderRout>(defender).is_none());
    app.world_mut().entity_mut(hostile).insert(HeldGroundBuff);
    for _ in 0..confirm - 1 {
        app.update();
        assert!(app.world().get::<DefenderRout>(defender).is_none());
        assert_eq!(
            app.world()
                .get::<DefenderResponse>(defender)
                .map(|response| response.target),
            Some(hostile)
        );
    }

    app.update();
    assert_eq!(
        app.world()
            .get::<DefenderRout>(defender)
            .map(|rout| rout.cell),
        Some(retreat_cell)
    );
    assert!(app.world().get::<DefenderResponse>(defender).is_none());
}

#[test]
fn rout_reaches_safe_cell_and_rejoins_after_minimum_time_and_clearance() {
    let cell = IVec2::ONE;
    let retreat_cell = cell - IVec2::X;
    let mut app = held_app(&[retreat_cell, cell]);
    let start = common::cell_world_center(cell);
    let destination = common::cell_world_center(retreat_cell);
    let obstacle_at = |app: &mut App, point| {
        let structure = common::spawn_structure_at(app, point);
        Obstacle::structure(app.world().get::<Transform>(structure).unwrap())
    };
    let obstacles = [
        obstacle_at(&mut app, start.midpoint(destination)),
        obstacle_at(&mut app, destination),
    ];
    assert!(!obstacles[1].admits_body(destination));
    let hostile_position = start + Vec2::X * 160.0;
    let hostile = common::spawn_stationary_defender_at(&mut app, hostile_position, OPPONENT);
    let defender = common::spawn_defender_at(&mut app, start);
    app.world_mut().entity_mut(defender).insert(Health {
        current: 20,
        max: 100,
    });
    let minimum = 220;
    let mut tuning = app.world_mut().resource_mut::<Tuning>();
    tuning.combat.rout_confirm_ticks = 1;
    tuning.combat.rout_min_ticks = minimum;
    let clear_distance = 2.0 * tuning.combat.rout_radius;
    assert!(destination.distance(hostile_position) < clear_distance);

    app.update();
    assert!(app.world().get::<DefenderRout>(defender).is_some());
    let mut arrived = false;
    for _ in 0..minimum - 2 {
        app.update();
        let current = position(&app, defender);
        assert!(
            obstacles
                .iter()
                .all(|obstacle| obstacle.admits_body(current))
        );
        arrived |= world_to_cell(current) == retreat_cell
            && app
                .world()
                .get::<DirectMovementComponent>(defender)
                .is_none();
        assert!(app.world().get::<DefenderResponse>(defender).is_none());
    }
    assert!(
        arrived,
        "routing Defender failed to reach {destination:?}, ended at {:?}",
        position(&app, defender)
    );
    assert_eq!(world_to_cell(position(&app, defender)), retreat_cell);

    let distant_hostile = destination + Vec2::X * (clear_distance + 256.0);
    move_hostile(&mut app, hostile, distant_hostile);
    app.update();
    assert!(
        app.world().get::<DefenderRout>(defender).is_some(),
        "clearance alone cannot end routing before the minimum"
    );

    move_hostile(&mut app, hostile, hostile_position);
    app.update();
    assert!(
        app.world().get::<DefenderRout>(defender).is_some(),
        "reaching the minimum cannot end routing with hostiles nearby"
    );

    move_hostile(&mut app, hostile, distant_hostile);
    let worker = common::spawn_worker_at(&mut app, destination + Vec2::Y * 140.0);
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember(OPPONENT));
    app.update();
    assert!(app.world().get::<DefenderRout>(defender).is_none());
    for _ in 0..10 {
        if app.world().get::<DefenderResponse>(defender).is_some() {
            break;
        }
        app.update();
    }
    assert_eq!(
        app.world()
            .get::<DefenderResponse>(defender)
            .map(|response| response.target),
        Some(worker)
    );
}

#[test]
fn a_rout_needs_a_safe_held_cell_and_ignores_claims_and_other_paint() {
    let cell = IVec2::ONE;
    let held = cell - IVec2::X;
    let mut app = held_app(&[held, cell]);
    let painted = cell + IVec2::Y;
    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        grid.paint(painted, IntentKind::Defend, SwarmId::PLAYER);
        grid.paint(painted, IntentKind::Gather, SwarmId::PLAYER);
    }
    let center = common::cell_world_center(cell);
    // Near enough to make every Held Cell unsafe, but not the painted one.
    let hostile =
        common::spawn_stationary_defender_at(&mut app, center - Vec2::new(160.0, 100.0), OPPONENT);
    let defender = common::spawn_defender_at(&mut app, center + Vec2::new(0.0, 60.0));
    app.world_mut().entity_mut(defender).insert((
        Health {
            current: 20,
            max: 100,
        },
        DefenderResponse { target: hostile },
    ));
    let confirm = 2;
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .rout_confirm_ticks = confirm;
    for _ in 0..confirm + 4 {
        app.update();
    }
    assert!(
        app.world().get::<DefenderRout>(defender).is_none(),
        "no Held Cell is safe, and paint is no refuge"
    );

    move_hostile(&mut app, hostile, center + Vec2::new(160.0, 60.0));
    for _ in 0..confirm + 4 {
        app.update();
        if app.world().get::<DefenderRout>(defender).is_some() {
            break;
        }
    }
    assert_eq!(
        app.world()
            .get::<DefenderRout>(defender)
            .map(|rout| rout.cell),
        Some(held),
        "the nearest safe Held Cell, though the painted cell is nearer"
    );
}

#[test]
fn with_no_held_cell_a_rout_goes_to_the_nearest_safe_cell_with_a_completed_structure() {
    let mut app = common::sim_app_with_held_ground();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ONE;
    let refuge = IVec2::new(3, 1);
    spawn_structure(&mut app, player, common::cell_world_center(refuge));
    app.world_mut().resource_mut::<IntentGrid>().paint(
        cell - IVec2::X,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    app.update();
    let center = common::cell_world_center(cell);
    let hostile =
        common::spawn_stationary_defender_at(&mut app, center - Vec2::X * 160.0, OPPONENT);
    out_in_a_wave(&mut app, hostile);
    let defender = common::spawn_defender_at(&mut app, center);
    app.world_mut().entity_mut(defender).insert(Health {
        current: 20,
        max: 100,
    });
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .rout_confirm_ticks = 1;

    for _ in 0..4 {
        app.update();
        if app.world().get::<DefenderRout>(defender).is_some() {
            break;
        }
    }
    assert_eq!(
        app.world()
            .get::<DefenderRout>(defender)
            .map(|rout| rout.cell),
        Some(refuge)
    );
}

#[test]
fn with_no_held_cell_a_rout_passes_a_nearer_structure_within_the_rout_radius_of_a_hostile() {
    let mut app = common::sim_app_with_held_ground();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let cell = IVec2::ONE;
    let unsafe_cell = cell - IVec2::X;
    let refuge = IVec2::new(3, 1);
    for structure_cell in [unsafe_cell, refuge] {
        spawn_structure(&mut app, player, common::cell_world_center(structure_cell));
    }
    app.update();
    let center = common::cell_world_center(cell);
    let hostile = center - Vec2::X * 160.0;
    let radius = app.world().resource::<Tuning>().combat.rout_radius;
    assert!(
        hostile.distance(common::cell_world_center(unsafe_cell)) < radius,
        "the hostile stands within the Rout radius of the nearer structure's cell"
    );
    let hostile = common::spawn_stationary_defender_at(&mut app, hostile, OPPONENT);
    out_in_a_wave(&mut app, hostile);
    let defender = common::spawn_defender_at(&mut app, center);
    app.world_mut().entity_mut(defender).insert(Health {
        current: 20,
        max: 100,
    });
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .rout_confirm_ticks = 1;

    for _ in 0..4 {
        app.update();
        if app.world().get::<DefenderRout>(defender).is_some() {
            break;
        }
    }
    assert_eq!(
        app.world()
            .get::<DefenderRout>(defender)
            .map(|rout| rout.cell),
        Some(refuge)
    );
}

#[test]
fn rout_uses_the_accessible_part_of_a_retreat_cell_across_a_wall() {
    let start_cell = IVec2::ONE;
    let retreat_cell = start_cell - IVec2::X;
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(IntentGrid::new(4, 4));
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::hold_cells(&mut app, player, &[retreat_cell, start_cell]);
    app.update();
    let start = common::cell_world_center(start_cell);
    let retreat_center = common::cell_world_center(retreat_cell);
    let wall = common::spawn_structure_at(&mut app, Vec2::new(360.0, 0.0));
    let mut wall_transform = app.world_mut().get_mut::<Transform>(wall).unwrap();
    wall_transform.scale.y = 33.0;
    let footprint = Obstacle::structure(&wall_transform);
    assert!(footprint.admits_body(retreat_center));
    common::spawn_stationary_defender_at(&mut app, start + Vec2::X * 160.0, OPPONENT);
    let defender = common::spawn_defender_at(&mut app, start);
    app.world_mut().entity_mut(defender).insert(Health {
        current: 20,
        max: 100,
    });
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .rout_confirm_ticks = 1;

    for _ in 0..240 {
        app.update();
        let current = position(&app, defender);
        assert!(footprint.admits_body(current));
        if world_to_cell(current) == retreat_cell
            && app
                .world()
                .get::<DirectMovementComponent>(defender)
                .is_none()
        {
            assert!(current.x > 360.0);
            assert_eq!(
                app.world().get::<DefenderRout>(defender).unwrap().cell,
                retreat_cell
            );
            return;
        }
    }
    panic!("Defender failed to reach the accessible part of its retreat cell");
}

/// A completed structure of `owner` standing at `position`.
fn spawn_structure(app: &mut App, owner: Entity, position: Vec2) {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{Structure, StructureKind};
    let facility = common::spawn_facility_with_hopper(app, owner, position, 0);
    app.world_mut()
        .entity_mut(facility)
        .insert(Structure::new(StructureKind::Basic));
}
