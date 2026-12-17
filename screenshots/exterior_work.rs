//! Live gathering evidence at circular and scaled rectangular target surfaces.

use crate::harness::{
    TestContext, TestFlow, assert_logistics_operational, clear_claims,
    clear_nanobots_and_sprite_entities, hold_ground, paint_logistics_footprint,
    refuse_automatic_claims_beside_claims,
};
use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    claim::ClaimGrid,
    fly_camera::CameraZoom2d,
    nanobot::{
        Commitment, Health, Nanobot, NanobotType, OwnerSwarm, Swarm, SwarmId, SwarmMember,
        VelocityComponent,
    },
    resources::{ResourceDeposit, ResourceKind, Stockpile, StockpileRole},
    zones::ZoneMaterial,
};

#[derive(Resource)]
struct ExteriorScene {
    deposit: Entity,
    stockpile: Entity,
    worker: Entity,
    extracted: bool,
    delivered: bool,
}

pub fn exterior_work(ctx: &mut TestContext) -> TestFlow {
    if ctx.frame == 2 {
        clear_nanobots_and_sprite_entities(ctx.world);
        let nodes = ctx
            .world
            .query_filtered::<Entity, (
                Or<(With<Node>, With<Mesh2d>)>,
                Without<MeshMaterial2d<ZoneMaterial>>,
            )>()
            .iter(ctx.world)
            .collect::<Vec<_>>();
        for entity in nodes {
            let _ = ctx.world.despawn(entity);
        }
        clear_claims(ctx.world);
        ctx.world.resource_mut::<ClaimGrid>().claim(
            IVec2::ZERO,
            top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmId::PLAYER,
        );
        for (mut transform, mut projection, mut zoom) in ctx
            .world
            .query::<(&mut Transform, &mut Projection, &mut CameraZoom2d)>()
            .iter_mut(ctx.world)
        {
            transform.translation.x = 240.0;
            transform.translation.y = 140.0;
            zoom.zoom = 0.5;
            if let Projection::Orthographic(ortho) = &mut *projection {
                ortho.scale = 0.5;
            }
        }
        let mesh = ctx
            .world
            .resource_mut::<Assets<Mesh>>()
            .add(Circle::new(48.0));
        let material = ctx
            .world
            .resource_mut::<Assets<ColorMaterial>>()
            .add(Color::srgb(0.18, 0.65, 0.34));
        let deposit = ctx
            .world
            .spawn((
                ResourceDeposit {
                    kind: ResourceKind::Minerals,
                    amount: 80,
                    capacity: 80,
                    radius: 48.0,
                },
                Mesh2d(mesh),
                MeshMaterial2d(material),
                Transform::from_xyz(140.0, 140.0, GAMEPLAY_SPRITE_Z),
            ))
            .id();
        let owner = ctx
            .world
            .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
            .iter(ctx.world)
            .find_map(|(entity, &id)| (id == SwarmId::PLAYER).then_some(entity))
            .expect("startup player swarm");
        let stockpile = ctx
            .world
            .spawn((
                Stockpile {
                    kind: ResourceKind::Minerals,
                    amount: 0,
                    capacity: 100,
                    radius: 32.0,
                },
                StockpileRole::Source,
                OwnerSwarm(owner),
                Sprite::from_color(Color::srgb(0.18, 0.35, 0.62), Vec2::splat(64.0)),
                Transform::from_xyz(350.0, 140.0, GAMEPLAY_SPRITE_Z)
                    .with_scale(Vec3::new(2.0, 1.0, 1.0)),
            ))
            .id();
        paint_logistics_footprint(ctx.world, stockpile);
        hold_ground(ctx.world, owner, IVec2::new(6, 6), &[]);
        refuse_automatic_claims_beside_claims(ctx.world, SwarmId::PLAYER);
        let worker = ctx
            .world
            .spawn((
                Nanobot {},
                NanobotType::Worker,
                Commitment::Idle,
                VelocityComponent::default(),
                Health::default(),
                SwarmMember::new(SwarmId::PLAYER),
                Transform::from_xyz(30.0, 140.0, GAMEPLAY_SPRITE_Z),
            ))
            .id();
        ctx.world.insert_resource(ExteriorScene {
            deposit,
            stockpile,
            worker,
            extracted: false,
            delivered: false,
        });
    }
    if ctx.frame <= 2 {
        return TestFlow::Continue;
    }
    let scene = ctx.world.resource::<ExteriorScene>();
    if scene.delivered {
        return TestFlow::Exit;
    }
    assert_logistics_operational(ctx.world, &[scene.stockpile]);
    let position = ctx
        .world
        .get::<Transform>(scene.worker)
        .unwrap()
        .translation
        .truncate();
    let amount = ctx
        .world
        .get::<ResourceDeposit>(scene.deposit)
        .unwrap()
        .amount;
    let stock = ctx.world.get::<Stockpile>(scene.stockpile).unwrap().amount;
    if !scene.extracted && amount < 80 {
        let clearance = position.distance(Vec2::new(140.0, 140.0)) - 48.0;
        assert!(
            (33.999..=38.001).contains(&clearance),
            "live extraction body clearance: {clearance}"
        );
        ctx.world.resource_mut::<ExteriorScene>().extracted = true;
        return TestFlow::Screenshot("exterior_work_gather".into());
    }
    if scene.extracted && stock > 0 {
        let clearance = ((position - Vec2::new(350.0, 140.0)).abs() - Vec2::new(64.0, 32.0))
            .max(Vec2::ZERO)
            .length();
        assert!(
            (33.999..=38.001).contains(&clearance),
            "live delivery body clearance: {clearance}"
        );
        ctx.world.resource_mut::<ExteriorScene>().delivered = true;
        return TestFlow::Screenshot("exterior_work_delivery".into());
    }
    assert!(
        ctx.frame < 500,
        "worker must gather and deliver through full app schedules"
    );
    TestFlow::Continue
}
