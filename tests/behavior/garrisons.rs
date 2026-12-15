//! Garrisons and the Reserve: each claimed and held cell is owed a Garrison,
//! Garrisons fill evenly before the Reserve, posts change only at a review
//! and survive Threat responses and Routs, and the Reserve gathers in the
//! Muster Cell or, with no Objective, stages over the swarm's Held Cells.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        DefenderResponse, DefenderRout, DefenderStanding, DirectMovementComponent, GarrisonPost,
        Health, NanobotType, Objectives, PopulationDemand, PopulationDemandPlugin, SwarmId,
        SwarmMember, world_to_cell,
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
            let offset = Vec2::new(index as f32 * 12.0 - 60.0, 120.0);
            common::spawn_defender_at(app, common::cell_world_center(cell) + offset)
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
fn defender_demand_is_a_garrison_for_each_claimed_cell_and_no_other_paint() {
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
        3 * garrison_size,
        "two Garrisons owed and a Reserve for the pending cell"
    );

    {
        let mut grid = app.world_mut().resource_mut::<IntentGrid>();
        for cell in [IVec2::new(3, 1), IVec2::new(0, 2)] {
            grid.paint(cell, IntentKind::Gather, SwarmId::PLAYER);
            grid.paint(cell, IntentKind::Build, SwarmId::PLAYER);
            grid.paint(cell, IntentKind::Corridor, SwarmId::PLAYER);
        }
        grid.paint(MIDDLE, IntentKind::Gather, SwarmId::PLAYER);
    }
    assert_eq!(
        defender_demand(&mut app),
        3 * garrison_size,
        "paint of other kinds raises no demand"
    );

    app.world_mut()
        .resource_mut::<IntentGrid>()
        .erase(EAST, IntentKind::Defend, SwarmId::PLAYER);
    assert_eq!(defender_demand(&mut app), 2 * garrison_size);
}

#[test]
fn garrisons_fill_evenly_before_the_reserve() {
    let mut app = garrison_app(&[WEST, MIDDLE, EAST], &[WEST, MIDDLE, EAST], 1);
    let mut defenders = defenders_in(&mut app, WEST, 5);
    app.update();
    assert_eq!(
        [WEST, MIDDLE, EAST].map(|cell| posted_to(&app, &defenders, cell)),
        [2, 2, 1],
        "no cell gets a second Defender while another has none, and the Reserve stays empty"
    );

    defenders.extend(defenders_in(&mut app, EAST, 9));
    app.update();
    assert_eq!(
        [WEST, MIDDLE, EAST].map(|cell| posted_to(&app, &defenders, cell)),
        [4, 4, 4]
    );
    let reserve = defenders
        .iter()
        .filter(|defender| post(&app, **defender).is_none())
        .count();
    assert_eq!(
        reserve, 2,
        "Defenders beyond the Garrisons form the Reserve"
    );

    for _ in 0..240 {
        app.update();
    }
    for defender in &defenders {
        if let Some(cell) = post(&app, *defender) {
            assert_eq!(
                cell_of(&app, *defender),
                cell,
                "a posted Defender roams its post"
            );
        }
    }
}

#[test]
fn a_vacancy_takes_the_nearest_reserve_defender_or_else_one_of_the_fullest_garrison() {
    let mut app = garrison_app(&[WEST, MIDDLE, EAST], &[WEST], 1);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_size = 1;
    let [first] = defenders_in(&mut app, WEST, 1)[..] else {
        unreachable!()
    };
    app.update();
    assert_eq!(post(&app, first), Some(WEST));
    let far = common::spawn_defender_at(&mut app, common::cell_world_center(WEST));
    let near = common::spawn_defender_at(&mut app, common::cell_world_center(EAST));
    app.update();
    assert_eq!(
        [post(&app, far), post(&app, near)],
        [None, None],
        "the Reserve"
    );

    common::claim_cells(&mut app, SwarmId::PLAYER, [EAST]);
    app.update();
    assert_eq!(post(&app, near), Some(EAST), "the nearest Reserve Defender");
    assert_eq!(post(&app, far), None);

    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_size = 2;
    app.update();
    assert_eq!(
        post(&app, far),
        Some(WEST),
        "the emptiest Garrison with the lowest row and column"
    );
    common::claim_cells(&mut app, SwarmId::PLAYER, [MIDDLE]);
    app.update();
    let all = [first, far, near];
    assert_eq!(
        [WEST, MIDDLE, EAST].map(|cell| posted_to(&app, &all, cell)),
        [1, 1, 1],
        "with no Reserve the fullest Garrison gives up a Defender"
    );
    assert_eq!(
        post(&app, near),
        Some(EAST),
        "a Garrison of one keeps its Defender"
    );
}

#[test]
fn paint_edits_reach_posts_only_at_a_review() {
    let review_ticks = 30;
    let mut app = garrison_app(&[WEST, MIDDLE], &[WEST], review_ticks);
    let defenders = defenders_in(&mut app, WEST, 2);
    for _ in 0..review_ticks {
        app.update();
        if posted_to(&app, &defenders, WEST) == 2 {
            break;
        }
    }
    assert_eq!(posted_to(&app, &defenders, WEST), 2);

    common::claim_cells(&mut app, SwarmId::PLAYER, [MIDDLE]);
    for _ in 1..review_ticks {
        app.update();
        assert_eq!(
            posted_to(&app, &defenders, WEST),
            2,
            "the new claim waits for the next review"
        );
    }
    app.update();
    assert_eq!(
        [WEST, MIDDLE].map(|cell| posted_to(&app, &defenders, cell)),
        [1, 1]
    );

    app.world_mut()
        .resource_mut::<IntentGrid>()
        .erase(WEST, IntentKind::Defend, SwarmId::PLAYER);
    for _ in 1..review_ticks {
        app.update();
        assert_eq!(
            posted_to(&app, &defenders, WEST),
            1,
            "the erased claim keeps its Garrison until the next review"
        );
    }
    app.update();
    assert_eq!(
        [WEST, MIDDLE].map(|cell| posted_to(&app, &defenders, cell)),
        [0, 2]
    );
}

#[test]
fn a_posted_defender_keeps_its_post_through_a_threat_response_and_returns_to_it() {
    let mut app = garrison_app(&[WEST, MIDDLE], &[WEST], 1);
    let [defender] = defenders_in(&mut app, WEST, 1)[..] else {
        unreachable!()
    };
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
fn without_an_objective_the_reserve_stages_evenly_over_held_cells() {
    let mut app = garrison_app(&[WEST, MIDDLE], &[], 1);
    let pending_elsewhere = IVec2::new(5, 5);
    app.world_mut().resource_mut::<IntentGrid>().paint(
        pending_elsewhere,
        IntentKind::Gather,
        SwarmId::PLAYER,
    );
    let defenders = defenders_in(&mut app, WEST, 4);
    app.update();
    assert!(
        app.world()
            .resource::<Objectives>()
            .get(SwarmId::PLAYER)
            .is_none()
    );
    let heading = |cell| {
        defenders
            .iter()
            .filter(|defender| destination(&app, **defender) == Some(cell))
            .count()
    };
    assert_eq!([heading(WEST), heading(MIDDLE)], [2, 2]);
}

#[test]
fn a_swarm_growing_only_into_clear_claims_has_no_objective_and_stages_its_reserve_over_held_cells()
{
    let growing = EAST + IVec2::X;
    let mut app = garrison_app(&[WEST, MIDDLE, EAST], &[WEST, MIDDLE, EAST, growing], 1);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_size = 1;
    let defenders = defenders_in(&mut app, WEST, 6);
    for _ in 0..8 {
        app.update();
    }
    assert!(
        app.world()
            .resource::<Objectives>()
            .get(SwarmId::PLAYER)
            .is_none(),
        "growth into a clear claim has no Objective and no Muster Cell"
    );
    assert_eq!(
        app.world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::GrowingCells>()
            .get(SwarmId::PLAYER),
        [growing]
    );
    let reserve = defenders
        .iter()
        .copied()
        .filter(|defender| post(&app, *defender).is_none())
        .collect::<Vec<_>>();
    assert_eq!(reserve.len(), 3);
    let heading = |cell| {
        reserve
            .iter()
            .filter(|defender| destination(&app, **defender) == Some(cell))
            .count()
    };
    assert_eq!(
        [heading(WEST), heading(MIDDLE), heading(EAST)],
        [1, 1, 1],
        "the Reserve stages over the Held Cells, not beside the growth"
    );
}

#[test]
fn the_reserve_gathers_in_the_muster_cell_of_the_objective() {
    let objective = EAST + IVec2::X;
    let mut app = garrison_app(&[WEST, MIDDLE, EAST], &[WEST, MIDDLE, EAST, objective], 1);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_size = 1;
    let defenders = defenders_in(&mut app, WEST, 5);
    common::spawn_stationary_defender_at(
        &mut app,
        common::cell_world_center(objective) + Vec2::splat(100.0),
        OPPONENT,
    );
    for _ in 0..8 {
        app.update();
    }
    let found = app
        .world()
        .resource::<Objectives>()
        .get(SwarmId::PLAYER)
        .expect("the contested claim beside held ground is the Objective");
    assert_eq!((found.cell, found.muster), (objective, EAST));
    let reserve = defenders
        .iter()
        .copied()
        .filter(|defender| post(&app, *defender).is_none())
        .collect::<Vec<_>>();
    assert_eq!(reserve.len(), 2);
    for defender in &reserve {
        assert_eq!(destination(&app, *defender), Some(EAST));
    }

    for _ in 0..240 {
        app.update();
    }
    for defender in &reserve {
        let position = app
            .world()
            .get::<Transform>(*defender)
            .unwrap()
            .translation
            .truncate();
        assert_eq!(
            world_to_cell(position),
            EAST,
            "the Reserve waits in the Muster Cell"
        );
        assert!(
            DefenderStanding {
                posted: false,
                out: false,
                routing: false,
                position
            }
            .is_gathered(Some(found))
        );
    }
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
    let defenders = defenders_in(&mut app, WEST, 2);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(posted_to(&app, &defenders, EAST), 1);
    let defender_demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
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
    assert_eq!(
        posted_to(&app, &defenders, EAST),
        1,
        "the cut-off cell keeps its Garrison through later reviews"
    );
    assert_eq!(defender_demand(&app), demand, "and is still owed it");
}

#[test]
fn a_dead_defender_leaves_a_vacancy_the_next_review_fills_from_the_reserve() {
    let mut app = garrison_app(&[WEST], &[WEST], 1);
    let garrison_size = app.world().resource::<Tuning>().combat.garrison_size as usize;
    let defenders = defenders_in(&mut app, WEST, garrison_size + 1);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(posted_to(&app, &defenders, WEST), garrison_size);
    let (posted, reserve): (Vec<Entity>, Vec<Entity>) = defenders
        .iter()
        .partition(|defender| post(&app, **defender).is_some());
    assert_eq!(reserve.len(), 1);

    app.world_mut()
        .get_mut::<Health>(posted[0])
        .unwrap()
        .current = 0;
    app.update();
    assert_eq!(
        post(&app, reserve[0]),
        Some(WEST),
        "the Reserve Defender takes the fallen Defender's post"
    );
}
