//! Offscreen evidence of the Held Ground buff core: one Defender on its
//! swarm's live ground and one beside it off that ground, side by side, and
//! then a crowd of two hundred across the edge of live ground at middle zoom.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    fly_camera::CameraZoom2d,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Commitment, Filament, Health, HeldGround, HeldGroundBuff, Nanobot, NanobotType, OwnerSwarm,
        Structure, StructureKind, Swarm, SwarmId, SwarmMember, VelocityComponent, nav_cell_center,
        world_to_cell,
    },
    terrain::RockFormation,
    tuning::Tuning,
    ui::match_banner::MatchBannerRoot,
};

use crate::harness::{TestContext, TestFlow, clear_intent, clear_nanobots_and_sprite_entities};

const CELL: IVec2 = IVec2::new(0, 5);
const LIVE_CELL: IVec2 = IVec2::new(0, 5);

#[derive(Component)]
struct BuffDefender;

#[derive(Component)]
struct CrowdDefender;

/// Middle zoom, where a match is played zoomed out.
const CROWD_ZOOM: f32 = 4.0;

fn cell_center(cell: IVec2) -> Vec2 {
    Vec2::new(
        (cell.x as f32 + 0.5) * ZONE_BLOCK_SIZE,
        (cell.y as f32 + 0.5) * ZONE_BLOCK_SIZE,
    )
}

fn clear_scene(world: &mut World) {
    clear_nanobots_and_sprite_entities(world);
    for entity in world
        .query_filtered::<Entity, Or<(With<RockFormation>, With<MatchBannerRoot>)>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(entity);
    }
    clear_intent(world);
    let target = cell_center(CELL) + Vec2::X * 88.0;
    let mut camera = world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>();
    for (mut transform, mut projection, mut zoom) in camera.iter_mut(world) {
        transform.translation.x = target.x;
        transform.translation.y = target.y;
        zoom.zoom = 0.85;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = 0.85;
        }
    }
}

fn spawn_defender(world: &mut World, position: Vec2, swarm: SwarmId) -> Entity {
    world
        .spawn((
            BuffDefender,
            Nanobot {},
            NanobotType::Defender,
            Commitment::Working,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(swarm),
            Transform::from_translation(position.extend(GAMEPLAY_SPRITE_Z)),
        ))
        .id()
}

fn setup_scene(world: &mut World) {
    clear_scene(world);
    let player = world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find_map(|(entity, id)| (*id == SwarmId::PLAYER).then_some(entity))
        .expect("default scenario must contain the player swarm");
    let tuning = world.resource::<Tuning>().clone();
    world
        .resource_mut::<IntentGrid>()
        .paint(LIVE_CELL, IntentKind::Defend, SwarmId::PLAYER);
    let root_nav = IVec2::new(2, 37);
    assert_eq!(world_to_cell(nav_cell_center(root_nav)), LIVE_CELL);
    world.spawn((
        Filament,
        Structure::with_tuning(StructureKind::Filament, &tuning),
        OwnerSwarm(player),
        top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::Filament
            .footprint_transform(nav_cell_center(root_nav).extend(0.0)),
    ));
    let center = cell_center(CELL);
    // One Defender stands just inside live ground, the other just across the
    // cell edge in ground the swarm does not hold.
    spawn_defender(world, center + Vec2::X * 174.0, SwarmId::PLAYER);
    spawn_defender(world, center + Vec2::X * 338.0, SwarmId::PLAYER);
}

/// Two hundred Defenders in rows across the eastern edge of live ground.
fn spawn_crowd(world: &mut World) {
    let edge = cell_center(CELL) + Vec2::X * ZONE_BLOCK_SIZE / 2.0;
    for index in 0..200 {
        let (column, row) = (index % 20, index / 20);
        let position = edge
            + Vec2::new(
                (column as f32 - 9.5) * 44.0 + (row % 2) as f32 * 22.0,
                (row as f32 - 4.5) * 44.0,
            );
        let defender = spawn_defender(world, position, SwarmId::PLAYER);
        world
            .entity_mut(defender)
            .remove::<BuffDefender>()
            .insert(CrowdDefender);
    }
    let mut camera = world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>();
    for (mut transform, mut projection, mut zoom) in camera.iter_mut(world) {
        transform.translation.x = edge.x - 300.0;
        transform.translation.y = edge.y;
        zoom.zoom = CROWD_ZOOM;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = CROWD_ZOOM;
        }
    }
}

fn assert_crowd(world: &mut World) {
    let (mut buffed, mut unbuffed) = (0, 0);
    for (transform, has_buff) in world
        .query_filtered::<(&Transform, Has<HeldGroundBuff>), With<CrowdDefender>>()
        .iter(world)
    {
        let live = world_to_cell(transform.translation.truncate()) == LIVE_CELL;
        assert_eq!(has_buff, live, "only the crowd on live ground is buffed");
        if live {
            buffed += 1;
        } else {
            unbuffed += 1;
        }
    }
    assert_eq!(buffed + unbuffed, 200);
    assert!(
        buffed >= 80 && unbuffed >= 80,
        "{buffed} buffed, {unbuffed} not"
    );
}

fn assert_buff_state(world: &mut World) {
    let ground = world.resource::<HeldGround>();
    assert!(
        ground.is_live_ground(LIVE_CELL, SwarmId::PLAYER),
        "the Root holds its cell"
    );
    assert!(!ground.is_live_ground(LIVE_CELL + IVec2::X, SwarmId::PLAYER));
    let mut buffed = 0;
    let mut unbuffed = 0;
    for (transform, has_buff) in world
        .query_filtered::<(&Transform, Has<HeldGroundBuff>), With<BuffDefender>>()
        .iter(world)
    {
        let cell = world_to_cell(transform.translation.truncate());
        if cell == LIVE_CELL {
            assert!(has_buff, "the Defender on live ground is buffed");
            buffed += 1;
        } else {
            assert!(!has_buff, "the Defender off live ground is unbuffed");
            unbuffed += 1;
        }
    }
    assert_eq!((buffed, unbuffed), (1, 1));
}

pub fn held_ground_buff(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            setup_scene(ctx.world);
            TestFlow::Continue
        }
        1..=11 => TestFlow::Continue,
        12 => {
            assert_buff_state(ctx.world);
            TestFlow::Screenshot("held_ground_buff".to_string())
        }
        13 => {
            spawn_crowd(ctx.world);
            TestFlow::Continue
        }
        14..=24 => TestFlow::Continue,
        25 => {
            assert_crowd(ctx.world);
            TestFlow::Screenshot("held_ground_buff_crowd".to_string())
        }
        _ => TestFlow::Exit,
    }
}
