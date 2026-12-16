//! Staging of Defenders that hold no post: they stay in the cell they stand
//! in, roam there continuously, and cross cells at normal travel speed.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{DirectMovementComponent, SwarmId, world_to_cell},
};

#[path = "../common/mod.rs"]
mod common;

use common::HeldCellsFixture;

fn movement_stays_in_current_cell(app: &App, defender: Entity) -> bool {
    let entity = app.world().entity(defender);
    let current = world_to_cell(entity.get::<Transform>().unwrap().translation.truncate());
    entity
        .get::<DirectMovementComponent>()
        .is_none_or(|movement| world_to_cell(movement.xy) == current)
}

/// An app in which the player holds `cells` and claims none, so its
/// Defenders are a Reserve with no Objective.
fn held_app(cells: &[IVec2]) -> (App, HeldCellsFixture) {
    let mut app = common::sim_app_with_held_ground();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let held = common::hold_cells(&mut app, player, cells);
    app.update();
    (app, held)
}

/// An app in which the player holds `west` and `east`, which share no edge:
/// it holds the cells between them first and then releases them.
fn held_apart(west: IVec2, east: &[IVec2]) -> App {
    let line = (west.x..=east[east.len() - 1].x)
        .map(|x| IVec2::new(x, west.y))
        .collect::<Vec<_>>();
    let (mut app, mut held) = held_app(&line);
    for cell in &line[1..] {
        if !east.contains(cell) {
            held.release(&mut app, *cell);
        }
    }
    app.update();
    app
}

#[test]
fn large_cohort_avoids_crossed_travel_when_local_balanced_slots_exist() {
    let west = IVec2::new(0, 1);
    let east = IVec2::new(3, 1);
    let mut app = held_apart(west, &[east]);
    let mut defenders = Vec::new();
    for (cell, count) in [(west, 66), (east, 65)] {
        let center = common::cell_world_center(cell);
        defenders.extend((0..count).map(|index| {
            let offset = Vec2::new((index % 11) as f32 * 4.0, (index / 11) as f32 * 4.0);
            common::spawn_defender_at(&mut app, center + offset)
        }));
    }
    app.update();

    for defender in &defenders {
        assert!(
            movement_stays_in_current_cell(&app, *defender),
            "the 66-to-65 physical split already fills the balanced local layout",
        );
    }
    app.update();
    for defender in defenders {
        assert!(
            movement_stays_in_current_cell(&app, defender),
            "the unchanged large-cohort layout should not introduce crossed travel",
        );
    }
}

#[test]
fn cross_cell_redistribution_uses_normal_travel_speed() {
    let target_cell = IVec2::X;
    let (mut app, _) = held_app(&[target_cell]);
    app.world_mut().resource_mut::<Tuning>().logistics.bot_speed = 5.25;
    let defender = common::spawn_defender_at(&mut app, common::cell_world_center(IVec2::ZERO));
    app.update();
    app.update();
    let before = app
        .world()
        .entity(defender)
        .get::<Transform>()
        .unwrap()
        .translation
        .truncate();

    app.update();

    let after = app
        .world()
        .entity(defender)
        .get::<Transform>()
        .unwrap()
        .translation
        .truncate();
    let distance = before.distance(after);
    assert!(
        distance > 0.0 && distance <= 5.25,
        "cross-cell travel must progress without exceeding the configured 5.25 speed cap; moved {distance}",
    );
}

#[test]
fn with_no_held_cell_a_defender_stays_in_its_current_cell_whatever_another_swarm_holds() {
    let current = IVec2::ZERO;
    let enemy = IVec2::X;
    let mut app = common::sim_app_with_held_ground();
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    common::hold_cells(&mut app, opponent, &[enemy]);
    common::claim_cells(&mut app, SwarmId(1), [enemy]);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(enemy, SwarmId(11));
    app.update();
    let defender = common::spawn_defender_at(&mut app, common::cell_world_center(current));

    app.update();

    assert!(
        movement_stays_in_current_cell(&app, defender),
        "another swarm's ground and paint are no staging cells",
    );
}

#[test]
fn lone_defender_roams_continuously_and_replays_deterministically_without_territory() {
    let cell = IVec2::ZERO;
    let mut first_app = common::sim_app();
    let first_defender = common::spawn_defender_at(&mut first_app, common::cell_world_center(cell));
    first_app.update();
    let mut second_app = common::sim_app();
    let second_defender =
        common::spawn_defender_at(&mut second_app, common::cell_world_center(cell));
    second_app.update();

    let mut changed_direction = false;
    let mut waiting_ticks = 0;
    let mut consecutive_waiting = 0;
    let mut previous_delta = None;
    let mut previous_position = common::cell_world_center(cell);
    for index in 0..360 {
        first_app.update();
        second_app.update();
        let position = |app: &App, defender: Entity| {
            app.world()
                .entity(defender)
                .get::<Transform>()
                .unwrap()
                .translation
                .truncate()
        };
        let left = position(&first_app, first_defender);
        let right = position(&second_app, second_defender);
        assert_eq!(world_to_cell(left), cell);
        assert_eq!(world_to_cell(right), cell);
        assert!(
            left.distance(right) <= 1e-5,
            "deterministic replay diverged at fixed step {index}",
        );
        let delta = left - previous_position;
        if delta.length() < 1e-5 {
            waiting_ticks += 1;
            consecutive_waiting += 1;
            assert!(
                consecutive_waiting <= 2,
                "a routine open-space route must not starve roaming"
            );
            continue;
        }
        consecutive_waiting = 0;
        assert!(
            delta.length() <= first_app.world().resource::<Tuning>().logistics.bot_speed + 1e-4,
            "the lone roamer exceeded the configured speed cap at step {index}: {delta:?}",
        );
        if previous_delta
            .is_some_and(|previous: Vec2| previous.normalize().dot(delta.normalize()) < 0.99)
        {
            changed_direction = true;
        }
        previous_delta = Some(delta);
        previous_position = left;
    }
    assert!(
        waiting_ticks < 20,
        "queued legs must still leave the Defender roaming during most ticks"
    );
    assert!(
        changed_direction,
        "procedural arrival should advance to another subcell destination",
    );
}
