//! Staging of the Reserve over the swarm's Held Cells when it has no
//! Objective: even layouts, minimal relocation and travel, and continuous
//! roaming.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        DefenderResponse, DefenderStagingAssignments, DirectMovementComponent, SwarmId,
        SwarmMember, world_to_cell,
    },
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

fn destination(app: &App, defender: Entity) -> Option<IVec2> {
    app.world()
        .entity(defender)
        .get::<DirectMovementComponent>()
        .map(|movement| world_to_cell(movement.xy))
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
fn a_newly_held_cell_retargets_the_reserve_once_held_ground_is_published() {
    let (mut app, mut held) = held_app(&[IVec2::ZERO]);
    let start = common::cell_world_center(IVec2::ZERO);
    let target_cell = IVec2::X;
    let defenders = [
        common::spawn_defender_at(&mut app, start),
        common::spawn_defender_at(&mut app, start + Vec2::Y * 20.0),
    ];
    app.update();

    held.extend(&mut app, IVec2::ZERO, target_cell);
    app.update();
    app.update();

    let movement = defenders
        .iter()
        .find_map(|defender| {
            app.world()
                .entity(*defender)
                .get::<DirectMovementComponent>()
                .filter(|movement| world_to_cell(movement.xy) == target_cell)
        })
        .expect("one Defender should travel to the new Held Cell");
    assert!(
        movement.xy.x > start.x,
        "the cross-cell destination should physically lead toward the new ground",
    );
}

#[test]
fn clumped_defenders_redistribute_evenly_over_held_cells() {
    let crowded = IVec2::ZERO;
    let empty = IVec2::X;
    let (mut app, _) = held_app(&[crowded, empty]);
    let center = common::cell_world_center(crowded);
    let defenders = [
        common::spawn_defender_at(&mut app, center + Vec2::new(-20.0, 0.0)),
        common::spawn_defender_at(&mut app, center),
        common::spawn_defender_at(&mut app, center + Vec2::new(20.0, 0.0)),
    ];

    app.update();

    let moving_to_empty = defenders
        .iter()
        .filter(|defender| destination(&app, **defender) == Some(empty))
        .count();
    assert_eq!(
        moving_to_empty, 1,
        "a 3-to-0 clump across two Held Cells should rebalance to 2-to-1",
    );

    for _ in 0..180 {
        app.update();
    }
    let crowded_count = defenders
        .iter()
        .filter(|defender| {
            let position = app
                .world()
                .entity(**defender)
                .get::<Transform>()
                .unwrap()
                .translation
                .truncate();
            world_to_cell(position) == crowded
        })
        .count();
    let empty_count = defenders.len() - crowded_count;
    assert_eq!((crowded_count, empty_count), (2, 1));
}

#[test]
fn large_cohort_rebalances_once_and_keeps_the_observable_layout_stable() {
    let west = IVec2::ZERO;
    let east = IVec2::X;
    let (mut app, mut held) = held_app(&[west]);
    let cohort_center = common::cell_world_center(IVec2::new(2, 2));
    let defenders = (0..130)
        .map(|index| {
            let position =
                cohort_center + Vec2::new((index % 13) as f32 * 8.0, (index / 13) as f32 * 8.0);
            common::spawn_defender_at(&mut app, position)
        })
        .collect::<Vec<_>>();
    app.update();

    held.extend(&mut app, west, east);
    app.update();
    app.update();

    let assignments = defenders
        .iter()
        .map(|defender| {
            let cell = destination(&app, *defender)
                .expect("every Defender off held ground should travel to its staging cell");
            (*defender, cell)
        })
        .collect::<Vec<_>>();
    let west_count = assignments.iter().filter(|(_, cell)| *cell == west).count();
    let east_count = assignments.iter().filter(|(_, cell)| *cell == east).count();
    assert_eq!((west_count, east_count), (65, 65));

    app.update();
    let unchanged_assignments = defenders
        .iter()
        .map(|defender| {
            let cell = destination(&app, *defender)
                .expect("the unchanged staging layout should keep each travel assignment");
            (*defender, cell)
        })
        .collect::<Vec<_>>();
    assert_eq!(unchanged_assignments, assignments);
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
fn disconnected_ground_receives_defenders_in_proportion_to_its_area() {
    let small_zone = IVec2::new(-2, 0);
    let large_zone = [IVec2::new(1, 0), IVec2::new(2, 0), IVec2::new(3, 0)];
    let mut app = held_apart(small_zone, &large_zone);
    let center = common::cell_world_center(small_zone);
    let defenders = (0..5)
        .map(|index| {
            common::spawn_defender_at(&mut app, center + Vec2::new(0.0, index as f32 * 8.0))
        })
        .collect::<Vec<_>>();

    app.update();

    let moving_to_large_zone = defenders
        .iter()
        .filter(|defender| {
            destination(&app, **defender).is_some_and(|cell| large_zone.contains(&cell))
        })
        .count();
    assert_eq!(
        moving_to_large_zone, 4,
        "one Held Cell should stage one Defender while three cells stage four",
    );
}

#[test]
fn balanced_layout_chooses_the_extra_slot_that_minimizes_travel() {
    let west = IVec2::new(-2, 0);
    let east = IVec2::new(2, 0);
    let mut app = held_apart(west, &[east]);
    let west_defender = common::spawn_defender_at(&mut app, common::cell_world_center(west));
    let east_defender = common::spawn_defender_at(&mut app, common::cell_world_center(east));
    let returning =
        common::spawn_defender_at(&mut app, common::cell_world_center(IVec2::new(1, 0)));

    app.update();

    assert_eq!(
        destination(&app, returning),
        Some(east),
        "the equally balanced 1-to-2 layout should choose the nearby eastern extra slot",
    );
    for defender in [west_defender, east_defender] {
        assert!(
            movement_stays_in_current_cell(&app, defender),
            "Defenders already filling required cells should not be displaced",
        );
    }
}

#[test]
fn remaining_cohort_uses_the_global_minimum_travel_assignment() {
    let west = IVec2::new(-2, 0);
    let east = IVec2::new(2, 0);
    let mut app = held_apart(west, &[east]);
    let first = common::spawn_defender_at(&mut app, Vec2::ZERO);
    let second = common::spawn_defender_at(&mut app, Vec2::ZERO);
    let (eastern_defender, western_defender) = if first.to_bits() < second.to_bits() {
        (first, second)
    } else {
        (second, first)
    };
    app.world_mut()
        .entity_mut(eastern_defender)
        .get_mut::<Transform>()
        .unwrap()
        .translation = Vec2::new(200.0, 0.0).extend(0.0);
    app.world_mut()
        .entity_mut(western_defender)
        .get_mut::<Transform>()
        .unwrap()
        .translation = Vec2::new(-200.0, 0.0).extend(0.0);

    app.update();

    assert_eq!(destination(&app, eastern_defender), Some(east));
    assert_eq!(destination(&app, western_defender), Some(west));
}

#[test]
fn remainder_capacity_and_matching_minimize_travel_together() {
    let west = IVec2::new(-2, 0);
    let east = IVec2::new(2, 0);
    let mut app = held_apart(west, &[east]);
    let defenders = [
        common::spawn_defender_at(&mut app, Vec2::new(-512.0, 256.0)),
        common::spawn_defender_at(&mut app, Vec2::new(1023.9, 256.0)),
        common::spawn_defender_at(&mut app, Vec2::new(1000.0, 156.0)),
    ];

    app.update();

    let east_count = defenders
        .into_iter()
        .filter(|defender| destination(&app, *defender) == Some(east))
        .count();
    assert_eq!(
        east_count, 2,
        "the extra eastern slot lowers total cohort travel despite a slightly cheaper western first match",
    );
}

#[test]
fn losing_a_held_cell_retargets_only_the_now_displaced_defender() {
    let west = IVec2::ZERO;
    let east = IVec2::X;
    let (mut app, mut held) = held_app(&[west, east]);
    let west_defender = common::spawn_defender_at(&mut app, common::cell_world_center(west));
    let east_defender = common::spawn_defender_at(&mut app, common::cell_world_center(east));
    app.update();

    held.release(&mut app, east);
    app.update();
    app.update();

    assert_eq!(
        destination(&app, east_defender),
        Some(west),
        "the Defender in the lost cell should join the remaining Held Cell",
    );
    assert!(
        movement_stays_in_current_cell(&app, west_defender),
        "the Defender already filling the remaining Held Cell should stay there",
    );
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
fn response_defenders_do_not_consume_staging_slots() {
    let crowded = IVec2::ZERO;
    let empty = IVec2::X;
    let (mut app, _) = held_app(&[crowded, empty]);
    let crowded_center = common::cell_world_center(crowded);
    let staged = [
        common::spawn_defender_at(&mut app, crowded_center + Vec2::new(-20.0, 0.0)),
        common::spawn_defender_at(&mut app, crowded_center),
        common::spawn_defender_at(&mut app, crowded_center + Vec2::new(20.0, 0.0)),
    ];
    let empty_center = common::cell_world_center(empty);
    let hostile = common::spawn_worker_at(&mut app, empty_center + Vec2::new(20.0, 0.0));
    app.world_mut()
        .entity_mut(hostile)
        .insert(SwarmMember::new(SwarmId(1)));
    let responder = common::spawn_defender_at(&mut app, empty_center);
    app.world_mut()
        .entity_mut(responder)
        .insert(DefenderResponse { target: hostile });

    app.update();

    let moving_to_empty = staged
        .iter()
        .filter(|defender| destination(&app, **defender) == Some(empty))
        .count();
    assert_eq!(
        moving_to_empty, 1,
        "a response duty should not satisfy the empty staging slot",
    );
    assert_eq!(
        app.world()
            .entity(responder)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(hostile),
    );
}

#[test]
fn returning_response_defenders_join_the_current_layout() {
    let old_west = IVec2::ZERO;
    let old_east = IVec2::X;
    let new_west = IVec2::Y;
    let new_east = IVec2::ONE;
    let (mut app, mut held) = held_app(&[new_west, new_east, old_west, old_east]);
    let old_west_center = common::cell_world_center(old_west);
    let old_east_center = common::cell_world_center(old_east);
    let responder = common::spawn_defender_at(&mut app, old_west_center);
    let second_responder = common::spawn_defender_at(&mut app, old_east_center);
    app.update();

    let hostile = common::spawn_worker_at(&mut app, old_east_center + Vec2::new(20.0, 0.0));
    app.world_mut()
        .entity_mut(hostile)
        .insert(SwarmMember::new(SwarmId(1)));
    app.world_mut()
        .entity_mut(responder)
        .insert(DefenderResponse { target: hostile });
    app.world_mut()
        .entity_mut(second_responder)
        .insert(DefenderResponse { target: hostile });
    app.update();

    held.release(&mut app, old_west);
    held.release(&mut app, old_east);
    let west_incumbent = common::spawn_defender_at(&mut app, common::cell_world_center(new_west));
    let east_incumbent = common::spawn_defender_at(&mut app, common::cell_world_center(new_east));
    app.update();

    app.world_mut().despawn(hostile);
    app.update();

    let assignments = app.world().resource::<DefenderStagingAssignments>();
    for (defender, expected_cell) in [(responder, new_west), (second_responder, new_east)] {
        assert_eq!(
            assignments.destination(defender),
            Some(expected_cell),
            "returning duty should join the current staging layout, its route pending or not",
        );
    }
    for incumbent in [west_incumbent, east_incumbent] {
        assert!(
            movement_stays_in_current_cell(&app, incumbent),
            "returning duty should not displace a valid incumbent",
        );
    }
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
        .resource_mut::<IntentGrid>()
        .paint(enemy, IntentKind::Defend, SwarmId(11));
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
