//! Offscreen presentation draws only the frames something asks for, so that a
//! headless run advances at the speed of its simulation rather than of its
//! drawing.

use bevy::{prelude::*, render::view::screenshot::Screenshot};

use crate::MainCamera;

/// Whether this update's frame is drawn offscreen. A pending [`Screenshot`]
/// asks for its frames itself until its readback is done; any other reader of
/// the offscreen target calls [`OffscreenFrames::request`] in each update it
/// needs drawn.
#[derive(Resource, Debug, Default)]
pub struct OffscreenFrames {
    requested: bool,
}

impl OffscreenFrames {
    pub fn request(&mut self) {
        self.requested = true;
    }
}

pub struct OffscreenFramesPlugin;

impl Plugin for OffscreenFramesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OffscreenFrames>()
            .add_systems(Last, draw_requested_frames);
    }
}

fn draw_requested_frames(
    mut frames: ResMut<OffscreenFrames>,
    screenshots: Query<(), With<Screenshot>>,
    mut cameras: Query<&mut Camera, With<MainCamera>>,
) {
    let wanted = std::mem::take(&mut frames.requested) || !screenshots.is_empty();
    for mut camera in &mut cameras {
        if camera.is_active != wanted {
            camera.is_active = wanted;
        }
    }
}
