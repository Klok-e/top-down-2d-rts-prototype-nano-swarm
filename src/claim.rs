//! Swarm-owned claims.
//!
//! The [`ClaimGrid`] resource is the simulation-side source of truth for the
//! one thing a player paints: the claim on a cell. It is plain Rust data with
//! no dependency on Bevy rendering or shader storage buffers. The GPU zone
//! material reads from this resource via a mirror system; the resource itself
//! never reads from rendering.

use std::collections::{HashMap, HashSet};

use bevy::prelude::{IVec2, Resource};

use crate::nanobot::SwarmId;

/// An edit to a claim: the only edit there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClaimAction {
    Claim,
    Release,
}

/// Who made a claim, which decides when its wire is grown: claims are served
/// in this order, oldest first within each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClaimClass {
    /// Made by an Attack that won its target.
    Attack,
    /// Made by the swarm's controller: the paint, agent control or a plan.
    Controller,
    /// Made by the swarm itself.
    Automatic,
}

/// A current claim: its class, the revision that made it and, when an Attack
/// took over an Automatic Claim, the class it falls back to when the Attack's
/// claim ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Claim {
    class: ClaimClass,
    order: u64,
    before_attack: Option<ClaimClass>,
}

/// The swarms that claim one cell, in ascending swarm-ID order. Claims are
/// independent: a swarm's claim never changes another swarm's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaimCell {
    owners: Vec<SwarmId>,
}

impl ClaimCell {
    /// True when no swarm claims this cell.
    pub fn is_empty(&self) -> bool {
        self.owners.is_empty()
    }

    /// True when any swarm claims this cell.
    pub fn is_claimed(&self) -> bool {
        !self.is_empty()
    }

    /// True when `swarm` claims this cell.
    pub fn is_claimed_by(&self, swarm: SwarmId) -> bool {
        self.owners
            .binary_search_by_key(&swarm.0, |owner| owner.0)
            .is_ok()
    }

    /// The claiming swarms in ascending swarm-ID order.
    pub fn owners(&self) -> impl Iterator<Item = SwarmId> + '_ {
        self.owners.iter().copied()
    }

    fn claim(&mut self, swarm: SwarmId) -> bool {
        match self.owners.binary_search_by_key(&swarm.0, |owner| owner.0) {
            Ok(_) => false,
            Err(index) => {
                self.owners.insert(index, swarm);
                true
            }
        }
    }

    fn release(&mut self, swarm: SwarmId) -> bool {
        match self.owners.binary_search_by_key(&swarm.0, |owner| owner.0) {
            Ok(index) => {
                self.owners.remove(index);
                true
            }
            Err(_) => false,
        }
    }
}

/// Swarm-owned simulation state for claims. Plain Rust, no rendering
/// dependencies. Inserted as a Bevy [`Resource`] so simulation systems can read
/// and write it without going through any GPU buffer or zone material.
#[derive(Debug, Clone, Resource)]
pub struct ClaimGrid {
    width: i32,
    height: i32,
    revision: u64,
    /// The revision at which the session began, so that claims are ordered by
    /// the same numbers in every session.
    session_start: u64,
    /// The revision of each swarm's latest edit to its own claims.
    swarm_revisions: HashMap<SwarmId, u64>,
    /// The revision that made each current claim, which orders claims.
    claims: HashMap<(SwarmId, IVec2), Claim>,
    /// Cells whose claim a swarm's controller released: refused to that
    /// swarm's Automatic Claims until the controller claims them again or
    /// another swarm comes to hold them.
    refused: HashSet<(SwarmId, IVec2)>,
    cells: Vec<ClaimCell>,
    /// Claimed cells in deterministic `(y, x)` order. Simulation systems use
    /// this sparse index instead of scanning the million-cell map every tick.
    active_cells: Vec<IVec2>,
    /// Cells awaiting render-mirror consumption.
    render_dirty: HashSet<IVec2>,
    /// Cells awaiting actionable-projection consumption.
    projection_dirty: HashSet<IVec2>,
}

impl ClaimGrid {
    /// Build a new grid of `width` x `height` unclaimed cells.
    pub fn new(width: i32, height: i32) -> Self {
        let size = (width.max(0) as usize) * (height.max(0) as usize);
        Self {
            width: width.max(0),
            height: height.max(0),
            revision: 0,
            session_start: 0,
            swarm_revisions: HashMap::new(),
            claims: HashMap::new(),
            refused: HashSet::new(),
            cells: vec![ClaimCell::default(); size],
            active_cells: Vec::new(),
            render_dirty: HashSet::new(),
            projection_dirty: HashSet::new(),
        }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// Clear session claims while invalidating external snapshots and render mirrors.
    pub(crate) fn reset_session(&mut self) {
        let revision = self.revision.saturating_add(1);
        let mut dirty = self.render_dirty.clone();
        dirty.extend(self.active_cells.iter().copied());
        *self = Self::new(self.width, self.height);
        self.revision = revision;
        self.session_start = revision;
        self.render_dirty.extend(dirty);
    }

    /// Monotonic revision of externally visible cell state.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The revision at which `swarm`'s claims, or the cells refused to it, last
    /// changed. Another swarm's edits leave it alone.
    pub fn revision_of(&self, swarm: SwarmId) -> u64 {
        self.swarm_revisions
            .get(&swarm)
            .copied()
            .unwrap_or_default()
    }

    /// The order in which a current claim is served: its class first, then
    /// its age. Claiming again leaves its place within the class; releasing and
    /// claiming again puts it at the end.
    pub fn claim_order(&self, swarm: SwarmId, cell: IVec2) -> Option<u64> {
        self.claims
            .get(&(swarm, cell))
            .map(|claim| ((claim.class as u64) << 60) | claim.order)
    }

    /// When a current claim was made, whatever its class.
    pub fn claim_age(&self, swarm: SwarmId, cell: IVec2) -> Option<u64> {
        self.claims.get(&(swarm, cell)).map(|claim| claim.order)
    }

    /// Who made the current claim of `swarm` on `cell`.
    pub fn claim_class(&self, swarm: SwarmId, cell: IVec2) -> Option<ClaimClass> {
        self.claims.get(&(swarm, cell)).map(|claim| claim.class)
    }

    /// True when `point` falls inside the grid bounds.
    ///
    /// Claim grid coordinates are world-aligned zone-cell coordinates, centered
    /// around `(0, 0)`. For example, a `4 x 4` grid spans `x/y = -2..2`, and a
    /// `3 x 3` grid spans `x/y = -1..2`.
    pub fn in_bounds(&self, point: IVec2) -> bool {
        let min = self.origin_min();
        let max = IVec2::new(min.x + self.width, min.y + self.height);
        point.x >= min.x && point.x < max.x && point.y >= min.y && point.y < max.y
    }

    /// Read the cell at `point`, or `None` if `point` is out of bounds.
    pub fn cell(&self, point: IVec2) -> Option<&ClaimCell> {
        if !self.in_bounds(point) {
            None
        } else {
            Some(&self.cells[self.index(point)])
        }
    }

    /// True when `swarm` claims `point`.
    pub fn is_claimed_by(&self, point: IVec2, swarm: SwarmId) -> bool {
        self.cell(point)
            .is_some_and(|cell| cell.is_claimed_by(swarm))
    }

    /// Claim `point` for `swarm`'s controller without changing any other
    /// swarm's claim. Returns whether `point` is in bounds; a claim the swarm
    /// already has keeps its place and becomes the controller's.
    pub fn claim(&mut self, point: IVec2, swarm: SwarmId) -> bool {
        self.claim_as(point, swarm, ClaimClass::Controller)
    }

    /// [`ClaimGrid::claim`] by `class`. A claim the swarm already has keeps its
    /// place: the controller's claim makes it the controller's, an Attack's
    /// makes an Automatic Claim the Attack's, and an Automatic Claim changes
    /// nothing.
    pub fn claim_as(&mut self, point: IVec2, swarm: SwarmId, class: ClaimClass) -> bool {
        if !self.in_bounds(point) {
            return false;
        }
        let idx = self.index(point);
        let was_empty = self.cells[idx].is_empty();
        if self.cells[idx].claim(swarm) {
            if was_empty {
                self.insert_active(point);
            }
            self.mark_dirty(point, swarm);
            self.claims.insert(
                (swarm, point),
                Claim {
                    class,
                    order: self.revision - self.session_start,
                    before_attack: None,
                },
            );
        } else if let Some(claim) = self.claims.get_mut(&(swarm, point)) {
            match class {
                ClaimClass::Controller => {
                    claim.class = class;
                    claim.before_attack = None;
                }
                ClaimClass::Attack if claim.class == ClaimClass::Automatic => {
                    claim.class = class;
                    claim.before_attack = Some(ClaimClass::Automatic);
                }
                _ => {}
            }
        }
        if class != ClaimClass::Automatic {
            self.refused.remove(&(swarm, point));
        }
        true
    }

    /// End `swarm`'s claim of `class` on `point`, if it has that claim, without
    /// refusing the cell to its Automatic Claims: the controller released
    /// nothing. A claim an Attack took over from an Automatic Claim goes back
    /// to it, with its age.
    pub fn release_claim_of_class(
        &mut self,
        point: IVec2,
        swarm: SwarmId,
        class: ClaimClass,
    ) -> bool {
        if self.claim_class(swarm, point) != Some(class) {
            return false;
        }
        if let Some(claim) = self.claims.get_mut(&(swarm, point))
            && let Some(before) = claim.before_attack.take()
        {
            claim.class = before;
            return true;
        }
        let refused = self.refused.contains(&(swarm, point));
        self.release(point, swarm);
        if !refused {
            self.refused.remove(&(swarm, point));
        }
        true
    }

    /// End `swarm`'s claim on `point`, of any class, without refusing the cell
    /// to its Automatic Claims. Returns whether it had a claim there.
    pub fn withdraw(&mut self, point: IVec2, swarm: SwarmId) -> bool {
        if !self.is_claimed_by(point, swarm) {
            return false;
        }
        let refused = self.refused.contains(&(swarm, point));
        self.release(point, swarm);
        if !refused {
            self.refused.remove(&(swarm, point));
        }
        true
    }

    /// Release only `swarm`'s claim at `point`.
    /// Returns whether `point` is in bounds; releasing an unclaimed cell is a no-op.
    pub fn release(&mut self, point: IVec2, swarm: SwarmId) -> bool {
        if !self.in_bounds(point) {
            return false;
        }
        let idx = self.index(point);
        if self.cells[idx].release(swarm) {
            if self.cells[idx].is_empty() {
                self.remove_active(point);
            }
            self.mark_dirty(point, swarm);
            self.claims.remove(&(swarm, point));
            self.refused.insert((swarm, point));
        }
        true
    }

    /// Whether `swarm`'s controller released its claim on `point` and has not
    /// claimed it since, so the swarm's Automatic Claims leave it alone.
    pub fn is_refused(&self, point: IVec2, swarm: SwarmId) -> bool {
        self.refused.contains(&(swarm, point))
    }

    /// Every cell refused to a swarm's Automatic Claims, with the swarm.
    pub fn refusals(&self) -> impl Iterator<Item = (SwarmId, IVec2)> + '_ {
        self.refused.iter().copied()
    }

    /// Lift the refusal of `point` to `swarm`'s Automatic Claims.
    pub fn lift_refusal(&mut self, point: IVec2, swarm: SwarmId) {
        self.refused.remove(&(swarm, point));
    }

    /// Number of changed cells awaiting the render mirror.
    pub fn render_dirty_count(&self) -> usize {
        self.render_dirty.len()
    }

    /// Number of changed cells awaiting actionable projection.
    pub fn projection_dirty_count(&self) -> usize {
        self.projection_dirty.len()
    }

    /// Drain changed cells for the render mirror in deterministic `(y, x)` order.
    pub fn drain_render_dirty(&mut self) -> Vec<IVec2> {
        drain_sorted(&mut self.render_dirty)
    }

    /// Drain changed cells for actionable projection in deterministic `(y, x)` order.
    pub fn drain_projection_dirty(&mut self) -> Vec<IVec2> {
        drain_sorted(&mut self.projection_dirty)
    }

    /// Iterate every cell in row-major order. Reserved for consumers that truly
    /// need unclaimed cells too, such as full-grid serialization.
    pub fn iter_cells(&self) -> impl Iterator<Item = (IVec2, &ClaimCell)> {
        let w = self.width;
        let min = self.origin_min();
        self.cells.iter().enumerate().map(move |(i, cell)| {
            let x = min.x + (i as i32) % w;
            let y = min.y + (i as i32) / w;
            (IVec2::new(x, y), cell)
        })
    }

    /// Iterate only claimed cells in deterministic row-major order.
    pub fn iter_active_cells(&self) -> impl Iterator<Item = (IVec2, &ClaimCell)> {
        self.active_cells
            .iter()
            .copied()
            .map(|point| (point, &self.cells[self.index(point)]))
    }

    /// The cells `swarm` claims in deterministic row-major order.
    pub fn claimed_by(&self, swarm: SwarmId) -> impl Iterator<Item = IVec2> + '_ {
        self.iter_active_cells()
            .filter_map(move |(point, cell)| cell.is_claimed_by(swarm).then_some(point))
    }

    fn insert_active(&mut self, point: IVec2) {
        let key = |candidate: &IVec2| (candidate.y, candidate.x);
        if let Err(index) = self
            .active_cells
            .binary_search_by_key(&(point.y, point.x), key)
        {
            self.active_cells.insert(index, point);
        }
    }

    fn remove_active(&mut self, point: IVec2) {
        let key = |candidate: &IVec2| (candidate.y, candidate.x);
        if let Ok(index) = self
            .active_cells
            .binary_search_by_key(&(point.y, point.x), key)
        {
            self.active_cells.remove(index);
        }
    }

    fn mark_dirty(&mut self, point: IVec2, editor: SwarmId) {
        self.revision = self.revision.saturating_add(1);
        self.swarm_revisions.insert(editor, self.revision);
        self.render_dirty.insert(point);
        self.projection_dirty.insert(point);
    }

    fn index(&self, point: IVec2) -> usize {
        let min = self.origin_min();
        let local = point - min;
        (local.y as usize) * (self.width as usize) + (local.x as usize)
    }

    fn origin_min(&self) -> IVec2 {
        IVec2::new(-(self.width / 2), -(self.height / 2))
    }
}

fn drain_sorted(dirty: &mut HashSet<IVec2>) -> Vec<IVec2> {
    let mut points: Vec<IVec2> = dirty.drain().collect();
    points.sort_by_key(|point| (point.y, point.x));
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: SwarmId = SwarmId(0);
    const B: SwarmId = SwarmId(1);

    #[test]
    fn claims_are_independent_per_swarm_and_cell() {
        let mut grid = ClaimGrid::new(4, 4);
        let cell = IVec2::new(1, -1);
        assert!(grid.claim(cell, A));
        assert!(grid.claim(cell, B));
        assert!(grid.is_claimed_by(cell, A) && grid.is_claimed_by(cell, B));
        assert!(grid.release(cell, A));
        assert!(!grid.is_claimed_by(cell, A) && grid.is_claimed_by(cell, B));
        assert_eq!(grid.iter_active_cells().count(), 1);
        assert!(grid.release(cell, B));
        assert_eq!(grid.iter_active_cells().count(), 0);
    }

    #[test]
    fn a_claim_keeps_its_place_until_released() {
        let mut grid = ClaimGrid::new(4, 4);
        let (first, second) = (IVec2::new(0, 0), IVec2::new(1, 0));
        grid.claim(first, A);
        grid.claim(second, A);
        let before = grid.claim_order(A, first).unwrap();
        grid.claim(first, A);
        assert_eq!(grid.claim_order(A, first), Some(before));
        grid.release(first, A);
        grid.claim(first, A);
        assert!(grid.claim_order(A, first) > grid.claim_order(A, second));
    }

    #[test]
    fn a_swarms_revision_follows_its_own_edits_alone() {
        let mut grid = ClaimGrid::new(4, 4);
        let cell = IVec2::new(1, 1);
        grid.claim(cell, A);
        let before = grid.revision_of(A);
        grid.claim(cell, B);
        grid.release(cell, B);
        assert_eq!(grid.revision_of(A), before);
        grid.release(cell, A);
        assert!(grid.revision_of(A) > before);
    }

    #[test]
    fn a_released_claim_is_refused_until_it_is_claimed_again() {
        let mut grid = ClaimGrid::new(4, 4);
        let cell = IVec2::new(1, 1);
        grid.release(cell, A);
        assert!(!grid.is_refused(cell, A), "nothing was released");
        grid.claim(cell, A);
        grid.claim(cell, B);
        grid.release(cell, A);
        assert!(grid.is_refused(cell, A));
        assert!(!grid.is_refused(cell, B), "refusals are per swarm");
        assert_eq!(grid.refusals().collect::<Vec<_>>(), vec![(A, cell)]);
        grid.claim(cell, A);
        assert!(!grid.is_refused(cell, A));
    }

    #[test]
    fn cells_outside_the_grid_take_no_claim() {
        let mut grid = ClaimGrid::new(2, 2);
        assert!(!grid.claim(IVec2::new(5, 5), A));
        assert!(!grid.release(IVec2::new(5, 5), A));
        assert!(grid.cell(IVec2::new(5, 5)).is_none());
    }
}
