//! Offscreen power network, spectator HUD, and tactical overlay evidence.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    fly_camera::CameraZoom2d,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        ActiveFilaments, Filament, OwnerSwarm, PLANNED_LINE_ALPHA, PlannedKind, PlannedStructure,
        PowerNetworks, PowerStation, ProductionFacility, StrategicController, Structure,
        StructureKind, Swarm, SwarmId, nav_cell_center,
    },
    structure_sprites::{StructureSprites, StructureVisual, StructureVisualState},
    tactical_overlay::{TacticalClusterKey, TacticalMarkerKind},
    ui::match_banner::MatchBannerRoot,
};

use crate::harness::{TestContext, TestFlow};

const POWERED_CONSUMER: IVec2 = IVec2::new(10, 2);
const UNPOWERED_CONSUMER: IVec2 = IVec2::new(10, 7);
const LONE_UNPOWERED_CONSUMER: IVec2 = IVec2::new(14, 6);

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
    if cell == IVec2::new(8, 6) {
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

fn spawn_consumer(world: &mut World, owner: Entity, cell: IVec2) -> Entity {
    let kind = PlannedKind::ProductionFacility;
    let transform = kind.footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z));
    let image = world
        .resource::<StructureSprites>()
        .handle(kind, StructureVisualState::Completed)
        .unwrap();
    let mut facility = ProductionFacility::new();
    facility.input_amount = 4;
    facility.input_capacity = 20;
    world
        .spawn((
            facility,
            OwnerSwarm(owner),
            Structure::new(StructureKind::Basic),
            StructureVisual::completed(kind).components(image, transform),
        ))
        .id()
}

fn setup_scene(world: &mut World) {
    for entity in world
        .query_filtered::<Entity, Or<(
            With<MatchBannerRoot>,
            With<top_down_2d_rts_prototype_nano_swarm::nanobot::Nanobot>,
        )>>()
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
    for cell in [IVec2::X, IVec2::ONE, IVec2::new(2, 0), IVec2::new(2, 1)] {
        world
            .resource_mut::<IntentGrid>()
            .paint(cell, IntentKind::Build, SwarmId::PLAYER);
    }
    for cell in [IVec2::X, IVec2::ONE] {
        world
            .resource_mut::<IntentGrid>()
            .paint(cell, IntentKind::Defend, SwarmId::PLAYER);
    }

    // Lines east of the starting station connect a powered Production Facility.
    for x in 6..=8 {
        spawn_line(world, owner, IVec2::new(x, 1));
    }
    let powered = spawn_consumer(world, owner, POWERED_CONSUMER);
    // A separate line run reaches another consumer with no Power Station.
    for x in 7..=8 {
        spawn_line(world, owner, IVec2::new(x, 6));
    }
    let unpowered = spawn_consumer(world, owner, UNPOWERED_CONSUMER);
    world.spawn((
        PlannedStructure::new(PlannedKind::Filament, IVec2::X).with_work_budget(u32::MAX),
        OwnerSwarm(owner),
        PlannedKind::Filament
            .footprint_transform(nav_cell_center(IVec2::new(8, 0)).extend(GAMEPLAY_SPRITE_Z)),
        Visibility::default(),
    ));
    let facility = world
        .query_filtered::<(Entity, &OwnerSwarm), With<ProductionFacility>>()
        .iter(world)
        .find_map(|(entity, facility_owner)| (facility_owner.0 == owner).then_some(entity))
        .expect("the default scenario has a home facility");
    let unpowered_facility = spawn_consumer(world, owner, LONE_UNPOWERED_CONSUMER);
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
        "the starting station powers the facility through the line run"
    );
    assert!(
        world
            .resource::<ActiveFilaments>()
            .iter()
            .all(|segment| (segment.color.alpha() - PLANNED_LINE_ALPHA).abs() < 1e-4),
        "only planned Filaments are drawn as segments; completed ones are growth trunks"
    );
    assert!(world.resource::<ActiveFilaments>().iter().len() > 0);
    assert!(
        world
            .query::<&PowerStation>()
            .iter(world)
            .any(|station| station.amount > 0)
    );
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
        ("Facilities without power: 2", true),
        ("Facilities without power: 0", false),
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
