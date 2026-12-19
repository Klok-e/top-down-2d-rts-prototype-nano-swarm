//! Conversions between Claim Grid cells and world positions.

use bevy::{
    math::vec2,
    prelude::{IVec2, Vec2},
};

use crate::ZONE_BLOCK_SIZE;

pub fn get_world_from_zone(zone_pos: IVec2) -> Vec2 {
    vec2(
        (zone_pos.x) as f32 * ZONE_BLOCK_SIZE,
        (zone_pos.y) as f32 * ZONE_BLOCK_SIZE,
    ) + ZONE_BLOCK_SIZE / 2.
}
