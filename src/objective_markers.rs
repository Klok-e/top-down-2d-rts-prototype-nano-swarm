//! Markers on each swarm's Objective, the cell it is growing into, and its
//! Muster Cell, where its Reserve gathers. A player sees only their own
//! swarm's markers; a spectator sees every swarm's. The markers are drawn in
//! the world under structures and Nanobots and take no input, so a click on
//! one paints the cell under it.

use bevy::{
    asset::Asset,
    prelude::*,
    reflect::TypePath,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
    sprite_render::{AlphaMode2d, Material2d, Material2dPlugin},
};

use crate::{
    MainCamera, ZONE_BLOCK_SIZE, ZONE_OVERLAY_Z,
    ai::get_world_from_zone,
    nanobot::{Objectives, SwarmId, swarm_presentation_color},
    session::SessionRules,
};

/// Over the paint, under structures and Nanobots.
pub const OBJECTIVE_MARKER_Z: f32 = ZONE_OVERLAY_Z + 0.5;
/// Fewest screen pixels a marker spans, so that it reads when zoomed out.
const MIN_SCREEN_PX: f32 = 64.0;
/// The colour of a contested Objective's clash.
const CONTESTED_COLOR: Color = Color::srgb(1.0, 0.45, 0.22);

/// What a marker marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    Objective { contested: bool },
    Muster,
}

/// A marker on `swarm`'s Objective or Muster Cell, standing on `cell`.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectiveMarker {
    pub swarm: SwarmId,
    pub kind: MarkerKind,
    pub cell: IVec2,
}

/// Draws [`ObjectiveMarker`]s.
pub struct ObjectiveMarkerPlugin;

impl Plugin for ObjectiveMarkerPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ObjectiveMarkerLayerPlugin,
            Material2dPlugin::<ObjectiveMarkerMaterial>::default(),
        ));
    }
}

/// Keeps one [`ObjectiveMarker`] per visible Objective and Muster Cell:
/// everything of [`ObjectiveMarkerPlugin`] but the renderer. Needs the asset
/// storages of meshes and marker materials.
pub struct ObjectiveMarkerLayerPlugin;

impl Plugin for ObjectiveMarkerLayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_marker_slots)
            .add_systems(PostUpdate, update_objective_markers);
    }
}

/// Marker slots spawned at startup: an Objective and a Muster Cell for each
/// of two swarms. More are spawned only for more swarms.
const SLOTS: usize = 4;

/// An entity that draws a marker while it carries an [`ObjectiveMarker`].
/// Slots are reused rather than spawned during a match, so that markers never
/// change which entities the simulation's Nanobots and structures get.
#[derive(Component)]
struct MarkerSlot;

/// The quad every marker is drawn on.
#[derive(Resource)]
struct MarkerMesh(Handle<Mesh>);

fn marker_slot(mesh: &MarkerMesh, materials: &mut Assets<ObjectiveMarkerMaterial>) -> impl Bundle {
    (
        Name::new("Objective marker"),
        MarkerSlot,
        Mesh2d(mesh.0.clone()),
        MeshMaterial2d(materials.add(ObjectiveMarkerMaterial {
            params: MarkerParams::default(),
        })),
        Transform::default(),
        Visibility::Hidden,
    )
}

fn spawn_marker_slots(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ObjectiveMarkerMaterial>>,
) {
    let mesh = MarkerMesh(meshes.add(Rectangle::new(1.0, 1.0)));
    for _ in 0..SLOTS {
        commands.spawn(marker_slot(&mesh, &mut materials));
    }
    commands.insert_resource(mesh);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
struct MarkerParams {
    color: Vec4,
    contested_color: Vec4,
    /// `x`: 0 for an Objective, 1 for a Muster Cell; `y`: 1 while contested;
    /// `z`: the side of the cell as a fraction of the marker's side.
    shape: Vec4,
    /// `xy`: for a Muster Cell, the direction of its Objective.
    toward: Vec4,
}

#[derive(AsBindGroup, Asset, TypePath, Debug, Clone)]
pub struct ObjectiveMarkerMaterial {
    #[uniform(0)]
    params: MarkerParams,
}

impl Material2d for ObjectiveMarkerMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/objective_marker.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

fn linear(color: Color) -> Vec4 {
    let color = color.to_linear();
    Vec4::new(color.red, color.green, color.blue, 1.0)
}

fn params(marker: ObjectiveMarker, toward: Vec2, cell_fraction: f32) -> MarkerParams {
    let (kind, contested) = match marker.kind {
        MarkerKind::Objective { contested } => (0.0, f32::from(u8::from(contested))),
        MarkerKind::Muster => (1.0, 0.0),
    };
    MarkerParams {
        color: linear(swarm_presentation_color(marker.swarm)),
        contested_color: linear(CONTESTED_COLOR),
        shape: Vec4::new(kind, contested, cell_fraction, 0.0),
        toward: toward.extend(0.0).extend(0.0),
    }
}

/// The markers `viewer` sees, their own swarm's or every swarm's for a
/// spectator (`None`), each with the direction from its cell to the
/// Objective.
fn visible_markers(
    objectives: &Objectives,
    viewer: Option<SwarmId>,
) -> Vec<(ObjectiveMarker, Vec2)> {
    objectives
        .iter()
        .filter(|(swarm, _)| viewer.is_none_or(|viewer| viewer == *swarm))
        .flat_map(|(swarm, objective)| {
            [
                (
                    ObjectiveMarker {
                        swarm,
                        kind: MarkerKind::Objective {
                            contested: objective.contested,
                        },
                        cell: objective.cell,
                    },
                    Vec2::ZERO,
                ),
                (
                    ObjectiveMarker {
                        swarm,
                        kind: MarkerKind::Muster,
                        cell: objective.muster,
                    },
                    (objective.cell - objective.muster)
                        .as_vec2()
                        .normalize_or_zero(),
                ),
            ]
        })
        .collect()
}

#[allow(clippy::type_complexity)]
fn update_objective_markers(
    mut commands: Commands,
    objectives: Option<Res<Objectives>>,
    rules: Option<Res<SessionRules>>,
    camera: Query<&Projection, With<MainCamera>>,
    mut slots: Query<
        (
            Entity,
            Option<&ObjectiveMarker>,
            &mut Transform,
            &mut Visibility,
            &MeshMaterial2d<ObjectiveMarkerMaterial>,
        ),
        With<MarkerSlot>,
    >,
    mut materials: ResMut<Assets<ObjectiveMarkerMaterial>>,
    mesh: Res<MarkerMesh>,
) {
    let viewer = rules.map_or(Some(SwarmId::PLAYER), |rules| rules.player_swarm);
    let wanted =
        objectives.map_or_else(Vec::new, |objectives| visible_markers(&objectives, viewer));
    let zoom = camera
        .iter()
        .find_map(|projection| match projection {
            Projection::Orthographic(ortho) => Some(ortho.scale),
            _ => None,
        })
        .unwrap_or(1.0);
    let side = ZONE_BLOCK_SIZE.max(MIN_SCREEN_PX * zoom);
    let cell_fraction = ZONE_BLOCK_SIZE / side;

    let mut free = slots.iter().map(|(entity, ..)| entity).collect::<Vec<_>>();
    free.sort_unstable();
    for (index, (marker, toward)) in wanted.iter().copied().enumerate() {
        let Some(&entity) = free.get(index) else {
            commands.spawn(marker_slot(&mesh, &mut materials));
            continue;
        };
        let (_, current, mut transform, mut visibility, material) =
            slots.get_mut(entity).expect("a free slot");
        if current != Some(&marker) {
            commands.entity(entity).insert(marker);
        }
        let translation = get_world_from_zone(marker.cell).extend(OBJECTIVE_MARKER_Z);
        transform.set_if_neq(
            Transform::from_translation(translation).with_scale(Vec3::new(side, side, 1.0)),
        );
        visibility.set_if_neq(Visibility::Inherited);
        let next = params(marker, toward, cell_fraction);
        if materials
            .get(&material.0)
            .is_some_and(|material| material.params != next)
        {
            materials
                .get_mut(&material.0)
                .expect("checked above")
                .params = next;
        }
    }
    for &entity in free.iter().skip(wanted.len()) {
        let (_, current, _, mut visibility, _) = slots.get_mut(entity).expect("a free slot");
        if current.is_some() {
            commands.entity(entity).remove::<ObjectiveMarker>();
        }
        visibility.set_if_neq(Visibility::Hidden);
    }
}
