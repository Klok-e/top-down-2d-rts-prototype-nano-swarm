//! Held ground drawn as a still growth: fine threads from the Filaments over
//! each Held Cell, which fill in a newly held cell and pale and draw back
//! while it is cut off. Drawn for both swarms and every viewer from held
//! ground and Filaments alone, never from paint. Every strength of the look
//! is a key of [`GrowthTuning`].

mod field;

pub use field::{
    Colour, GridRect, GroundHistory, GrowthCell, GrowthField, GrowthPace, Member, MemberKind,
    Trunk, interior_cells,
};

use bevy::{
    asset::Asset,
    color::{LinearRgba, Oklcha},
    ecs::system::SystemParam,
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
    claim::ClaimGrid,
    nanobot::{
        Filament, GrowingCells, HeldGround, HeldGroundSet, OwnerSwarm, PlannedStructure,
        ProductionFacility, Swarm, SwarmId, footprint_cells, swarm_presentation_color,
    },
    reachability::SwarmReachabilityMap,
    scenario::map_bounds,
    tuning::{GrowthTuning, Tuning},
};

fn pace(tuning: &Tuning) -> GrowthPace {
    GrowthPace {
        capture_seconds: tuning.growth.capture_seconds,
        wither_seconds: tuning.filament.wither_ticks as f32 / crate::SIMULATION_HZ as f32,
    }
}

/// Above the claims and below the Objective markers, structures and
/// Nanobots, so a pending claim lies under the wire it is drawn over.
pub const GROWTH_Z: f32 = crate::ZONE_OVERLAY_Z + 0.25;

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
            // Held ground is also published outside fixed ticks, as when a
            // session starts, and the tuning can change while paused.
            .add_systems(
                PostUpdate,
                (record_ground_history, rebuild_growth_field).chain(),
            );
    }
}

/// Forget the previous session's ground.
pub(crate) fn reset_session(world: &mut World) {
    if world.contains_resource::<GroundHistory>() {
        world.insert_resource(GroundHistory::default());
    }
}

/// Draws [`GrowthField`] under the paint.
pub struct GrowthPlugin;

impl Plugin for GrowthPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            GrowthLayerPlugin,
            Material2dPlugin::<GrowthMaterial>::default(),
        ));
    }
}

/// Keeps a [`GrowthMaterial`] and its buffers current with [`GrowthField`]:
/// everything of [`GrowthPlugin`] but the renderer. Needs the asset storages
/// of meshes, storage buffers and growth materials.
pub struct GrowthLayerPlugin;

impl Plugin for GrowthLayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(GrowthStatePlugin)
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
    if !ground.is_changed() && !tuning.is_changed() {
        return;
    }
    if history
        .bypass_change_detection()
        .record(ground.cells(), time.elapsed_secs(), pace(&tuning))
    {
        history.set_changed();
    }
}

/// Filaments and facilities that appeared or went away since the last frame.
#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct MemberTurnover<'w, 's> {
    added: Query<'w, 's, (), Or<(Added<Filament>, Added<ProductionFacility>)>>,
    removed: (
        RemovedComponents<'w, 's, Filament>,
        RemovedComponents<'w, 's, ProductionFacility>,
        RemovedComponents<'w, 's, PlannedStructure>,
    ),
}

impl MemberTurnover<'_, '_> {
    /// Whether any member appeared or went away; forgets what it reported.
    fn happened(&mut self) -> bool {
        let removed = &mut self.removed;
        let gone = !removed.0.is_empty() || !removed.1.is_empty() || !removed.2.is_empty();
        removed.0.clear();
        removed.1.clear();
        removed.2.clear();
        gone || !self.added.is_empty()
    }
}

#[allow(clippy::type_complexity)]
fn rebuild_growth_field(
    history: Res<GroundHistory>,
    ground: Res<HeldGround>,
    mut turnover: MemberTurnover,
    members: Query<
        (Entity, &Transform, &OwnerSwarm, Has<Filament>),
        (
            Or<(With<Filament>, With<ProductionFacility>)>,
            Without<PlannedStructure>,
        ),
    >,
    swarms: Query<&SwarmId, With<Swarm>>,
    mut interior: InteriorSources,
    mut field: ResMut<GrowthField>,
) {
    let turned_over = turnover.happened();
    let ground_changed = history.is_changed() || ground.is_changed() || turned_over;
    let enabled = interior.enabled();
    // While no key dims interior ground nothing reads its marks, so they are
    // neither computed nor compared; switching a key on marks them at once.
    let switched = enabled != *interior.was_enabled;
    if !ground_changed && !switched && !(enabled && interior.may_have_changed()) {
        return;
    }
    *interior.was_enabled = enabled;
    let mut interior_now = if enabled {
        interior.cells(&ground)
    } else {
        Vec::new()
    };
    interior_now.sort_unstable_by_key(|cell| (cell.y, cell.x));
    if !ground_changed && !switched && interior_now == *interior.shown {
        return;
    }
    let members = members
        .iter()
        .filter_map(|(entity, transform, owner, filament)| {
            let swarm = *swarms.get(owner.0).ok()?;
            let kind = if filament {
                MemberKind::Filament {
                    live: ground.is_live(entity),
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
    field.mark_interior(interior_now.iter().copied());
    *interior.shown = interior_now;
}

/// What decides which held ground is interior: Border Cells need the
/// Swarm-Reachable Map, and ground beside a Growing Cell is not interior.
#[derive(SystemParam)]
struct InteriorSources<'w, 's> {
    grid: Option<Res<'w, ClaimGrid>>,
    reachability: Option<Res<'w, SwarmReachabilityMap>>,
    growing: Option<Res<'w, GrowingCells>>,
    tuning: Res<'w, Tuning>,
    /// The interior cells the field shows, by row then column.
    shown: Local<'s, Vec<IVec2>>,
    /// Whether a key dimmed interior ground when the field was last built.
    was_enabled: Local<'s, bool>,
}

impl InteriorSources<'_, '_> {
    /// Whether a key dims interior ground.
    fn enabled(&self) -> bool {
        let look = &self.tuning.growth;
        look.interior_wire_dimming > 0.0 || look.interior_growth_dimming > 0.0
    }

    /// Whether a source changed, or was written to unchanged.
    fn may_have_changed(&self) -> bool {
        self.reachability
            .as_ref()
            .is_some_and(|map| map.is_changed())
            || self
                .growing
                .as_ref()
                .is_some_and(|growing| growing.is_changed())
    }

    fn cells(&self, ground: &HeldGround) -> Vec<IVec2> {
        let held = ground
            .cells()
            .map(|(cell, held)| (cell, held.holder))
            .collect();
        interior_cells(
            &held,
            |swarm, cell| match (&self.grid, &self.reachability) {
                (Some(grid), Some(map)) => grid.in_bounds(cell) && map.contains(swarm, cell, grid),
                (Some(grid), None) => grid.in_bounds(cell),
                _ => true,
            },
            |swarm, cell| {
                self.growing
                    .as_ref()
                    .is_some_and(|growing| growing.get(swarm).contains(&cell))
            },
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub struct GrowthParams {
    /// Claim Grid cells of `cells`: south-west corner in `xy`, size in `zw`.
    cell_rect: IVec4,
    /// Navigation cells of `nav` and `near`, likewise.
    nav_rect: IVec4,
    /// Simulation seconds in `x`, and the capture and wither durations in
    /// `z` and `w`.
    clock: Vec4,
    player: Vec4,
    other: Vec4,
    /// The brightness of threads, wash, live wires and withering wires.
    brightness: Vec4,
    /// The strength of the capture change in `x` and of the withering change
    /// in `y`, and how much interior ground dims its wire in `z` and its
    /// threads and wash in `w`.
    change: Vec4,
    /// The playable map as [`crate::scenario::playable_area`] gives it.
    playable: Vec4,
    /// Dying ground's warning edge and pulse opacities and the pulse's
    /// starting period in seconds.
    dying: Vec4,
}

impl GrowthParams {
    fn set_look(&mut self, pace: GrowthPace, look: &GrowthTuning) {
        self.clock.z = pace.capture_seconds;
        self.clock.w = pace.wither_seconds;
        self.brightness = Vec4::new(
            look.thread_brightness,
            look.wash_brightness,
            look.wire_brightness,
            look.withering_wire_brightness,
        );
        self.change = Vec4::new(
            look.capture_strength,
            look.wither_strength,
            look.interior_wire_dimming,
            look.interior_growth_dimming,
        );
        self.dying = Vec4::new(
            look.cut_off_edge_brightness,
            look.cut_off_pulse_strength,
            look.cut_off_pulse_seconds,
            0.0,
        );
    }
}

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

impl GrowthMaterial {
    /// The storage buffers of the field's cells, trunks and nearby trunks.
    pub fn buffers(&self) -> [&Handle<ShaderStorageBuffer>; 3] {
        [&self.cells, &self.nav, &self.near]
    }

    /// The pace at which the shader fills in and draws back ground.
    pub fn pace(&self) -> GrowthPace {
        GrowthPace {
            capture_seconds: self.params.clock.z,
            wither_seconds: self.params.clock.w,
        }
    }

    /// The look the shader draws.
    pub fn look(&self) -> GrowthTuning {
        let GrowthParams {
            dying,
            clock,
            brightness,
            change,
            ..
        } = self.params;
        GrowthTuning {
            thread_brightness: brightness.x,
            wash_brightness: brightness.y,
            wire_brightness: brightness.z,
            withering_wire_brightness: brightness.w,
            capture_seconds: clock.z,
            capture_strength: change.x,
            wither_strength: change.y,
            interior_wire_dimming: change.z,
            interior_growth_dimming: change.w,
            cut_off_edge_brightness: dying.x,
            cut_off_pulse_strength: dying.y,
            cut_off_pulse_seconds: dying.z,
        }
    }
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

/// Lightness and chroma, in Oklch, of the colour each swarm's ground is
/// drawn in: the same for every swarm, so that no swarm's ground outweighs
/// another's.
const GROUND_LIGHTNESS: f32 = 0.75;
const GROUND_CHROMA: f32 = 0.15;

/// The colour `swarm`'s ground is drawn in: its swarm's hue at the shared
/// lightness and chroma, in linear RGB.
fn ground_tone(swarm: SwarmId) -> Vec4 {
    let hue = Oklcha::from(swarm_presentation_color(swarm)).hue;
    let color = LinearRgba::from(Oklcha::new(GROUND_LIGHTNESS, GROUND_CHROMA, hue, 1.0));
    let clamp = |channel: f32| channel.clamp(0.0, 1.0);
    Vec4::new(clamp(color.red), clamp(color.green), clamp(color.blue), 1.0)
}

fn rect_param(rect: GridRect) -> IVec4 {
    IVec4::new(rect.min.x, rect.min.y, rect.size.x, rect.size.y)
}

fn spawn_growth_layer(
    mut commands: Commands,
    field: Res<GrowthField>,
    tuning: Res<Tuning>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut buffers: ResMut<Assets<ShaderStorageBuffer>>,
    mut materials: ResMut<Assets<GrowthMaterial>>,
) {
    let mut params = GrowthParams {
        cell_rect: rect_param(field.cell_rect),
        nav_rect: rect_param(field.nav_rect),
        player: ground_tone(SwarmId::PLAYER),
        other: ground_tone(SwarmId(1)),
        playable: crate::scenario::playable_area(),
        ..default()
    };
    params.set_look(pace(&tuning), &tuning.growth);
    let material = materials.add(GrowthMaterial {
        cells: buffers.add(ShaderStorageBuffer::from(field.cell_words().to_vec())),
        nav: buffers.add(ShaderStorageBuffer::from(field.nav_words().to_vec())),
        near: buffers.add(ShaderStorageBuffer::from(field.near_words().to_vec())),
        params,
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
    history: Res<GroundHistory>,
    tuning: Res<Tuning>,
    time: Res<Time<Fixed>>,
    mut materials: ResMut<Assets<GrowthMaterial>>,
    mut buffers: ResMut<Assets<ShaderStorageBuffer>>,
) {
    let Some(layer) = layer else {
        return;
    };
    let now = time.elapsed_secs();
    let Some(current) = materials.get(&layer.material) else {
        return;
    };
    let pace = history.pace();
    let mut params = current.params;
    params.clock.x = now;
    params.set_look(pace, &tuning.growth);
    if params == current.params && !field.is_changed() {
        return;
    }
    let material = materials
        .get_mut(&layer.material)
        .expect("growth material checked above");
    material.params = params;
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
    }
}

#[cfg(test)]
mod tests {
    /// The renderer drops a shader that fails to compile without a word, so
    /// the layer would silently stop drawing.
    #[test]
    fn the_growth_shader_is_valid_wgsl() {
        let source = include_str!("../assets/shaders/growth.wgsl").replace(
            "#import bevy_sprite::mesh2d_vertex_output::VertexOutput",
            "struct VertexOutput { @builtin(position) position: vec4<f32>, \
             @location(0) world_position: vec4<f32> }",
        );
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("the growth shader validates");
    }
}
