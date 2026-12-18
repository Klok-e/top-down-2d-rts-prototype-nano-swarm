mod brush_feedback;
mod mouse_brush;
mod stronghold_gesture;
mod zone_brush;

pub use brush_feedback::{BrushFeedback, BrushHover, Prompt, PromptTone};
pub use mouse_brush::zone_brush_system;
pub use stronghold_gesture::{
    MENU_CHOICES, MENU_HALF_SIZE, MENU_INNER_RADIUS, MENU_OUTER_RADIUS, MenuChoice, RadialMenu,
    StrongholdGesture, TARGETING_PROMPT, menu_segment_at, stronghold_gesture_system,
    targeting_line,
};
pub use zone_brush::*;

use bevy::{
    asset::AssetEventSystems,
    camera::CameraUpdateSystems,
    ecs::schedule::IntoScheduleConfigs,
    prelude::{Plugin, PostUpdate, Startup},
    sprite_render::Material2dPlugin,
    ui::UiSystems,
};

#[derive(Debug, Default)]
pub struct ZonesPlugin {}

impl Plugin for ZonesPlugin {
    fn build(&self, app: &mut bevy::prelude::App) {
        app.add_plugins((Material2dPlugin::<ZoneMaterial>::default(), ClaimLookPlugin))
            .init_resource::<BrushFeedback>()
            .init_resource::<StrongholdGesture>()
            .init_resource::<crate::session::SessionRules>()
            .add_systems(Startup, brush_feedback::setup_brush_feedback)
            .add_systems(
                PostUpdate,
                (
                    stronghold_gesture_system,
                    zone_brush_system,
                    (
                        brush_feedback::update_brush_feedback,
                        crate::materials::update_paint_grid,
                        mirror_claims_to_zone_material_system,
                    ),
                )
                    .chain()
                    .after(CameraUpdateSystems)
                    .before(AssetEventSystems)
                    .before(UiSystems::Layout),
            );
    }
}
