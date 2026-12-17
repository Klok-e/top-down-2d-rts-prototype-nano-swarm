pub mod button_bg_interaction;
pub mod consts;
mod defender_target_keys;
mod fps_count;
pub mod match_banner;
pub mod scenario_menu;
mod status_panel;
pub mod tuning_panel;
mod ui_interaction_system;
mod ui_setup;

pub use ui_interaction_system::*;
pub use ui_setup::*;

use bevy::{
    diagnostic::FrameTimeDiagnosticsPlugin,
    prelude::{
        App, IntoScheduleConfigs, Plugin, Startup, SystemCondition, Update, resource_exists,
    },
};

use crate::{nanobot::DefenderTargets, tuning::Tuning};

use self::{
    button_bg_interaction::button_background_system,
    defender_target_keys::defender_target_keys_system,
    fps_count::fps_ui_system,
    match_banner::{setup_match_banner, update_match_banner_system},
    status_panel::{setup_status_panel, update_status_panel_system},
};

#[derive(Debug, Default)]
pub struct NanoswarmUiSetupPlugin;

impl Plugin for NanoswarmUiSetupPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(UiHandling::default())
            .add_plugins(tuning_panel::TuningPanelPlugin)
            .init_resource::<crate::session::SessionRules>()
            .add_plugins(FrameTimeDiagnosticsPlugin::default())
            .add_systems(
                Startup,
                (setup_ui_system, setup_status_panel, setup_match_banner).chain(),
            )
            .add_systems(Update, check_ui_interaction)
            .add_systems(Update, fps_ui_system)
            .add_systems(
                Update,
                defender_target_keys_system
                    .run_if(resource_exists::<DefenderTargets>.and(resource_exists::<Tuning>)),
            )
            .add_systems(Update, update_status_panel_system)
            .add_systems(Update, update_match_banner_system)
            .add_systems(Update, button_background_system);
    }
}
