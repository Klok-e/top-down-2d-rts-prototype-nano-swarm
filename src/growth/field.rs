//! The data the growth shader reads, built from held ground and the swarms'
//! Filaments and Roots alone, never from paint.
//!
//! - `cells`: two words per Intent Grid cell of the map. Word 0 holds the
//!   holder slot in bits 0-1 (0 unheld, 1 [`SwarmId::PLAYER`], 2 any other
//!   swarm), whether the cell is cut off in bit 2, and the cover at the last
//!   change of state in bits 8-15. Word 1 holds the simulation time of that
//!   change in seconds, as `f32` bits.
//! - `nav`: one word per navigation cell of the map where a Filament or Root
//!   stands: owner slot in bits 0-1, links to the east, north, west and south
//!   trunk in bits 2-5, live in bit 6, Root in bit 7, and the path length from
//!   the Root in navigation steps in bits 8-23.
//! - `near`: two words per navigation cell: up to eight trunk cells whose
//!   segments may be nearest to a point of that cell, one byte each, as the
//!   offset `(dx + 8) | (dy + 8) << 4`; zero bytes are empty.

use std::collections::{HashMap, VecDeque};

use bevy::prelude::*;

use crate::{
    ZONE_BLOCK_SIZE,
    nanobot::{HeldCell, SwarmId},
    navigation::CELL_WIDTH,
};

/// Seconds a newly held cell takes to grow over from its Filaments.
pub const SPREAD_SECONDS: f32 = 4.0;

/// Chebyshev distance, in navigation cells, within which a trunk can grow
/// threads into a navigation cell. Covers the corners of an Intent Grid cell
/// from a Filament at its centre.
const REACH: i32 = 5;
/// How much farther than a swarm's nearest trunk segment, in navigation
/// cells, another segment may lie and still be listed: threads of two trunks
/// overlap in this band so that they meet without a crease.
const BAND: f32 = 1.5;
const NEAR_SLOTS: usize = 8;
// A listed offset is never the zero byte that ends a list.
const _: () = assert!(REACH < 8);
const HALF_DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;

const LINK_EAST: u32 = 1 << 2;
const LINK_NORTH: u32 = 1 << 3;
const LINK_WEST: u32 = 1 << 4;
const LINK_SOUTH: u32 = 1 << 5;
const LINKS: u32 = LINK_EAST | LINK_NORTH | LINK_WEST | LINK_SOUTH;
/// The bits that decide where a trunk is drawn: its owner and its links.
const SHAPE: u32 = 3 | LINKS;
const LIVE: u32 = 1 << 6;
const ROOT: u32 = 1 << 7;
const DEPTH_SHIFT: u32 = 8;
const MAX_DEPTH: u32 = 0xffff;
const CUT_OFF: u32 = 1 << 2;
const START_SHIFT: u32 = 8;

/// Which of the two growth colours a swarm is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Colour {
    Player,
    Other,
}

impl Colour {
    pub fn of(swarm: SwarmId) -> Self {
        if swarm == SwarmId::PLAYER {
            Colour::Player
        } else {
            Colour::Other
        }
    }

    fn slot(self) -> u32 {
        match self {
            Colour::Player => 1,
            Colour::Other => 2,
        }
    }

    fn from_slot(slot: u32) -> Option<Self> {
        match slot {
            1 => Some(Colour::Player),
            2 => Some(Colour::Other),
            _ => None,
        }
    }
}

/// A Held Cell's growth: who holds it, whether it is cut off, and when that
/// state began on the simulation clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrowthCell {
    pub holder: SwarmId,
    pub cut_off: bool,
    /// Simulation seconds at which the cell took its current state.
    pub since: f32,
    /// How much of the cell the growth covered when it took its current state.
    pub start: f32,
}

impl GrowthCell {
    /// How much of the cell the growth covers at simulation time `now`: it
    /// spreads to 1 while the cell is live and draws back to 0 over
    /// `wither_seconds` while it is cut off.
    pub fn cover(&self, now: f32, wither_seconds: f32) -> f32 {
        let age = (now - self.since).max(0.0);
        if self.cut_off {
            (self.start - age / wither_seconds.max(1e-3)).max(0.0)
        } else {
            (self.start + age / SPREAD_SECONDS).min(1.0)
        }
    }
}

/// When each Held Cell of the session took its current state, recorded on
/// the simulation clock so that a paused, fast or headless game draws the
/// same growth.
#[derive(Resource, Debug, Default)]
pub struct GroundHistory {
    cells: HashMap<IVec2, GrowthCell>,
    /// Seconds cut-off ground takes to draw back: the `wither_ticks` after
    /// which its Filaments are removed.
    wither_seconds: f32,
}

impl GroundHistory {
    pub fn cell(&self, cell: IVec2) -> Option<GrowthCell> {
        self.cells.get(&cell).copied()
    }

    /// How much of Held Cell `cell` the growth covers at simulation time `now`.
    pub fn cover(&self, cell: IVec2, now: f32) -> Option<f32> {
        Some(self.cell(cell)?.cover(now, self.wither_seconds))
    }

    pub fn wither_seconds(&self) -> f32 {
        self.wither_seconds
    }

    /// Follow `ground` at simulation time `now`, with cut-off ground taking
    /// `wither_seconds` to draw back. A cell whose holder or cut-off state
    /// changes starts again from its present cover; a cell taken by another
    /// swarm starts bare. A new `wither_seconds` restarts withering cells from
    /// their present cover, so no cover jumps. Returns whether anything
    /// changed.
    pub fn record(
        &mut self,
        ground: impl IntoIterator<Item = (IVec2, HeldCell)>,
        now: f32,
        wither_seconds: f32,
    ) -> bool {
        let rewithered = wither_seconds != self.wither_seconds;
        if rewithered {
            for growth in self.cells.values_mut().filter(|growth| growth.cut_off) {
                growth.start = quantize(growth.cover(now, self.wither_seconds));
                growth.since = now;
            }
            self.wither_seconds = wither_seconds;
        }
        let previous = std::mem::take(&mut self.cells);
        self.cells = ground
            .into_iter()
            .map(|(cell, held)| {
                let growth = match previous.get(&cell) {
                    Some(old) if old.holder == held.holder && old.cut_off == held.cut_off => *old,
                    Some(old) if old.holder == held.holder => GrowthCell {
                        holder: held.holder,
                        cut_off: held.cut_off,
                        since: now,
                        start: quantize(old.cover(now, wither_seconds)),
                    },
                    _ => GrowthCell {
                        holder: held.holder,
                        cut_off: held.cut_off,
                        since: now,
                        start: 0.0,
                    },
                };
                (cell, growth)
            })
            .collect();
        rewithered || self.cells != previous
    }
}

/// The shader stores a cover in eight bits; round it so that the simulation
/// and the picture agree.
fn quantize(cover: f32) -> f32 {
    (cover.clamp(0.0, 1.0) * 255.0).round() / 255.0
}

/// What a completed Power Network member adds to the growth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    Filament {
        live: bool,
    },
    Root,
    /// Any other member, such as a Power Station or a Production Facility: it
    /// carries the path from the Root but draws no trunk.
    Other,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub swarm: SwarmId,
    pub kind: MemberKind,
    /// Whether it operates. Like its Power Network, the path from the Root
    /// crosses only operating members; a Root that does not operate sends no
    /// light.
    pub operational: bool,
    /// Navigation cells under the member's Building Footprint.
    pub cells: Vec<IVec2>,
}

/// A rectangle of grid cells, stored row by row from its south-west corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridRect {
    pub min: IVec2,
    pub size: IVec2,
}

impl GridRect {
    /// Every cell of side `cell` that overlaps `bounds`.
    pub fn covering(bounds: Rect, cell: f32) -> Self {
        let min = (bounds.min / cell).floor().as_ivec2();
        let max = (bounds.max / cell).ceil().as_ivec2();
        Self {
            min,
            size: max - min,
        }
    }

    pub fn len(&self) -> usize {
        (self.size.x * self.size.y) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn index(&self, cell: IVec2) -> Option<usize> {
        let local = cell - self.min;
        (local.cmpge(IVec2::ZERO).all() && local.cmplt(self.size).all())
            .then(|| (local.y * self.size.x + local.x) as usize)
    }

    fn cell(&self, index: usize) -> IVec2 {
        self.min + IVec2::new(index as i32 % self.size.x, index as i32 / self.size.x)
    }
}

/// A navigation cell's trunk as the shader sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trunk {
    pub colour: Colour,
    pub live: bool,
    pub root: bool,
    /// Navigation steps from the Root.
    pub depth: u32,
    /// Trunks joined to it, as [`crate::nanobot::EDGE_NEIGHBOURS`] offsets.
    pub links: usize,
}

/// A Root as the shader sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrowthRoot {
    pub position: Vec2,
    pub colour: Colour,
    pub operational: bool,
}

/// Everything the growth shader reads except the clock, for the scenario's
/// map. Rebuilt only when held ground or the Power Network members change.
#[derive(Resource, Debug, Clone)]
pub struct GrowthField {
    pub cell_rect: GridRect,
    pub nav_rect: GridRect,
    cells: Vec<u32>,
    nav: Vec<u32>,
    near: Vec<u32>,
    roots: Vec<GrowthRoot>,
}

impl GrowthField {
    pub fn empty(map: Rect) -> Self {
        let cell_rect = GridRect::covering(map, ZONE_BLOCK_SIZE);
        let nav_rect = GridRect::covering(map, CELL_WIDTH);
        Self {
            cell_rect,
            nav_rect,
            cells: vec![0; cell_rect.len() * 2],
            nav: vec![0; nav_rect.len()],
            near: vec![0; nav_rect.len() * 2],
            roots: Vec::new(),
        }
    }

    pub fn build(map: Rect, history: &GroundHistory, members: &[Member]) -> Self {
        let mut field = Self::empty(map);
        field.update(history, members);
        field
    }

    /// Show `history` and `members`. The lists of nearby trunks are
    /// recomputed only around trunks that were added, removed or relinked.
    pub fn update(&mut self, history: &GroundHistory, members: &[Member]) {
        self.cells.fill(0);
        for (&cell, growth) in &history.cells {
            if let Some(index) = self.cell_rect.index(cell) {
                let start = (growth.start * 255.0).round() as u32;
                self.cells[index * 2] = Colour::of(growth.holder).slot()
                    | if growth.cut_off { CUT_OFF } else { 0 }
                    | start << START_SHIFT;
                self.cells[index * 2 + 1] = growth.since.to_bits();
            }
        }
        let nav = trunks(self.nav_rect, members);
        let reshaped = nav
            .iter()
            .zip(&self.nav)
            .enumerate()
            .filter(|(_, (new, old))| (*new ^ *old) & SHAPE != 0)
            .map(|(index, _)| self.nav_rect.cell(index))
            .collect::<Vec<_>>();
        self.nav = nav;
        refresh_near(self.nav_rect, &self.nav, &mut self.near, &reshaped);
        self.roots = members
            .iter()
            .filter_map(|member| match member.kind {
                MemberKind::Root => Some(GrowthRoot {
                    position: member
                        .cells
                        .iter()
                        .map(|&cell| nav_centre(cell))
                        .sum::<Vec2>()
                        / member.cells.len().max(1) as f32,
                    colour: Colour::of(member.swarm),
                    operational: member.operational,
                }),
                _ => None,
            })
            .collect();
        self.roots.sort_by(|a, b| {
            (a.colour, a.position.x, a.position.y)
                .partial_cmp(&(b.colour, b.position.x, b.position.y))
                .unwrap()
        });
    }

    /// The colour and cut-off state the growth shows at Intent Grid `cell`.
    pub fn shown_at(&self, cell: IVec2) -> Option<(Colour, bool)> {
        let word = self.cells[self.cell_rect.index(cell)? * 2];
        Some((Colour::from_slot(word & 3)?, word & CUT_OFF != 0))
    }

    /// The trunk drawn on navigation cell `cell`.
    pub fn trunk_at(&self, cell: IVec2) -> Option<Trunk> {
        let word = self.nav[self.nav_rect.index(cell)?];
        Some(Trunk {
            colour: Colour::from_slot(word & 3)?,
            live: word & LIVE != 0,
            root: word & ROOT != 0,
            depth: (word >> DEPTH_SHIFT) & MAX_DEPTH,
            links: ((word >> 2) & 15).count_ones() as usize,
        })
    }

    /// Trunk cells listed for navigation cell `cell`.
    pub fn near(&self, cell: IVec2) -> Vec<IVec2> {
        let Some(index) = self.nav_rect.index(cell) else {
            return Vec::new();
        };
        (0..NEAR_SLOTS)
            .map(|slot| (self.near[index * 2 + slot / 4] >> (8 * (slot % 4))) & 0xff)
            .filter(|&byte| byte != 0)
            .map(|byte| cell + IVec2::new((byte & 15) as i32 - 8, (byte >> 4) as i32 - 8))
            .collect()
    }

    pub fn roots(&self) -> &[GrowthRoot] {
        &self.roots
    }

    pub fn cell_words(&self) -> &[u32] {
        &self.cells
    }

    pub fn nav_words(&self) -> &[u32] {
        &self.nav
    }

    pub fn near_words(&self) -> &[u32] {
        &self.near
    }
}

fn nav_centre(cell: IVec2) -> Vec2 {
    (cell.as_vec2() + Vec2::splat(0.5)) * CELL_WIDTH
}

const STEPS: [(IVec2, u32); 4] = [
    (IVec2::X, LINK_EAST),
    (IVec2::Y, LINK_NORTH),
    (IVec2::NEG_X, LINK_WEST),
    (IVec2::NEG_Y, LINK_SOUTH),
];

/// One word per navigation cell of `rect`: the trunk drawn there, if any.
fn trunks(rect: GridRect, members: &[Member]) -> Vec<u32> {
    const MEMBER: u8 = 1;
    const TRUNK: u8 = 2;
    const OPERATING: u8 = 4;
    let mut words = vec![0u32; rect.len()];
    // Each member cell's swarm, as an index into `swarms` plus one.
    let mut swarms = Vec::<SwarmId>::new();
    let mut swarm_of = vec![0u8; rect.len()];
    let mut kind_of = vec![0u8; rect.len()];
    let mut roots = Vec::new();
    for member in members {
        let slot = match swarms.iter().position(|&swarm| swarm == member.swarm) {
            Some(slot) => slot,
            None => {
                swarms.push(member.swarm);
                swarms.len() - 1
            }
        } as u8
            + 1;
        let (trunk, live, root) = match member.kind {
            MemberKind::Filament { live } => (true, live, false),
            MemberKind::Root => (true, member.operational, true),
            MemberKind::Other => (false, false, false),
        };
        let operating = if member.operational { OPERATING } else { 0 };
        for &cell in &member.cells {
            let Some(index) = rect.index(cell) else {
                continue;
            };
            swarm_of[index] = slot;
            kind_of[index] = MEMBER | operating | if trunk { TRUNK } else { 0 };
            if root {
                roots.push(index);
            }
            if trunk {
                words[index] = Colour::of(member.swarm).slot()
                    | if live { LIVE } else { 0 }
                    | if root { ROOT } else { 0 };
            }
        }
    }
    let neighbour = |index: usize, step: IVec2| rect.index(rect.cell(index) + step);
    for index in (0..rect.len()).filter(|&index| kind_of[index] & TRUNK != 0) {
        for (step, bit) in STEPS {
            if neighbour(index, step).is_some_and(|other| {
                kind_of[other] & TRUNK != 0 && swarm_of[other] == swarm_of[index]
            }) {
                words[index] |= bit;
            }
        }
    }

    // Path length from the Root through operating members, which carry its
    // light as they carry its Power Network. Trunks it does not reach count on
    // through every member, from the nearest reached cell or else from the
    // first cell of their part, so that their threads still follow them.
    let mut depth = vec![u32::MAX; rect.len()];
    let spread = |queue: &mut VecDeque<usize>, depth: &mut [u32], through: u8| {
        while let Some(index) = queue.pop_front() {
            for (step, _) in STEPS {
                if let Some(next) = neighbour(index, step)
                    && kind_of[next] & through != 0
                    && swarm_of[next] == swarm_of[index]
                    && depth[next] == u32::MAX
                {
                    depth[next] = depth[index] + 1;
                    queue.push_back(next);
                }
            }
        }
    };
    let mut queue = VecDeque::new();
    roots.sort_unstable();
    for root in roots {
        if depth[root] == u32::MAX {
            depth[root] = 0;
            queue.push_back(root);
            spread(&mut queue, &mut depth, OPERATING);
        }
    }
    let mut reached = (0..rect.len())
        .filter(|&index| depth[index] != u32::MAX)
        .collect::<Vec<_>>();
    reached.sort_by_key(|&index| depth[index]);
    queue.extend(reached);
    spread(&mut queue, &mut depth, MEMBER);
    for start in (0..rect.len()).filter(|&index| kind_of[index] & TRUNK != 0) {
        if depth[start] == u32::MAX {
            depth[start] = 0;
            queue.push_back(start);
            spread(&mut queue, &mut depth, MEMBER);
        }
    }
    for (word, &steps) in words.iter_mut().zip(&depth) {
        if *word & 3 != 0 {
            *word |= steps.min(MAX_DEPTH) << DEPTH_SHIFT;
        }
    }
    words
}

fn segment_distance(point: Vec2, from: Vec2, to: Vec2) -> f32 {
    let along = to - from;
    let t = ((point - from).dot(along) / along.length_squared().max(1e-6)).clamp(0.0, 1.0);
    point.distance(from + along * t)
}

/// Recompute the lists of nearby trunks of every navigation cell within
/// reach of `reshaped`, the cells whose trunk was added, removed or relinked.
/// Two words per navigation cell: the trunk cells whose segments may be
/// nearest to some point of it, for each colour, nearest first. The nearest
/// trunk of each colour is always listed, so that a cell beside a dense block
/// of the other colour still finds its holder's trunk; the shader keeps the
/// first segments when a list has more than it holds.
fn refresh_near(rect: GridRect, nav: &[u32], near: &mut [u32], reshaped: &[IVec2]) {
    let mut stale = vec![false; rect.len()];
    for &cell in reshaped {
        for dy in -REACH..=REACH {
            for dx in -REACH..=REACH {
                if let Some(index) = rect.index(cell + IVec2::new(dx, dy)) {
                    stale[index] = true;
                }
            }
        }
    }
    let mut found = Vec::new();
    for index in (0..rect.len()).filter(|&index| stale[index]) {
        let cell = rect.cell(index);
        let point = cell.as_vec2();
        found.clear();
        let mut best = [f32::INFINITY; 2];
        for dy in -REACH..=REACH {
            for dx in -REACH..=REACH {
                let offset = IVec2::new(dx, dy);
                let Some(word) = rect.index(cell + offset).map(|other| nav[other]) else {
                    continue;
                };
                let Some(colour) = Colour::from_slot(word & 3) else {
                    continue;
                };
                let from = (cell + offset).as_vec2();
                let ends = [
                    (word & LINK_EAST != 0).then_some(from + Vec2::X),
                    (word & LINK_NORTH != 0).then_some(from + Vec2::Y),
                    // A cell with no segment of its own east or north is
                    // measured by its centre: a lone cell, or a corner whose
                    // trunk turns on an arc there.
                    (word & (LINK_EAST | LINK_NORTH) == 0).then_some(from),
                ];
                let Some(distance) = ends
                    .into_iter()
                    .flatten()
                    .map(|to| segment_distance(point, from, to))
                    .reduce(f32::min)
                else {
                    continue;
                };
                let colour = colour as usize;
                best[colour] = best[colour].min(distance + HALF_DIAGONAL);
                found.push((distance - HALF_DIAGONAL, colour, offset));
            }
        }
        found.retain(|&(lower, colour, _)| lower <= best[colour] + BAND);
        found.sort_by(|a, b| {
            (a.0, a.2.y, a.2.x)
                .partial_cmp(&(b.0, b.2.y, b.2.x))
                .unwrap()
        });
        let mut nearest_of_colour = [None; 2];
        for (entry, &(_, colour, _)) in found.iter().enumerate() {
            nearest_of_colour[colour].get_or_insert(entry);
        }
        let mut room = NEAR_SLOTS - nearest_of_colour.iter().flatten().count();
        let listed = found
            .iter()
            .enumerate()
            .filter(|&(entry, _)| {
                if nearest_of_colour.contains(&Some(entry)) {
                    return true;
                }
                let fits = room > 0;
                room = room.saturating_sub(1);
                fits
            })
            .map(|(_, entry)| entry);
        let mut words = [0u32; 2];
        for (slot, &(_, _, offset)) in listed.enumerate() {
            let byte = (offset.x + 8) as u32 | ((offset.y + 8) as u32) << 4;
            words[slot / 4] |= byte << (8 * (slot % 4));
        }
        near[index * 2..index * 2 + 2].copy_from_slice(&words);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENEMY: SwarmId = SwarmId(1);
    const WITHER_SECONDS: f32 = 60.0;

    fn held(holder: SwarmId, cut_off: bool) -> HeldCell {
        HeldCell { holder, cut_off }
    }

    #[test]
    fn a_new_cell_spreads_from_bare_and_a_cut_off_cell_draws_back_from_its_cover() {
        let cell = IVec2::new(2, 3);
        let mut history = GroundHistory::default();
        let cover = |history: &GroundHistory, now| history.cover(cell, now).unwrap();

        assert!(history.record([(cell, held(SwarmId::PLAYER, false))], 10.0, WITHER_SECONDS));
        assert_eq!(cover(&history, 10.0), 0.0);
        assert_eq!(cover(&history, 10.0 + SPREAD_SECONDS / 2.0), 0.5);
        assert_eq!(cover(&history, 100.0), 1.0);
        assert!(!history.record([(cell, held(SwarmId::PLAYER, false))], 11.0, WITHER_SECONDS));

        history.record([(cell, held(SwarmId::PLAYER, true))], 20.0, WITHER_SECONDS);
        assert_eq!(cover(&history, 20.0), 1.0);
        assert!((cover(&history, 20.0 + WITHER_SECONDS / 4.0) - 0.75).abs() < 1e-6);

        history.record(
            [(cell, held(SwarmId::PLAYER, false))],
            20.0 + WITHER_SECONDS / 4.0,
            WITHER_SECONDS,
        );
        assert!(
            (cover(&history, 20.0 + WITHER_SECONDS / 4.0) - 0.75).abs() < 0.01,
            "rejoined ground grows back from where it had drawn back to"
        );

        history.record([(cell, held(ENEMY, false))], 40.0, WITHER_SECONDS);
        assert_eq!(cover(&history, 40.0), 0.0);
        history.record([], 41.0, WITHER_SECONDS);
        assert_eq!(history.cell(cell), None);
    }

    #[test]
    fn a_new_wither_time_carries_on_from_the_present_cover() {
        let cell = IVec2::new(2, 3);
        let mut history = GroundHistory::default();
        history.record([(cell, held(SwarmId::PLAYER, false))], 0.0, WITHER_SECONDS);
        history.record([(cell, held(SwarmId::PLAYER, true))], 10.0, WITHER_SECONDS);
        let before = history.cover(cell, 25.0).unwrap();

        assert!(history.record([(cell, held(SwarmId::PLAYER, true))], 25.0, 10.0));
        assert_eq!(history.wither_seconds(), 10.0);
        let after = history.cover(cell, 25.0).unwrap();
        assert!((after - before).abs() < 0.01, "{after} after {before}");
        let later = history.cover(cell, 26.0).unwrap();
        assert!(
            (after - later - 0.1).abs() < 0.01,
            "now draws back over ten seconds"
        );

        history.record([(cell, held(SwarmId::PLAYER, false))], 26.0, 10.0);
        let rejoined = history.cover(cell, 26.0).unwrap();
        assert!((rejoined - later).abs() < 0.01, "{rejoined} after {later}");
    }

    fn filament(swarm: SwarmId, x: i32, y: i32, live: bool) -> Member {
        Member {
            swarm,
            kind: MemberKind::Filament { live },
            operational: true,
            cells: vec![IVec2::new(x, y)],
        }
    }

    fn map() -> Rect {
        Rect::new(-1024.0, -1024.0, 2048.0, 2048.0)
    }

    #[test]
    fn trunks_join_adjacent_filaments_and_count_steps_from_the_root() {
        let members = [
            Member {
                swarm: SwarmId::PLAYER,
                kind: MemberKind::Root,
                operational: true,
                cells: vec![IVec2::new(0, 0)],
            },
            filament(SwarmId::PLAYER, 1, 0, true),
            filament(SwarmId::PLAYER, 2, 0, true),
            filament(SwarmId::PLAYER, 2, 1, false),
            filament(ENEMY, 3, 0, true),
        ];
        let field = GrowthField::build(map(), &GroundHistory::default(), &members);

        let root = field.trunk_at(IVec2::new(0, 0)).unwrap();
        assert!(root.root && root.live && root.depth == 0 && root.links == 1);
        let joint = field.trunk_at(IVec2::new(2, 0)).unwrap();
        assert_eq!(
            (joint.depth, joint.links),
            (2, 2),
            "an enemy Filament never joins"
        );
        let withering = field.trunk_at(IVec2::new(2, 1)).unwrap();
        assert!(!withering.live && withering.depth == 3);
        assert_eq!(
            field.trunk_at(IVec2::new(3, 0)).unwrap().colour,
            Colour::Other
        );
        assert_eq!(field.trunk_at(IVec2::new(4, 0)), None);
        assert_eq!(field.roots().len(), 1);
    }

    #[test]
    fn a_cell_lists_the_nearest_trunk_of_each_colour() {
        let members = [
            filament(SwarmId::PLAYER, 0, 0, true),
            filament(SwarmId::PLAYER, 0, 1, true),
            filament(ENEMY, 4, 0, true),
        ];
        let field = GrowthField::build(map(), &GroundHistory::default(), &members);
        let near = field.near(IVec2::new(1, 0));
        assert!(near.contains(&IVec2::new(0, 0)));
        assert!(near.contains(&IVec2::new(4, 0)), "{near:?}");
        assert!(field.near(IVec2::new(0, 20)).is_empty());
    }

    #[test]
    fn a_corner_whose_trunk_turns_west_and_south_is_listed_where_its_arc_runs() {
        let members = [
            filament(SwarmId::PLAYER, -1, 0, true),
            filament(SwarmId::PLAYER, 0, 0, true),
            filament(SwarmId::PLAYER, 0, -1, true),
        ];
        let field = GrowthField::build(map(), &GroundHistory::default(), &members);
        assert!(
            field.near(IVec2::ZERO).contains(&IVec2::ZERO),
            "{:?}",
            field.near(IVec2::ZERO)
        );
    }

    #[test]
    fn a_cell_beside_a_dense_block_of_the_other_colour_lists_its_own_nearest_trunk() {
        let mut members = (-1..=1)
            .flat_map(|x| (1..=3).map(move |y| filament(SwarmId::PLAYER, x, y, true)))
            .collect::<Vec<_>>();
        members.push(filament(ENEMY, 4, 0, true));
        let field = GrowthField::build(map(), &GroundHistory::default(), &members);

        let near = field.near(IVec2::ZERO);
        assert_eq!(near.len(), NEAR_SLOTS);
        assert_eq!(
            near.last(),
            Some(&IVec2::new(4, 0)),
            "the farther trunk of the other colour keeps its place, nearest first: {near:?}"
        );
    }

    #[test]
    fn the_path_from_the_root_crosses_operating_members_alone() {
        let station = |operational| Member {
            swarm: SwarmId::PLAYER,
            kind: MemberKind::Other,
            operational,
            cells: vec![IVec2::new(2, 0)],
        };
        // From the Root east across a station to (3, 0), and around it.
        let mut members = vec![
            Member {
                swarm: SwarmId::PLAYER,
                kind: MemberKind::Root,
                operational: true,
                cells: vec![IVec2::ZERO],
            },
            station(true),
        ];
        members.extend(
            [(1, 0), (3, 0), (1, 1), (1, 2), (2, 2), (3, 2), (3, 1)]
                .map(|(x, y)| filament(SwarmId::PLAYER, x, y, true)),
        );
        let depth = |members: &[Member], x, y| {
            GrowthField::build(map(), &GroundHistory::default(), members)
                .trunk_at(IVec2::new(x, y))
                .unwrap()
                .depth
        };
        assert_eq!(depth(&members, 3, 0), 3, "across the operating station");
        assert_eq!(
            GrowthField::build(map(), &GroundHistory::default(), &members)
                .trunk_at(IVec2::new(2, 0)),
            None,
            "a station draws no trunk"
        );

        members[1] = station(false);
        assert_eq!(depth(&members, 3, 0), 7, "around the station that stopped");

        // Filaments that stopped operating, one beside the Root and two apart
        // from everything.
        let mut stopped =
            [(0, 1), (6, 0), (7, 0)].map(|(x, y)| filament(SwarmId::PLAYER, x, y, false));
        for filament in &mut stopped {
            filament.operational = false;
        }
        members.extend(stopped);
        assert_eq!(
            depth(&members, 0, 1),
            1,
            "a stopped trunk counts on from the cells the Root reaches"
        );
        assert_eq!(
            depth(&members, 7, 0),
            depth(&members, 6, 0) + 1,
            "a part apart from them still counts its steps"
        );

        members[0].operational = false;
        let field = GrowthField::build(map(), &GroundHistory::default(), &members);
        let root = field.trunk_at(IVec2::ZERO).unwrap();
        assert!(root.root && !root.live);
        assert!(!field.roots()[0].operational);
    }

    #[test]
    fn an_update_lists_the_same_nearby_trunks_as_a_fresh_build() {
        let mut members = vec![
            filament(SwarmId::PLAYER, 0, 0, true),
            filament(SwarmId::PLAYER, 1, 0, true),
            filament(ENEMY, 6, 0, true),
        ];
        let mut field = GrowthField::build(map(), &GroundHistory::default(), &members);
        members.push(filament(SwarmId::PLAYER, 2, 0, true));
        members.remove(2);
        field.update(&GroundHistory::default(), &members);
        let fresh = GrowthField::build(map(), &GroundHistory::default(), &members);
        assert_eq!(field.near_words(), fresh.near_words());
        assert_eq!(field.nav_words(), fresh.nav_words());
    }
}
