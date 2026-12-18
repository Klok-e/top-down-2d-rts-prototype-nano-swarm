//! Scenario-stable ownership-aware claim bounds.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

use bevy::{
    platform::collections::HashMap as RegionMap,
    prelude::{IVec2, Resource, Vec2},
};

use crate::{
    ZONE_BLOCK_SIZE,
    claim::{ClaimAction, ClaimClass, ClaimGrid},
    nanobot::{HeldGround, SwarmId, world_to_cell},
    navigation::{Navigation, Obstacle},
};

/// A rejected claim edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClaimWriteError {
    #[error("claim cell is outside the map")]
    OutOfBounds,
    #[error("claim cell is outside the swarm-reachable map")]
    Unreachable,
    #[error("claim cell is held by another swarm")]
    HeldByAnother,
}

/// A scenario cannot establish a claim boundary for this swarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReachabilitySetupError {
    #[error("Swarm {0:?} has an unreachable home")]
    UnreachableHome(SwarmId),
    #[error("starting claim for Swarm {owner:?} at {cell} is outside the swarm-reachable map")]
    UnreachableStartingClaim { owner: SwarmId, cell: IVec2 },
}

/// Immutable permanent-terrain connectivity plus memoized owner/cell membership.
///
/// The resource deliberately owns a navigation instance separate from runtime navigation:
/// deposits, structures, and transient clearing barriers must not make the playable map
/// flicker. The navigation topology and each answer are retained for the scenario lifetime.
#[derive(Resource, Clone)]
pub struct SwarmReachabilityMap {
    inner: Arc<ReachabilityInner>,
}

impl std::fmt::Debug for SwarmReachabilityMap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SwarmReachabilityMap")
            .field("homes", &self.inner.homes)
            .finish_non_exhaustive()
    }
}

struct ReachabilityInner {
    navigation: Navigation,
    homes: BTreeMap<SwarmId, Vec2>,
    cells: Mutex<HashMap<(SwarmId, IVec2), Option<Vec2>>>,
    home_regions: Mutex<HashMap<SwarmId, RegionMap<IVec2, bool>>>,
}

impl SwarmReachabilityMap {
    /// Build a scenario's permanent-terrain reachability boundary.
    pub fn new(
        grid: &ClaimGrid,
        terrain: impl IntoIterator<Item = Obstacle>,
        homes: impl IntoIterator<Item = (SwarmId, Vec2)>,
    ) -> Result<Self, ReachabilitySetupError> {
        let navigation = Navigation::new(grid, terrain.into_iter().collect());
        let homes = homes.into_iter().collect::<BTreeMap<_, _>>();
        for (&owner, &home) in &homes {
            if !navigation.point_clear(home) {
                return Err(ReachabilitySetupError::UnreachableHome(owner));
            }
        }
        Ok(Self {
            inner: Arc::new(ReachabilityInner {
                navigation,
                homes,
                cells: Mutex::new(HashMap::new()),
                home_regions: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// Whether the cell contains ground accessible from the swarm's scenario home.
    pub fn contains(&self, owner: SwarmId, cell: IVec2, grid: &ClaimGrid) -> bool {
        self.contains_with_budget(owner, cell, grid, &mut || true)
            .expect("unlimited cell reachability query")
    }

    pub(crate) fn contains_with_budget(
        &self,
        owner: SwarmId,
        cell: IVec2,
        grid: &ClaimGrid,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Result<bool, ()> {
        Ok(self
            .reachable_point_with_budget(owner, cell, grid, allow_work)?
            .is_some())
    }

    /// A representative point in the cell, preferring its center when accessible.
    pub fn reachable_point(&self, owner: SwarmId, cell: IVec2, grid: &ClaimGrid) -> Option<Vec2> {
        self.reachable_point_with_budget(owner, cell, grid, &mut || true)
            .expect("unlimited cell reachability query")
    }

    pub(crate) fn reachable_point_with_budget(
        &self,
        owner: SwarmId,
        cell: IVec2,
        grid: &ClaimGrid,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Result<Option<Vec2>, ()> {
        if !grid.in_bounds(cell) {
            return Ok(None);
        }
        let Some(&home) = self.inner.homes.get(&owner) else {
            return Ok(None);
        };
        if let Some(&point) = self.inner.cells.lock().unwrap().get(&(owner, cell)) {
            return Ok(point);
        }
        let min = cell.as_vec2() * ZONE_BLOCK_SIZE;
        let center = min + Vec2::splat(ZONE_BLOCK_SIZE / 2.0);
        let navigation = &self.inner.navigation;
        let mut point = navigation.connected_point_with_budget(home, [Some(center)], allow_work)?;
        if point.is_none() {
            if world_to_cell(home) == cell {
                point = Some(home);
            } else {
                let max = tile_upper_bound(cell);
                point = navigation.tile_ground_point(home, min, max, center, allow_work)?;
            }
        }
        self.inner
            .cells
            .lock()
            .unwrap()
            .insert((owner, cell), point);
        Ok(point)
    }

    /// Whether a specific point is accessible with normal body clearance.
    pub fn position_is_reachable(&self, owner: SwarmId, position: Vec2, grid: &ClaimGrid) -> bool {
        let navigation = &self.inner.navigation;
        let cell = world_to_cell(position);
        if !grid.in_bounds(cell) || !navigation.point_clear(position) {
            return false;
        }
        let Some(&home) = self.inner.homes.get(&owner) else {
            return false;
        };
        self.reachable_point(owner, cell, grid)
            .is_some_and(|ground| navigation.segment_clear(ground, position))
            || navigation.point_reaches_home(
                home,
                position,
                self.inner
                    .home_regions
                    .lock()
                    .unwrap()
                    .entry(owner)
                    .or_default(),
            )
    }
}

impl SwarmReachabilityMap {
    /// Whether permanent terrain permits a valid approach to an interaction region.
    pub fn interaction_is_reachable(
        &self,
        owner: SwarmId,
        region: crate::nanobot::InteractionRegion,
    ) -> bool {
        self.interaction_is_reachable_with_budget(owner, region, &mut || true)
            .expect("unlimited interaction reachability query")
    }

    pub(crate) fn interaction_is_reachable_with_budget(
        &self,
        owner: SwarmId,
        region: crate::nanobot::InteractionRegion,
        allow_work: &mut dyn FnMut() -> bool,
    ) -> Result<bool, ()> {
        let Some(&home) = self.inner.homes.get(&owner) else {
            return Ok(false);
        };
        let navigation = &self.inner.navigation;
        Ok(region.contains(home)
            || navigation
                .connected_interaction_with_budget(home, region, allow_work)?
                .is_some())
    }
}

fn tile_upper_bound(cell: IVec2) -> Vec2 {
    let upper = (cell + IVec2::ONE).as_vec2();
    // Step inside in cell coordinates so rounding cannot cross the origin into the next tile.
    Vec2::new(upper.x.next_down(), upper.y.next_down()) * ZONE_BLOCK_SIZE
}

/// Apply an owner-scoped claim edit through the scenario boundary.
///
/// Releases remain legal outside the reachable map so cleanup can remove a
/// malformed claim. Only claiming can create a prohibited claim.
pub fn apply_reachable_claim(
    grid: &mut ClaimGrid,
    reachability: &SwarmReachabilityMap,
    owner: SwarmId,
    cell: IVec2,
    action: ClaimAction,
) -> Result<bool, ClaimWriteError> {
    apply_claim(grid, reachability, None, owner, cell, action)
}

/// [`apply_reachable_claim`] for a claim the swarm makes by `class`.
pub fn apply_reachable_claim_as(
    grid: &mut ClaimGrid,
    reachability: &SwarmReachabilityMap,
    owner: SwarmId,
    cell: IVec2,
    class: ClaimClass,
) -> Result<bool, ClaimWriteError> {
    write_claim(
        grid,
        reachability,
        None,
        owner,
        cell,
        ClaimAction::Claim,
        class,
    )
}

/// [`apply_reachable_claim`] under the rule of play: a claim on a cell another
/// swarm holds in `ground` is refused. The paint, agent control and the
/// Strategic Controller write claims through it.
pub fn apply_claim(
    grid: &mut ClaimGrid,
    reachability: &SwarmReachabilityMap,
    ground: Option<&HeldGround>,
    owner: SwarmId,
    cell: IVec2,
    action: ClaimAction,
) -> Result<bool, ClaimWriteError> {
    write_claim(
        grid,
        reachability,
        ground,
        owner,
        cell,
        action,
        ClaimClass::Controller,
    )
}

fn write_claim(
    grid: &mut ClaimGrid,
    reachability: &SwarmReachabilityMap,
    ground: Option<&HeldGround>,
    owner: SwarmId,
    cell: IVec2,
    action: ClaimAction,
    class: ClaimClass,
) -> Result<bool, ClaimWriteError> {
    let before = grid
        .cell(cell)
        .cloned()
        .ok_or(ClaimWriteError::OutOfBounds)?;
    if action == ClaimAction::Claim && !reachability.contains(owner, cell, grid) {
        return Err(ClaimWriteError::Unreachable);
    }
    if action == ClaimAction::Claim
        && ground.is_some_and(|ground| ground.holder(cell).is_some_and(|holder| holder != owner))
    {
        return Err(ClaimWriteError::HeldByAnother);
    }
    match action {
        ClaimAction::Claim => grid.claim_as(cell, owner, class),
        ClaimAction::Release => grid.release(cell, owner),
    };
    Ok(before != *grid.cell(cell).expect("validated claim cell"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::Obstacle;

    #[test]
    fn permanent_wall_separates_reachable_claim_cells() {
        let grid = ClaimGrid::new(8, 8);
        let map = SwarmReachabilityMap::new(
            &grid,
            [Obstacle::Rectangle {
                center: Vec2::new(0.0, 0.0),
                half: Vec2::new(36.0, 8_000.0),
            }],
            [(SwarmId::PLAYER, Vec2::new(-252.0, 36.0))],
        )
        .unwrap();

        assert!(map.contains(SwarmId::PLAYER, IVec2::new(-1, 0), &grid));
        assert!(!map.contains(SwarmId::PLAYER, IVec2::new(1, 0), &grid));
    }

    #[test]
    fn both_swarms_can_paint_a_split_tile_with_ground_on_their_side() {
        let mut grid = ClaimGrid::new(8, 8);
        let left = SwarmId::PLAYER;
        let right = SwarmId(1);
        let left_point = Vec2::new(96.0, 256.0);
        let right_point = Vec2::new(416.0, 256.0);
        let tile = IVec2::ZERO;
        let map = SwarmReachabilityMap::new(
            &grid,
            [Obstacle::Rectangle {
                center: Vec2::new(256.0, 0.0),
                half: Vec2::new(36.0, 8_000.0),
            }],
            [(left, left_point), (right, right_point)],
        )
        .unwrap();

        for (owner, accessible, isolated) in [
            (left, left_point, right_point),
            (right, right_point, left_point),
        ] {
            let point = map.reachable_point(owner, tile, &grid).unwrap();
            assert_eq!(world_to_cell(point), tile);
            assert!(map.position_is_reachable(owner, accessible, &grid));
            assert!(!map.position_is_reachable(owner, isolated, &grid));
            assert_eq!(
                apply_reachable_claim(&mut grid, &map, owner, tile, ClaimAction::Claim,),
                Ok(true)
            );
        }
        let paint = grid.cell(tile).unwrap();
        assert!(paint.is_claimed_by(left));
        assert!(paint.is_claimed_by(right));
    }

    #[test]
    fn gameplay_paint_rejects_unreachable_cells_without_changing_the_grid() {
        let mut grid = ClaimGrid::new(8, 8);
        let map = SwarmReachabilityMap::new(
            &grid,
            [Obstacle::Rectangle {
                center: Vec2::new(0.0, 0.0),
                half: Vec2::new(36.0, 8_000.0),
            }],
            [(SwarmId::PLAYER, Vec2::new(-252.0, 36.0))],
        )
        .unwrap();

        assert_eq!(
            apply_reachable_claim(
                &mut grid,
                &map,
                SwarmId::PLAYER,
                IVec2::new(1, 0),
                ClaimAction::Claim,
            ),
            Err(ClaimWriteError::Unreachable)
        );
        assert!(grid.iter_active_cells().next().is_none());
    }
}
