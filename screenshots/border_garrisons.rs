//! Offscreen evidence that two Garrisons at a shared border rest: each swarm
//! holds one cell, four posted Defenders stand on each side within attack
//! range of the others, and nobody fires, closes or routs.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    fly_camera::CameraZoom2d,
    nanobot::{
        Commitment, DefenderRout, GarrisonPost, Health, HeldGround, Nanobot, NanobotType,
        StrategicController, Swarm, SwarmId, SwarmMember, VelocityComponent, world_to_cell,
    },
    navigation::CELL_WIDTH,
    terrain::RockFormation,
    ui::match_banner::MatchBannerRoot,
};

use crate::harness::{
    TestContext, TestFlow, clear_claims, clear_nanobots_and_sprite_entities, hold_ground,
};

const WEST: IVec2 = IVec2::new(1, 5);
const EAST: IVec2 = IVec2::new(2, 5);

#[derive(Component)]
struct BorderDefender {
    start: Vec2,
}

fn border_x() -> f32 {
    EAST.x as f32 * ZONE_BLOCK_SIZE
}

fn row_y() -> f32 {
    (WEST.y as f32 + 0.5) * ZONE_BLOCK_SIZE
}

fn swarms(world: &mut World) -> [(Entity, SwarmId); 2] {
    [true, false].map(|is_player| {
        world
            .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
            .iter(world)
            .find(|(_, id)| id.is_player() == is_player)
            .map(|(entity, id)| (entity, *id))
            .expect("the default scenario has a player and an opponent swarm")
    })
}

fn setup_scene(world: &mut World) {
    clear_nanobots_and_sprite_entities(world);
    for entity in world
        .query_filtered::<Entity, Or<(With<RockFormation>, With<MatchBannerRoot>)>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(entity);
    }
    clear_claims(world);
    let swarms = swarms(world);
    world
        .entity_mut(swarms[1].0)
        .remove::<StrategicController>();
    for ((owner, swarm), (cell, side)) in swarms.into_iter().zip([(WEST, -1.0), (EAST, 1.0)]) {
        // Each home Filament stands in the far half of its cell, holding the cell.
        let home_filament = Vec2::new(border_x() + side * 384.0, row_y() - 128.0);
        hold_ground(
            world,
            owner,
            (home_filament / CELL_WIDTH).floor().as_ivec2(),
            &[],
        );
        world.resource_mut::<ClaimGrid>().claim(cell, swarm);
        for dy in [-96.0, -32.0, 32.0, 96.0] {
            let start = Vec2::new(border_x() + side * 48.0, row_y() + dy);
            world.spawn((
                BorderDefender { start },
                Nanobot {},
                NanobotType::Defender,
                Commitment::Working,
                VelocityComponent::default(),
                Health::default(),
                SwarmMember::new(swarm),
                GarrisonPost { cell },
                Transform::from_translation(start.extend(GAMEPLAY_SPRITE_Z)),
            ));
        }
    }
    let target = Vec2::new(border_x(), row_y());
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

fn assert_at_rest(world: &mut World) {
    let ground = world.resource::<HeldGround>();
    let [west, east] = [WEST, EAST].map(|cell| ground.holder(cell));
    assert!(
        west.is_some() && east.is_some() && west != east,
        "each swarm holds its side of the border: {west:?} {east:?}"
    );
    let mut defenders = 0;
    for (border, transform, health, routing) in world
        .query::<(&BorderDefender, &Transform, &Health, Has<DefenderRout>)>()
        .iter(world)
    {
        let position = transform.translation.truncate();
        assert_eq!(
            health.current, health.max,
            "no Garrison fires across the border"
        );
        assert!(!routing, "no Garrison routs");
        assert_eq!(
            world_to_cell(position),
            world_to_cell(border.start),
            "no Garrison crosses the border"
        );
        defenders += 1;
    }
    assert_eq!(defenders, 8);
}

pub fn border_garrisons(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            setup_scene(ctx.world);
            TestFlow::Continue
        }
        frame @ (60 | 120 | 180 | 240) => {
            assert_at_rest(ctx.world);
            TestFlow::Screenshot(format!("border_garrisons_{}", frame / 60))
        }
        241.. => TestFlow::Exit,
        _ => TestFlow::Continue,
    }
}
