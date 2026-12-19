//! Offscreen evidence of claims wire cannot reach, in a Standard match with its
//! interface: from the player's start, a row of claims that grows and waits
//! cell after cell, and two patches of claims with no way for wire to them.
//! The patches are edged in the warning colour, the row is not, and the status
//! panel counts the patches' cells. Captured at middle and far zoom and over
//! the whole map.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{GrowingCells, PendingClaims, SwarmId},
    ui::match_banner::MatchBannerRoot,
};

use crate::{
    harness::{TestContext, TestFlow},
    held_ground_look::{Script, Step, cell_centre, drive},
};

const CHAIN: [IVec2; 4] = [
    IVec2::new(1, 0),
    IVec2::new(2, 0),
    IVec2::new(3, 0),
    IVec2::new(4, 0),
];
/// Two patches: one a row away from the chain, one farther off alone.
const BLOCKED: [IVec2; 5] = [
    IVec2::new(2, 2),
    IVec2::new(3, 2),
    IVec2::new(4, 2),
    IVec2::new(4, 3),
    IVec2::new(1, 4),
];
const CLAIM_AT: f32 = 0.5;
const SHOWN_AT: f32 = 1.5;

fn claim(world: &mut World) {
    for entity in world
        .query_filtered::<Entity, With<MatchBannerRoot>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(entity);
    }
    let mut grid = world.resource_mut::<ClaimGrid>();
    for cell in CHAIN.into_iter().chain(BLOCKED) {
        grid.claim(cell, SwarmId::PLAYER);
    }
}

fn assert_classed(world: &mut World) {
    let growing = world.resource::<GrowingCells>().get(SwarmId::PLAYER);
    assert!(growing.contains(&CHAIN[0]), "{growing:?}");
    let claims = world.resource::<PendingClaims>();
    assert_eq!(claims.waiting(SwarmId::PLAYER), &CHAIN[1..]);
    let blocked = claims
        .blocked(SwarmId::PLAYER)
        .iter()
        .map(|claim| claim.cell)
        .collect::<Vec<_>>();
    assert_eq!(blocked, BLOCKED);
}

pub fn blocked_claims(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |_| {
        let centre = cell_centre(IVec2::new(2, 2));
        Script {
            name: "blocked_claims".into(),
            steps: vec![
                Step::RunUntil(CLAIM_AT),
                Step::Act(claim),
                Step::RunUntil(SHOWN_AT),
                Step::Act(assert_classed),
                Step::Shot("middle", centre, 5.0),
                Step::Shot("far", centre, 10.0),
                Step::Shot("whole_map", Vec2::splat(6400.0), 21.0),
            ],
            index: 0,
            settle: 0,
        }
    })
}
