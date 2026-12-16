//! Garrisons and the Muster: every Defender holds a post on a Border Cell,
//! half of them on the Front Cells, posts change only at a review and survive
//! Threat responses and Routs, and each claim on an enemy-held cell calls a
//! share of the Defenders to the Muster, the nearest posts giving first.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        DefenderResponse, DefenderRout, DirectMovementComponent, GarrisonPost, Health,
        MusterMember, NanobotType, Objectives, PopulationDemand, PopulationDemandPlugin, SwarmId,
        SwarmMember, WaveMember, world_to_cell,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);
const WEST: IVec2 = IVec2::new(0, 1);
const MIDDLE: IVec2 = IVec2::new(1, 1);
const EAST: IVec2 = IVec2::new(2, 1);

/// An app in which the player holds `held` and claims `claimed`, with posts
/// reviewed every `review_ticks`, after held ground is first published.
fn garrison_app(held: &[IVec2], claimed: &[IVec2], review_ticks: u32) -> App {
    hold_and_claim(
        common::sim_app_with_held_ground(),
        held,
        claimed,
        review_ticks,
    )
}

fn hold_and_claim(mut app: App, held: &[IVec2], claimed: &[IVec2], review_ticks: u32) -> App {
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = review_ticks;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::hold_cells(&mut app, swarm, held);
    common::claim_cells(&mut app, SwarmId::PLAYER, claimed.iter().copied());
    app.update();
    app
}

fn defenders_in(app: &mut App, cell: IVec2, count: usize) -> Vec<Entity> {
    (0..count)
        .map(|index| {
            let offset = Vec2::new(
                (index % 8) as f32 * 12.0 - 60.0,
                120.0 + (index / 8) as f32 * 12.0,
            );
            common::spawn_defender_at(app, common::cell_world_center(cell) + offset)
        })
        .collect()
}

/// `count` Defenders of the player that never move, standing in `cell`.
fn stationary_in(app: &mut App, cell: IVec2, count: usize) -> Vec<Entity> {
    (0..count)
        .map(|index| {
            let offset = Vec2::new(
                (index % 16) as f32 * 24.0 - 180.0,
                (index / 16) as f32 * 24.0,
            );
            common::spawn_stationary_defender_at(
                app,
                common::cell_world_center(cell) + offset,
                SwarmId::PLAYER,
            )
        })
        .collect()
}

fn post(app: &App, defender: Entity) -> Option<IVec2> {
    app.world()
        .get::<GarrisonPost>(defender)
        .map(|post| post.cell)
}

fn posted_to(app: &App, defenders: &[Entity], cell: IVec2) -> usize {
    defenders
        .iter()
        .filter(|defender| post(app, **defender) == Some(cell))
        .count()
}

fn mustering(app: &App, defenders: &[Entity]) -> Vec<Entity> {
    defenders
        .iter()
        .copied()
        .filter(|defender| app.world().get::<MusterMember>(*defender).is_some())
        .collect()
}

fn destination(app: &App, defender: Entity) -> Option<IVec2> {
    app.world()
        .get::<DirectMovementComponent>(defender)
        .map(|movement| world_to_cell(movement.xy))
}

fn cell_of(app: &App, entity: Entity) -> IVec2 {
    world_to_cell(
        app.world()
            .get::<Transform>(entity)
            .unwrap()
            .translation
            .truncate(),
    )
}

fn hostile_worker(app: &mut App, position: Vec2) -> Entity {
    let worker = common::spawn_worker_at(app, position);
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember::new(OPPONENT));
    worker
}

#[test]
fn defender_demand_is_a_garrison_for_each_held_claim_and_nothing_for_the_pending_ones() {
    let mut app = common::sim_app_with_held_ground();
    app.add_plugins(PopulationDemandPlugin);
    let mut app = hold_and_claim(app, &[WEST, MIDDLE], &[WEST, MIDDLE, EAST], 1);
    let defender_demand = |app: &mut App| {
        app.update();
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
    let garrison_size = app.world().resource::<Tuning>().combat.garrison_size;
    assert_eq!(
        defender_demand(&mut app),
        2 * garrison_size,
        "two Garrisons owed and nothing for the pending cell"
    );

    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(EAST, SwarmId::PLAYER);
    assert_eq!(defender_demand(&mut app), 2 * garrison_size);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(MIDDLE, SwarmId::PLAYER);
    assert_eq!(defender_demand(&mut app), garrison_size);
}

#[test]
fn a_three_by_three_block_of_held_cells_posts_nobody_in_its_centre() {
    let block = (5..8)
        .flat_map(|y| (5..8).map(move |x| IVec2::new(x, y)))
        .collect::<Vec<_>>();
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    let mut app = hold_and_claim(app, &block, &block, 1);
    let defenders = stationary_in(&mut app, IVec2::new(6, 6), 32);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(
        posted_to(&app, &defenders, IVec2::new(6, 6)),
        0,
        "no neighbour of the centre is unheld"
    );
    let edge = block
        .iter()
        .filter(|cell| **cell != IVec2::new(6, 6))
        .map(|cell| posted_to(&app, &defenders, *cell))
        .collect::<Vec<_>>();
    assert_eq!(edge.iter().sum::<usize>(), 32, "all stand on the border");
    assert!(
        edge.iter().all(|count| *count == 4),
        "evenly, four each: {edge:?}"
    );
}

/// A line of 30 Held Cells along row 2 from x = -15 to 14, with the opponent
/// holding the cell at its east end, x = 15.
fn line_beside_hostile_ground(
    defenders: usize,
    share: Option<f32>,
) -> (App, Vec<IVec2>, Vec<Entity>) {
    let line = (-15..15).map(|x| IVec2::new(x, 2)).collect::<Vec<_>>();
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    if let Some(share) = share {
        app.world_mut().resource_mut::<Tuning>().combat.front_share = share;
    }
    let mut app = hold_and_claim(app, &line, &line, 1);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    common::hold_cells(&mut app, opponent, &[IVec2::new(15, 2)]);
    app.update();
    let defenders = stationary_in(&mut app, IVec2::new(-15, 2), defenders);
    for _ in 0..4 {
        app.update();
    }
    (app, line, defenders)
}

#[test]
fn half_the_posted_defenders_stand_on_the_front_cell_and_the_rest_spread_over_the_other_border_cells()
 {
    let (app, line, defenders) = line_beside_hostile_ground(120, None);
    let front = *line.last().unwrap();
    assert_eq!(posted_to(&app, &defenders, front), 60);
    let others = line[..29]
        .iter()
        .map(|cell| posted_to(&app, &defenders, *cell))
        .collect::<Vec<_>>();
    assert_eq!(others.iter().sum::<usize>(), 60);
    assert!(
        others.iter().all(|count| (2..=3).contains(count)),
        "spread evenly over the other 29: {others:?}"
    );
}

#[test]
fn with_no_hostile_ground_in_reach_all_the_posted_are_spread_over_the_border_cells() {
    let line = (-15..15).map(|x| IVec2::new(x, 2)).collect::<Vec<_>>();
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    let mut app = hold_and_claim(app, &line, &line, 1);
    let defenders = stationary_in(&mut app, IVec2::new(-15, 2), 120);
    for _ in 0..4 {
        app.update();
    }
    let counts = line
        .iter()
        .map(|cell| posted_to(&app, &defenders, *cell))
        .collect::<Vec<_>>();
    assert_eq!(counts.iter().sum::<usize>(), 120);
    assert!(
        counts.iter().all(|count| *count == 4),
        "all 120 spread over the 30 cells: {counts:?}"
    );
}

#[test]
fn the_front_share_is_a_tuning_value() {
    let (app, line, defenders) = line_beside_hostile_ground(120, Some(0.25));
    assert_eq!(posted_to(&app, &defenders, *line.last().unwrap()), 30);
}

#[test]
fn a_review_moves_the_fewest_defenders() {
    let (mut app, line, defenders) = line_beside_hostile_ground(60, None);
    let before = defenders
        .iter()
        .map(|defender| post(&app, *defender))
        .collect::<Vec<_>>();
    // Six more arrive; the earlier ones keep every post that breaks no rule
    // of the new division.
    let more = stationary_in(&mut app, IVec2::new(-15, 2), 6);
    for _ in 0..3 {
        app.update();
    }
    let moved = defenders
        .iter()
        .zip(&before)
        .filter(|(defender, before)| post(&app, **defender) != **before)
        .count();
    let counts = line
        .iter()
        .map(|cell| posted_to(&app, &defenders, *cell) + posted_to(&app, &more, *cell))
        .collect::<Vec<_>>();
    assert_eq!(counts.iter().sum::<usize>(), 66);
    assert_eq!(*counts.last().unwrap(), 33, "half on the Front Cell");
    // 60 on 30 cells with 30 in front: front keeps 30, 29 others hold 30, one
    // each and one with two. With 66, front 33 and 33 on 29 others.
    assert!(moved <= 6, "only the surplus and the new move: {moved}");
}

#[test]
fn changes_of_ground_reach_posts_only_at_a_review() {
    let review_ticks = 30;
    let mut app = common::sim_app_with_held_ground();
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = review_ticks;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let mut held = common::hold_cells(&mut app, swarm, &[WEST, MIDDLE]);
    common::claim_cells(&mut app, SwarmId::PLAYER, [WEST, MIDDLE]);
    app.update();
    let defenders = defenders_in(&mut app, WEST, 2);
    for _ in 0..review_ticks {
        app.update();
        if defenders
            .iter()
            .all(|defender| post(&app, *defender).is_some())
        {
            break;
        }
    }
    assert_eq!(
        [WEST, MIDDLE].map(|cell| posted_to(&app, &defenders, cell)),
        [1, 1]
    );

    held.release(&mut app, MIDDLE);
    for _ in 1..review_ticks {
        app.update();
        assert_eq!(
            [WEST, MIDDLE].map(|cell| posted_to(&app, &defenders, cell)),
            [1, 1],
            "the lost cell keeps its post until the next review"
        );
    }
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(
        [WEST, MIDDLE].map(|cell| posted_to(&app, &defenders, cell)),
        [2, 0]
    );
}

#[test]
fn a_posted_defender_keeps_its_post_through_a_threat_response_and_returns_to_it() {
    let mut app = garrison_app(&[WEST, MIDDLE], &[WEST], 1);
    let [defender] = defenders_in(&mut app, WEST, 1)[..] else {
        unreachable!()
    };
    app.world_mut()
        .entity_mut(defender)
        .insert(GarrisonPost { cell: WEST });
    app.update();
    assert_eq!(post(&app, defender), Some(WEST));

    let hostile = hostile_worker(&mut app, common::cell_world_center(MIDDLE));
    app.update();
    assert_eq!(
        app.world()
            .get::<DefenderResponse>(defender)
            .map(|response| response.target),
        Some(hostile),
        "a hostile in a Held Cell is a Threat"
    );
    for _ in 0..120 {
        app.update();
    }
    assert_eq!(
        cell_of(&app, defender),
        MIDDLE,
        "the responder chases the Threat"
    );
    assert_eq!(
        post(&app, defender),
        Some(WEST),
        "the response keeps the post"
    );

    app.world_mut().despawn(hostile);
    app.update();
    assert!(app.world().get::<DefenderResponse>(defender).is_none());
    assert_eq!(destination(&app, defender), Some(WEST), "back to its post");
}

#[test]
fn a_posted_defender_keeps_its_post_through_a_rout_to_the_nearest_safe_held_cell() {
    let mut app = garrison_app(&[WEST, MIDDLE], &[MIDDLE], 1);
    let [defender] = defenders_in(&mut app, MIDDLE, 1)[..] else {
        unreachable!()
    };
    app.world_mut()
        .entity_mut(defender)
        .insert(GarrisonPost { cell: MIDDLE });
    app.update();
    assert_eq!(post(&app, defender), Some(MIDDLE));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.combat.rout_confirm_ticks = 1;
        tuning.combat.rout_min_ticks = 30;
    }
    // A pending claim beside the Defender is nearer than the held cell west.
    let pending = MIDDLE + IVec2::Y;
    common::claim_cells(&mut app, SwarmId::PLAYER, [pending]);
    let middle = common::cell_world_center(MIDDLE);
    app.world_mut().entity_mut(defender).insert(Health {
        current: 20,
        max: 100,
    });
    app.world_mut()
        .get_mut::<Transform>(defender)
        .unwrap()
        .translation = (middle + Vec2::Y * 200.0).extend(0.0);
    let hostile =
        common::spawn_stationary_defender_at(&mut app, middle + Vec2::new(160.0, 100.0), OPPONENT);

    let mut routed = false;
    for _ in 0..5 {
        app.update();
        if let Some(rout) = app.world().get::<DefenderRout>(defender) {
            assert_eq!(rout.cell, WEST, "the nearest safe Held Cell");
            routed = true;
            break;
        }
    }
    assert!(routed, "the outmatched Defender routs");
    assert_eq!(
        post(&app, defender),
        Some(MIDDLE),
        "the Rout keeps the post"
    );

    app.world_mut().despawn(hostile);
    for _ in 0..240 {
        app.update();
        if app.world().get::<DefenderRout>(defender).is_none() {
            break;
        }
    }
    assert!(app.world().get::<DefenderRout>(defender).is_none());
    app.update();
    assert_eq!(post(&app, defender), Some(MIDDLE));
    assert_eq!(
        destination(&app, defender),
        Some(MIDDLE),
        "back to its post"
    );
}

#[test]
fn a_cut_off_cell_that_is_claimed_and_held_keeps_its_garrison_and_its_demand() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{HeldCell, HeldGround};

    let mut app = common::sim_app_with_held_ground();
    app.add_plugins(PopulationDemandPlugin);
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.combat.garrison_review_ticks = 1;
        tuning.combat.garrison_size = 1;
    }
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let mut held = common::hold_cells(&mut app, swarm, &[WEST, MIDDLE, EAST]);
    // MIDDLE is held but not claimed, so releasing it changes no Garrison.
    common::claim_cells(&mut app, SwarmId::PLAYER, [WEST, EAST]);
    app.update();
    let defender_demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
    for _ in 0..3 {
        app.update();
    }
    let demand = defender_demand(&app);
    assert_eq!(
        demand, 2,
        "a Garrison of one for each claimed and held cell"
    );

    held.release(&mut app, MIDDLE);
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(
        app.world().resource::<HeldGround>().cell(EAST),
        Some(HeldCell {
            holder: SwarmId::PLAYER,
            cut_off: true,
        })
    );
    assert_eq!(defender_demand(&app), demand, "and is still owed it");
}

#[test]
fn a_dead_defender_leaves_a_vacancy_the_next_review_fills() {
    let mut app = garrison_app(&[WEST, MIDDLE], &[WEST, MIDDLE], 1);
    let defenders = defenders_in(&mut app, WEST, 3);
    for _ in 0..3 {
        app.update();
    }
    let counts = [WEST, MIDDLE].map(|cell| posted_to(&app, &defenders, cell));
    assert_eq!(counts.iter().sum::<usize>(), 3);
    let fallen = defenders
        .iter()
        .copied()
        .find(|defender| post(&app, *defender) == Some(WEST))
        .unwrap();
    app.world_mut().get_mut::<Health>(fallen).unwrap().current = 0;
    app.update();
    let rest = defenders
        .iter()
        .copied()
        .filter(|defender| *defender != fallen)
        .collect::<Vec<_>>();
    let after = [WEST, MIDDLE].map(|cell| posted_to(&app, &rest, cell));
    assert_eq!(
        after.iter().max().unwrap() - after.iter().min().unwrap(),
        0,
        "the two that remain stand one to a cell: {after:?}"
    );
}

/// The player holds WEST, MIDDLE and EAST in a row; the opponent holds the
/// `enemy` cells east of EAST, and the player claims the first `claimed` of
/// them. Twelve Defenders stand posted [6, 3, 3] by the front rule, unless
/// told otherwise, and posts are reviewed every tick from now on.
struct Muster {
    app: App,
    defenders: Vec<Entity>,
}

fn muster_scene(enemy_cells: usize, claimed: usize, defenders: usize) -> Muster {
    let enemy = (0..enemy_cells)
        .map(|step| IVec2::new(3 + step as i32, 1))
        .collect::<Vec<_>>();
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.combat.garrison_review_ticks = u32::MAX;
        // No Wave sets out of the Muster these tests count.
        tuning.combat.wave_ready_fraction = 100.0;
    }
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::hold_cells(&mut app, swarm, &[WEST, MIDDLE, EAST]);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    common::hold_cells(&mut app, opponent, &enemy);
    common::claim_cells(&mut app, OPPONENT, enemy.iter().copied());
    common::claim_cells(
        &mut app,
        SwarmId::PLAYER,
        [WEST, MIDDLE, EAST]
            .into_iter()
            .chain(enemy.iter().take(claimed).copied()),
    );
    for _ in 0..12 {
        app.update();
    }
    let defenders = (0..defenders)
        .map(|index| {
            let cell = [EAST, MIDDLE, WEST][index % 3];
            let defender = common::spawn_stationary_defender_at(
                &mut app,
                common::cell_world_center(cell) + Vec2::new(index as f32 * 6.0 - 100.0, -150.0),
                SwarmId::PLAYER,
            );
            app.world_mut()
                .entity_mut(defender)
                .insert(GarrisonPost { cell });
            defender
        })
        .collect();
    Muster { app, defenders }
}

impl Muster {
    /// One review, then a few ticks.
    fn review(&mut self) {
        self.app
            .world_mut()
            .resource_mut::<Tuning>()
            .combat
            .garrison_review_ticks = 1;
        self.app.update();
        self.app
            .world_mut()
            .resource_mut::<Tuning>()
            .combat
            .garrison_review_ticks = u32::MAX;
        for _ in 0..3 {
            self.app.update();
        }
    }
}

#[test]
fn each_claim_on_an_enemy_held_cell_calls_a_tenth_of_the_defenders_and_releasing_sends_them_back() {
    for (claims, called) in [(1, 12), (5, 60), (10, 120)] {
        let mut scene = muster_scene(10, claims, 120);
        scene.review();
        assert_eq!(
            mustering(&scene.app, &scene.defenders).len(),
            called,
            "{claims} claims"
        );
        assert!(
            scene
                .defenders
                .iter()
                .all(|defender| (post(&scene.app, *defender).is_some())
                    != scene.app.world().get::<MusterMember>(*defender).is_some()),
            "a Defender is posted or in the Muster, never both or neither"
        );

        // The claims are released; the share returns at the next review.
        {
            let mut grid = scene.app.world_mut().resource_mut::<ClaimGrid>();
            for step in 0..claims {
                grid.release(IVec2::new(3 + step as i32, 1), SwarmId::PLAYER);
            }
        }
        scene.review();
        assert!(
            mustering(&scene.app, &scene.defenders).is_empty(),
            "{claims} released"
        );
        assert!(
            scene
                .defenders
                .iter()
                .all(|defender| post(&scene.app, *defender).is_some()),
            "all posted again"
        );
    }
}

#[test]
fn the_posts_nearest_the_muster_cell_give_first() {
    let mut scene = muster_scene(6, 6, 12);
    // Posted 6, 3 and 3 to EAST (the Front Cell), MIDDLE and WEST, 12 in all.
    for (index, defender) in scene.defenders.clone().into_iter().enumerate() {
        let cell = if index < 6 {
            EAST
        } else if index < 9 {
            MIDDLE
        } else {
            WEST
        };
        scene
            .app
            .world_mut()
            .entity_mut(defender)
            .insert(GarrisonPost { cell });
    }
    scene.review();
    let muster = mustering(&scene.app, &scene.defenders);
    assert_eq!(muster.len(), 8, "six claims call eight of twelve");
    let from = |cells: &[usize]| {
        cells
            .iter()
            .filter(|index| muster.contains(&scene.defenders[**index]))
            .count()
    };
    assert_eq!(
        from(&[0, 1, 2, 3, 4, 5]),
        6,
        "EAST, beside the Muster Cell, gives all"
    );
    assert_eq!(from(&[6, 7, 8]), 2, "MIDDLE gives the rest");
    assert_eq!(from(&[9, 10, 11]), 0, "WEST, the farthest, gives none");
}

#[test]
fn a_new_defender_is_posted_at_the_next_review_and_not_before() {
    let mut app = garrison_app(&[WEST, MIDDLE], &[WEST, MIDDLE], 100);
    for _ in 0..3 {
        app.update();
    }
    let [defender] = defenders_in(&mut app, WEST, 1)[..] else {
        unreachable!()
    };
    for _ in 0..50 {
        app.update();
    }
    assert!(post(&app, defender).is_none(), "no review yet");
    for _ in 0..60 {
        app.update();
    }
    assert!(post(&app, defender).is_some(), "posted at the review");
}

#[test]
fn a_muster_defender_gathers_in_the_muster_cell_of_the_objective() {
    let mut scene = muster_scene(2, 1, 12);
    scene.review();
    let objective = scene
        .app
        .world()
        .resource::<Objectives>()
        .get(SwarmId::PLAYER)
        .expect("the claimed enemy cell is the Objective");
    let muster = mustering(&scene.app, &scene.defenders);
    assert!(!muster.is_empty());
    for _ in 0..3 {
        scene.app.update();
    }
    for defender in muster {
        let destination = scene
            .app
            .world()
            .get::<DirectMovementComponent>(defender)
            .map(|movement| world_to_cell(movement.xy));
        assert_eq!(destination, Some(objective.muster), "the Muster gathers");
    }
}

#[test]
fn a_wave_member_is_neither_posted_nor_called() {
    let mut scene = muster_scene(2, 1, 12);
    let out = scene.defenders[0];
    scene
        .app
        .world_mut()
        .entity_mut(out)
        .remove::<GarrisonPost>()
        .insert(WaveMember {
            muster: EAST,
            returning_to: None,
        });
    scene.review();
    assert!(post(&scene.app, out).is_none());
    assert!(scene.app.world().get::<MusterMember>(out).is_none());
}
