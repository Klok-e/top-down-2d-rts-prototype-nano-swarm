//! Offscreen evidence of the held-ground tint: both swarms' Held Cells in
//! their holders' colours, at close and far zoom, seen by the player.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    fly_camera::CameraZoom2d,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Filament, HeldCell, HeldGround, Nanobot, OwnerSwarm, PlannedKind, Root,
        StrategicController, Structure, StructureKind, Swarm, SwarmId, nav_cell_center,
    },
    navigation::CELL_WIDTH,
    scenario::cell_origin,
    ui::match_banner::MatchBannerRoot,
    zones::{ZoneMaterial, ZoneMaterialHandleComponent},
};

use crate::harness::{TestContext, TestFlow};

/// The player's Filaments run east from its Root to this navigation column.
const PLAYER_REACH_X: i32 = 16;
/// The player's last held cell, whose Build paint is erased once it is held,
/// so that its tint shows without paint over it.
const UNPAINTED: IVec2 = IVec2::new(2, 0);
/// The opponent's Filaments end on this navigation cell, in the intent cell
/// east of the player's ground.
const OPPONENT_REACH: IVec2 = IVec2::new(22, 1);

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

fn nav_cell(position: Vec2) -> IVec2 {
    (position / CELL_WIDTH).floor().as_ivec2()
}

/// Lay completed Filaments on `cells` for `owner`, with its Build paint on
/// every intent cell under them.
fn lay(world: &mut World, owner: Entity, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    for cell in cells {
        let low = (cell.as_vec2() * CELL_WIDTH / ZONE_BLOCK_SIZE)
            .floor()
            .as_ivec2();
        let high = (((cell + IVec2::ONE).as_vec2() * CELL_WIDTH - 0.01) / ZONE_BLOCK_SIZE)
            .floor()
            .as_ivec2();
        let mut grid = world.resource_mut::<IntentGrid>();
        for y in low.y..=high.y {
            for x in low.x..=high.x {
                grid.paint(IVec2::new(x, y), IntentKind::Build, swarm);
            }
        }
        world.spawn((
            Filament,
            OwnerSwarm(owner),
            Structure::new(StructureKind::Filament),
            PlannedKind::Filament
                .footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z)),
            Visibility::default(),
        ));
    }
}

fn setup_scene(world: &mut World) {
    for entity in world
        .query_filtered::<Entity, Or<(With<MatchBannerRoot>, With<Nanobot>)>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(entity);
    }
    for controller in world
        .query_filtered::<Entity, With<StrategicController>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.entity_mut(controller).remove::<StrategicController>();
    }
    let swarms = world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .map(|(entity, id)| (*id, entity))
        .collect::<Vec<_>>();
    let roots = world
        .query_filtered::<(&OwnerSwarm, &Transform), With<Root>>()
        .iter(world)
        .map(|(owner, transform)| (owner.0, nav_cell(transform.translation.truncate())))
        .collect::<Vec<_>>();
    for (swarm, owner) in swarms {
        let root = roots
            .iter()
            .find_map(|&(root_owner, cell)| (root_owner == owner).then_some(cell))
            .expect("every swarm starts with a Root");
        if swarm == SwarmId::PLAYER {
            lay(
                world,
                owner,
                swarm,
                (root.x + 1..=PLAYER_REACH_X).map(|x| IVec2::new(x, root.y)),
            );
        } else {
            // West from the Root, then south to the player's ground.
            let west = (OPPONENT_REACH.x..root.x)
                .rev()
                .map(|x| IVec2::new(x, root.y));
            let south = (OPPONENT_REACH.y..root.y)
                .rev()
                .map(|y| IVec2::new(OPPONENT_REACH.x, y));
            lay(world, owner, swarm, west.chain(south));
        }
    }
}

fn assert_scene(world: &mut World) {
    let ground = world.resource::<HeldGround>();
    let opponent = SwarmId(1);
    assert_eq!(
        ground.cell(UNPAINTED),
        Some(HeldCell {
            holder: SwarmId::PLAYER,
            cut_off: true
        }),
        "erasing the paint under Filaments that were live cuts their cell off but keeps it held"
    );
    for (cell, holder) in [
        (IVec2::new(0, 0), SwarmId::PLAYER),
        (IVec2::new(1, 0), SwarmId::PLAYER),
        (IVec2::new(3, 0), opponent),
        (IVec2::new(3, 5), opponent),
        (IVec2::new(24, 24), opponent),
    ] {
        assert!(
            ground.is_live_ground(cell, holder),
            "{cell} is live ground of {holder:?}"
        );
    }
    let handle = world
        .query::<&ZoneMaterialHandleComponent>()
        .single(world)
        .unwrap()
        .handle
        .clone();
    let material = world
        .resource::<Assets<ZoneMaterial>>()
        .get(&handle)
        .unwrap();
    assert_eq!(material.holder_shown_at(UNPAINTED), Some(SwarmId::PLAYER));
    assert_eq!(material.holder_shown_at(IVec2::new(3, 0)), Some(opponent));
    assert_eq!(material.holder_shown_at(IVec2::new(4, 0)), None);
}

pub fn held_ground(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            setup_scene(ctx.world);
            focus_camera(ctx.world, cell_origin(IVec2::new(2, 1)), 3.0);
            TestFlow::Continue
        }
        6 => {
            ctx.world.resource_mut::<IntentGrid>().erase(
                UNPAINTED,
                IntentKind::Build,
                SwarmId::PLAYER,
            );
            TestFlow::Continue
        }
        1..12 => TestFlow::Continue,
        12 => {
            assert_scene(ctx.world);
            TestFlow::Screenshot("held_ground_close".into())
        }
        13 => {
            focus_camera(ctx.world, cell_origin(IVec2::new(12, 12)), 24.0);
            TestFlow::Continue
        }
        14 => TestFlow::Continue,
        15 => {
            assert_scene(ctx.world);
            TestFlow::Screenshot("held_ground_far".into())
        }
        _ => TestFlow::Exit,
    }
}
