pub mod button_bg_interaction;
pub mod consts;
mod defender_target_keys;
mod fps_count;
pub mod match_banner;
pub mod match_clock;
mod replay_line;
pub mod scenario_menu;
mod status_panel;
mod stronghold_controls;
pub mod tuning_panel;
mod ui_interaction_system;
mod ui_setup;

pub use replay_line::ReplayLine;
pub use stronghold_controls::{Pill, PillKind, RadialMenuMaterial};
pub use ui_interaction_system::*;
pub use ui_setup::*;

use bevy::{
    camera::CameraUpdateSystems,
    diagnostic::FrameTimeDiagnosticsPlugin,
    prelude::{
        App, IntoScheduleConfigs, Plugin, PostUpdate, Startup, SystemCondition, Update,
        resource_exists,
    },
    ui::UiSystems,
};

use crate::{nanobot::DefenderTargets, tuning::Tuning};

use self::{
    button_bg_interaction::button_background_system,
    defender_target_keys::defender_target_keys_system,
    fps_count::fps_ui_system,
    match_banner::{setup_match_banner, update_match_banner_system},
    match_clock::{setup_match_clock, update_match_clock},
    replay_line::update_replay_line,
    status_panel::{setup_status_panel, update_status_panel_system},
    stronghold_controls::{
        setup_stronghold_controls, stronghold_pill_click_system, update_radial_menu,
        update_stronghold_pills,
    },
};

#[derive(Debug, Default)]
pub struct NanoswarmUiSetupPlugin;

impl Plugin for NanoswarmUiSetupPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(UiHandling::default())
            .init_resource::<crate::zones::StrongholdGesture>()
            .add_plugins(tuning_panel::TuningPanelPlugin)
            .init_resource::<crate::session::SessionRules>()
            .add_plugins(FrameTimeDiagnosticsPlugin::default())
            .add_systems(
                Startup,
                (
                    setup_ui_system,
                    setup_status_panel,
                    setup_match_banner,
                    setup_match_clock,
                    setup_stronghold_controls,
                )
                    .chain(),
            )
            .add_systems(Update, check_ui_interaction)
            .add_systems(Update, fps_ui_system)
            .add_systems(
                Update,
                defender_target_keys_system
                    .run_if(resource_exists::<DefenderTargets>.and(resource_exists::<Tuning>)),
            )
            .add_systems(Update, update_status_panel_system)
            .add_systems(Update, (update_match_banner_system, update_match_clock))
            .add_systems(Update, update_replay_line)
            .add_systems(Update, stronghold_pill_click_system)
            .add_systems(
                PostUpdate,
                (update_radial_menu, update_stronghold_pills)
                    .after(crate::zones::stronghold_gesture_system)
                    .after(CameraUpdateSystems)
                    .before(UiSystems::Layout),
            )
            .add_systems(Update, button_background_system);
    }
}
