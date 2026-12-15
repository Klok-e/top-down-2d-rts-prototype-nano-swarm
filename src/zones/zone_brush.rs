use std::collections::HashMap;

use bevy::{
    asset::Asset,
    math::vec2,
    prelude::{Assets, Color, DetectChanges, Handle, IVec2, Query, Res, ResMut, Vec2, Vec4},
    reflect::TypePath,
    render::{render_resource::AsBindGroup, storage::ShaderStorageBuffer},
    shader::ShaderRef,
    sprite_render::{AlphaMode2d, Material2d},
};

use crate::{
    ZONE_BLOCK_SIZE,
    intent::{IntentCell, IntentGrid, IntentKind},
    nanobot::{HeldGround, MatchOutcome, SwarmId},
    reachability::{
        IntentWriteAction, IntentWriteError, SwarmReachabilityMap, apply_reachable_intent,
    },
    session::SessionRules,
};

pub fn zone_color(kind: IntentKind) -> Color {
    match kind {
        IntentKind::Gather => Color::srgb(0.91, 0.36, 0.30),
        IntentKind::Build => Color::srgb(0.85, 0.42, 0.73),
        IntentKind::Defend => Color::srgb(0.36, 0.62, 0.94),
        IntentKind::Corridor => Color::srgb(0.87, 0.75, 0.28),
    }
}

/// The intent overlay of the whole map as the session's viewer sees it.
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
    palette: [Vec4; IntentKind::COUNT],
    #[uniform(6)]
    spectator: u32,
    /// The session's player swarm, or `None` when a spectator views every swarm.
    viewer: Option<SwarmId>,
    /// Holder of each held cell by storage index, so that each row of paint
    /// is drawn against its own swarm's ground.
    held: HashMap<usize, SwarmId>,
}

/// Shader bits above the two paint rows: the first row's swarm holds the
/// cell, or (for a spectator) a swarm of the second row does.
const FIRST_HOLDS: u32 = 1 << (2 * IntentKind::COUNT);
const SECOND_HOLDS: u32 = FIRST_HOLDS << 1;

impl ZoneMaterial {
    pub fn new(width: u32, height: u32, buffers: &mut Assets<ShaderStorageBuffer>) -> ZoneMaterial {
        let cells = (width * height) as usize;
        ZoneMaterial {
            zone_map: buffers.add(ShaderStorageBuffer::from(vec![0u32; cells])),
            zone_data: vec![ZonePointData::default(); cells],
            width,
            height,
            palette: IntentKind::ALL.map(|kind| {
                let color = zone_color(kind).to_linear();
                Vec4::new(color.red, color.green, color.blue, color.alpha)
            }),
            spectator: 0,
            viewer: Some(SwarmId::PLAYER),
            held: HashMap::new(),
        }
    }

    /// What the overlay shows at intent-grid `point`, or `None` off the map.
    pub fn shown_at(&self, point: IVec2) -> Option<ZonePointData> {
        self.index(point).map(|index| self.zone_data[index])
    }

    /// Whether the swarm of each row of paint at intent-grid `point` holds
    /// the cell: the first row's (the viewer's, or [`SwarmId::PLAYER`]'s for a
    /// spectator) and, for a spectator only, any other swarm's.
    pub fn rows_held_at(&self, point: IVec2) -> Option<(bool, bool)> {
        let index = self.index(point)?;
        let word = self.held_bits(index);
        Some((word & FIRST_HOLDS != 0, word & SECOND_HOLDS != 0))
    }

    /// The word last uploaded for the shader at intent-grid `point`.
    pub fn uploaded_at(&self, buffers: &Assets<ShaderStorageBuffer>, point: IVec2) -> Option<u32> {
        let index = self.index(point)?;
        let bytes = buffers.get(&self.zone_map)?.data.as_ref()?;
        Some(u32::from_le_bytes(
            bytes.get(index * 4..index * 4 + 4)?.try_into().ok()?,
        ))
    }

    /// Judge paint against `holders`, every Held Cell with its holder.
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
    pub fn rebuild(&mut self, grid: &IntentGrid, viewer: Option<SwarmId>) {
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
        buffers
            .get_mut(&self.zone_map)
            .expect("zone storage buffer handle must remain valid")
            .set_data(packed);
    }

    fn show(&mut self, point: IVec2, cell: &IntentCell) {
        if let Some(index) = self.index(point) {
            self.zone_data[index] = ZonePointData::visible(cell, self.viewer);
        }
    }

    /// Storage index of intent-grid `point`. Storage rows run from the top of the map.
    fn index(&self, point: IVec2) -> Option<usize> {
        let (width, height) = (self.width as i32, self.height as i32);
        let x = point.x + width / 2;
        let y = height - 1 - (point.y + height / 2);
        ((0..width).contains(&x) && (0..height).contains(&y)).then(|| (y * width + x) as usize)
    }
}

/// Intent kinds the overlay draws in one cell, as [`IntentKind::bit`] masks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZonePointData {
    /// Orders of the viewing player's swarm, or of [`SwarmId::PLAYER`] for a spectator.
    pub first: u8,
    /// Orders of every other swarm, which only a spectator sees.
    pub second: u8,
}

impl ZonePointData {
    /// The orders at `cell` that `viewer` sees: a player swarm sees only its own,
    /// while a spectator (`None`) sees every swarm's.
    fn visible(cell: &IntentCell, viewer: Option<SwarmId>) -> Self {
        let Some(player) = viewer else {
            return Self {
                first: cell.owned_mask(SwarmId::PLAYER),
                second: IntentKind::ALL
                    .into_iter()
                    .filter(|&kind| cell.owners(kind).any(|owner| owner != SwarmId::PLAYER))
                    .fold(0, |mask, kind| mask | kind.bit()),
            };
        };
        Self {
            first: cell.owned_mask(player),
            second: 0,
        }
    }

    /// Shader layout: `first` in bits 0..=3 and `second` in bits 4..=7.
    fn packed(self) -> u32 {
        u32::from(self.first) | u32::from(self.second) << IntentKind::COUNT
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerIntentAction {
    Paint,
    Erase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PlayerIntentError {
    #[error("the match is already complete")]
    MatchFinished,
    #[error("this session is spectator-only; swarms control their own intent")]
    SpectatorOnly,
    #[error("intent cell is outside the map")]
    OutOfBounds,
    #[error("intent cell is outside the swarm-reachable map")]
    Unreachable,
}

/// Apply one player-owned intent edit from mouse or agent input.
/// Other swarms' orders remain unchanged.
pub fn apply_player_intent(
    intent_grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    outcome: MatchOutcome,
    rules: SessionRules,
    cell: IVec2,
    kind: IntentKind,
    action: PlayerIntentAction,
) -> Result<bool, PlayerIntentError> {
    let owner = rules.player_swarm.ok_or(PlayerIntentError::SpectatorOnly)?;
    if outcome != MatchOutcome::InProgress {
        return Err(PlayerIntentError::MatchFinished);
    }
    apply_reachable_intent(
        intent_grid,
        reachability,
        owner,
        cell,
        kind,
        match action {
            PlayerIntentAction::Paint => IntentWriteAction::Paint,
            PlayerIntentAction::Erase => IntentWriteAction::Erase,
        },
    )
    .map_err(|error| match error {
        IntentWriteError::OutOfBounds => PlayerIntentError::OutOfBounds,
        IntentWriteError::Unreachable => PlayerIntentError::Unreachable,
    })
}

/// Drains render-dirty cells from [`IntentGrid`] and mirrors what the session's
/// viewer sees of them, with whether each row's swarm holds the cell, into the
/// [`ZoneMaterial`] GPU buffer, rebuilding every cell when the viewer changes. Projection dirty state remains available to
/// simulation consumers.
pub fn mirror_intent_to_zone_material_system(
    mut zone_mats: ResMut<Assets<ZoneMaterial>>,
    mut buffers: ResMut<Assets<ShaderStorageBuffer>>,
    zone_handle: Query<&ZoneMaterialHandleComponent>,
    mut intent_grid: ResMut<IntentGrid>,
    rules: Res<SessionRules>,
    held_ground: Option<Res<HeldGround>>,
) {
    let Ok(handle) = zone_handle.single() else {
        return;
    };
    let dirty = intent_grid.drain_render_dirty();
    let viewer = rules.player_swarm;
    let viewer_changed = zone_mats
        .get(&handle.handle)
        .is_some_and(|material| material.viewer != viewer);
    let held_ground = held_ground.filter(|ground| ground.is_changed());
    if dirty.is_empty() && !viewer_changed && held_ground.is_none() {
        return;
    }
    let material = zone_mats
        .get_mut(&handle.handle)
        .expect("Zone material handle must be valid");
    let held_changed = held_ground.is_some_and(|ground| {
        material.show_held(ground.cells().map(|(cell, held)| (cell, held.holder)))
    });
    if dirty.is_empty() && !viewer_changed && !held_changed {
        return;
    }
    if viewer_changed {
        material.rebuild(&intent_grid, viewer);
    } else {
        for point in dirty {
            let cell = intent_grid
                .cell(point)
                .expect("dirty point must be in-bounds");
            material.show(point, cell);
        }
    }
    material.upload(&mut buffers);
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

    fn reachability(grid: &IntentGrid) -> SwarmReachabilityMap {
        SwarmReachabilityMap::new(grid, [], [(SwarmId::PLAYER, Vec2::ZERO)]).unwrap()
    }

    const ENEMY: SwarmId = SwarmId(9);
    const SHARED: IVec2 = IVec2::new(1, -1);
    const ENEMY_ONLY: IVec2 = IVec2::new(-2, 1);

    /// Both swarms paint Defend in `SHARED`, where the player also paints Gather
    /// and the enemy Build; only the enemy paints Corridor in `ENEMY_ONLY`.
    fn contested_grid() -> IntentGrid {
        let mut grid = IntentGrid::new(5, 5);
        grid.paint(SHARED, IntentKind::Gather, SwarmId::PLAYER);
        grid.paint(SHARED, IntentKind::Defend, SwarmId::PLAYER);
        grid.paint(SHARED, IntentKind::Build, ENEMY);
        grid.paint(SHARED, IntentKind::Defend, ENEMY);
        grid.paint(ENEMY_ONLY, IntentKind::Corridor, ENEMY);
        grid
    }

    fn rows(first: &[IntentKind], second: &[IntentKind]) -> ZonePointData {
        let mask = |kinds: &[IntentKind]| kinds.iter().fold(0, |mask, kind| mask | kind.bit());
        ZonePointData {
            first: mask(first),
            second: mask(second),
        }
    }

    #[test]
    fn players_see_only_their_own_orders_while_spectators_see_every_swarm() {
        let grid = contested_grid();
        let shared = grid.cell(SHARED).unwrap();
        let enemy_only = grid.cell(ENEMY_ONLY).unwrap();

        assert_eq!(
            ZonePointData::visible(shared, Some(SwarmId::PLAYER)),
            rows(&[IntentKind::Gather, IntentKind::Defend], &[])
        );
        assert_eq!(
            ZonePointData::visible(enemy_only, Some(SwarmId::PLAYER)),
            ZonePointData::default()
        );
        assert_eq!(
            ZonePointData::visible(shared, Some(ENEMY)),
            rows(&[IntentKind::Build, IntentKind::Defend], &[])
        );
        assert_eq!(
            ZonePointData::visible(shared, None),
            rows(
                &[IntentKind::Gather, IntentKind::Defend],
                &[IntentKind::Build, IntentKind::Defend]
            )
        );
        assert_eq!(
            ZonePointData::visible(enemy_only, None),
            rows(&[], &[IntentKind::Corridor])
        );
    }

    #[test]
    fn rebuilding_for_a_new_viewer_replaces_every_cell() {
        let grid = contested_grid();
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let mut material = ZoneMaterial::new(5, 5, &mut buffers);

        material.rebuild(&grid, None);
        assert_eq!(
            material.shown_at(ENEMY_ONLY),
            Some(rows(&[], &[IntentKind::Corridor]))
        );

        material.rebuild(&grid, Some(SwarmId::PLAYER));
        assert_eq!(
            material.shown_at(SHARED),
            Some(rows(&[IntentKind::Gather, IntentKind::Defend], &[]))
        );
        assert_eq!(
            material.shown_at(ENEMY_ONLY),
            Some(ZonePointData::default())
        );
    }

    /// What the overlay shows at `cell`: the visible paint of each row and
    /// whether each row's swarm holds the cell.
    fn shader_constant(name: &str) -> u32 {
        let prefix = format!("const {name}: u32 = ");
        include_str!("../../assets/shaders/zone_shader.wgsl")
            .lines()
            .find_map(|line| line.strip_prefix(&prefix)?.strip_suffix("u;")?.parse().ok())
            .unwrap_or_else(|| panic!("the zone shader defines {name}"))
    }

    /// What the zone shader reads at `cell` once uploaded: the kinds of each
    /// row and whether each row's swarm holds the cell, decoded with the
    /// shader's own constants.
    fn shown(
        material: &ZoneMaterial,
        buffers: &Assets<ShaderStorageBuffer>,
        cell: IVec2,
    ) -> (ZonePointData, (bool, bool)) {
        let word = material.uploaded_at(buffers, cell).unwrap();
        let kinds = shader_constant("KINDS");
        let shown = (
            ZonePointData {
                first: (word & kinds) as u8,
                second: (word >> shader_constant("SECOND_SHIFT") & kinds) as u8,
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
    fn paint_is_judged_against_its_own_swarms_ground_and_a_player_sees_nothing_of_the_enemy() {
        // From west to east: the player's held claim, pending claim, active
        // and inactive Gather, active and inactive Build; the enemy holds the
        // cells of the player's inactive Gather and Build.
        let held_claim = IVec2::new(-2, 0);
        let pending_claim = IVec2::new(-1, 0);
        let active_gather = IVec2::new(0, 0);
        let inactive_gather = IVec2::new(1, 0);
        let active_build = IVec2::new(2, 0);
        let inactive_build = IVec2::new(-2, 1);
        let mut grid = IntentGrid::new(6, 6);
        for (cell, kind) in [
            (held_claim, IntentKind::Defend),
            (pending_claim, IntentKind::Defend),
            (active_gather, IntentKind::Gather),
            (inactive_gather, IntentKind::Gather),
            (active_build, IntentKind::Build),
            (inactive_build, IntentKind::Build),
        ] {
            grid.paint(cell, kind, SwarmId::PLAYER);
        }
        grid.paint(inactive_gather, IntentKind::Defend, ENEMY);
        grid.paint(pending_claim, IntentKind::Build, ENEMY);
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let mut material = ZoneMaterial::new(6, 6, &mut buffers);
        material.show_held([
            (held_claim, SwarmId::PLAYER),
            (active_gather, SwarmId::PLAYER),
            (active_build, SwarmId::PLAYER),
            (inactive_gather, ENEMY),
            (inactive_build, ENEMY),
        ]);
        let only = |kind: IntentKind| rows(&[kind], &[]);

        material.rebuild(&grid, Some(SwarmId::PLAYER));
        material.upload(&mut buffers);
        assert_eq!(
            shown(&material, &buffers, held_claim),
            (only(IntentKind::Defend), (true, false))
        );
        assert_eq!(
            shown(&material, &buffers, pending_claim),
            (only(IntentKind::Defend), (false, false))
        );
        assert_eq!(
            shown(&material, &buffers, active_gather),
            (only(IntentKind::Gather), (true, false))
        );
        assert_eq!(
            shown(&material, &buffers, inactive_gather),
            (only(IntentKind::Gather), (false, false)),
            "the enemy's claim and its holding of the cell stay out of the player's view"
        );
        assert_eq!(
            shown(&material, &buffers, active_build),
            (only(IntentKind::Build), (true, false))
        );
        assert_eq!(
            shown(&material, &buffers, inactive_build),
            (only(IntentKind::Build), (false, false))
        );

        material.rebuild(&grid, None);
        material.upload(&mut buffers);
        assert_eq!(
            shown(&material, &buffers, inactive_gather),
            (
                rows(&[IntentKind::Gather], &[IntentKind::Defend]),
                (false, true)
            ),
            "a spectator sees the enemy's held claim over the player's inactive Gather"
        );
        assert_eq!(
            shown(&material, &buffers, pending_claim),
            (
                rows(&[IntentKind::Defend], &[IntentKind::Build]),
                (false, false)
            )
        );
        assert_eq!(
            shown(&material, &buffers, held_claim),
            (only(IntentKind::Defend), (true, false))
        );
    }

    #[test]
    fn player_actions_add_and_erase_only_player_intent_on_enemy_paint() {
        for kind in IntentKind::ALL {
            let mut grid = IntentGrid::new(5, 5);
            let reachability = reachability(&grid);
            let cell = IVec2::new(1, -1);
            let opponent = SwarmId(9);
            grid.paint(cell, kind, opponent);
            assert_eq!(
                apply_player_intent(
                    &mut grid,
                    &reachability,
                    MatchOutcome::InProgress,
                    SessionRules::default(),
                    cell,
                    kind,
                    PlayerIntentAction::Erase
                ),
                Ok(false)
            );
            assert_eq!(
                apply_player_intent(
                    &mut grid,
                    &reachability,
                    MatchOutcome::InProgress,
                    SessionRules::default(),
                    cell,
                    kind,
                    PlayerIntentAction::Paint
                ),
                Ok(true)
            );
            assert!(grid.cell(cell).unwrap().has_owned(kind, SwarmId::PLAYER));
            assert!(grid.cell(cell).unwrap().has_owned(kind, opponent));
            assert_eq!(
                apply_player_intent(
                    &mut grid,
                    &reachability,
                    MatchOutcome::InProgress,
                    SessionRules::default(),
                    cell,
                    kind,
                    PlayerIntentAction::Paint
                ),
                Ok(false)
            );
            assert_eq!(
                apply_player_intent(
                    &mut grid,
                    &reachability,
                    MatchOutcome::InProgress,
                    SessionRules::default(),
                    cell,
                    kind,
                    PlayerIntentAction::Erase
                ),
                Ok(true)
            );
            assert!(!grid.cell(cell).unwrap().has_owned(kind, SwarmId::PLAYER));
            assert!(grid.cell(cell).unwrap().has_owned(kind, opponent));
        }
    }

    #[test]
    fn player_paint_skips_an_unreachable_cell() {
        let mut grid = IntentGrid::new(8, 8);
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
            apply_player_intent(
                &mut grid,
                &reachability,
                MatchOutcome::InProgress,
                SessionRules::default(),
                IVec2::new(1, 0),
                IntentKind::Defend,
                PlayerIntentAction::Paint,
            ),
            Err(PlayerIntentError::Unreachable)
        );
        assert!(grid.iter_active_cells().next().is_none());
    }

    #[test]
    fn zone_material_uses_alpha_blending_so_empty_pixels_show_background() {
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let material = ZoneMaterial::new(2, 2, &mut buffers);

        assert_eq!(material.alpha_mode(), AlphaMode2d::Blend);
    }

    #[test]
    fn centered_intent_points_map_to_gpu_buffer_indices() {
        let mut buffers = Assets::<ShaderStorageBuffer>::default();
        let material = ZoneMaterial::new(crate::MAP_WIDTH, crate::MAP_HEIGHT, &mut buffers);

        assert_eq!(material.index(IVec2::new(-500, -500)), Some(999 * 1000));
        assert_eq!(material.index(IVec2::new(499, 499)), Some(999));
        assert_eq!(material.index(IVec2::new(500, 0)), None);
    }
}
