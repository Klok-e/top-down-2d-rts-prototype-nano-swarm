//! The Filament: the one-cell structure a swarm grows to hold ground.

use bevy::prelude::*;

use crate::navigation::{CELL_WIDTH, Obstacle};

/// A one-cell structure that holds the cell it stands in. It carries nothing,
/// never blocks movement, and never ages while it is live.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct Filament;

/// Navigation cells covered by a structure's Building Footprint.
pub fn footprint_cells(transform: &Transform) -> impl Iterator<Item = IVec2> {
    let Obstacle::Rectangle { center, half } = Obstacle::structure(transform) else {
        unreachable!("structures are rectangles")
    };
    let min = ((center - half) / CELL_WIDTH + Vec2::splat(0.01))
        .floor()
        .as_ivec2();
    let max = ((center + half) / CELL_WIDTH - Vec2::splat(0.01))
        .floor()
        .as_ivec2();
    (min.y..=max.y).flat_map(move |y| (min.x..=max.x).map(move |x| IVec2::new(x, y)))
}

/// World center of a navigation cell.
pub fn nav_cell_center(cell: IVec2) -> Vec2 {
    (cell.as_vec2() + Vec2::splat(0.5)) * CELL_WIDTH
}

pub const EDGE_NEIGHBOURS: [IVec2; 4] = [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y];
