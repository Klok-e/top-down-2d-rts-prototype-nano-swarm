//! Offscreen evidence of what decides matches, on simulation state built
//! directly: dying ground, fighting at the border and planned wire, each at
//! close, middle and far zoom.
//!
//! - `dying_ground`: a group of the player's cells and a corner of the
//!   Opponent Swarm's block cut off halfway through their withering, beside
//!   live ground.
//! - `border_fight`: Defenders of both swarms out in Skirmish Parties and a
//!   Wave at the front between the two swarms' ground.
//! - `planned_wire`: the player's ground with pending claims beside it and
//!   the Filaments planned into them, none built.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    nanobot::{NanobotType, SkirmishMember, SkirmishParties, WaveMember},
};

use crate::{
    harness::{TestContext, TestFlow},
    held_ground_look::{
        CUT_GROUP, OPPONENT_BLOCK, PLAYER_BLOCK, Script, Step, cell_centre, clear_scene, drive,
        lay_ground, layer, nanobot, swarm_entity,
    },
};

const CLOSE: f32 = 1.2;
const MIDDLE: f32 = 4.0;
const FAR: f32 = 8.0;
const WHOLE_MAP: f32 = 13.6;
/// Simulation seconds after which every cell of the scene is grown.
const GROWN_AT: f32 = 12.0;
/// The Opponent Swarm's cells whose claims it releases.
const OPPONENT_CUT: [IVec2; 2] = [IVec2::new(11, 7), IVec2::new(11, 6)];

fn front() -> Vec2 {
    Vec2::new(
        OPPONENT_BLOCK.0.x as f32,
        (PLAYER_BLOCK.0.y + PLAYER_BLOCK.1.y + 1) as f32 * 0.5,
    ) * ZONE_BLOCK_SIZE
}

fn release(world: &mut World, player: bool, cells: &[IVec2]) {
    let (_, swarm) = swarm_entity(world, player);
    let mut grid = world.resource_mut::<ClaimGrid>();
    for &cell in cells {
        grid.release(cell, swarm);
    }
}

fn cut(world: &mut World) {
    release(world, true, &CUT_GROUP[..1]);
    release(world, false, &OPPONENT_CUT);
}

fn shots(at: Vec2) -> [Step; 4] {
    [
        Step::Shot("close", at, CLOSE),
        Step::Shot("middle", at, MIDDLE),
        Step::Shot("far", front(), FAR),
        Step::Shot("whole_map", Vec2::splat(6400.0), WHOLE_MAP),
    ]
}

pub fn dying_ground(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |_| {
        let mut steps = vec![
            Step::Act(lay_ground),
            Step::RunUntil(GROWN_AT),
            Step::Act(cut),
            // Halfway through a withering of sixty seconds.
            Step::RunUntil(GROWN_AT + 30.0),
        ];
        steps.extend(shots(cell_centre(IVec2::new(6, 8))));
        Script {
            name: "dying_ground".into(),
            steps,
            index: 0,
            settle: 0,
        }
    })
}

/// Defenders of both swarms at the front, half of them out in Skirmish
/// Parties and a few of the player's in a Wave, among idle Garrisons.
fn spawn_fighters(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    let (_, opponent) = swarm_entity(world, false);
    let front_x = OPPONENT_BLOCK.0.x as f32 * ZONE_BLOCK_SIZE;
    for row in PLAYER_BLOCK.0.y..=PLAYER_BLOCK.1.y {
        for k in 0..6 {
            let y = (row as f32 + 0.15 + 0.14 * k as f32) * ZONE_BLOCK_SIZE;
            let depth = 60.0 + 70.0 * (k % 3) as f32;
            for (swarm, side, own, enemy) in [
                (player, -1.0, IVec2::new(7, row), IVec2::new(8, row)),
                (opponent, 1.0, IVec2::new(8, row), IVec2::new(7, row)),
            ] {
                let at = Vec2::new(front_x + side * depth, y);
                let heading = if side < 0.0 {
                    0.0
                } else {
                    std::f32::consts::PI
                };
                let entity = nanobot(world, swarm, NanobotType::Defender, at, heading);
                if row % 2 == 0 && k < 4 {
                    world.entity_mut(entity).insert(SkirmishMember {
                        front: own,
                        target: enemy,
                    });
                    world
                        .resource_mut::<SkirmishParties>()
                        .set(swarm, own, enemy);
                } else if swarm == player && row == PLAYER_BLOCK.1.y && k < 5 {
                    world.entity_mut(entity).insert(WaveMember {
                        stronghold: own,
                        returning_to: None,
                    });
                }
            }
        }
    }
    // Garrisons at rest away from the front.
    for (block, swarm) in [(PLAYER_BLOCK, player), (OPPONENT_BLOCK, opponent)] {
        for x in block.0.x..=block.1.x {
            for y in block.0.y..=block.1.y {
                if (x + y) % 2 == 0 {
                    nanobot(
                        world,
                        swarm,
                        NanobotType::Defender,
                        cell_centre(IVec2::new(x, y)),
                        0.0,
                    );
                }
            }
        }
    }
}

pub fn border_fight(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |_| {
        let mut steps = vec![
            Step::Act(|world| {
                lay_ground(world);
                release(world, true, &CUT_GROUP);
            }),
            Step::RunUntil(GROWN_AT),
            Step::Act(spawn_fighters),
        ];
        steps.extend(shots(front()));
        Script {
            name: "border_fight".into(),
            steps,
            index: 0,
            settle: 0,
        }
    })
}

/// Twenty cells around the player's ground that it claims and plans
/// Filaments into: the rows above it and the columns either side.
fn planned_into() -> impl Iterator<Item = IVec2> {
    let (min, max) = PLAYER_BLOCK;
    let above = (min.x - 1..=max.x + 1).map(move |x| IVec2::new(x, max.y + 1));
    let further = (min.x..=max.x).map(move |x| IVec2::new(x, max.y + 2));
    let sides =
        (min.y..=max.y).flat_map(move |y| [IVec2::new(min.x - 1, y), IVec2::new(max.x + 1, y)]);
    above.chain(further).chain(sides)
}

fn lay_player_ground(world: &mut World) {
    clear_scene(world);
    layer(world, true).comb(PLAYER_BLOCK, 5);
}

fn claim_beside(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    let mut grid = world.resource_mut::<ClaimGrid>();
    for cell in planned_into() {
        grid.claim(cell, player);
    }
}

pub fn planned_wire(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |_| {
        let mut steps = vec![
            Step::Act(lay_player_ground),
            Step::RunUntil(GROWN_AT),
            Step::Act(claim_beside),
            Step::RunUntil(GROWN_AT + 1.0),
        ];
        steps.extend(shots(cell_centre(IVec2::new(5, 8))));
        Script {
            name: "planned_wire".into(),
            steps,
            index: 0,
            settle: 0,
        }
    })
}
