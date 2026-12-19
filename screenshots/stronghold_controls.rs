//! Offscreen evidence of the player's Stronghold controls: the radial menu a
//! held press opens on a held cell, and a Stronghold whose Attack is under
//! way with the buttons above it and above the attacked cell.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    ai::get_world_from_zone,
    fly_camera::CameraZoom2d,
    nanobot::{
        Attacks, Commitment, Health, HeldGround, Nanobot, NanobotType, StrategicController,
        StrongholdMember, Strongholds, Swarm, SwarmId, SwarmMember, VelocityComponent, WaveMember,
    },
    navigation::CELL_WIDTH,
    terrain::RockFormation,
    tuning::Tuning,
    ui::match_banner::MatchBannerRoot,
    zones::{MENU_CHOICES, StrongholdGesture},
};

use crate::harness::{
    TestContext, TestFlow, clear_claims, clear_nanobots_and_sprite_entities, hold_ground,
};

/// The player's two held cells, west to east, and the Stronghold's cell.
const WEST: IVec2 = IVec2::new(2, 5);
const STRONGHOLD: IVec2 = IVec2::new(3, 5);
/// The cell the opponent holds, east of the Stronghold.
const ENEMY: IVec2 = IVec2::new(4, 5);

/// Frames the held ground takes to settle after the scene is set up.
const SETTLE: u32 = 40;

/// The zoom of the far view of an Attack.
const FAR_ZOOM: f32 = 3.0;

#[derive(Component)]
struct Called;

/// The navigation cell at the centre of a Claim Grid cell.
fn nav(cell: IVec2) -> IVec2 {
    (cell_center(cell) / CELL_WIDTH).floor().as_ivec2()
}

fn cell_center(cell: IVec2) -> Vec2 {
    get_world_from_zone(cell)
}

fn swarm(world: &mut World, is_player: bool) -> (Entity, SwarmId) {
    world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find(|(_, id)| id.is_player() == is_player)
        .map(|(entity, id)| (entity, *id))
        .expect("the default scenario has a player and an opponent swarm")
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
    let (player, player_id) = swarm(world, true);
    let (opponent, opponent_id) = swarm(world, false);
    world.entity_mut(opponent).remove::<StrategicController>();
    world.entity_mut(player).remove::<StrategicController>();
    hold_ground(world, player, nav(WEST), &[nav(STRONGHOLD)]);
    hold_ground(world, opponent, nav(ENEMY), &[]);
    // A swarm left without a Worker cannot rebuild and is eliminated (ADR
    // 0081), which ends the match and the player's input: each swarm keeps
    // a Worker beside its ground.
    for (swarm, cell, side) in [(player_id, WEST, -1.0), (opponent_id, ENEMY, 1.0)] {
        let at = cell_center(cell) + Vec2::new(side * 200.0, -200.0);
        world.spawn((
            Nanobot {},
            NanobotType::Worker,
            Commitment::Idle,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(swarm),
            Transform::from_translation(at.extend(GAMEPLAY_SPRITE_Z)),
        ));
    }
    world
        .resource_mut::<Tuning>()
        .presentation
        .wheel_hold_seconds = 0.05;
    let border = Vec2::new(ENEMY.x as f32 * ZONE_BLOCK_SIZE, cell_center(STRONGHOLD).y);
    let mut camera = world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>();
    for (mut transform, mut projection, mut zoom) in camera.iter_mut(world) {
        transform.translation.x = border.x - 40.0;
        transform.translation.y = border.y;
        zoom.zoom = 0.85;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = 0.85;
        }
    }
}

/// A 20 percent Stronghold with six called Defenders standing in it.
fn stand_at_the_stronghold(world: &mut World) {
    world.resource_scope(|world, mut strongholds: Mut<Strongholds>| {
        strongholds
            .set(
                world.resource::<HeldGround>(),
                SwarmId::PLAYER,
                STRONGHOLD,
                20,
            )
            .expect("the player holds the Stronghold's cell");
    });
    let (_, player) = swarm(world, true);
    let center = cell_center(STRONGHOLD);
    for index in 0..6 {
        let at = center
            + Vec2::new(
                140.0 + (index % 2) as f32 * 44.0,
                (index / 2) as f32 * 52.0 - 52.0,
            );
        world.spawn((
            Called,
            Nanobot {},
            NanobotType::Defender,
            Commitment::Idle,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(player),
            StrongholdMember { cell: STRONGHOLD },
            Transform::from_translation(at.extend(GAMEPLAY_SPRITE_Z)),
        ));
    }
}

fn window(world: &mut World, cursor: Vec2) -> Entity {
    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(cursor));
    world.spawn(window).id()
}

fn set_cursor(world: &mut World, window: Entity, cursor: Vec2) {
    world
        .entity_mut(window)
        .get_mut::<Window>()
        .expect("the test window")
        .set_cursor_position(Some(cursor));
}

/// Where the Stronghold's cell centre is in the window.
fn stronghold_on_screen() -> Vec2 {
    // The camera looks at the border, 40 units west of it, at zoom 0.85.
    let offset = cell_center(STRONGHOLD)
        - Vec2::new(
            ENEMY.x as f32 * ZONE_BLOCK_SIZE - 40.0,
            cell_center(STRONGHOLD).y,
        );
    Vec2::new(640.0, 360.0) + Vec2::new(offset.x, -offset.y) / 0.85
}

pub fn stronghold_menu(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            setup_scene(ctx.world);
            let at = stronghold_on_screen();
            let window = window(ctx.world, at);
            ctx.world.insert_resource(MenuWindow(window));
        }
        SETTLE => stand_at_the_stronghold(ctx.world),
        frame if frame == SETTLE + 4 => {
            ctx.world
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
        }
        frame if (SETTLE + 5..SETTLE + 60).contains(&frame) => {
            let gesture = ctx.world.resource::<StrongholdGesture>();
            if let Some(menu) = gesture.menu {
                assert_eq!(
                    menu.cell, STRONGHOLD,
                    "the press opened the menu on its cell"
                );
                let window = ctx.world.resource::<MenuWindow>().0;
                // The cursor moves onto the Attack icon.
                let angle = (4.0_f32 * 60.0).to_radians();
                set_cursor(
                    ctx.world,
                    window,
                    menu.center + Vec2::new(angle.sin(), -angle.cos()) * 79.0,
                );
                if !ctx.world.contains_resource::<MenuOpened>() {
                    ctx.world.insert_resource(MenuOpened(ctx.frame));
                }
            }
        }
        _ => {}
    }
    if let Some(opened) = ctx
        .world
        .get_resource::<MenuOpened>()
        .map(|opened| opened.0)
        && ctx.frame == opened + 12
    {
        let gesture = ctx.world.resource::<StrongholdGesture>();
        assert_eq!(gesture.hover, Some(4), "the Attack icon is hovered");
        assert_eq!(MENU_CHOICES.len(), 6);
        return TestFlow::Screenshot("stronghold_menu".to_string());
    }
    if ctx.frame > SETTLE + 90 {
        return TestFlow::Exit;
    }
    TestFlow::Continue
}

#[derive(Resource)]
struct MenuWindow(Entity);

#[derive(Resource)]
struct MenuOpened(u32);

pub fn stronghold_attack(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => setup_scene(ctx.world),
        SETTLE => stand_at_the_stronghold(ctx.world),
        frame if frame == SETTLE + 6 => {
            ctx.world
                .resource_scope(|world, mut attacks: Mut<Attacks>| {
                    attacks
                        .order(
                            world.resource::<Strongholds>(),
                            world.resource::<HeldGround>(),
                            SwarmId::PLAYER,
                            STRONGHOLD,
                            ENEMY,
                        )
                        .expect("the Attack is ordered");
                });
        }
        frame if frame == SETTLE + 44 => {
            let attacks = ctx.world.resource::<Attacks>();
            let attack = attacks
                .get(SwarmId::PLAYER, STRONGHOLD)
                .expect("the Attack is under way");
            assert_eq!((attack.target, attack.set_out, attack.alive), (ENEMY, 6, 6));
            let wave = ctx
                .world
                .query_filtered::<&WaveMember, With<Called>>()
                .iter(ctx.world)
                .count();
            assert_eq!(wave, 6);
            return TestFlow::Screenshot("stronghold_attack".to_string());
        }
        frame if frame == SETTLE + 46 => {
            let mut camera = ctx
                .world
                .query_filtered::<(&mut Projection, &mut CameraZoom2d), With<Camera2d>>();
            for (mut projection, mut zoom) in camera.iter_mut(ctx.world) {
                zoom.zoom = FAR_ZOOM;
                if let Projection::Orthographic(orthographic) = &mut *projection {
                    orthographic.scale = FAR_ZOOM;
                }
            }
        }
        frame if frame == SETTLE + 52 => {
            return TestFlow::Screenshot("stronghold_attack_far".to_string());
        }
        frame if frame > SETTLE + 52 => return TestFlow::Exit,
        _ => {}
    }
    TestFlow::Continue
}

/// Where the centre of `cell` is in the window, the camera as `setup_scene`
/// leaves it.
fn on_screen(cell: IVec2) -> Vec2 {
    let offset = cell_center(cell)
        - Vec2::new(
            ENEMY.x as f32 * ZONE_BLOCK_SIZE - 40.0,
            cell_center(STRONGHOLD).y,
        );
    Vec2::new(640.0, 360.0) + Vec2::new(offset.x, -offset.y) / 0.85
}

/// Targeting an Attack with the cursor over the enemy's cell: the line shows
/// what would set out and what would meet it.
pub fn stronghold_targeting(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            setup_scene(ctx.world);
            let window = window(ctx.world, on_screen(ENEMY));
            ctx.world.insert_resource(MenuWindow(window));
            // Each swarm has a Worker from the start, or the match is drawn
            // before the scene settles.
            for (is_player, at) in [(true, WEST), (false, ENEMY + IVec2::X)] {
                let (_, id) = swarm(ctx.world, is_player);
                ctx.world.spawn((
                    Nanobot {},
                    NanobotType::Worker,
                    Commitment::Idle,
                    VelocityComponent::default(),
                    Health::default(),
                    SwarmMember::new(id),
                    Transform::from_translation(cell_center(at).extend(GAMEPLAY_SPRITE_Z)),
                ));
            }
            // Four hostile Defenders stand in the target.
            let (_, opponent) = swarm(ctx.world, false);
            for index in 0..4 {
                ctx.world.spawn((
                    Nanobot {},
                    NanobotType::Defender,
                    Commitment::Idle,
                    VelocityComponent::default(),
                    Health::default(),
                    SwarmMember::new(opponent),
                    Transform::from_translation(
                        (cell_center(ENEMY) + Vec2::new(index as f32 * 30.0 - 45.0, 60.0))
                            .extend(GAMEPLAY_SPRITE_Z),
                    ),
                ));
            }
        }
        SETTLE => {
            stand_at_the_stronghold(ctx.world);
            let (_, player) = swarm(ctx.world, true);
            // Two more called Defenders are still walking to the Stronghold.
            for index in 0..2 {
                ctx.world.spawn((
                    Called,
                    Nanobot {},
                    NanobotType::Defender,
                    Commitment::Idle,
                    VelocityComponent::default(),
                    Health::default(),
                    SwarmMember::new(player),
                    StrongholdMember { cell: STRONGHOLD },
                    Transform::from_translation(
                        (cell_center(WEST) + Vec2::new(index as f32 * 30.0, 0.0))
                            .extend(GAMEPLAY_SPRITE_Z),
                    ),
                ));
            }
        }
        frame if frame == SETTLE + 6 => {
            ctx.world.resource_mut::<StrongholdGesture>().targeting = Some(STRONGHOLD);
        }
        frame if frame == SETTLE + 20 => {
            let prompt = ctx
                .world
                .resource::<top_down_2d_rts_prototype_nano_swarm::zones::BrushFeedback>()
                .prompt
                .clone()
                .expect("targeting shows its line");
            assert_eq!(
                prompt.text,
                "Attack 4,5: 6 set out (2 walking) against 4 nearby: poor odds: 8 needed"
            );
            return TestFlow::Screenshot("stronghold_targeting".to_string());
        }
        frame if frame > SETTLE + 22 => return TestFlow::Exit,
        _ => {}
    }
    TestFlow::Continue
}
