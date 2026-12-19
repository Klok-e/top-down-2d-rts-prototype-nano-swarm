//! Source Stockpile placement algorithm (issue #24).
//!
//! Pure helpers (ring, jitter, containment, overlap, score) plus
//! [`find_source_stockpile_placement`] which runs the full
//! pipeline. The helpers have no `Res`/`Query` access, so the
//! algorithm is trivially unit-testable and the demand-system
//! behaviour tests can focus on the integration with the rest
//! of the simulation.
//!
//! ## Why pure
//!
//! The "stable across ticks" contract comes for free from
//! being a pure function of the deposit, the grid, and the
//! obstacle set: the same inputs always produce the same
//! answer, so a follow-up planning pass for the same deposit
//! lands at the same position. The "deterministic jitter"
//! contract is pinned by a `splitmix64`-based hash of
//! `(angle_index, deposit_cell)`; the seed is a function of
//! the deposit's cell, not the tick counter, so jitter is
//! stable across ticks too.

use bevy::prelude::*;

use crate::nanobot::gather::world_to_cell;
use crate::navigation::{CELL_WIDTH, Obstacle, align_structure};

/// SplitMix64 mix constant. Used both as the initial increment
/// and as the multiplier in [`mix_hash`].
const SPLITMIX64_MIX: u64 = 0x9E37_79B9_7F4A_7C15;

/// Distance from a Resource Deposit's center where its Source
/// Stockpile candidates are generated: far enough that a
/// candidate jittered toward the deposit still keeps
/// [`SOURCE_STOCKPILE_PADDING`] from the bodies on its Work
/// Positions. Snapping to a cell can move a candidate closer,
/// and the obstacle check then rejects it.
pub const fn source_stockpile_ring_radius(deposit_radius: f32) -> f32 {
    crate::nanobot::deposit_work_ring_radius(deposit_radius)
        + SOURCE_STOCKPILE_FOOTPRINT_RADIUS
        + SOURCE_STOCKPILE_PADDING
        + 2.0 * SOURCE_STOCKPILE_JITTER_AMPLITUDE
}

/// Number of candidates generated on the placement ring.
/// Eight gives a candidate every 45 degrees, which is dense
/// enough that the haul-direction bias has a real choice
/// while keeping the per-deposit filter pass O(count).
pub const SOURCE_STOCKPILE_PLACEMENT_COUNT: usize = 8;

/// Maximum absolute offset (world units) added to a
/// candidate's ring position by the deterministic jitter,
/// so that successive planning passes do not collapse to the
/// same point.
pub const SOURCE_STOCKPILE_JITTER_AMPLITUDE: f32 = 16.0;

/// Extra space required between Source Stockpile footprints
/// beyond the sum of half-footprints. Models the "keep a
/// little space from deposits and other structures" user
/// story from the PRD: the swarm's support structures
/// should not pile on top of each other.
pub const SOURCE_STOCKPILE_PADDING: f32 = 16.0;

/// Half width of an automatically placed one-cell Source Stockpile.
pub const SOURCE_STOCKPILE_FOOTPRINT_RADIUS: f32 = CELL_WIDTH / 2.0;

/// Half width of an unscaled support sprite. Physical dimensions include its transform.
pub const BUILDING_FOOTPRINT_RADIUS: f32 = crate::navigation::STRUCTURE_SPRITE_SIZE / 2.0;

/// Shared padding gap between support structure footprints and
/// between support structures and Resource Deposits.
pub const BUILDING_FOOTPRINT_PADDING: f32 = 16.0;

/// Maximum in-cell offset used when searching for a valid one-cell
/// Build-Zone placement. `ZONE_BLOCK_SIZE / 2 - radius - padding`
/// keeps candidates inside the painted cell with room for gap.
pub const BUILD_ZONE_PLACEMENT_MAX_OFFSET: f32 = build_zone_placement_max_offset(CELL_WIDTH / 2.0);

const fn build_zone_placement_max_offset(half_extent: f32) -> f32 {
    crate::ZONE_BLOCK_SIZE / 2.0 - half_extent - BUILDING_FOOTPRINT_PADDING
}

const BUILD_ZONE_RANDOM_CANDIDATES_PER_CELL: u32 = 16;

/// Generate `count` evenly spaced angles in radians around
/// the full circle. The first angle is 0 (east). The list
/// is empty when `count == 0`. Exposed for tests that want
/// to enumerate the same ring the algorithm uses.
pub fn placement_angles(count: usize) -> Vec<f32> {
    if count == 0 {
        return Vec::new();
    }
    let step = std::f32::consts::TAU / count as f32;
    (0..count).map(|i| i as f32 * step).collect()
}

/// World position of a candidate on the placement ring at
/// `angle` (radians) around `deposit_pos`. The first
/// candidate (`angle = 0`) is east of the deposit.
pub fn ring_position(deposit_pos: Vec2, radius: f32, angle: f32) -> Vec2 {
    deposit_pos + Vec2::new(angle.cos() * radius, angle.sin() * radius)
}

/// Deterministic jitter offset for a candidate at
/// `angle_index` (0..count) around a deposit whose world
/// position falls in `deposit_cell`. The same
/// `(angle_index, deposit_cell)` pair always produces the
/// same offset, so repeated planning passes for the same
/// deposit are stable across ticks. The hash is a pure
/// function of the inputs; it does not consult any tick
/// counter, global state, or random source.
///
/// `amplitude` is the maximum absolute value of the offset
/// on either axis. The returned vector has both components
/// in `[-amplitude, +amplitude]`. A non-positive `amplitude`
/// collapses to a zero offset (still deterministic).
pub fn deterministic_jitter(angle_index: u32, deposit_cell: IVec2, amplitude: f32) -> Vec2 {
    if amplitude <= 0.0 {
        return Vec2::ZERO;
    }
    let seed = mix_hash(angle_index, deposit_cell);
    let h1 = splitmix64(seed);
    let h2 = splitmix64(seed.wrapping_add(SPLITMIX64_MIX));
    // Map the high 24 bits of the hash to `[-1, +1]` -- the
    // f32 mantissa width, which is enough for the small world
    // distances we work with and gives stable rounding.
    let dx = map_to_unit(h1) * 2.0 - 1.0;
    let dy = map_to_unit(h2) * 2.0 - 1.0;
    Vec2::new(dx * amplitude, dy * amplitude)
}

/// Mix `angle_index` and `deposit_cell` into a 64-bit seed
/// for the hash. The cell bits are stored in the high
/// 32 bits; the angle index is mixed through a multiplier
/// so adjacent angle indices still spread the seeds.
fn mix_hash(angle_index: u32, deposit_cell: IVec2) -> u64 {
    let cell_bits = ((deposit_cell.x as i64 as u64) << 32) | (deposit_cell.y as i64 as u64);
    cell_bits ^ (angle_index as u64).wrapping_mul(SPLITMIX64_MIX)
}

/// SplitMix64 hash step. Fast, well-distributed, and pure
/// (no global state, no platform-dependent behavior). Used
/// in Bevy's own deterministic scheduling code, so the
/// project is already familiar with the family.
fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(SPLITMIX64_MIX);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Map a `u64` hash to `[0, 1)` using the top 24 bits (the
/// precision range of an `f32` mantissa). The high bits are
/// the most-mixed output of `splitmix64`, so the result has
/// a uniform distribution in the unit interval.
fn map_to_unit(x: u64) -> f32 {
    let top = (x >> 40) as u32;
    (top as f32) / ((1u32 << 24) as f32)
}

/// True when `pos` is inside one of the `gather_cells`. The
/// "inside" test is "the cell that contains `pos` is one of
/// the cells in the list". Pure grid membership, so a
/// candidate at the cell boundary counts as inside whichever
/// cell the cell-conversion function assigns it to.
pub fn is_inside_gather_zone(pos: Vec2, gather_cells: &[IVec2]) -> bool {
    let cell = world_to_cell(pos);
    gather_cells.contains(&cell)
}

/// A structure or plan as an obstacle to placing another structure. A
/// Filament lies flat under traffic, so another footprint may share its
/// edges: the planners' padding is taken off its footprint in advance.
pub(crate) fn placement_obstacle(transform: &Transform, filament: bool) -> Obstacle {
    const _: () = assert!(BUILDING_FOOTPRINT_PADDING == SOURCE_STOCKPILE_PADDING);
    match Obstacle::structure(transform) {
        Obstacle::Rectangle { center, half } if filament => Obstacle::Rectangle {
            center,
            half: (half - Vec2::splat(BUILDING_FOOTPRINT_PADDING)).max(Vec2::ZERO),
        },
        obstacle => obstacle,
    }
}

/// Whether `plan` is a planned Filament.
pub(crate) fn plans_filament(plan: Option<&super::PlannedStructure>) -> bool {
    plan.is_some_and(|plan| plan.kind == super::PlannedKind::Filament)
}

/// True when the candidate rectangle intersects an obstacle or its padding.
pub fn overlaps_any_obstacle(
    pos: Vec2,
    self_radius: f32,
    padding: f32,
    obstacles: &[Obstacle],
) -> bool {
    obstacles
        .iter()
        .any(|obstacle| obstacle.overlaps_rectangle(pos, Vec2::splat(self_radius), padding))
}

/// One-cell alignment puts the center on a cell center, which also aligns every
/// odd-cell footprint; an even-cell kind would need its own snapping.
fn snap_candidate(pos: Vec2) -> Vec2 {
    align_structure(Transform::from_translation(pos.extend(0.0)))
        .translation
        .truncate()
}

/// Claim cells intersecting the interior of a rectangular footprint.
pub fn footprint_claim_cells(center: Vec2, half: Vec2) -> impl Iterator<Item = IVec2> {
    let min = world_to_cell(center - half);
    let max = world_to_cell(center + half - Vec2::splat(0.001));
    (min.x..=max.x).flat_map(move |x| (min.y..=max.y).map(move |y| IVec2::new(x, y)))
}

fn footprint_inside_zone(pos: Vec2, half_extent: f32, cells: &[IVec2]) -> bool {
    footprint_covered_by(pos, Vec2::splat(half_extent), |cell| cells.contains(&cell))
}

pub(super) fn footprint_covered_by(
    center: Vec2,
    half: Vec2,
    covers: impl FnMut(IVec2) -> bool,
) -> bool {
    footprint_claim_cells(center, half).all(covers)
}

/// Score a candidate for the haul-direction bias. The
/// score is the dot product of the unit vector from the
/// deposit to the candidate with the unit haul direction.
/// Range: `[-1, +1]`. A score of `+1` means the candidate
/// is exactly along the haul direction; `-1` means exactly
/// opposite. When `haul_dir` is the zero vector (no
/// expected haul destination) the score is `0` for every
/// candidate, leaving the choice to the tie-breaker.
pub fn haul_direction_score(candidate_pos: Vec2, deposit_pos: Vec2, haul_dir: Vec2) -> f32 {
    let offset = candidate_pos - deposit_pos;
    let offset_len = offset.length();
    if offset_len < f32::EPSILON {
        return 0.0;
    }
    let haul_len = haul_dir.length();
    if haul_len < f32::EPSILON {
        return 0.0;
    }
    let offset_unit = offset / offset_len;
    let haul_unit = haul_dir / haul_len;
    offset_unit.dot(haul_unit)
}

/// Run the Source Stockpile placement algorithm. Returns
/// the best valid candidate's position, or `None` when
/// every candidate is rejected by the zone-containment or
/// overlap filters. Pure function: same inputs always
/// produce the same answer, so the chosen position is
/// stable across ticks.
///
/// `obstacles` is the union of existing and planned Source
/// Stockpile centers (with their half-footprints) plus any
/// in-tick "newly planned" positions the demand system
/// tracks locally. `haul_direction` is the unit vector
/// toward the expected haul destination (e.g. a Build
/// Zone or the swarm origin); a zero vector means "no
/// bias" and the choice falls back to the lowest
/// `angle_index`.
///
/// On a tie in the haul-direction score, the lower
/// `angle_index` wins. The tie-breaker is deterministic
/// and stable, so two calls with the same inputs pick the
/// same candidate.
#[allow(clippy::too_many_arguments)]
pub fn find_source_stockpile_placement(
    deposit_pos: Vec2,
    gather_cells: &[IVec2],
    obstacles: &[Obstacle],
    haul_direction: Vec2,
    ring_radius: f32,
    ring_count: usize,
    jitter_amplitude: f32,
    footprint_radius: f32,
    padding: f32,
) -> Option<Vec2> {
    find_source_stockpile_placement_accepting(
        deposit_pos,
        gather_cells,
        obstacles,
        haul_direction,
        ring_radius,
        ring_count,
        jitter_amplitude,
        footprint_radius,
        padding,
        |_| true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn find_source_stockpile_placement_accepting(
    deposit_pos: Vec2,
    gather_cells: &[IVec2],
    obstacles: &[Obstacle],
    haul_direction: Vec2,
    ring_radius: f32,
    ring_count: usize,
    jitter_amplitude: f32,
    footprint_radius: f32,
    padding: f32,
    mut accepts: impl FnMut(Vec2) -> bool,
) -> Option<Vec2> {
    if ring_count == 0 {
        return None;
    }
    let deposit_cell = world_to_cell(deposit_pos);
    let step = std::f32::consts::TAU / ring_count as f32;
    let mut candidates = Vec::new();
    for angle_index in 0..ring_count as u32 {
        let angle = angle_index as f32 * step;
        let base = ring_position(deposit_pos, ring_radius, angle);
        let jitter = deterministic_jitter(angle_index, deposit_cell, jitter_amplitude);
        let pos = snap_candidate(base + jitter);
        if !footprint_inside_zone(pos, CELL_WIDTH / 2.0, gather_cells) {
            continue;
        }
        if overlaps_any_obstacle(
            pos,
            footprint_radius.max(CELL_WIDTH / 2.0),
            padding,
            obstacles,
        ) {
            continue;
        }
        let score = haul_direction_score(pos, deposit_pos, haul_direction);
        candidates.push((score, angle_index, pos));
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates
        .into_iter()
        .map(|(_, _, position)| position)
        .find(|position| accepts(*position))
}

fn seeded_build_zone_candidates(
    build_cells: &[IVec2],
    half_extent: f32,
    kind_seed: u32,
) -> Vec<(u64, IVec2, Vec2)> {
    let max_offset = build_zone_placement_max_offset(half_extent);
    let mut candidates =
        Vec::with_capacity(build_cells.len() * BUILD_ZONE_RANDOM_CANDIDATES_PER_CELL as usize);
    for &cell in build_cells {
        let center = crate::ai::get_world_from_zone(cell);
        for candidate_index in 0..BUILD_ZONE_RANDOM_CANDIDATES_PER_CELL {
            let index = kind_seed
                .wrapping_mul(0x9E37_79B9)
                .wrapping_add(candidate_index);
            let seed = mix_hash(index, cell);
            let x = map_to_unit(splitmix64(seed)) * 2.0 - 1.0;
            let y = map_to_unit(splitmix64(seed.wrapping_add(SPLITMIX64_MIX))) * 2.0 - 1.0;
            let priority = splitmix64(seed ^ 0xD1B5_4A32_D192_ED03);
            let offset = Vec2::new(x, y) * max_offset;
            candidates.push((priority, cell, snap_candidate(center + offset)));
        }
    }
    candidates.sort_unstable_by_key(|(priority, cell, pos)| {
        (*priority, cell.x, cell.y, pos.x.to_bits(), pos.y.to_bits())
    });
    candidates
}

fn find_dense_build_zone_placement(
    build_cells: &[IVec2],
    obstacles: &[Obstacle],
    half_extent: f32,
    kind_seed: u32,
    accepts: &mut impl FnMut(Vec2) -> Option<bool>,
) -> Option<(IVec2, Vec2)> {
    let side = dense_build_zone_side();
    let candidate_count = side * side;
    let mut cells = build_cells.to_vec();
    cells.sort_unstable_by_key(|cell| {
        (
            splitmix64(mix_hash(kind_seed ^ 0xA511_E9B3, *cell)),
            cell.x,
            cell.y,
        )
    });
    for cell in cells {
        let center = crate::ai::get_world_from_zone(cell);
        let start = (splitmix64(mix_hash(kind_seed, cell)) % candidate_count as u64) as u32;
        for step in 0..candidate_count {
            // The prime stride is coprime with the in-cell lattice size.
            let index = (start + step * 353) % candidate_count;
            let pos = dense_build_zone_position(center, side, index);
            if world_to_cell(pos) != cell {
                continue;
            }
            if footprint_inside_zone(pos, half_extent, build_cells)
                && !overlaps_any_obstacle(pos, half_extent, BUILDING_FOOTPRINT_PADDING, obstacles)
                && accepts(pos)?
            {
                return Some((cell, pos));
            }
        }
    }
    None
}

fn dense_build_zone_side() -> u32 {
    (crate::ZONE_BLOCK_SIZE / CELL_WIDTH).ceil() as u32
}

fn dense_build_zone_position(center: Vec2, side: u32, index: u32) -> Vec2 {
    let cell_min = center - Vec2::splat(crate::ZONE_BLOCK_SIZE / 2.0);
    let first = ((cell_min - Vec2::splat(CELL_WIDTH / 2.0)) / CELL_WIDTH).ceil() * CELL_WIDTH
        + Vec2::splat(CELL_WIDTH / 2.0);
    first + Vec2::new((index % side) as f32, (index / side) as f32) * CELL_WIDTH
}

/// Pick a stable, non-overlapping support-structure placement inside one of
/// `build_cells` for a square footprint of `half_extent`. Seeded candidates
/// are ranked across the whole eligible region, so no cell or cell center
/// receives special priority. A dense, deterministic fallback finds tight
/// remaining spaces that random sampling can miss.
pub fn find_build_zone_placement(
    build_cells: &[IVec2],
    obstacles: &[Obstacle],
    half_extent: f32,
    kind_seed: u32,
) -> Option<(IVec2, Vec2)> {
    find_build_zone_placement_accepting(build_cells, obstacles, half_extent, kind_seed, |_| true)
}

/// Search every placement candidate until its access policy accepts a site.
pub fn find_build_zone_placement_accepting(
    build_cells: &[IVec2],
    obstacles: &[Obstacle],
    half_extent: f32,
    kind_seed: u32,
    mut accepts: impl FnMut(Vec2) -> bool,
) -> Option<(IVec2, Vec2)> {
    find_build_zone_placement_until(build_cells, obstacles, half_extent, kind_seed, |pos| {
        Some(accepts(pos))
    })
}

/// Stop at the first pending site so an unresolved candidate keeps its priority.
pub(crate) fn find_build_zone_placement_until(
    build_cells: &[IVec2],
    obstacles: &[Obstacle],
    half_extent: f32,
    kind_seed: u32,
    mut accepts: impl FnMut(Vec2) -> Option<bool>,
) -> Option<(IVec2, Vec2)> {
    for (_, cell, pos) in seeded_build_zone_candidates(build_cells, half_extent, kind_seed) {
        if footprint_inside_zone(pos, half_extent, build_cells)
            && !overlaps_any_obstacle(pos, half_extent, BUILDING_FOOTPRINT_PADDING, obstacles)
            && accepts(pos)?
        {
            return Some((cell, pos));
        }
    }
    find_dense_build_zone_placement(build_cells, obstacles, half_extent, kind_seed, &mut accepts)
}

/// Visit the footprint-valid sites for a structure of `half_extent` inside
/// `build_cells` nearest `origin` first, on the dense lattice of one cell's
/// width, ties by lower row and then lower column, and return the first one
/// `accepts` takes. `accepts` answers `None` to end the search without a site.
pub(crate) fn find_nearest_build_zone_placement_until(
    build_cells: &[IVec2],
    obstacles: &[Obstacle],
    half_extent: f32,
    origin: Vec2,
    mut accepts: impl FnMut(Vec2) -> Option<bool>,
) -> Option<(IVec2, Vec2)> {
    let side = dense_build_zone_side();
    let mut sites = Vec::with_capacity(build_cells.len() * (side * side) as usize);
    for &cell in build_cells {
        let center = crate::ai::get_world_from_zone(cell);
        for index in 0..side * side {
            let pos = dense_build_zone_position(center, side, index);
            if world_to_cell(pos) == cell {
                sites.push((origin.distance_squared(pos), cell, pos));
            }
        }
    }
    sites.sort_unstable_by(|(a, cell_a, pos_a), (b, cell_b, pos_b)| {
        a.total_cmp(b)
            .then_with(|| (cell_a.y, cell_a.x).cmp(&(cell_b.y, cell_b.x)))
            .then_with(|| pos_a.y.total_cmp(&pos_b.y))
            .then_with(|| pos_a.x.total_cmp(&pos_b.x))
    });
    for (_, cell, pos) in sites {
        if footprint_inside_zone(pos, half_extent, build_cells)
            && !overlaps_any_obstacle(pos, half_extent, BUILDING_FOOTPRINT_PADDING, obstacles)
            && accepts(pos)?
        {
            return Some((cell, pos));
        }
    }
    None
}

/// Footprint-valid sites for a one-cell support structure inside a set of
/// claim cells, such as a facility's Build cells for its Sink. It depends only on the cells and obstacles it was
/// built from, so callers may keep it until either differs by value.
pub struct SiteLattice {
    cells: Vec<IVec2>,
    obstacles: Vec<Obstacle>,
    sites: Vec<(IVec2, Vec2)>,
}

impl SiteLattice {
    /// `cells` must be sorted by `(x, y)`.
    pub fn build(cells: &[IVec2], obstacles: &[Obstacle]) -> Self {
        let side = dense_build_zone_side();
        let candidate_count = side * side;
        let mut sites = Vec::new();
        for &cell in cells {
            let center = crate::ai::get_world_from_zone(cell);
            // Sites lie in the cell, so only obstacles whose padded box meets it count.
            let reach = Vec2::splat(
                (crate::ZONE_BLOCK_SIZE + CELL_WIDTH) / 2.0 + BUILDING_FOOTPRINT_PADDING + 1.0,
            );
            let obstacles = obstacles
                .iter()
                .copied()
                .filter(|obstacle| {
                    let (other, half) = obstacle.bounds();
                    (other - center).abs().cmple(reach + half).all()
                })
                .collect::<Vec<_>>();
            for index in 0..candidate_count {
                let pos = dense_build_zone_position(center, side, index);
                if world_to_cell(pos) == cell
                    && footprint_inside_zone(pos, CELL_WIDTH / 2.0, cells)
                    && !overlaps_any_obstacle(
                        pos,
                        CELL_WIDTH / 2.0,
                        BUILDING_FOOTPRINT_PADDING,
                        &obstacles,
                    )
                {
                    sites.push((cell, pos));
                }
            }
        }
        Self {
            cells: cells.to_vec(),
            obstacles: obstacles.to_vec(),
            sites,
        }
    }

    pub fn is_for(&self, cells: &[IVec2], obstacles: &[Obstacle]) -> bool {
        self.cells == cells && self.obstacles == obstacles
    }

    /// Visit sites nearest-first and return the first one `accepts` takes.
    pub fn find_nearest_accepting(
        &self,
        origin: Vec2,
        mut accepts: impl FnMut(Vec2) -> bool,
    ) -> Option<(IVec2, Vec2)> {
        self.find_nearest(origin, |position| Some(accepts(position)))
    }

    /// Like [`Self::find_nearest_accepting`], but `accepts` may answer `None` to
    /// end the search without a site.
    pub fn find_nearest(
        &self,
        origin: Vec2,
        mut accepts: impl FnMut(Vec2) -> Option<bool>,
    ) -> Option<(IVec2, Vec2)> {
        for (cell, position) in self.nearest_sites(origin) {
            if accepts(position)? {
                return Some((cell, position));
            }
        }
        None
    }

    fn nearest_sites(&self, origin: Vec2) -> impl Iterator<Item = (IVec2, Vec2)> {
        let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<SiteOrder>> = self
            .sites
            .iter()
            .map(|&(cell, pos)| {
                std::cmp::Reverse(SiteOrder {
                    distance: origin.distance_squared(pos),
                    cell,
                    pos,
                })
            })
            .collect();
        std::iter::from_fn(move || heap.pop().map(|site| (site.0.cell, site.0.pos)))
    }
}

struct SiteOrder {
    distance: f32,
    cell: IVec2,
    pos: Vec2,
}

impl Ord for SiteOrder {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.distance
            .total_cmp(&other.distance)
            .then_with(|| self.cell.x.cmp(&other.cell.x))
            .then_with(|| self.cell.y.cmp(&other.cell.y))
            .then_with(|| self.pos.x.total_cmp(&other.pos.x))
            .then_with(|| self.pos.y.total_cmp(&other.pos.y))
    }
}
impl PartialOrd for SiteOrder {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for SiteOrder {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for SiteOrder {}

#[cfg(test)]
mod tests {
    //! Pure-helper unit tests. The end-to-end contracts
    //! ("Plan Source Stockpile inside the Gather Zone",
    //! "stable across ticks", "no planning when no valid
    //! candidate exists") are covered by
    //! `tests/behavior/source_stockpile_placement.rs`.

    use approx::assert_abs_diff_eq;

    use super::*;

    const EPS: f32 = 1e-3;
    /// A placement ring for the pure algorithm's tests.
    const RING_RADIUS: f32 = 96.0;

    fn nearest_site(
        cells: &[IVec2],
        obstacles: &[Obstacle],
        origin: Vec2,
    ) -> Option<(IVec2, Vec2)> {
        let mut cells = cells.to_vec();
        cells.sort_unstable_by_key(|cell| (cell.x, cell.y));
        SiteLattice::build(&cells, obstacles).find_nearest_accepting(origin, |_| true)
    }

    #[test]
    fn site_lattice_visits_sites_nearest_first_and_is_reusable() {
        let cells = [IVec2::new(0, 0), IVec2::new(1, 0)];
        let lattice = SiteLattice::build(&cells, &[]);
        let origin = Vec2::new(-500.0, 0.0);
        let mut visited = Vec::new();
        let _ = lattice.find_nearest_accepting(origin, |pos| {
            visited.push(origin.distance_squared(pos));
            visited.len() >= 5
        });
        assert_eq!(visited.len(), 5);
        assert!(visited.windows(2).all(|pair| pair[0] <= pair[1]));
        let first = lattice.find_nearest_accepting(origin, |_| true);
        assert_eq!(first, nearest_site(&cells, &[], origin));
        assert_eq!(lattice.find_nearest_accepting(origin, |_| false), None);
    }

    #[test]
    fn site_lattice_is_stale_when_cells_or_obstacles_differ() {
        let cells = [IVec2::new(0, 0)];
        let obstacle = Obstacle::deposit(Vec2::ZERO, 10.0);
        let lattice = SiteLattice::build(&cells, &[obstacle]);
        assert!(lattice.is_for(&cells, &[obstacle]));
        assert!(!lattice.is_for(&cells, &[]));
        assert!(!lattice.is_for(&[IVec2::new(1, 0)], &[obstacle]));
    }

    #[test]
    fn placement_angles_returns_count_evenly_spaced_angles() {
        let angles = placement_angles(8);
        assert_eq!(angles.len(), 8);
        // First angle is east (0 radians).
        assert!(angles[0].abs() < EPS);
        // Spaced by TAU / count = 45 degrees = pi/4 radians.
        let step = std::f32::consts::TAU / 8.0;
        for (i, angle) in angles.iter().enumerate() {
            let expected = i as f32 * step;
            assert!(
                (angle - expected).abs() < EPS,
                "angle {i} must be {expected}, got {angle}"
            );
        }
        // Last angle is one step short of TAU.
        assert!((angles[angles.len() - 1] - (std::f32::consts::TAU - step)).abs() < EPS);
    }

    #[test]
    fn placement_angles_handles_zero_and_one() {
        assert!(placement_angles(0).is_empty());
        let one = placement_angles(1);
        assert_eq!(one.len(), 1);
        assert!(one[0].abs() < EPS);
    }

    #[test]
    fn ring_position_places_candidate_at_radius_on_the_given_angle() {
        let deposit = Vec2::new(10.0, 20.0);
        // East of the deposit.
        let east = ring_position(deposit, 100.0, 0.0);
        assert!((east - Vec2::new(110.0, 20.0)).length() < EPS);
        // North of the deposit.
        let north = ring_position(deposit, 100.0, std::f32::consts::FRAC_PI_2);
        assert!((north - Vec2::new(10.0, 120.0)).length() < EPS);
        // The candidate is exactly at the configured radius
        // from the deposit.
        assert_abs_diff_eq!((east - deposit).length(), 100.0, epsilon = EPS);
        assert_abs_diff_eq!((north - deposit).length(), 100.0, epsilon = EPS);
    }

    #[test]
    fn deterministic_jitter_is_stable_across_repeated_calls() {
        // Same inputs -> same output. The "stable across
        // ticks" half of the contract is just this
        // property: the function is pure, so repeated
        // calls with the same arguments give the same
        // answer.
        let cell = IVec2::new(3, -2);
        let a1 = deterministic_jitter(2, cell, 16.0);
        let a2 = deterministic_jitter(2, cell, 16.0);
        assert_eq!(a1, a2, "jitter must be a pure function of the inputs");
    }

    #[test]
    fn deterministic_jitter_amplitude_bounds() {
        // The returned offset must be in `[-amplitude, +amplitude]`
        // on both axes for every angle index and cell we might
        // pick. We sweep the space and assert the bound.
        let amplitude = 16.0;
        for cell in [IVec2::new(0, 0), IVec2::new(7, -3), IVec2::new(-12, 5)] {
            for angle_index in 0..32u32 {
                let j = deterministic_jitter(angle_index, cell, amplitude);
                assert!(
                    j.x.abs() <= amplitude + EPS,
                    "jitter.x out of bounds: {} for angle_index={angle_index}, cell={cell:?}",
                    j.x
                );
                assert!(
                    j.y.abs() <= amplitude + EPS,
                    "jitter.y out of bounds: {} for angle_index={angle_index}, cell={cell:?}",
                    j.y
                );
            }
        }
    }

    #[test]
    fn deterministic_jitter_zero_amplitude_means_zero_offset() {
        // A non-positive amplitude collapses to a zero
        // offset. Useful for tests that want the ring
        // positions only.
        let cell = IVec2::new(1, 2);
        for jitter in [
            deterministic_jitter(0, cell, 0.0),
            deterministic_jitter(5, cell, -1.0),
        ] {
            assert_abs_diff_eq!(jitter.x, 0.0, epsilon = EPS);
            assert_abs_diff_eq!(jitter.y, 0.0, epsilon = EPS);
        }
    }

    #[test]
    fn deterministic_jitter_varies_with_angle_index_and_cell() {
        // Different angle indices produce different offsets
        // (most of the time) so the ring does not collapse
        // to a single jittered point. The hash mixes the
        // angle index in, so neighbouring indices are
        // guaranteed distinct seeds.
        let cell = IVec2::new(0, 0);
        let a = deterministic_jitter(0, cell, 16.0);
        let b = deterministic_jitter(1, cell, 16.0);
        assert_ne!(a, b, "adjacent angle indices must produce different jitter");
        // Different cells for the same angle index also
        // produce different offsets: the seed includes the
        // cell bits.
        let c1 = deterministic_jitter(0, IVec2::new(0, 0), 16.0);
        let c2 = deterministic_jitter(0, IVec2::new(1, 0), 16.0);
        assert_ne!(c1, c2, "different cells must produce different jitter");
    }

    #[test]
    fn is_inside_gather_zone_accepts_point_in_painted_cell() {
        let cells = vec![IVec2::new(0, 0), IVec2::new(1, 0)];
        // Cell (0, 0) world rect is (0, 0) - (512, 512); the
        // candidate is at the cell center.
        assert!(is_inside_gather_zone(Vec2::new(256.0, 256.0), &cells));
        // Edge of cell (0, 0) is still inside.
        assert!(is_inside_gather_zone(Vec2::new(511.0, 511.0), &cells));
    }

    #[test]
    fn is_inside_gather_zone_rejects_point_in_unpainted_cell() {
        let cells = vec![IVec2::new(0, 0)];
        // Cell (1, 0) world rect is (512, 0) - (1024, 512);
        // the candidate is at that cell's center.
        assert!(!is_inside_gather_zone(Vec2::new(768.0, 256.0), &cells));
    }

    #[test]
    fn is_inside_gather_zone_with_empty_list_rejects_everything() {
        // The "no gather cells" half of the contract: when
        // the swarm has not painted a Gather Zone, the
        // placement must reject every candidate and return
        // None. The single-cell check is the cheapest way
        // to pin that the algorithm does not fall back to
        // a permissive default.
        assert!(!is_inside_gather_zone(Vec2::new(256.0, 256.0), &[]));
    }

    #[test]
    fn overlaps_any_obstacle_centre_collision() {
        // Two Source Stockpiles at the same position. The
        // overlap must be true.
        let obstacles = vec![Obstacle::deposit(Vec2::ZERO, 32.0)];
        assert!(overlaps_any_obstacle(
            Vec2::new(0.0, 0.0),
            32.0,
            0.0,
            &obstacles
        ));
        // Centres 60 apart: inside the 64-sum half-footprint
        // overlap, no padding. Still overlaps.
        assert!(overlaps_any_obstacle(
            Vec2::new(60.0, 0.0),
            32.0,
            0.0,
            &obstacles
        ));
    }

    #[test]
    fn overlaps_any_obstacle_padding_rejects_near_misses() {
        // Centres 70 apart: outside the 64 footprint sum
        // but inside 64 + padding = 80. The overlap is
        // rejected only when padding > 0.
        let obstacles = vec![Obstacle::deposit(Vec2::ZERO, 32.0)];
        assert!(!overlaps_any_obstacle(
            Vec2::new(70.0, 0.0),
            32.0,
            0.0,
            &obstacles
        ));
        // Same geometry, padding 16: now 70 < 80, so the
        // overlap is true.
        assert!(overlaps_any_obstacle(
            Vec2::new(70.0, 0.0),
            32.0,
            16.0,
            &obstacles
        ));
    }

    #[test]
    fn overlaps_any_obstacle_exact_touch_is_allowed() {
        // The check is strict-less so a centre-to-centre
        // distance of exactly the threshold counts as
        // "just touching, not overlapping". This keeps
        // tight packs readable.
        let obstacles = vec![Obstacle::deposit(Vec2::ZERO, 32.0)];
        // Centres 64 apart: 64 == 32 + 32 (no padding).
        // Allowed, not an overlap.
        assert!(!overlaps_any_obstacle(
            Vec2::new(64.0, 0.0),
            32.0,
            0.0,
            &obstacles
        ));
        // Centres 80 apart with padding 16: 80 == 32 + 32
        // + 16. Allowed, not an overlap.
        assert!(!overlaps_any_obstacle(
            Vec2::new(80.0, 0.0),
            32.0,
            16.0,
            &obstacles
        ));
    }

    #[test]
    fn a_structure_may_share_a_filaments_footprint_edge_but_not_overlap_it() {
        let filament =
            super::super::PlannedKind::Filament.footprint_transform(Vec3::new(36.0, 36.0, 0.0));
        let facility_half = super::super::PlannedKind::ProductionFacility.footprint_half_extent();
        let beside = Vec2::new(72.0 + facility_half, 36.0);
        let overlapping = beside - Vec2::X * 36.0;
        for (is_filament, admits_beside) in [(true, true), (false, false)] {
            let obstacles = [placement_obstacle(&filament, is_filament)];
            assert_eq!(
                !overlaps_any_obstacle(
                    beside,
                    facility_half,
                    BUILDING_FOOTPRINT_PADDING,
                    &obstacles
                ),
                admits_beside
            );
            assert!(overlaps_any_obstacle(
                overlapping,
                facility_half,
                BUILDING_FOOTPRINT_PADDING,
                &obstacles
            ));
        }
    }

    #[test]
    fn overlaps_any_obstacle_empty_list_accepts_everything() {
        // No obstacles means no overlap. The "no valid
        // placement" path goes through the gather-zone
        // filter, not the obstacle filter, so this case is
        // reachable only when a swarm holds no ground.
        assert!(!overlaps_any_obstacle(Vec2::new(0.0, 0.0), 32.0, 16.0, &[]));
    }

    #[test]
    fn haul_direction_score_is_dot_product_with_unit_vectors() {
        // Candidate east of deposit, haul direction east.
        let score = haul_direction_score(Vec2::new(10.0, 0.0), Vec2::ZERO, Vec2::new(1.0, 0.0));
        assert!((score - 1.0).abs() < EPS);
        // Candidate east, haul direction west.
        let score = haul_direction_score(Vec2::new(10.0, 0.0), Vec2::ZERO, Vec2::new(-1.0, 0.0));
        assert!((score - -1.0).abs() < EPS);
        // Candidate east, haul direction north.
        let score = haul_direction_score(Vec2::new(10.0, 0.0), Vec2::ZERO, Vec2::new(0.0, 1.0));
        assert!(score.abs() < EPS, "perpendicular score is 0; got {score}");
    }

    #[test]
    fn haul_direction_score_collapses_to_zero_when_direction_unset() {
        // Zero haul direction means "no bias" -- every
        // candidate scores 0 and the algorithm falls back
        // to the angle-index tie-breaker.
        let score = haul_direction_score(Vec2::new(10.0, 0.0), Vec2::ZERO, Vec2::ZERO);
        assert_eq!(score, 0.0);
    }

    #[test]
    fn haul_direction_score_handles_non_unit_haul_direction() {
        // The score uses unit vectors, so a non-unit
        // haul_dir produces the same score as its unit
        // version. The helper is forgiving on the
        // caller's input shape.
        let score = haul_direction_score(Vec2::new(10.0, 0.0), Vec2::ZERO, Vec2::new(7.0, 0.0));
        assert!((score - 1.0).abs() < EPS);
        let score = haul_direction_score(Vec2::new(0.0, 10.0), Vec2::ZERO, Vec2::new(0.0, 0.001));
        assert!((score - 1.0).abs() < EPS);
    }

    #[test]
    fn find_source_stockpile_placement_picks_highest_scored_candidate() {
        // The deposit is at the origin; the haul direction
        // is north; the Gather Zone is the deposit's cell.
        // Eight candidates, the one due north (angle
        // pi/2) should win on score.
        let deposit = Vec2::new(256.0, 256.0);
        let gather_cells = vec![IVec2::new(0, 0)];
        let haul = Vec2::new(0.0, 1.0);
        let chosen = find_source_stockpile_placement(
            deposit,
            &gather_cells,
            &[],
            haul,
            RING_RADIUS,
            SOURCE_STOCKPILE_PLACEMENT_COUNT,
            0.0,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            0.0,
        )
        .expect(
            "a candidate must be chosen when the gather cell is painted and there are no obstacles",
        );
        // The north candidate snaps to a rectangle spanning x216..288, y288..360.
        assert!((chosen.x - 252.0).abs() < EPS, "x drift: {chosen}");
        assert!((chosen.y - 324.0).abs() < EPS, "y drift: {chosen}");
    }

    #[test]
    fn find_source_stockpile_placement_is_stable_across_calls() {
        // Same inputs -> same answer. The "stable across
        // ticks" half of the contract for the full
        // pipeline.
        let deposit = Vec2::new(100.0, 200.0);
        let gather_cells = vec![IVec2::new(0, 0)];
        let obstacles: Vec<Obstacle> = vec![Obstacle::deposit(Vec2::new(150.0, 250.0), 32.0)];
        let haul = Vec2::new(1.0, 0.0);
        let a = find_source_stockpile_placement(
            deposit,
            &gather_cells,
            &obstacles,
            haul,
            RING_RADIUS,
            SOURCE_STOCKPILE_PLACEMENT_COUNT,
            SOURCE_STOCKPILE_JITTER_AMPLITUDE,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            SOURCE_STOCKPILE_PADDING,
        );
        let b = find_source_stockpile_placement(
            deposit,
            &gather_cells,
            &obstacles,
            haul,
            RING_RADIUS,
            SOURCE_STOCKPILE_PLACEMENT_COUNT,
            SOURCE_STOCKPILE_JITTER_AMPLITUDE,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            SOURCE_STOCKPILE_PADDING,
        );
        assert_eq!(a, b, "placement must be a pure function of the inputs");
    }

    #[test]
    fn find_source_stockpile_placement_returns_none_when_no_gather_cells() {
        // The "no Gather Zone" half of the contract: every
        // candidate is rejected by the zone-containment
        // filter, so the algorithm returns None.
        let deposit = Vec2::new(256.0, 256.0);
        let chosen = find_source_stockpile_placement(
            deposit,
            &[],
            &[],
            Vec2::new(1.0, 0.0),
            RING_RADIUS,
            SOURCE_STOCKPILE_PLACEMENT_COUNT,
            0.0,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            0.0,
        );
        assert!(
            chosen.is_none(),
            "no Gather Zone must mean no placement; got {chosen:?}"
        );
    }

    #[test]
    fn find_source_stockpile_placement_returns_none_when_gather_cell_is_wrong() {
        // The candidate ring is around the deposit. If the
        // gather cell is somewhere else, every candidate
        // lands in the deposit's cell (which is not in the
        // gather list) and the algorithm returns None.
        let deposit = Vec2::new(256.0, 256.0);
        let chosen = find_source_stockpile_placement(
            deposit,
            &[IVec2::new(5, 5)],
            &[],
            Vec2::new(1.0, 0.0),
            RING_RADIUS,
            SOURCE_STOCKPILE_PLACEMENT_COUNT,
            0.0,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            0.0,
        );
        assert!(chosen.is_none());
    }

    #[test]
    fn find_source_stockpile_placement_returns_none_when_every_candidate_overlaps() {
        // The deposit is at the origin; the gather cell is
        // the same; every ring candidate is blocked by an
        // obstacle. The algorithm must return None rather
        // than pick an overlapping fallback.
        let deposit = Vec2::new(256.0, 256.0);
        let gather_cells = vec![IVec2::new(0, 0)];
        let radius = RING_RADIUS;
        let count = SOURCE_STOCKPILE_PLACEMENT_COUNT;
        let obstacles: Vec<Obstacle> = placement_angles(count)
            .into_iter()
            .map(|a| Obstacle::deposit(ring_position(deposit, radius, a), 64.0))
            .collect();
        let chosen = find_source_stockpile_placement(
            deposit,
            &gather_cells,
            &obstacles,
            Vec2::new(1.0, 0.0),
            radius,
            count,
            0.0,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            0.0,
        );
        assert!(
            chosen.is_none(),
            "overlap-everywhere must mean no placement; got {chosen:?}"
        );
    }

    #[test]
    fn find_source_stockpile_placement_score_bias_picks_aligned_candidate() {
        // The deposit is at the origin; the gather cell is
        // the same. With jitter = 0 and a clear haul
        // direction to the east, the algorithm must pick
        // the east candidate (angle 0).
        let deposit = Vec2::new(256.0, 256.0);
        let gather_cells = vec![IVec2::new(0, 0)];
        let chosen = find_source_stockpile_placement(
            deposit,
            &gather_cells,
            &[],
            Vec2::new(1.0, 0.0),
            RING_RADIUS,
            SOURCE_STOCKPILE_PLACEMENT_COUNT,
            0.0,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            0.0,
        )
        .expect("a candidate must be chosen");
        // The east candidate snaps to x288..360, y216..288.
        let expected = Vec2::new(324.0, 252.0);
        assert!(
            (chosen - expected).length() < EPS,
            "haul direction east must pick the east candidate; got {chosen:?}"
        );
    }

    #[test]
    fn find_source_stockpile_placement_tie_breaks_on_lowest_angle_index() {
        // With a zero haul direction, every candidate
        // scores 0 and the algorithm must pick the
        // candidate with angle_index 0 (east).
        let deposit = Vec2::new(256.0, 256.0);
        let gather_cells = vec![IVec2::new(0, 0)];
        let chosen = find_source_stockpile_placement(
            deposit,
            &gather_cells,
            &[],
            Vec2::ZERO,
            RING_RADIUS,
            SOURCE_STOCKPILE_PLACEMENT_COUNT,
            0.0,
            SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
            0.0,
        )
        .expect("a candidate must be chosen");
        // The east candidate snaps to x288..360, y216..288.
        let expected = Vec2::new(324.0, 252.0);
        assert!(
            (chosen - expected).length() < EPS,
            "zero haul direction must tie-break on angle 0; got {chosen:?}"
        );
    }

    #[test]
    fn build_zone_placement_is_seeded_stable_and_not_center_first() {
        let cell = IVec2::new(3, -2);
        let first = find_build_zone_placement(&[cell], &[], CELL_WIDTH / 2.0, 27).unwrap();
        let second = find_build_zone_placement(&[cell], &[], CELL_WIDTH / 2.0, 27).unwrap();
        let center = crate::ai::get_world_from_zone(cell);

        assert_eq!(first, second);
        assert_eq!(first.0, cell);
        assert_ne!(first.1, center, "the cell center has no special priority");
        let offset = first.1 - center;
        assert!(offset.x.abs() <= BUILD_ZONE_PLACEMENT_MAX_OFFSET);
        assert!(offset.y.abs() <= BUILD_ZONE_PLACEMENT_MAX_OFFSET);
    }

    #[test]
    fn multi_cell_footprint_stays_inside_a_lone_build_cell() {
        let cell = IVec2::new(3, -2);
        let half_extent = 1.5 * CELL_WIDTH;
        let (chosen_cell, chosen) =
            find_build_zone_placement(&[cell], &[], half_extent, 27).unwrap();

        assert_eq!(chosen_cell, cell);
        let center = crate::ai::get_world_from_zone(cell);
        let room = crate::ZONE_BLOCK_SIZE / 2.0 - half_extent;
        let offset = chosen - center;
        assert!(
            offset.x.abs() <= room && offset.y.abs() <= room,
            "a 3x3 footprint at {chosen:?} leaves Build cell {cell:?}"
        );
    }

    #[test]
    fn build_zone_placement_is_independent_of_cell_input_order() {
        let cells = [IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(-1, 2)];
        let mut reversed = cells;
        reversed.reverse();

        assert_eq!(
            find_build_zone_placement(&cells, &[], CELL_WIDTH / 2.0, 26),
            find_build_zone_placement(&reversed, &[], CELL_WIDTH / 2.0, 26),
        );
    }

    #[test]
    fn build_zone_placement_uses_dense_fallback_after_random_candidates_are_blocked() {
        let cell = IVec2::ZERO;
        let obstacles = seeded_build_zone_candidates(&[cell], CELL_WIDTH / 2.0, 27)
            .into_iter()
            .map(|(_, _, pos)| Obstacle::deposit(pos, 0.0))
            .collect::<Vec<_>>();

        let (_, chosen) = find_build_zone_placement(&[cell], &obstacles, CELL_WIDTH / 2.0, 27)
            .expect("dense fallback finds remaining in-cell space");
        assert!(!overlaps_any_obstacle(
            chosen,
            CELL_WIDTH / 2.0,
            BUILDING_FOOTPRINT_PADDING,
            &obstacles,
        ));
    }

    #[test]
    fn nearest_site_breaks_equal_distance_by_cell() {
        let left = IVec2::new(-1, 0);
        let right = IVec2::ZERO;
        let left_center = crate::ai::get_world_from_zone(left);
        let right_center = crate::ai::get_world_from_zone(right);
        let origin = (left_center + right_center) / 2.0;
        let chosen = nearest_site(&[right, left], &[], origin).unwrap();

        assert_eq!(chosen.0, left);
        assert!(chosen.1.abs_diff_eq(Vec2::new(-36.0, 252.0), 0.001));
    }

    #[test]
    fn nearest_site_uses_dense_space_beyond_ring_samples() {
        let cell = IVec2::ZERO;
        let center = crate::ai::get_world_from_zone(cell);
        let kind_seed = 28;
        let mut obstacles = vec![Obstacle::deposit(center, 0.0)];
        for (radius_index, radius) in [96.0, 160.0, BUILD_ZONE_PLACEMENT_MAX_OFFSET]
            .into_iter()
            .enumerate()
        {
            let phase = deterministic_jitter(kind_seed + radius_index as u32 + 1, cell, 1.0).x
                * std::f32::consts::TAU;
            obstacles.extend(placement_angles(8).into_iter().map(|angle| {
                Obstacle::deposit(
                    center + Vec2::new((angle + phase).cos(), (angle + phase).sin()) * radius,
                    0.0,
                )
            }));
        }

        let (_, chosen) = nearest_site(&[cell], &obstacles, center)
            .expect("open dense in-cell space must remain usable");

        assert!(!overlaps_any_obstacle(
            chosen,
            CELL_WIDTH / 2.0,
            BUILDING_FOOTPRINT_PADDING,
            &obstacles,
        ));
    }

    #[test]
    fn nearest_site_ranks_dense_sites_from_off_center_origin() {
        let cell = IVec2::ZERO;
        let center = crate::ai::get_world_from_zone(cell);
        let origin = center + Vec2::new(83.0, 51.0);

        let chosen = nearest_site(&[cell], &[], origin).unwrap();

        assert_eq!(chosen.0, cell);
        assert!(chosen.1.abs_diff_eq(Vec2::new(324.0, 324.0), 0.001));
    }
}

#[cfg(test)]
mod snapped_footprint_tests {
    use super::*;

    #[test]
    fn source_candidate_is_checked_after_snapping_toward_obstacle() {
        // East candidate (352,256) clears this circle before snapping, but
        // the snapped rectangle x288..360,y216..288 intersects its radius30.
        let chosen = find_source_stockpile_placement(
            Vec2::new(256.0, 256.0),
            &[IVec2::ZERO],
            &[Obstacle::deposit(Vec2::new(260.0, 252.0), 30.0)],
            Vec2::X,
            96.0,
            1,
            0.0,
            36.0,
            0.0,
        );
        assert!(
            chosen.is_none(),
            "snapped candidate clips the deposit: {chosen:?}"
        );
    }

    #[test]
    fn source_candidate_cannot_snap_across_owned_paint_boundary() {
        let chosen = find_source_stockpile_placement(
            Vec2::new(490.0, 256.0),
            &[IVec2::ZERO],
            &[],
            Vec2::X,
            16.0,
            1,
            0.0,
            36.0,
            0.0,
        );
        assert!(
            chosen.is_none(),
            "rectangle must remain inside eligible paint"
        );
    }
}
