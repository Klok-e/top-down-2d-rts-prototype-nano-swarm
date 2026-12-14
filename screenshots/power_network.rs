//! Offscreen power network, spectator HUD, and tactical overlay evidence.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    fly_camera::CameraZoom2d,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        ActiveChargerRadii, ActiveFilaments, Charge, Charger, Commitment, Filament, Health,
        IDLE_RING_ALPHA, Nanobot, NanobotType, OPERATIONAL_RING_ALPHA, OwnerSwarm,
        PLANNED_LINE_ALPHA, POWERED_LINE_ALPHA, PlannedKind, PlannedStructure, PowerNetworks,
        PowerStation, ProductionFacility, StrategicController, Structure, StructureKind, Swarm,
        SwarmId, SwarmMember, UNPOWERED_LINE_ALPHA, VelocityComponent, nav_cell_center,
    },
    structure_sprites::{StructureSprites, StructureVisual, StructureVisualState},
    tactical_overlay::{TacticalClusterKey, TacticalMarkerKind},
    ui::match_banner::MatchBannerRoot,
};

use crate::harness::{TestContext, TestFlow};

const POWERED_CHARGER: IVec2 = IVec2::new(9, 1);
const UNPOWERED_CHARGER: IVec2 = IVec2::new(12, 4);

#[derive(Resource)]
struct Scene {
    facility: Entity,
    unpowered_facility: Entity,
    powered: Entity,
    unpowered: Entity,
}

fn focus_camera(world: &mut World, scale: f32) {
    let mut camera = world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>();
    for (mut transform, mut projection, mut zoom) in camera.iter_mut(world) {
        transform.translation.x = 520.0;
        transform.translation.y = 330.0;
        zoom.zoom = scale;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = scale;
        }
    }
}

fn spawn_line(world: &mut World, owner: Entity, cell: IVec2) {
    let mut condition = Structure::new(StructureKind::Filament);
    if cell == IVec2::new(11, 4) {
        condition.health /= 2;
    }
    world.spawn((
        Filament,
        OwnerSwarm(owner),
        condition,
        PlannedKind::Filament.footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z)),
        Visibility::default(),
    ));
}

fn spawn_charger(world: &mut World, owner: Entity, cell: IVec2) -> Entity {
    let transform =
        PlannedKind::Charger.footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z));
    let image = world
        .resource::<StructureSprites>()
        .handle(PlannedKind::Charger, StructureVisualState::Completed)
        .unwrap();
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
    for cell in [IVec2::X, IVec2::ONE] {
        world
            .resource_mut::<IntentGrid>()
            .paint(cell, IntentKind::Build, SwarmId::PLAYER);
    }
    // The lines east of home stand in cell (1, 0) and need its claim.
    world
        .resource_mut::<IntentGrid>()
        .paint(IVec2::X, IntentKind::Defend, SwarmId::PLAYER);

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
        PlannedStructure::new(PlannedKind::Filament, IVec2::X).with_work_budget(u32::MAX),
        OwnerSwarm(owner),
        PlannedKind::Filament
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
    let kind = PlannedKind::ProductionFacility;
    let image = world
        .resource::<StructureSprites>()
        .handle(kind, StructureVisualState::Completed)
        .unwrap();
    let unpowered_facility = world
        .spawn((
            ProductionFacility::new(),
            OwnerSwarm(owner),
            Structure::new(StructureKind::Basic),
            StructureVisual::completed(kind).components(
                image,
                kind.footprint_transform(
                    nav_cell_center(IVec2::new(12, 7)).extend(GAMEPLAY_SPRITE_Z),
                ),
            ),
        ))
        .id();
    world.insert_resource(Scene {
        facility,
        unpowered_facility,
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
    assert!(!networks.is_powered(scene.unpowered_facility));
    assert_eq!(
        networks
            .network_of(powered)
            .map(|network| network.stations.len()),
        Some(1),
        "the starting station powers the Charger through the line run"
    );
    let alphas = world
        .resource::<ActiveFilaments>()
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
    let radii = world.resource::<ActiveChargerRadii>();
    for (cell, expected) in [
        (POWERED_CHARGER, OPERATIONAL_RING_ALPHA),
        (UNPOWERED_CHARGER, IDLE_RING_ALPHA),
    ] {
        assert!(radii.iter().any(|ring| ring.center == nav_cell_center(cell)
            && (ring.color.alpha() - expected).abs() < 1e-4));
    }
    assert_eq!(
        world
            .resource::<ActiveFilaments>()
            .unpowered_consumers()
            .len(),
        2
    );
    let entries = world
        .query::<(&TextSpan, &TextColor)>()
        .iter(world)
        .collect::<Vec<_>>();
    assert_eq!(
        entries
            .iter()
            .filter(|(span, _)| span.0.contains("Station minerals: 40"))
            .count(),
        2
    );
    for (label, warning) in [
        ("1 Charger / 1 Facility", true),
        ("0 Charger / 0 Facility", false),
    ] {
        let (_, color) = entries
            .iter()
            .find(|(span, _)| span.0.contains(label))
            .expect("both unpowered counts appear in the HUD");
        assert_eq!(color.0 != Color::WHITE, warning);
    }
}

pub fn power_network(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            setup_scene(ctx.world);
            focus_camera(ctx.world, 1.0);
            TestFlow::Continue
        }
        1..12 => TestFlow::Continue,
        12 => {
            assert_scene(ctx.world);
            TestFlow::Screenshot("power_network".into())
        }
        13 => {
            focus_camera(ctx.world, 8.0);
            TestFlow::Continue
        }
        14 => {
            assert!(
                ctx.world
                    .query::<(&TacticalClusterKey, &Visibility)>()
                    .iter(ctx.world)
                    .any(
                        |(key, visibility)| key.kind == TacticalMarkerKind::PowerStation
                            && key.owner == SwarmId::PLAYER
                            && *visibility != Visibility::Hidden
                    )
            );
            TestFlow::Screenshot("power_network_tactical".into())
        }
        _ => TestFlow::Exit,
    }
}
