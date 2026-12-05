//! Offscreen visual evidence for readable Defender combat and Charger radius
//! charging.

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        ActiveChargerRadii, Charge, Charger, Commitment, Health, Nanobot, NanobotType,
        OPERATIONAL_RING_ALPHA, OpponentSwarm, OwnerSwarm, PowerStation, StrategicController,
        Structure, StructureKind, Swarm, SwarmId, SwarmMember, VelocityComponent,
        WithinChargerRadius,
    },
    terrain::RockFormation,
    ui::match_banner::MatchBannerRoot,
    zones::ZonePointData,
};

use crate::harness::{TestContext, TestFlow, assert_rendered_zone, clear_intent};

const CENTER_CELL: IVec2 = IVec2::new(0, 5);
const PLAYER_CHARGER_CELL: IVec2 = IVec2::new(0, 6);
const OPPONENT_CHARGER_CELL: IVec2 = IVec2::new(1, 5);

#[derive(Component)]
struct FeelDefender;

fn cell_center(cell: IVec2) -> Vec2 {
    Vec2::new(
        (cell.x as f32 + 0.5) * ZONE_BLOCK_SIZE,
        (cell.y as f32 + 0.5) * ZONE_BLOCK_SIZE,
    )
}

fn swarm_entity(world: &mut World, id: SwarmId) -> Entity {
    world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find_map(|(entity, swarm)| (*swarm == id).then_some(entity))
        .expect("default scenario must contain both swarm entities")
}

fn focus_camera(world: &mut World) {
    // Frame the front and both Chargers.
    let target = cell_center(CENTER_CELL) + Vec2::new(128.0, 150.0);
    let mut camera = world.query_filtered::<(&mut Transform, &mut Projection), With<Camera2d>>();
    for (mut transform, mut projection) in camera.iter_mut(world) {
        transform.translation.x = target.x;
        transform.translation.y = target.y;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = 0.85;
        }
    }
}

fn spawn_defender(world: &mut World, position: Vec2, swarm: SwarmId, charge: f32) {
    let entity = world
        .spawn((
            FeelDefender,
            Nanobot {},
            NanobotType::Defender,
            Commitment::Idle,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(swarm),
            Transform::from_translation(position.extend(GAMEPLAY_SPRITE_Z)),
        ))
        .id();
    world.entity_mut(entity).insert(Charge {
        current: charge,
        max: 1.0,
    });
}

fn setup_scene(world: &mut World) {
    focus_camera(world);
    for banner in world
        .query_filtered::<Entity, With<MatchBannerRoot>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(banner);
    }
    for rock in world
        .query_filtered::<Entity, Or<(With<RockFormation>, With<Nanobot>)>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(rock);
    }
    for opponent in world
        .query_filtered::<Entity, With<StrategicController>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.entity_mut(opponent).remove::<StrategicController>();
    }
    clear_intent(world);
    let player_swarm = swarm_entity(world, SwarmId::PLAYER);
    let opponent_swarm_id = world
        .query_filtered::<&SwarmId, (With<Swarm>, With<OpponentSwarm>)>()
        .iter(world)
        .next()
        .copied()
        .expect("default scenario must contain an opponent swarm");
    let opponent_swarm = swarm_entity(world, opponent_swarm_id);
    let center = cell_center(CENTER_CELL);
    world
        .resource_mut::<IntentGrid>()
        .paint(CENTER_CELL, IntentKind::Defend, SwarmId::PLAYER);
    world
        .resource_mut::<IntentGrid>()
        .paint(CENTER_CELL, IntentKind::Defend, opponent_swarm_id);
    world.resource_mut::<IntentGrid>().paint(
        PLAYER_CHARGER_CELL,
        IntentKind::Build,
        SwarmId::PLAYER,
    );
    world.resource_mut::<IntentGrid>().paint(
        OPPONENT_CHARGER_CELL,
        IntentKind::Build,
        opponent_swarm_id,
    );

    for (index, offset) in [
        Vec2::new(-54.0, -42.0),
        Vec2::new(-54.0, 42.0),
        Vec2::new(-36.0, 0.0),
        Vec2::new(-72.0, 0.0),
        Vec2::new(-90.0, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        spawn_defender(
            world,
            center + offset,
            SwarmId::PLAYER,
            if index < 2 { 0.0 } else { 1.0 },
        );
    }
    for (index, offset) in [
        Vec2::new(54.0, -42.0),
        Vec2::new(54.0, 42.0),
        Vec2::new(36.0, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        spawn_defender(
            world,
            center + offset,
            opponent_swarm_id,
            if index == 0 { 0.0 } else { 1.0 },
        );
    }

    let player_charger_center = cell_center(PLAYER_CHARGER_CELL) - Vec2::new(0.0, 200.0);
    spawn_power_station(world, player_swarm, player_charger_center + Vec2::Y * 64.0);
    world.spawn((
        Charger::new(PLAYER_CHARGER_CELL),
        OwnerSwarm(player_swarm),
        Structure::new(StructureKind::Basic),
        Sprite {
            color: Color::srgb(0.20, 0.55, 0.95),
            custom_size: Some(Vec2::splat(54.0)),
            ..default()
        },
        Transform::from_translation(player_charger_center.extend(GAMEPLAY_SPRITE_Z)),
    ));
    let opponent_charger_center = cell_center(OPPONENT_CHARGER_CELL) - Vec2::new(200.0, 0.0);
    spawn_power_station(
        world,
        opponent_swarm,
        opponent_charger_center + Vec2::X * 64.0,
    );
    world.spawn((
        Charger::new(OPPONENT_CHARGER_CELL),
        OwnerSwarm(opponent_swarm),
        Structure::new(StructureKind::Basic),
        Sprite {
            color: Color::srgb(0.90, 0.25, 0.30),
            custom_size: Some(Vec2::splat(54.0)),
            ..default()
        },
        Transform::from_translation(opponent_charger_center.extend(GAMEPLAY_SPRITE_Z)),
    ));
}

/// A full Power Station touching a Charger, so the Charger is powered.
fn spawn_power_station(world: &mut World, owner: Entity, position: Vec2) {
    let station = PowerStation::full(
        world.resource::<top_down_2d_rts_prototype_nano_swarm::tuning::Tuning>(),
    );
    world.spawn((
        station,
        OwnerSwarm(owner),
        Structure::new(StructureKind::Basic),
        Sprite {
            color: Color::srgb(0.95, 0.80, 0.25),
            custom_size: Some(Vec2::splat(54.0)),
            ..default()
        },
        Transform::from_translation(position.extend(GAMEPLAY_SPRITE_Z)),
    ));
}

/// Standard shows the player only their own Defend paint, never the opponent's.
fn assert_only_player_paint_rendered(world: &mut World) {
    assert_rendered_zone(
        world,
        CENTER_CELL,
        ZonePointData {
            first: IntentKind::Defend.bit(),
            second: 0,
        },
    );
    assert_rendered_zone(world, OPPONENT_CHARGER_CELL, ZonePointData::default());
}

fn assert_front_state(world: &mut World, require_radius_charging: bool) {
    let mut living = 0;
    let mut within_radius = Vec::new();
    for (member, health, transform, within) in world
        .query_filtered::<(&SwarmMember, &Health, &Transform, Has<WithinChargerRadius>), With<FeelDefender>>()
        .iter(world)
    {
        assert!(transform.translation.is_finite());
        assert!(health.current <= health.max);
        if health.current > 0 {
            living += 1;
        }
        if within {
            within_radius.push(member.0);
        }
    }
    assert!(living > 0, "focused Defender scene must remain populated");
    if require_radius_charging {
        let operational_rings = world
            .resource::<ActiveChargerRadii>()
            .iter()
            .filter(|ring| (ring.color.alpha() - OPERATIONAL_RING_ALPHA).abs() < 1e-4)
            .count();
        assert_eq!(
            operational_rings, 2,
            "both stocked Chargers on Build paint must show an operational radius"
        );
        assert!(
            within_radius.contains(&SwarmId::PLAYER)
                && within_radius.iter().any(|swarm| *swarm != SwarmId::PLAYER),
            "each swarm must have a Defender within its Charger's radius: {within_radius:?}"
        );
    }
}

pub fn defender_combat_readability(ctx: &mut TestContext) -> TestFlow {
    focus_camera(ctx.world);
    if ctx.frame == 0 {
        setup_scene(ctx.world);
        return TestFlow::Continue;
    }
    if ctx.frame < 30 {
        return TestFlow::Continue;
    }
    if ctx.frame == 30 {
        let grid = ctx.world.resource::<IntentGrid>();
        assert!(
            grid.cell(CENTER_CELL)
                .unwrap()
                .owners(IntentKind::Defend)
                .count()
                == 2
        );
        assert_only_player_paint_rendered(ctx.world);
        assert_front_state(ctx.world, true);
        return TestFlow::Screenshot("defender_combat_early".to_string());
    }
    if ctx.frame < 125 {
        return TestFlow::Continue;
    }
    if ctx.frame == 125 {
        focus_camera(ctx.world);
        assert_only_player_paint_rendered(ctx.world);
        assert_front_state(ctx.world, true);
        return TestFlow::Screenshot("defender_combat_charger_radius".to_string());
    }
    if ctx.frame < 300 {
        return TestFlow::Continue;
    }
    if ctx.frame == 300 {
        focus_camera(ctx.world);
        assert_front_state(ctx.world, false);
        return TestFlow::Screenshot("defender_combat_late".to_string());
    }
    TestFlow::Exit
}
