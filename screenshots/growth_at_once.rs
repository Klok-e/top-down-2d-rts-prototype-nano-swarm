//! Offscreen evidence of a claim painted in one stroke growing at once: the
//! player claims a five-by-five block around its home, and each time the
//! planner has planned, its planned Filaments are completed, so every ring of
//! the block starts spreading together. Captured while the first ring
//! spreads, at close and middle zoom, and once the block is held, to show
//! where the wires end.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    fly_camera::CameraZoom2d,
    growth::GroundHistory,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Filament, HeldGround, OwnerSwarm, PlannedKind, PlannedStructure, StrategicController,
        Structure, StructureKind, Swarm, SwarmId,
    },
    scenario::cell_origin,
    ui::match_banner::MatchBannerRoot,
};

use crate::harness::{TestContext, TestFlow};

/// The claimed block, around the player's home cell (0, 0).
fn block() -> impl Iterator<Item = IVec2> {
    (-2..=2).flat_map(|y| (-2..=2).map(move |x| IVec2::new(x, y)))
}

const CLAIM_AT: f32 = 0.5;
const SPREADING_AT: f32 = 2.0;
const RINGS_AT: [f32; 4] = [1.2, 3.5, 5.0, 6.5];
const GROWN_AT: f32 = 14.0;

fn player(world: &mut World) -> Entity {
    world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find_map(|(entity, swarm)| (*swarm == SwarmId::PLAYER).then_some(entity))
        .expect("the player's swarm starts")
}

fn claim(world: &mut World) {
    for entity in world
        .query_filtered::<Entity, With<MatchBannerRoot>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(entity);
    }
    for entity in world
        .query_filtered::<Entity, With<Node>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.entity_mut(entity).insert(Visibility::Hidden);
    }
    for controller in world
        .query_filtered::<Entity, With<StrategicController>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.entity_mut(controller).remove::<StrategicController>();
    }
    let mut grid = world.resource_mut::<IntentGrid>();
    for cell in block() {
        grid.paint(cell, IntentKind::Defend, SwarmId::PLAYER);
    }
}

/// Complete every Filament the player has planned.
fn build_planned(world: &mut World) {
    let owner = player(world);
    let plans = world
        .query::<(Entity, &PlannedStructure, &OwnerSwarm, &Transform)>()
        .iter(world)
        .filter(|(_, plan, plan_owner, _)| {
            plan.kind == PlannedKind::Filament && plan_owner.0 == owner
        })
        .map(|(entity, _, _, transform)| (entity, transform.translation.truncate()))
        .collect::<Vec<_>>();
    for (plan, position) in plans {
        world.despawn(plan);
        world.spawn((
            Filament,
            OwnerSwarm(owner),
            Structure::new(StructureKind::Filament),
            PlannedKind::Filament.footprint_transform(position.extend(GAMEPLAY_SPRITE_Z)),
            Visibility::default(),
        ));
    }
}

fn held(world: &World) -> Vec<IVec2> {
    let ground = world.resource::<HeldGround>();
    block()
        .filter(|cell| ground.is_live_ground(*cell, SwarmId::PLAYER))
        .collect()
}

fn assert_spreading(world: &mut World) {
    let now = world.resource::<Time<Fixed>>().elapsed_secs();
    let history = world.resource::<GroundHistory>();
    let spreading = held(world)
        .into_iter()
        .filter(|cell| {
            history
                .cover(*cell, now)
                .is_some_and(|cover| (0.05..0.95).contains(&cover))
        })
        .count();
    assert!(spreading >= 3, "{spreading} cells spreading at once");
}

fn assert_grown(world: &mut World) {
    let held = held(world);
    assert!(held.len() >= 20, "{} of 25 cells held", held.len());
}

fn focus_camera(world: &mut World, center: Vec2, scale: f32) {
    let mut camera = world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>();
    for (mut transform, mut projection, mut zoom) in camera.iter_mut(world) {
        transform.translation.x = center.x;
        transform.translation.y = center.y;
        zoom.zoom = scale;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = scale;
        }
    }
}

enum Step {
    RunUntil(f32),
    Act(fn(&mut World)),
    Shot(&'static str, Vec2, f32),
}

fn steps() -> Vec<Step> {
    let home = cell_origin(IVec2::ZERO);
    let mut steps = vec![Step::RunUntil(CLAIM_AT), Step::Act(claim)];
    for (ring, at) in RINGS_AT.into_iter().enumerate() {
        steps.push(Step::RunUntil(at));
        steps.push(Step::Act(build_planned));
        if ring == 0 {
            steps.push(Step::RunUntil(SPREADING_AT));
            steps.push(Step::Act(assert_spreading));
            steps.push(Step::Shot("growth_at_once_close", home, 3.0));
            steps.push(Step::Shot("growth_at_once_middle", home, 6.0));
        }
    }
    steps.push(Step::RunUntil(GROWN_AT));
    steps.push(Step::Act(assert_grown));
    steps.push(Step::Shot("growth_at_once_grown", home, 6.0));
    steps.push(Step::Shot("growth_at_once_grown_close", home, 3.5));
    steps
}

#[derive(Resource)]
struct Script {
    steps: Vec<Step>,
    index: usize,
    settle: u32,
}

pub fn growth_at_once(ctx: &mut TestContext) -> TestFlow {
    let world = &mut *ctx.world;
    if ctx.frame == 0 {
        world.insert_resource(Script {
            steps: steps(),
            index: 0,
            settle: 0,
        });
    }
    let mut script = world.remove_resource::<Script>().expect("growth script");
    let flow = advance(world, &mut script);
    world.insert_resource(script);
    flow
}

fn advance(world: &mut World, script: &mut Script) -> TestFlow {
    loop {
        let Some(step) = script.steps.get(script.index) else {
            return TestFlow::Exit;
        };
        match step {
            Step::RunUntil(seconds) => {
                let now = world.resource::<Time<Fixed>>().elapsed_secs();
                let speed = if seconds - now > 1.0 { 4.0 } else { 1.0 };
                let mut time = world.resource_mut::<Time<Virtual>>();
                time.set_relative_speed(speed);
                if now + 1e-3 < *seconds {
                    time.unpause();
                    return TestFlow::Continue;
                }
                time.pause();
                script.index += 1;
            }
            Step::Act(act) => {
                act(world);
                script.index += 1;
            }
            Step::Shot(name, centre, scale) => {
                world.resource_mut::<Time<Virtual>>().pause();
                if script.settle == 0 {
                    focus_camera(world, *centre, *scale);
                }
                script.settle += 1;
                if script.settle < 3 {
                    return TestFlow::Continue;
                }
                script.settle = 0;
                script.index += 1;
                return TestFlow::Screenshot((*name).into());
            }
        }
    }
}
