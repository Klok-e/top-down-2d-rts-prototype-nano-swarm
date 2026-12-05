//! Offscreen visual evidence for the power network: the player's home
//! Production Facility and starting Power Station, a powered line run to a
//! Charger whose radius charges nearby Defenders, and an unpowered line run
//! to a Charger no station reaches, with a planned line beside it.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        ActivePowerLines, Charge, Charger, Commitment, Health, Nanobot, NanobotType, OwnerSwarm,
        PLANNED_LINE_ALPHA, POWERED_LINE_ALPHA, PlannedKind, PlannedStructure, PowerLine,
        PowerNetworks, PowerStation, ProductionFacility, StrategicController, Structure,
        StructureKind, Swarm, SwarmId, SwarmMember, UNPOWERED_LINE_ALPHA, VelocityComponent,
        nav_cell_center,
    },
    structure_sprites::{StructureSprites, StructureVisual, StructureVisualState},
    ui::match_banner::MatchBannerRoot,
};

use crate::harness::{TestContext, TestFlow};

const POWERED_CHARGER: IVec2 = IVec2::new(9, 1);
const UNPOWERED_CHARGER: IVec2 = IVec2::new(12, 4);

#[derive(Resource)]
struct Scene {
    facility: Entity,
    powered: Entity,
    unpowered: Entity,
}

fn focus_camera(world: &mut World) {
    let mut camera = world.query_filtered::<(&mut Transform, &mut Projection), With<Camera2d>>();
    for (mut transform, mut projection) in camera.iter_mut(world) {
        transform.translation.x = 620.0;
        transform.translation.y = 230.0;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = 0.75;
        }
    }
}

fn spawn_line(world: &mut World, owner: Entity, cell: IVec2) {
    world.spawn((
        PowerLine,
        OwnerSwarm(owner),
        Structure::new(StructureKind::Basic),
        PlannedKind::PowerLine.footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z)),
        Visibility::default(),
    ));
}

fn spawn_charger(world: &mut World, owner: Entity, cell: IVec2) -> Entity {
    let transform =
        PlannedKind::Charger.footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z));
    let image = world
        .resource::<StructureSprites>()
        .handle(PlannedKind::Charger, StructureVisualState::Completed);
    world
        .spawn((
            Charger::new(IVec2::ZERO),
            OwnerSwarm(owner),
            Structure::new(StructureKind::Basic),
            StructureVisual::completed(PlannedKind::Charger).components(image, transform),
        ))
        .id()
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
    let owner = world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find_map(|(entity, id)| (*id == SwarmId::PLAYER).then_some(entity))
        .expect("the default scenario has a player swarm");
    world
        .resource_mut::<IntentGrid>()
        .paint(IVec2::X, IntentKind::Build, SwarmId::PLAYER);

    // The starting station sits on cell (5, 1) under the home facility.
    for x in 6..=8 {
        spawn_line(world, owner, IVec2::new(x, 1));
    }
    let powered = spawn_charger(world, owner, POWERED_CHARGER);
    for x in 10..=11 {
        spawn_line(world, owner, IVec2::new(x, 4));
    }
    let unpowered = spawn_charger(world, owner, UNPOWERED_CHARGER);
    world.spawn((
        PlannedStructure::new(PlannedKind::PowerLine, IVec2::X).with_work_budget(u32::MAX),
        OwnerSwarm(owner),
        PlannedKind::PowerLine
            .footprint_transform(nav_cell_center(IVec2::new(12, 5)).extend(GAMEPLAY_SPRITE_Z)),
        Visibility::default(),
    ));
    for offset in [
        Vec2::new(-40.0, 110.0),
        Vec2::new(40.0, 110.0),
        Vec2::new(0.0, 180.0),
    ] {
        let position = nav_cell_center(POWERED_CHARGER) + offset;
        world.spawn((
            Nanobot {},
            NanobotType::Defender,
            Commitment::Idle,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(SwarmId::PLAYER),
            Charge {
                current: 0.0,
                max: 1.0,
            },
            Transform::from_translation(position.extend(GAMEPLAY_SPRITE_Z)),
        ));
    }
    let facility = world
        .query_filtered::<(Entity, &OwnerSwarm), With<ProductionFacility>>()
        .iter(world)
        .find_map(|(entity, facility_owner)| (facility_owner.0 == owner).then_some(entity))
        .expect("the default scenario has a home facility");
    world.insert_resource(Scene {
        facility,
        powered,
        unpowered,
    });
}

fn assert_scene(world: &mut World) {
    let scene = world.resource::<Scene>();
    let (facility, powered, unpowered) = (scene.facility, scene.powered, scene.unpowered);
    let networks = world.resource::<PowerNetworks>();
    assert!(
        networks.is_powered(facility),
        "the home facility is powered"
    );
    assert!(networks.is_powered(powered));
    assert!(!networks.is_powered(unpowered));
    assert_eq!(
        networks
            .network_of(powered)
            .map(|network| network.stations.len()),
        Some(1),
        "the starting station powers the Charger through the line run"
    );
    let alphas = world
        .resource::<ActivePowerLines>()
        .iter()
        .map(|segment| segment.color.alpha())
        .collect::<Vec<_>>();
    for alpha in [POWERED_LINE_ALPHA, UNPOWERED_LINE_ALPHA, PLANNED_LINE_ALPHA] {
        assert!(
            alphas.iter().any(|drawn| (drawn - alpha).abs() < 1e-4),
            "a segment with alpha {alpha} is drawn: {alphas:?}"
        );
    }
    assert!(
        world
            .query::<&PowerStation>()
            .iter(world)
            .any(|station| station.amount > 0)
    );
}

pub fn power_network(ctx: &mut TestContext) -> TestFlow {
    focus_camera(ctx.world);
    if ctx.frame == 0 {
        setup_scene(ctx.world);
        return TestFlow::Continue;
    }
    if ctx.frame < 12 {
        return TestFlow::Continue;
    }
    if ctx.frame == 12 {
        assert_scene(ctx.world);
        return TestFlow::Screenshot("power_network".to_string());
    }
    TestFlow::Exit
}
