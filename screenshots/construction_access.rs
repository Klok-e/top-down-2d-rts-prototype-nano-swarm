//! The game's Sink Stockpile planner leaves the only friendly passage open.
//!
//! A Production Facility asks for a Sink Stockpile. Deposits take the sites
//! beside it out of the planner's lattice, so the nearest site it can choose
//! stands in the wall's passage, where a structure would cut the facility off
//! from the structure beyond the wall. The scene spawns no plan: the picture
//! shows the site the planner chose.
use crate::harness::{
    TestContext, TestFlow, clear_intent, clear_nanobots_and_sprite_entities, hold_ground,
};
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    fly_camera::CameraZoom2d,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        NanobotBundle, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure, ProductionFacility,
        StrategicController, Structure, StructureKind, Swarm, SwarmId,
        construction_access::ConstructionAccess,
    },
    navigation::{AccessStatus, Obstacle},
    resources::{ResourceDeposit, ResourceKind, Stockpile, StockpileRole},
    tuning::Tuning,
    zones::ZoneMaterial,
};

const PASSAGE_END: Vec2 = Vec2::new(468.0, 252.0);
const PASSAGE_CENTRE: Vec2 = Vec2::new(252.0, 252.0);
const FACILITY: Vec2 = Vec2::new(108.0, 252.0);
const DEPOSITS: [Vec2; 2] = [Vec2::new(108.0, 108.0), Vec2::new(108.0, 396.0)];

#[derive(Resource)]
struct AccessScene {
    painted: bool,
    captured: bool,
}

pub fn construction_access(ctx: &mut TestContext) -> TestFlow {
    if ctx.frame == 2 {
        prepare(ctx.world);
        return TestFlow::Screenshot("construction_access_open_passage".into());
    }
    if ctx.frame < 2 {
        return TestFlow::Continue;
    }
    if !ctx.world.resource::<AccessScene>().painted {
        ctx.world.resource_mut::<IntentGrid>().paint(
            IVec2::ZERO,
            IntentKind::Build,
            SwarmId::PLAYER,
        );
        ctx.world.resource_mut::<AccessScene>().painted = true;
    }
    let mut found = false;
    for (mut plan, transform) in ctx
        .world
        .query::<(&mut PlannedStructure, &Transform)>()
        .iter_mut(ctx.world)
    {
        if plan.kind != PlannedKind::SinkStockpile {
            continue;
        }
        found = true;
        assert!(
            Obstacle::structure(transform).segment_clear(
                PASSAGE_CENTRE - Vec2::X * 72.0,
                PASSAGE_CENTRE + Vec2::X * 72.0
            ),
            "planned structure at {} must leave the wall's passage clear",
            transform.translation.truncate()
        );
        *plan = plan.with_work_remaining(100_000);
    }
    if !found {
        assert!(
            ctx.frame < 150,
            "construction access must select a safe alternate site: {:?}",
            ctx.world
                .query::<(&NanobotType, &Transform)>()
                .iter(ctx.world)
                .map(|(kind, transform)| (*kind, transform.translation))
                .collect::<Vec<_>>()
        );
        return TestFlow::Continue;
    }
    // The site the planner passed over is the one that would have cut the
    // passage.
    let centre_status = ctx
        .world
        .run_system_once(|access: ConstructionAccess, grid: Res<IntentGrid>| {
            access.placement_status(
                &access.snapshot(),
                &grid,
                SwarmId::PLAYER,
                PlannedKind::SinkStockpile,
                PASSAGE_CENTRE,
            )
        })
        .expect("construction access answers");
    if centre_status == AccessStatus::Pending {
        return TestFlow::Continue;
    }
    assert_eq!(
        centre_status,
        AccessStatus::Rejected,
        "the passage centre must close the only friendly connection"
    );
    if ctx.world.resource::<AccessScene>().captured {
        return TestFlow::Exit;
    }
    ctx.world.resource_mut::<AccessScene>().captured = true;
    TestFlow::Screenshot("construction_access_safe_alternative".into())
}

fn prepare(world: &mut World) {
    clear_nanobots_and_sprite_entities(world);
    for entity in world
        .query_filtered::<Entity, (
            Or<(
                With<Mesh2d>,
                With<Node>,
                With<Swarm>,
                With<StrategicController>,
            )>,
            Without<MeshMaterial2d<ZoneMaterial>>,
        )>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        let _ = world.despawn(entity);
    }
    clear_intent(world);
    world
        .resource_mut::<IntentGrid>()
        .paint(IVec2::ZERO, IntentKind::Gather, SwarmId::PLAYER);
    for (mut transform, mut projection, mut zoom) in world
        .query::<(&mut Transform, &mut Projection, &mut CameraZoom2d)>()
        .iter_mut(world)
    {
        transform.translation.x = 252.0;
        transform.translation.y = 200.0;
        zoom.zoom = 0.9;
        if let Projection::Orthographic(ortho) = &mut *projection {
            ortho.scale = 0.9;
        }
    }
    let friendly = world
        .spawn((Swarm {}, SwarmId::PLAYER, Transform::default()))
        .id();
    let enemy = world
        .spawn((Swarm {}, SwarmId(2), Transform::default()))
        .id();
    // The Filaments hold the cell the facility stands in.
    hold_ground(world, friendly, IVec2::new(0, 3), &[]);
    let wall = Color::srgb(0.65, 0.25, 0.18);
    for (center, half, owner, color) in [
        (
            Vec2::new(252.0, -166.0),
            Vec2::new(36.0, 346.0),
            enemy,
            wall,
        ),
        (Vec2::new(252.0, 418.0), Vec2::new(36.0, 94.0), enemy, wall),
        (Vec2::new(256.0, -36.0), Vec2::new(292.0, 36.0), enemy, wall),
        (Vec2::new(256.0, 548.0), Vec2::new(292.0, 36.0), enemy, wall),
        (Vec2::new(-36.0, 256.0), Vec2::new(36.0, 292.0), enemy, wall),
        (Vec2::new(548.0, 256.0), Vec2::new(36.0, 292.0), enemy, wall),
    ] {
        world.spawn((
            Stockpile {
                kind: ResourceKind::Minerals,
                amount: 0,
                capacity: 20,
                radius: 32.0,
            },
            OwnerSwarm(owner),
            StockpileRole::Source,
            Sprite::from_color(color, Vec2::splat(64.0)),
            Transform::from_translation(center.extend(GAMEPLAY_SPRITE_Z))
                .with_scale((half / 32.0).extend(1.0)),
        ));
    }
    // A friendly structure on the facility's side of the wall and one beyond it:
    // the passage between them must stay open.
    world.spawn((
        Structure::with_tuning(StructureKind::Basic, &world.resource::<Tuning>().clone()),
        OwnerSwarm(friendly),
        Sprite::from_color(Color::srgb(0.2, 0.6, 0.3), Vec2::splat(64.0)),
        Transform::from_translation(Vec2::new(18.0, 126.0).extend(GAMEPLAY_SPRITE_Z))
            .with_scale(Vec3::splat(18.0 / 32.0)),
    ));
    let tuning = world.resource::<Tuning>().clone();
    world.spawn((
        Structure::with_tuning(StructureKind::Basic, &tuning),
        OwnerSwarm(friendly),
        Sprite::from_color(Color::srgb(0.2, 0.6, 0.3), Vec2::splat(64.0)),
        Transform::from_translation(PASSAGE_END.extend(GAMEPLAY_SPRITE_Z))
            .with_scale(Vec3::splat(36.0 / 32.0)),
    ));
    world.spawn((
        ProductionFacility::new(),
        OwnerSwarm(friendly),
        Sprite::from_color(Color::srgb(0.2, 0.6, 0.3), Vec2::splat(64.0)),
        Transform::from_translation(FACILITY.extend(GAMEPLAY_SPRITE_Z)),
    ));
    for position in DEPOSITS {
        world.spawn((
            ResourceDeposit {
                kind: ResourceKind::Minerals,
                amount: 100,
                capacity: 100,
                radius: 32.0,
            },
            Sprite::from_color(Color::srgb(0.9, 0.8, 0.2), Vec2::splat(64.0)),
            Transform::from_translation(position.extend(GAMEPLAY_SPRITE_Z)),
        ));
    }
    world.spawn((
        NanobotBundle {
            swarm_member: top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmMember::new(
                SwarmId::PLAYER,
            ),
            ..Default::default()
        },
        Transform::from_xyz(36.0, 36.0, GAMEPLAY_SPRITE_Z),
        Sprite::from_color(Color::WHITE, Vec2::splat(48.0)),
    ));
    world.insert_resource(AccessScene {
        painted: false,
        captured: false,
    });
}
