//! Strongholds: a Held Cell that its swarm's controller has given a share of
//! its Defenders. The share is a percentage of all the swarm's living
//! Defenders, rounded up, filled from the nearest posts at a review.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        GarrisonPost, HeldGround, StrongholdMember, StrongholdRefusal, Strongholds, SwarmId,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const PLAYER: SwarmId = SwarmId::PLAYER;
const ROW: [IVec2; 4] = [
    IVec2::new(0, 1),
    IVec2::new(1, 1),
    IVec2::new(2, 1),
    IVec2::new(3, 1),
];

struct Scene {
    app: App,
    fixture: common::HeldCellsFixture,
    defenders: Vec<Entity>,
}

/// The player holds and claims a row of four cells, every one of them a
/// Border Cell, with `per_cell[i]` stationary Defenders posted to `ROW[i]`.
fn scene(per_cell: [usize; 4]) -> Scene {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = u32::MAX;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let fixture = common::hold_cells(&mut app, swarm, &ROW);
    common::claim_cells(&mut app, PLAYER, ROW);
    for _ in 0..12 {
        app.update();
    }
    let mut defenders = Vec::new();
    for (cell, count) in ROW.into_iter().zip(per_cell) {
        for index in 0..count {
            let offset = Vec2::new(
                (index % 16) as f32 * 24.0 - 180.0,
                (index / 16) as f32 * 24.0 - 150.0,
            );
            let defender = common::spawn_stationary_defender_at(
                &mut app,
                common::cell_world_center(cell) + offset,
                PLAYER,
            );
            app.world_mut()
                .entity_mut(defender)
                .insert(GarrisonPost { cell });
            defenders.push(defender);
        }
    }
    Scene {
        app,
        fixture,
        defenders,
    }
}

impl Scene {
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

    fn set(&mut self, cell: IVec2, share: u32) -> Result<(), StrongholdRefusal> {
        set_stronghold(&mut self.app, PLAYER, cell, share)
    }

    fn called(&self, cell: IVec2) -> Vec<Entity> {
        self.defenders
            .iter()
            .copied()
            .filter(|defender| {
                self.app
                    .world()
                    .get::<StrongholdMember>(*defender)
                    .is_some_and(|member| member.cell == cell)
            })
            .collect()
    }

    fn posted_to(&self, cell: IVec2) -> usize {
        self.defenders
            .iter()
            .filter(|defender| {
                self.app
                    .world()
                    .get::<GarrisonPost>(**defender)
                    .is_some_and(|post| post.cell == cell)
            })
            .count()
    }
}

fn set_stronghold(
    app: &mut App,
    swarm: SwarmId,
    cell: IVec2,
    share: u32,
) -> Result<(), StrongholdRefusal> {
    app.world_mut()
        .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
            strongholds.set(world.resource::<HeldGround>(), swarm, cell, share)
        })
}

#[test]
fn a_twenty_percent_stronghold_calls_twenty_of_a_hundred_the_nearest_posts_first_and_the_rest_are_posted_over_the_border()
 {
    let mut scene = scene([25, 25, 25, 25]);
    scene.review();
    assert_eq!(scene.set(ROW[3], 20), Ok(()));
    scene.review();

    let called = scene.called(ROW[3]);
    assert_eq!(called.len(), 20);
    for defender in &called {
        assert!(
            scene.app.world().get::<GarrisonPost>(*defender).is_none(),
            "a called Defender holds no post"
        );
        let at = scene
            .app
            .world()
            .get::<Transform>(*defender)
            .unwrap()
            .translation
            .truncate();
        assert_eq!(
            top_down_2d_rts_prototype_nano_swarm::nanobot::world_to_cell(at),
            ROW[3],
            "the posts in the Stronghold's own cell give first"
        );
    }
    // The other 80 are divided evenly over the four Border Cells, the
    // Stronghold's cell included: it keeps its ordinary posts beside its share.
    for cell in ROW {
        assert_eq!(scene.posted_to(cell), 20, "{cell}");
    }
}

#[test]
fn the_nearest_posts_give_first_and_a_cell_far_away_gives_last() {
    let mut scene = scene([40, 30, 20, 10]);
    assert_eq!(scene.set(ROW[3], 50), Ok(()));
    scene.review();
    let called = scene.called(ROW[3]);
    assert_eq!(called.len(), 50);
    let from = |cell: IVec2| {
        called
            .iter()
            .filter(|defender| {
                top_down_2d_rts_prototype_nano_swarm::nanobot::world_to_cell(
                    scene
                        .app
                        .world()
                        .get::<Transform>(**defender)
                        .unwrap()
                        .translation
                        .truncate(),
                ) == cell
            })
            .count()
    };
    assert_eq!(from(ROW[3]), 10, "all of its own cell's posts");
    assert_eq!(from(ROW[2]), 20, "then the next cell's");
    assert_eq!(from(ROW[1]), 20, "then the one beyond, as far as it takes");
    assert_eq!(from(ROW[0]), 0, "the farthest gives nothing");
}

#[test]
fn shares_of_fifty_twenty_twenty_and_ten_are_accepted_and_a_further_five_is_refused() {
    let mut scene = scene([5, 5, 5, 5]);
    assert_eq!(scene.set(ROW[0], 50), Ok(()));
    assert_eq!(scene.set(ROW[1], 20), Ok(()));
    assert_eq!(scene.set(ROW[2], 20), Ok(()));
    assert_eq!(scene.set(ROW[3], 10), Ok(()));
    assert_eq!(
        scene
            .app
            .world()
            .resource::<Strongholds>()
            .committed(PLAYER),
        100
    );
    let beside = IVec2::new(4, 1);
    scene.fixture.extend(&mut scene.app, ROW[3], beside);
    common::claim_cells(&mut scene.app, PLAYER, [beside]);
    for _ in 0..3 {
        scene.app.update();
    }
    assert_eq!(
        scene.set(beside, 5),
        Err(StrongholdRefusal::OverCommitted),
        "a further 5 percent is over 100"
    );
    assert_eq!(
        scene.set(ROW[3], 20),
        Err(StrongholdRefusal::OverCommitted),
        "a larger share for a Stronghold counts what the others hold"
    );
    assert_eq!(scene.set(ROW[3], 5), Ok(()), "a smaller share fits");
    assert_eq!(scene.set(beside, 5), Ok(()), "and frees room for a new one");
}

#[test]
fn only_the_four_shares_are_accepted_and_only_on_a_cell_the_swarm_holds() {
    let mut scene = scene([1, 1, 1, 1]);
    for share in [0, 1, 4, 15, 25, 100] {
        assert_eq!(
            scene.set(ROW[0], share),
            Err(StrongholdRefusal::InvalidShare),
            "{share}"
        );
    }
    assert_eq!(
        scene.set(IVec2::new(9, 9), 10),
        Err(StrongholdRefusal::NotHeld)
    );
    assert_eq!(
        scene.set(ROW[0], 10),
        Ok(()),
        "the refusals changed nothing"
    );
    let mut strongholds = scene.app.world_mut().resource_mut::<Strongholds>();
    assert_eq!(
        strongholds.clear(PLAYER, ROW[1]),
        Err(StrongholdRefusal::NotAStronghold)
    );
    assert_eq!(strongholds.clear(PLAYER, ROW[0]), Ok(()));
    assert_eq!(strongholds.committed(PLAYER), 0);
}

#[test]
fn a_share_counts_all_the_living_defenders_rounded_up_and_follows_their_number() {
    let mut scene = scene([3, 3, 3, 3]);
    scene.review();
    assert_eq!(scene.set(ROW[0], 10), Ok(()));
    scene.review();
    assert_eq!(
        scene.called(ROW[0]).len(),
        2,
        "ten percent of 12 is 1.2: two"
    );
    let extra = common::spawn_stationary_defender_at(
        &mut scene.app,
        common::cell_world_center(ROW[1]),
        PLAYER,
    );
    scene.defenders.push(extra);
    for _ in 0..9 {
        let defender = common::spawn_stationary_defender_at(
            &mut scene.app,
            common::cell_world_center(ROW[1]),
            PLAYER,
        );
        scene.defenders.push(defender);
    }
    scene.review();
    assert_eq!(
        scene.called(ROW[0]).len(),
        3,
        "ten percent of 22 is 2.2: three"
    );
}

#[test]
fn a_stronghold_whose_cell_the_swarm_no_longer_holds_loses_its_share_and_its_defenders_return_to_posts()
 {
    let mut scene = scene([10, 10, 10, 10]);
    assert_eq!(scene.set(ROW[3], 20), Ok(()));
    scene.review();
    assert_eq!(scene.called(ROW[3]).len(), 8);

    scene.fixture.release(&mut scene.app, ROW[3]);
    for _ in 0..3 {
        scene.app.update();
    }
    assert!(
        scene
            .app
            .world()
            .resource::<Strongholds>()
            .get(PLAYER, ROW[3])
            .is_none(),
        "the share went with the cell"
    );
    assert!(
        scene.called(ROW[3]).is_empty(),
        "its Defenders are released"
    );
    scene.review();
    let posted: usize = ROW[..3].iter().map(|cell| scene.posted_to(*cell)).sum();
    assert_eq!(posted, 40, "everyone is posted over the cells still held");
}

#[test]
fn clearing_a_share_returns_its_defenders_to_the_ordinary_division() {
    let mut scene = scene([10, 10, 10, 10]);
    assert_eq!(scene.set(ROW[1], 50), Ok(()));
    scene.review();
    assert_eq!(scene.called(ROW[1]).len(), 20);
    assert_eq!(
        scene
            .app
            .world_mut()
            .resource_mut::<Strongholds>()
            .clear(PLAYER, ROW[1]),
        Ok(())
    );
    for _ in 0..2 {
        scene.app.update();
    }
    assert!(scene.called(ROW[1]).is_empty());
    scene.review();
    for cell in ROW {
        assert_eq!(scene.posted_to(cell), 10, "{cell}");
    }
}

#[test]
fn called_defenders_walk_to_the_stronghold_and_count_as_standing_there() {
    let mut scene = scene([0, 0, 0, 0]);
    let walkers = (0..10)
        .map(|index| {
            let defender = common::spawn_defender_at(
                &mut scene.app,
                common::cell_world_center(ROW[0]) + Vec2::new(index as f32 * 12.0 - 60.0, 120.0),
            );
            scene
                .app
                .world_mut()
                .entity_mut(defender)
                .insert(GarrisonPost { cell: ROW[0] });
            defender
        })
        .collect::<Vec<_>>();
    scene.defenders.extend(&walkers);
    assert_eq!(scene.set(ROW[3], 50), Ok(()));
    scene.review();
    assert_eq!(scene.called(ROW[3]).len(), 5);
    let standing = |scene: &Scene| {
        scene
            .app
            .world()
            .resource::<Strongholds>()
            .get(PLAYER, ROW[3])
            .unwrap()
    };
    assert_eq!(standing(&scene).called, 5);
    assert_eq!(standing(&scene).standing, 0, "they are still on their way");
    for _ in 0..1_500 {
        scene.app.update();
    }
    assert_eq!(standing(&scene).standing, 5, "now they stand in its cell");
}

/// The Defenders the Stronghold in `cell` has called, as a sorted set.
fn called_set(scene: &Scene, cell: IVec2) -> Vec<Entity> {
    let mut called = scene.called(cell);
    called.sort();
    called
}

#[test]
fn a_stronghold_keeps_its_called_defenders_while_the_swarm_gains_three_border_cells() {
    let mut scene = scene([5, 5, 5, 5]);
    assert_eq!(scene.set(ROW[3], 50), Ok(()));
    scene.review();
    let called = called_set(&scene, ROW[3]);
    assert_eq!(called.len(), 10);

    // Each new Border Cell changes the division of the posts at its review.
    let more = [IVec2::new(0, 2), IVec2::new(1, 2), IVec2::new(2, 2)];
    for (from, to) in [ROW[0], ROW[1], ROW[2]].into_iter().zip(more) {
        scene.fixture.extend(&mut scene.app, from, to);
        common::claim_cells(&mut scene.app, PLAYER, [to]);
        for _ in 0..12 {
            scene.app.update();
        }
        scene.review();
        assert_eq!(called_set(&scene, ROW[3]), called, "after gaining {to}");
        assert!(
            scene.called(ROW[3]).iter().all(|&defender| scene
                .app
                .world()
                .get::<GarrisonPost>(defender)
                .is_none()),
            "a called Defender holds no post"
        );
    }
}

#[test]
fn called_defenders_answering_a_threat_stay_called_and_walk_back_to_the_stronghold() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderResponse;

    let mut scene = scene([0, 0, 0, 0]);
    let walkers = (0..10)
        .map(|index| {
            common::spawn_defender_at(
                &mut scene.app,
                // The first spawned, which the call takes first, stand nearest the Threat.
                common::cell_world_center(ROW[3])
                    + Vec2::new((9 - index) as f32 * 12.0 - 60.0, 120.0),
            )
        })
        .collect::<Vec<_>>();
    scene.defenders.extend(&walkers);
    assert_eq!(scene.set(ROW[3], 50), Ok(()));
    scene.review();
    for _ in 0..600 {
        scene.app.update();
    }
    let called = called_set(&scene, ROW[3]);
    assert_eq!(called.len(), 5);

    // An enemy Defender stands in a held cell: the Defenders answer it, the
    // called ones among them, and stay called while they are away.
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut scene.app, Vec2::ZERO, &[]);
    let enemy = *scene.app.world().get::<SwarmId>(opponent).unwrap();
    // One called Defender stands beside the Threat, so it is among those that answer
    // whichever order the others are in.
    let nearest = called[0];
    scene
        .app
        .world_mut()
        .get_mut::<Transform>(nearest)
        .unwrap()
        .translation = (common::cell_world_center(ROW[2]) + Vec2::new(40.0, 0.0)).extend(0.0);
    let hostile = common::spawn_stationary_defender_at(
        &mut scene.app,
        common::cell_world_center(ROW[2]),
        enemy,
    );
    let mut answered = false;
    for _ in 0..600 {
        scene.app.update();
        answered |= called.iter().any(|&defender| {
            scene
                .app
                .world()
                .get::<DefenderResponse>(defender)
                .is_some()
        });
    }
    assert!(answered, "a called Defender answered the Threat");
    scene.review();
    assert_eq!(called_set(&scene, ROW[3]), called, "away, they stay called");

    scene.app.world_mut().despawn(hostile);
    for _ in 0..1_500 {
        scene.app.update();
    }
    scene.review();
    let stronghold = scene
        .app
        .world()
        .resource::<Strongholds>()
        .get(PLAYER, ROW[3])
        .unwrap();
    assert_eq!((stronghold.called, stronghold.standing), (5, 5));
    assert_eq!(called_set(&scene, ROW[3]), called);
}
