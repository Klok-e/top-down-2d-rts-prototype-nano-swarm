//! Held ground drawn as a living growth: fine threads that spread from the
//! Filaments over each Held Cell, light that travels outward from the Root
//! along live Filaments, and ground that pales and draws back while it is cut
//! off. Drawn for both swarms and every viewer from held ground and Power
//! Network members alone, never from paint.

mod field;

pub use field::{
    Colour, GridRect, GroundHistory, GrowthCell, GrowthField, GrowthRoot, Member, MemberKind,
    SPREAD_SECONDS, Trunk,
};

use bevy::{
    asset::Asset,
    prelude::*,
    reflect::TypePath,
    render::{
        render_resource::{AsBindGroup, ShaderType},
        storage::ShaderStorageBuffer,
    },
    shader::ShaderRef,
    sprite_render::{AlphaMode2d, Material2d, Material2dPlugin},
};

use crate::{
    nanobot::{
        Filament, HeldGround, HeldGroundSet, OwnerSwarm, PlannedStructure, PowerStation,
        ProductionFacility, Root, Structure, Swarm, SwarmId, footprint_cells,
        swarm_presentation_color,
    },
    scenario::map_bounds,
    tuning::Tuning,
};

/// Seconds after which a withering Filament is removed.
fn wither_seconds(tuning: &Tuning) -> f32 {
    tuning.power.wither_ticks as f32 / crate::SIMULATION_HZ as f32
}

/// Between the floor and the paint, so paint, structures and Nanobots draw
/// over the growth.
pub const GROWTH_Z: f32 = -99.5;
/// Most Roots the shader draws.
const MAX_ROOTS: usize = 4;

/// Records held ground on the simulation clock and keeps [`GrowthField`]
/// current. Needs no renderer.
pub struct GrowthStatePlugin;

impl Plugin for GrowthStatePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GroundHistory>()
            .insert_resource(GrowthField::empty(map_bounds()))
            .add_systems(
                FixedLast,
                record_ground_history.after_ignore_deferred(HeldGroundSet),
            )
            .add_systems(PostUpdate, rebuild_growth_field);
    }
}

/// Draws [`GrowthField`] under the paint.
pub struct GrowthPlugin;

impl Plugin for GrowthPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            GrowthStatePlugin,
            Material2dPlugin::<GrowthMaterial>::default(),
        ))
        .add_systems(Startup, spawn_growth_layer)
        .add_systems(
            PostUpdate,
            update_growth_material.after(rebuild_growth_field),
        );
    }
}

fn record_ground_history(
    ground: Res<HeldGround>,
    time: Res<Time<Fixed>>,
    tuning: Res<Tuning>,
    mut history: ResMut<GroundHistory>,
) {
    if !ground.is_changed() {
        return;
    }
    if history.bypass_change_detection().record(
        ground.cells(),
        time.elapsed_secs(),
        wither_seconds(&tuning),
    ) {
        history.set_changed();
    }
}

#[allow(clippy::type_complexity)]
fn rebuild_growth_field(
    history: Res<GroundHistory>,
    ground: Res<HeldGround>,
    added: Query<
        (),
        Or<(
            Added<Filament>,
            Added<PowerStation>,
            Added<ProductionFacility>,
            Added<Root>,
        )>,
    >,
    mut removed: (
        RemovedComponents<Filament>,
        RemovedComponents<PowerStation>,
        RemovedComponents<ProductionFacility>,
        RemovedComponents<PlannedStructure>,
    ),
    members: Query<
        (
            Entity,
            &Transform,
            &OwnerSwarm,
            Has<Filament>,
            Has<Root>,
            Option<&Structure>,
        ),
        (
            Or<(With<Filament>, With<PowerStation>, With<ProductionFacility>)>,
            Without<PlannedStructure>,
        ),
    >,
    swarms: Query<&SwarmId, With<Swarm>>,
    mut field: ResMut<GrowthField>,
) {
    let removed_any = !removed.0.is_empty()
        || !removed.1.is_empty()
        || !removed.2.is_empty()
        || !removed.3.is_empty();
    removed.0.clear();
    removed.1.clear();
    removed.2.clear();
    removed.3.clear();
    if !history.is_changed() && !ground.is_changed() && added.is_empty() && !removed_any {
        return;
    }
    let members = members
        .iter()
        .filter_map(|(entity, transform, owner, filament, root, condition)| {
            let swarm = *swarms.get(owner.0).ok()?;
            let kind = if filament {
                MemberKind::Filament {
                    live: ground.is_live(entity),
                }
            } else if root {
                MemberKind::Root {
                    operational: condition.is_none_or(Structure::is_operational),
                }
            } else {
                MemberKind::Other
            };
            Some(Member {
                swarm,
                kind,
                cells: footprint_cells(transform).collect(),
            })
        })
        .collect::<Vec<_>>();
    field.update(&history, &members);
}

#[derive(Clone, Copy, Debug, Default, ShaderType)]
pub struct GrowthParams {
    /// Intent Grid cells of `cells`: south-west corner in `xy`, size in `zw`.
    cell_rect: IVec4,
    /// Navigation cells of `nav` and `near`, likewise.
    nav_rect: IVec4,
    /// Simulation seconds, the same modulo the light's period, and the
    /// spread and wither durations.
    clock: Vec4,
    player: Vec4,
    other: Vec4,
    /// Each Root's position in `xy`, colour slot in `z` (0 for none) and
    /// whether it is operational in `w`.
    roots: [Vec4; MAX_ROOTS],
}

/// Seconds after which the travelling light repeats exactly; the shader's
/// light periods divide it.
const LIGHT_CYCLE: f32 = 60.0;

#[derive(AsBindGroup, Asset, TypePath, Debug, Clone)]
pub struct GrowthMaterial {
    #[storage(0, read_only)]
    cells: Handle<ShaderStorageBuffer>,
    #[storage(1, read_only)]
    nav: Handle<ShaderStorageBuffer>,
    #[storage(2, read_only)]
    near: Handle<ShaderStorageBuffer>,
    #[uniform(3)]
    params: GrowthParams,
}

impl Material2d for GrowthMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/growth.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

#[derive(Resource)]
struct GrowthLayer {
    material: Handle<GrowthMaterial>,
}

fn linear(color: Color) -> Vec4 {
    let color = color.to_linear();
    Vec4::new(color.red, color.green, color.blue, 1.0)
}

fn rect_param(rect: GridRect) -> IVec4 {
    IVec4::new(rect.min.x, rect.min.y, rect.size.x, rect.size.y)
}

fn spawn_growth_layer(
    mut commands: Commands,
    field: Res<GrowthField>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut buffers: ResMut<Assets<ShaderStorageBuffer>>,
    mut materials: ResMut<Assets<GrowthMaterial>>,
) {
    let material = materials.add(GrowthMaterial {
        cells: buffers.add(ShaderStorageBuffer::from(field.cell_words().to_vec())),
        nav: buffers.add(ShaderStorageBuffer::from(field.nav_words().to_vec())),
        near: buffers.add(ShaderStorageBuffer::from(field.near_words().to_vec())),
        params: GrowthParams {
            cell_rect: rect_param(field.cell_rect),
            nav_rect: rect_param(field.nav_rect),
            clock: Vec4::new(0.0, 0.0, SPREAD_SECONDS, 60.0),
            player: linear(swarm_presentation_color(SwarmId::PLAYER)),
            other: linear(swarm_presentation_color(SwarmId(1))),
            roots: [Vec4::ZERO; MAX_ROOTS],
        },
    });
    let bounds = map_bounds();
    commands.spawn((
        Mesh2d(meshes.add(Rectangle::from_size(bounds.size()))),
        MeshMaterial2d(material.clone()),
        Transform::from_translation(bounds.center().extend(GROWTH_Z)),
    ));
    commands.insert_resource(GrowthLayer { material });
}

fn update_growth_material(
    layer: Option<Res<GrowthLayer>>,
    field: Res<GrowthField>,
    time: Res<Time<Fixed>>,
    tuning: Res<Tuning>,
    mut materials: ResMut<Assets<GrowthMaterial>>,
    mut buffers: ResMut<Assets<ShaderStorageBuffer>>,
) {
    let Some(layer) = layer else {
        return;
    };
    let now = time.elapsed_secs();
    let light = (time.elapsed().as_secs_f64() % f64::from(LIGHT_CYCLE)) as f32;
    let Some(current) = materials.get(&layer.material) else {
        return;
    };
    let wither = wither_seconds(&tuning);
    if current.params.clock.x == now && current.params.clock.w == wither && !field.is_changed() {
        return;
    }
    let material = materials
        .get_mut(&layer.material)
        .expect("growth material checked above");
    material.params.clock.x = now;
    material.params.clock.y = light;
    material.params.clock.w = wither;
    if field.is_changed() {
        for (handle, words) in [
            (&material.cells, field.cell_words()),
            (&material.nav, field.nav_words()),
            (&material.near, field.near_words()),
        ] {
            buffers
                .get_mut(handle)
                .expect("growth buffers live as long as the material")
                .set_data(words.to_vec());
        }
        material.params.roots = [Vec4::ZERO; MAX_ROOTS];
        for (slot, root) in material.params.roots.iter_mut().zip(field.roots()) {
            *slot = Vec4::new(
                root.position.x,
                root.position.y,
                match root.colour {
                    Colour::Player => 1.0,
                    Colour::Other => 2.0,
                },
                if root.operational { 1.0 } else { 0.0 },
            );
        }
    }
}
