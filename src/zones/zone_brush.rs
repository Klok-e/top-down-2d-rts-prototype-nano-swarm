use std::collections::{HashMap, HashSet};

use bevy::{
    asset::Asset,
    math::vec2,
    prelude::{
        App, Assets, Color, DetectChanges, Handle, IVec2, Plugin, PostUpdate, Query, Res, ResMut,
        Vec2, Vec4,
    },
    reflect::TypePath,
    render::{render_resource::AsBindGroup, storage::ShaderStorageBuffer},
    shader::ShaderRef,
    sprite_render::{AlphaMode2d, Material2d},
};

use crate::{
    ZONE_BLOCK_SIZE,
    claim::{ClaimAction, ClaimCell, ClaimGrid},
    nanobot::{HeldGround, MatchOutcome, PendingClaims, SwarmId},
    reachability::{ClaimWriteError, SwarmReachabilityMap, apply_claim},
    session::SessionRules,
    tuning::{ClaimLookTuning, Tuning},
};

/// The colour of a claim.
pub fn claim_color() -> Color {
    Color::srgb(0.36, 0.62, 0.94)
}

/// The claim overlay of the whole map as the session's viewer sees it.
#[derive(AsBindGroup, Asset, TypePath, Debug, Clone)]
pub struct ZoneMaterial {
    #[storage(2, read_only)]
    zone_map: Handle<ShaderStorageBuffer>,
    zone_data: Vec<ZonePointData>,
    #[uniform(3)]
    pub width: u32,
    #[uniform(4)]
    pub height: u32,
    #[uniform(5)]
    color: Vec4,
    #[uniform(6)]
    spectator: u32,
    /// A pending claim's stripe, fill and outline opacities, and the share of
    /// the stripes' spacing a stripe covers.
    #[uniform(7)]
    pending: Vec4,
    /// The playable map as [`crate::scenario::playable_area`] gives it.
    #[uniform(8)]
    playable: Vec4,
    /// The session's player swarm, or `None` when a spectator views every swarm.
    viewer: Option<SwarmId>,
    /// Holder of each held cell by storage index, so that each row of claims
    /// is drawn against its own swarm's ground.
    held: HashMap<usize, SwarmId>,
    /// Storage indices of the player's claims that wire cannot reach.
    blocked: HashSet<usize>,
}

/// Shader bits above the two claim rows: the first row's swarm holds the
/// cell, or (for a spectator) a swarm of the second row does, and wire cannot
/// reach the first row's claim.
const FIRST_HOLDS: u32 = 1 << 2;
const SECOND_HOLDS: u32 = FIRST_HOLDS << 1;
const FIRST_BLOCKED: u32 = SECOND_HOLDS << 1;

impl ZoneMaterial {
    pub fn new(width: u32, height: u32, buffers: &mut Assets<ShaderStorageBuffer>) -> ZoneMaterial {
        let cells = (width * height) as usize;
        ZoneMaterial {
            zone_map: buffers.add(ShaderStorageBuffer::from(vec![0u32; cells])),
            zone_data: vec![ZonePointData::default(); cells],
            width,
            height,
            color: {
                let color = claim_color().to_linear();
                Vec4::new(color.red, color.green, color.blue, color.alpha)
            },
            spectator: 0,
            pending: pending_look(&ClaimLookTuning::default()),
            playable: crate::scenario::playable_area(),
            viewer: Some(SwarmId::PLAYER),
            held: HashMap::new(),
            blocked: HashSet::new(),
        }
    }

    /// The pending claim's look the shader draws: stripe, fill and outline
    /// opacities and the stripe width.
    pub fn pending_look(&self) -> Vec4 {
        self.pending
    }

    /// What the overlay shows at claim-grid `point`, or `None` off the map.
    pub fn shown_at(&self, point: IVec2) -> Option<ZonePointData> {
        self.index(point).map(|index| self.zone_data[index])
    }

    /// Whether the swarm of each row of claims at claim-grid `point` holds
    /// the cell: the first row's (the viewer's, or [`SwarmId::PLAYER`]'s for a
    /// spectator) and, for a spectator only, any other swarm's.
    pub fn rows_held_at(&self, point: IVec2) -> Option<(bool, bool)> {
        let index = self.index(point)?;
        let word = self.held_bits(index);
        Some((word & FIRST_HOLDS != 0, word & SECOND_HOLDS != 0))
    }

    /// The word last uploaded for the shader at claim-grid `point`.
    pub fn uploaded_at(&self, buffers: &Assets<ShaderStorageBuffer>, point: IVec2) -> Option<u32> {
        let index = self.index(point)?;
        let bytes = buffers.get(&self.zone_map)?.data.as_ref()?;
        Some(u32::from_le_bytes(
            bytes.get(index * 4..index * 4 + 4)?.try_into().ok()?,
        ))
    }

    /// Judge claims against `holders`, every Held Cell with its holder.
    /// Returns whether anything changed.
    pub fn show_held(&mut self, holders: impl IntoIterator<Item = (IVec2, SwarmId)>) -> bool {
        let held = holders
            .into_iter()
            .filter_map(|(point, holder)| Some((self.index(point)?, holder)))
            .collect::<HashMap<_, _>>();
        let changed = held != self.held;
        self.held = held;
        changed
    }

    /// Mark `cells`, the viewer's claims that wire cannot reach. Returns whether
    /// anything changed.
    pub fn show_blocked(&mut self, cells: impl IntoIterator<Item = IVec2>) -> bool {
        let blocked = cells
            .into_iter()
            .filter_map(|point| self.index(point))
            .collect::<HashSet<_>>();
        let changed = blocked != self.blocked;
        self.blocked = blocked;
        changed
    }

    fn held_bits(&self, index: usize) -> u32 {
        let Some(&holder) = self.held.get(&index) else {
            return 0;
        };
        match self.viewer {
            Some(player) if holder == player => FIRST_HOLDS,
            Some(_) => 0,
            None if holder == SwarmId::PLAYER => FIRST_HOLDS,
            None => SECOND_HOLDS,
        }
    }

    /// Show every cell of `grid` to `viewer`, a player swarm or a spectator (`None`).
    pub fn rebuild(&mut self, grid: &ClaimGrid, viewer: Option<SwarmId>) {
        self.viewer = viewer;
        self.spectator = u32::from(viewer.is_none());
        self.zone_data.fill(ZonePointData::default());
        for (point, cell) in grid.iter_active_cells() {
            self.show(point, cell);
        }
    }

    /// Copy the overlay into the shader's storage buffer.
    pub fn upload(&self, buffers: &mut Assets<ShaderStorageBuffer>) {
        let mut packed = self
            .zone_data
            .iter()
            .map(|point| point.packed())
            .collect::<Vec<_>>();
        for &index in self.held.keys() {
            packed[index] |= self.held_bits(index);
        }
        for &index in &self.blocked {
            packed[index] |= FIRST_BLOCKED;
        }
        buffers
            .get_mut(&self.zone_map)
            .expect("zone storage buffer handle must remain valid")
            .set_data(packed);
    }

    fn show(&mut self, point: IVec2, cell: &ClaimCell) {
        if let Some(index) = self.index(point) {
            self.zone_data[index] = ZonePointData::visible(cell, self.viewer);
        }
    }

    /// Storage index of claim-grid `point`. Storage rows run from the top of the map.
    fn index(&self, point: IVec2) -> Option<usize> {
        let (width, height) = (self.width as i32, self.height as i32);
        let x = point.x + width / 2;
        let y = height - 1 - (point.y + height / 2);
        ((0..width).contains(&x) && (0..height).contains(&y)).then(|| (y * width + x) as usize)
    }
}

/// The claims the overlay draws in one cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZonePointData {
    /// The viewing player's swarm claims the cell, or [`SwarmId::PLAYER`] does for a spectator.
    pub first: bool,
    /// Another swarm claims the cell, which only a spectator sees.
    pub second: bool,
}

impl ZonePointData {
    /// The claims at `cell` that `viewer` sees: a player swarm sees only its own,
    /// while a spectator (`None`) sees every swarm's.
    fn visible(cell: &ClaimCell, viewer: Option<SwarmId>) -> Self {
        let Some(player) = viewer else {
            return Self {
                first: cell.is_claimed_by(SwarmId::PLAYER),
                second: cell.owners().any(|owner| owner != SwarmId::PLAYER),
            };
        };
        Self {
            first: cell.is_claimed_by(player),
            second: false,
        }
    }

    /// Shader layout: `first` in bit 0 and `second` in bit 1.
    fn packed(self) -> u32 {
        u32::from(self.first) | u32::from(self.second) << 1
    }
}

impl Material2d for ZoneMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/zone_shader.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

#[derive(Debug, bevy::prelude::Component)]
pub struct ZoneMaterialHandleComponent {
    pub handle: Handle<ZoneMaterial>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClaimError {
    #[error("the match is already complete")]
    MatchFinished,
    #[error("this session is spectator-only; swarms control their own claims")]
    SpectatorOnly,
    #[error("claim cell is outside the map")]
    OutOfBounds,
    #[error("rock: it cannot be claimed")]
    Unreachable,
    #[error("claim cell is held by another swarm")]
    HeldByAnother,
}

/// Apply one player-owned claim edit from mouse or agent input.
/// Other swarms' claims remain unchanged.
pub fn apply_player_claim(
    claim_grid: &mut ClaimGrid,
    reachability: &SwarmReachabilityMap,
    ground: Option<&HeldGround>,
    outcome: MatchOutcome,
    rules: SessionRules,
    cell: IVec2,
    action: ClaimAction,
) -> Result<bool, ClaimError> {
    let owner = rules.player_swarm.ok_or(ClaimError::SpectatorOnly)?;
    if outcome != MatchOutcome::InProgress {
        return Err(ClaimError::MatchFinished);
    }
    apply_claim(claim_grid, reachability, ground, owner, cell, action).map_err(
        |error| match error {
            ClaimWriteError::OutOfBounds => ClaimError::OutOfBounds,
            ClaimWriteError::Unreachable => ClaimError::Unreachable,
            ClaimWriteError::HeldByAnother => ClaimError::HeldByAnother,
        },
    )
}

/// Drains render-dirty cells from [`ClaimGrid`] and mirrors what the session's
/// viewer sees of them, with whether each row's swarm holds the cell and which
/// of a player's claims are blocked, into the [`ZoneMaterial`] GPU buffer,
/// rebuilding every cell when the viewer changes. Projection dirty state
/// remains available to simulation consumers.
pub fn mirror_claims_to_zone_material_system(
    mut zone_mats: ResMut<Assets<ZoneMaterial>>,
    mut buffers: ResMut<Assets<ShaderStorageBuffer>>,
    zone_handle: Query<&ZoneMaterialHandleComponent>,
    mut claim_grid: ResMut<ClaimGrid>,
    rules: Res<SessionRules>,
    held_ground: Option<Res<HeldGround>>,
    pending_claims: Option<Res<PendingClaims>>,
) {
    let Ok(handle) = zone_handle.single() else {
        return;
    };
    let dirty = claim_grid.drain_render_dirty();
    let viewer = rules.player_swarm;
    let viewer_changed = zone_mats
        .get(&handle.handle)
        .is_some_and(|material| material.viewer != viewer);
    let held_ground = held_ground.filter(|ground| ground.is_changed());
    let pending_claims = pending_claims.filter(|claims| claims.is_changed() || viewer_changed);
    if dirty.is_empty() && !viewer_changed && held_ground.is_none() && pending_claims.is_none() {
        return;
    }
    let material = zone_mats
        .get_mut(&handle.handle)
        .expect("Zone material handle must be valid");
    let held_changed = held_ground.is_some_and(|ground| {
        material.show_held(ground.cells().map(|(cell, held)| (cell, held.holder)))
    });
    let blocked_changed = pending_claims.is_some_and(|claims| {
        let blocked = viewer.map_or(&[][..], |player| claims.blocked(player));
        material.show_blocked(blocked.iter().map(|claim| claim.cell))
    });
    if dirty.is_empty() && !viewer_changed && !held_changed && !blocked_changed {
        return;
    }
    if viewer_changed {
        material.rebuild(&claim_grid, viewer);
    } else {
        for point in dirty {
            let cell = claim_grid
                .cell(point)
                .expect("dirty point must be in-bounds");
            material.show(point, cell);
        }
    }
    material.upload(&mut buffers);
}

fn pending_look(look: &ClaimLookTuning) -> Vec4 {
    Vec4::new(
        look.stripe_brightness,
        look.fill_brightness,
        look.outline_brightness,
        look.stripe_width,
    )
}

/// Keeps the claim overlay's look current with the tuning.
pub struct ClaimLookPlugin;

impl Plugin for ClaimLookPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, update_claim_look);
    }
}

fn update_claim_look(
    tuning: Res<Tuning>,
    zone_handle: Query<&ZoneMaterialHandleComponent>,
    mut zone_mats: ResMut<Assets<ZoneMaterial>>,
) {
    let Ok(handle) = zone_handle.single() else {
        return;
    };
    let pending = pending_look(&tuning.claim_look);
    if zone_mats
        .get(&handle.handle)
        .is_none_or(|material| material.pending == pending)
    {
        return;
    }
    if let Some(material) = zone_mats.get_mut(&handle.handle) {
        material.pending = pending;
    }
}

pub fn get_zone_pos_from_world(world_pos: Vec2) -> IVec2 {
    vec2(
        (world_pos.x / ZONE_BLOCK_SIZE).floor(),
        (world_pos.y / ZONE_BLOCK_SIZE).floor(),
    )
    .as_ivec2()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{navigation::Obstacle, reachability::SwarmReachabilityMap};

    fn reachability(grid: &ClaimGrid) -> SwarmReachabilityMap {
        SwarmReachabilityMap::new(grid, [], [(SwarmId::PLAYER, Vec2::ZERO)]).unwrap()
    }

    const ENEMY: SwarmId = SwarmId(9);
    const SHARED: IVec2 = IVec2::new(1, -1);
    const ENEMY_ONLY: IVec2 = IVec2::new(-2, 1);

    /// Both swarms claim `SHARED`; only the enemy claims `ENEMY_ONLY`.
    fn contested_grid() -> ClaimGrid {
        let mut grid = ClaimGrid::new(5, 5);
        grid.claim(SHARED, SwarmId::PLAYER);
        grid.claim(SHARED, ENEMY);
        grid.claim(ENEMY_ONLY, ENEMY);
        grid
    }

    fn rows(first: bool, second: bool) -> ZonePointData {
        ZonePointData { first, second }
    }

    #[test]
    fn players_see_only_their_own_claims_while_spectators_see_every_swarm() {
        let grid = contested_grid();
        let shared = grid.cell(SHARED).unwrap();
        let enemy_only = grid.cell(ENEMY_ONLY).unwrap();

        assert_eq!(
            ZonePointData::visible(shared, Some(SwarmId::PLAYER)),
            rows(true, false)
        );
        assert_eq!(
            ZonePointData::visible(enemy_only, Some(SwarmId::PLAYER)),
            ZonePointData::default()
        );
        assert_eq!(
            ZonePointData::visible(shared, Some(ENEMY)),
            rows(true, false)
        );
        assert_eq!(ZonePointData::visible(shared, None), rows(true, true));
        assert_eq!(ZonePointData::visible(enemy_only, None), rows(false, true));
    }

    #[test]
    fn rebuilding_for_a_new_viewer_replaces_every_cell() {
        let grid = contested_grid();
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let mut material = ZoneMaterial::new(5, 5, &mut buffers);

        material.rebuild(&grid, None);
        assert_eq!(material.shown_at(ENEMY_ONLY), Some(rows(false, true)));

        material.rebuild(&grid, Some(SwarmId::PLAYER));
        assert_eq!(material.shown_at(SHARED), Some(rows(true, false)));
        assert_eq!(
            material.shown_at(ENEMY_ONLY),
            Some(ZonePointData::default())
        );
    }

    /// The renderer drops a shader that fails to compile without a word, so the
    /// overlay would silently stop drawing.
    #[test]
    fn the_zone_shader_is_valid_wgsl() {
        let source = include_str!("../../assets/shaders/zone_shader.wgsl").replace(
            "#import bevy_sprite::mesh2d_vertex_output::VertexOutput",
            "struct VertexOutput { @builtin(position) position: vec4<f32>, \
             @location(0) world_position: vec4<f32>, @location(2) uv: vec2<f32> }",
        );
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("the zone shader validates");
    }

    fn shader_constant(name: &str) -> u32 {
        let prefix = format!("const {name}: u32 = ");
        include_str!("../../assets/shaders/zone_shader.wgsl")
            .lines()
            .find_map(|line| line.strip_prefix(&prefix)?.strip_suffix("u;")?.parse().ok())
            .unwrap_or_else(|| panic!("the zone shader defines {name}"))
    }

    /// What the zone shader reads at `cell` once uploaded: the claims of each
    /// row and whether each row's swarm holds the cell, decoded with the
    /// shader's own constants.
    fn shown(
        material: &ZoneMaterial,
        buffers: &Assets<ShaderStorageBuffer>,
        cell: IVec2,
    ) -> (ZonePointData, (bool, bool)) {
        let word = material.uploaded_at(buffers, cell).unwrap();
        let shown = (
            ZonePointData {
                first: word & shader_constant("FIRST_CLAIMS") != 0,
                second: word & shader_constant("SECOND_CLAIMS") != 0,
            },
            (
                word & shader_constant("FIRST_HOLDS") != 0,
                word & shader_constant("SECOND_HOLDS") != 0,
            ),
        );
        assert_eq!(
            shown,
            (
                material.shown_at(cell).unwrap(),
                material.rows_held_at(cell).unwrap()
            ),
            "the shader reads what the overlay shows at {cell}"
        );
        shown
    }

    #[test]
    fn a_claim_is_judged_against_its_own_swarms_ground_and_a_player_sees_nothing_of_the_enemy() {
        // From west to east: the player's held claim, its pending claim, and a
        // claim of the player's on a cell the enemy holds.
        let held_claim = IVec2::new(-2, 0);
        let pending_claim = IVec2::new(-1, 0);
        let enemy_held = IVec2::new(1, 0);
        let mut grid = ClaimGrid::new(6, 6);
        for cell in [held_claim, pending_claim, enemy_held] {
            grid.claim(cell, SwarmId::PLAYER);
        }
        grid.claim(enemy_held, ENEMY);
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let mut material = ZoneMaterial::new(6, 6, &mut buffers);
        material.show_held([(held_claim, SwarmId::PLAYER), (enemy_held, ENEMY)]);

        material.rebuild(&grid, Some(SwarmId::PLAYER));
        material.upload(&mut buffers);
        assert_eq!(
            shown(&material, &buffers, held_claim),
            (rows(true, false), (true, false))
        );
        assert_eq!(
            shown(&material, &buffers, pending_claim),
            (rows(true, false), (false, false))
        );
        assert_eq!(
            shown(&material, &buffers, enemy_held),
            (rows(true, false), (false, false)),
            "the enemy's claim and its holding of the cell stay out of the player's view"
        );

        material.rebuild(&grid, None);
        material.upload(&mut buffers);
        assert_eq!(
            shown(&material, &buffers, enemy_held),
            (rows(true, true), (false, true)),
            "a spectator sees the enemy's held claim over the player's"
        );
        assert_eq!(
            shown(&material, &buffers, held_claim),
            (rows(true, false), (true, false))
        );
    }

    #[test]
    fn a_blocked_claim_is_marked_for_the_player_until_it_is_blocked_no_more() {
        let (blocked, waiting) = (IVec2::new(-1, 0), IVec2::new(1, 0));
        let mut grid = ClaimGrid::new(6, 6);
        grid.claim(blocked, SwarmId::PLAYER);
        grid.claim(waiting, SwarmId::PLAYER);
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let mut material = ZoneMaterial::new(6, 6, &mut buffers);
        material.rebuild(&grid, Some(SwarmId::PLAYER));
        let mut marked = |material: &ZoneMaterial| {
            material.upload(&mut buffers);
            [blocked, waiting].map(|cell| {
                material.uploaded_at(&buffers, cell).unwrap() & shader_constant("FIRST_BLOCKED")
                    != 0
            })
        };
        assert!(material.show_blocked([blocked]));
        assert_eq!(marked(&material), [true, false]);
        assert!(!material.show_blocked([blocked]), "nothing changed");
        assert!(material.show_blocked([]));
        assert_eq!(marked(&material), [false, false]);
    }

    #[test]
    fn player_actions_add_and_release_only_the_players_claim() {
        let mut grid = ClaimGrid::new(5, 5);
        let reachability = reachability(&grid);
        let cell = IVec2::new(1, -1);
        let opponent = SwarmId(9);
        grid.claim(cell, opponent);
        let apply = |grid: &mut ClaimGrid, action| {
            apply_player_claim(
                grid,
                &reachability,
                None,
                MatchOutcome::InProgress,
                SessionRules::default(),
                cell,
                action,
            )
        };
        assert_eq!(apply(&mut grid, ClaimAction::Release), Ok(false));
        assert_eq!(apply(&mut grid, ClaimAction::Claim), Ok(true));
        assert!(grid.is_claimed_by(cell, SwarmId::PLAYER));
        assert!(grid.is_claimed_by(cell, opponent));
        assert_eq!(apply(&mut grid, ClaimAction::Claim), Ok(false));
        assert_eq!(apply(&mut grid, ClaimAction::Release), Ok(true));
        assert!(!grid.is_claimed_by(cell, SwarmId::PLAYER));
        assert!(grid.is_claimed_by(cell, opponent));
    }

    #[test]
    fn a_player_claim_skips_an_unreachable_cell() {
        let mut grid = ClaimGrid::new(8, 8);
        let reachability = SwarmReachabilityMap::new(
            &grid,
            [Obstacle::Rectangle {
                center: Vec2::ZERO,
                half: Vec2::new(36.0, 8_000.0),
            }],
            [(SwarmId::PLAYER, Vec2::new(-252.0, 36.0))],
        )
        .unwrap();

        assert_eq!(
            apply_player_claim(
                &mut grid,
                &reachability,
                None,
                MatchOutcome::InProgress,
                SessionRules::default(),
                IVec2::new(1, 0),
                ClaimAction::Claim,
            ),
            Err(ClaimError::Unreachable)
        );
        assert!(grid.iter_active_cells().next().is_none());
    }

    #[test]
    fn the_pending_claim_look_follows_its_tuning_keys() {
        use bevy::prelude::*;

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<ShaderStorageBuffer>()
            .init_asset::<ZoneMaterial>()
            .init_resource::<crate::tuning::Tuning>()
            .add_plugins(ClaimLookPlugin);
        let material = {
            let world = app.world_mut();
            let mut buffers = world.resource_mut::<Assets<ShaderStorageBuffer>>();
            let material = ZoneMaterial::new(2, 2, &mut buffers);
            world.resource_mut::<Assets<ZoneMaterial>>().add(material)
        };
        app.world_mut().spawn(ZoneMaterialHandleComponent {
            handle: material.clone(),
        });
        let drawn = |app: &App| {
            app.world()
                .resource::<Assets<ZoneMaterial>>()
                .get(&material)
                .unwrap()
                .pending_look()
        };

        app.update();
        let look = crate::tuning::Tuning::default().claim_look;
        assert_eq!(
            drawn(&app),
            Vec4::new(
                look.stripe_brightness,
                look.fill_brightness,
                look.outline_brightness,
                look.stripe_width,
            )
        );

        let mut tuning = app.world_mut().resource_mut::<crate::tuning::Tuning>();
        tuning.claim_look.stripe_brightness = 0.5;
        tuning.claim_look.fill_brightness = 0.2;
        tuning.claim_look.outline_brightness = 0.3;
        tuning.claim_look.stripe_width = 0.1;
        app.update();
        assert_eq!(drawn(&app), Vec4::new(0.5, 0.2, 0.3, 0.1));
    }

    #[test]
    fn zone_material_uses_alpha_blending_so_empty_pixels_show_background() {
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let material = ZoneMaterial::new(2, 2, &mut buffers);

        assert_eq!(material.alpha_mode(), AlphaMode2d::Blend);
    }

    #[test]
    fn centered_claim_points_map_to_gpu_buffer_indices() {
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let material = ZoneMaterial::new(crate::MAP_WIDTH, crate::MAP_HEIGHT, &mut buffers);

        assert_eq!(material.index(IVec2::new(-500, -500)), Some(999 * 1000));
        assert_eq!(material.index(IVec2::new(499, 499)), Some(999));
        assert_eq!(material.index(IVec2::new(500, 0)), None);
    }
}
