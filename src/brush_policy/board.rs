//! The playable area from one swarm's perspective.

use bevy::prelude::{IVec2, Vec2};

use crate::{ZONE_BLOCK_SIZE, nanobot::world_to_cell};

/// Intent cells along each side of the playable area.
pub const SIDE: usize = 29;
pub const CELLS: usize = SIDE * SIDE;

const MIN_CELL: IVec2 = IVec2::splat(-2);

/// Maps Intent Grid cells to board indices. The map is rotationally symmetric,
/// so a swarm based in its upper half sees it rotated by half a turn and both
/// sides learn from one orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Board {
    rotated: bool,
}

impl Board {
    pub fn for_home(home: Vec2) -> Self {
        let local = world_to_cell(home) - MIN_CELL;
        Self {
            rotated: local.x + local.y > SIDE as i32 - 1,
        }
    }

    /// The board index of `cell`, or `None` outside the playable area.
    pub fn index(self, cell: IVec2) -> Option<usize> {
        let local = cell - MIN_CELL;
        let side = SIDE as i32;
        if local.min_element() < 0 || local.max_element() >= side {
            return None;
        }
        let index = (local.y * side + local.x) as usize;
        Some(if self.rotated {
            CELLS - 1 - index
        } else {
            index
        })
    }

    /// The Intent Grid cell at board `index`.
    pub fn cell(self, index: usize) -> IVec2 {
        let index = if self.rotated {
            CELLS - 1 - index
        } else {
            index
        };
        MIN_CELL + IVec2::new((index % SIDE) as i32, (index / SIDE) as i32)
    }

    pub(super) fn world_cells(self) -> impl Iterator<Item = (usize, Vec2)> {
        (0..CELLS).map(move |index| (index, self.cell(index).as_vec2() * ZONE_BLOCK_SIZE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ai::get_world_from_zone, scenario::LayoutSetup};

    #[test]
    fn opposite_homes_see_the_rotated_map_as_the_same_board() {
        for layout in [
            crate::ai_battle::AiBattleLayout::Standard,
            crate::ai_battle::AiBattleLayout::Flanks,
        ] {
            let setup = LayoutSetup::for_layout(layout);
            let near = Board::for_home(get_world_from_zone(setup.home));
            let far = Board::for_home(get_world_from_zone(LayoutSetup::opposite(setup.home)));
            for index in 0..CELLS {
                assert_eq!(near.index(near.cell(index)), Some(index));
                assert_eq!(far.cell(index), LayoutSetup::opposite(near.cell(index)));
            }
        }
        let board = Board::for_home(Vec2::ZERO);
        assert_eq!(board.index(IVec2::new(-3, 0)), None);
        assert_eq!(board.index(IVec2::new(0, 27)), None);
    }
}
