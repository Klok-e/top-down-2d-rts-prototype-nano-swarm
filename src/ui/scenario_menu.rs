//! Session controls, scenario selection and the list of saved replays.

use super::ui_setup::FontsResource;
use crate::nanobot::MatchOutcome;
use crate::replay::{
    self, MatchRecorder, REPLAYS_A_PAGE, ReplayFile, ReplayLibrary, ReplayPlayback, ReplayRow,
    ReplaySettings,
};
use crate::scenario_selection::{Scenario, ScenarioSelection};
use crate::session_lifecycle::{StartReplay, StartScenario};
use bevy::{input::InputSystems, prelude::*, ui::UiSystems};
use std::path::PathBuf;

#[derive(Resource, Default)]
pub struct ScenarioMenu {
    pub open: bool,
    /// Closing the menu consumes the frame's input as well.
    pub blocks_world_input: bool,
    was_paused_before_open: Option<bool>,
    /// The list of replays, while it is the page in view.
    replays: Option<ReplayLibrary>,
    /// What came of the last action, when there is something to say.
    notice: String,
}

impl ScenarioMenu {
    pub fn toggle(&mut self) {
        self.blocks_world_input = true;
        self.open = !self.open;
        self.show_main_page();
    }

    fn show_main_page(&mut self) {
        self.replays = None;
        self.notice.clear();
    }

    pub fn notice(&self) -> &str {
        &self.notice
    }

    /// Whether the page in view has a button for `action` that can be pressed
    /// in a session that plays a match or a replay, or neither.
    pub fn offers(&self, action: MenuAction, session: SessionKind) -> bool {
        use MenuAction::*;
        match (&self.replays, action) {
            (None, Select(_) | Start | WatchReplays | Quit) => true,
            (None, SaveReplay) => session == SessionKind::Match,
            (None, WatchAgain) => session == SessionKind::Replay,
            (Some(_), Back) => true,
            (Some(replays), NewerReplays) => replays.newer() > 0,
            (Some(replays), OlderReplays) => replays.older() > 0,
            (Some(replays), Replay(row)) => replays
                .rows()
                .get(row)
                .is_some_and(|row| row.summary.is_ok()),
            _ => false,
        }
    }

    /// Finish the menu transition after a new scenario has been installed.
    pub fn finish_scenario_start(&mut self) {
        self.open = false;
        self.blocks_world_input = true;
        self.was_paused_before_open = None;
        self.show_main_page();
    }
}

/// What the session in play is to the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// A match that is being recorded.
    Match,
    Replay,
    Unrecorded,
}

impl SessionKind {
    pub fn of(world: &World) -> Self {
        Self::from_presence(
            world.contains_resource::<ReplayPlayback>(),
            world.contains_resource::<MatchRecorder>(),
        )
    }

    fn from_presence(replay: bool, recorder: bool) -> Self {
        match (replay, recorder) {
            (true, _) => Self::Replay,
            (false, true) => Self::Match,
            (false, false) => Self::Unrecorded,
        }
    }
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MenuInputSet {
    Keyboard,
    Actions,
}

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Select(Scenario),
    Start,
    /// Save the match so far as a replay.
    SaveReplay,
    /// Play the replay in view from its start again.
    WatchAgain,
    /// Show the list of saved replays.
    WatchReplays,
    Quit,
    /// Play the replay in this row of the list.
    Replay(usize),
    NewerReplays,
    OlderReplays,
    /// Return from the list to the menu's first page.
    Back,
}
#[derive(Component)]
pub struct MenuRoot;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum MenuPage {
    Main,
    Replays,
}
#[derive(Component)]
enum MenuLabel {
    Title,
    CurrentScenario,
    Error,
    Notice,
    ReplayCount,
}
/// A text of the list of replays.
#[derive(Component)]
struct ReplayCell {
    row: usize,
    column: ReplayColumn,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReplayColumn {
    Written,
    Scenario,
    Length,
    Players,
    Outcome,
    Build,
    /// Why the file cannot be played, in place of what it holds.
    Error,
    Name,
}

/// Each column with its width in pixels; the error spans those before it but
/// the first.
const REPLAY_COLUMNS: [(ReplayColumn, f32); 8] = [
    (ReplayColumn::Written, 145.0),
    (ReplayColumn::Scenario, 130.0),
    (ReplayColumn::Length, 60.0),
    (ReplayColumn::Players, 200.0),
    (ReplayColumn::Outcome, 110.0),
    (ReplayColumn::Build, 120.0),
    (ReplayColumn::Error, 620.0),
    (ReplayColumn::Name, 220.0),
];

impl ReplayColumn {
    /// The column's text in `row`, or nothing when the row does not have it.
    fn text(self, row: &ReplayRow) -> Option<String> {
        match (self, &row.summary) {
            (Self::Written, _) => Some(row.written.clone()),
            (Self::Name, _) => Some(shortened(&row.name(), 28)),
            (Self::Error, Err(error)) => Some(shortened(&format!("cannot be played: {error}"), 78)),
            (Self::Error, Ok(_)) | (_, Err(_)) => None,
            (Self::Scenario, Ok(summary)) => Some(summary.scenario.clone()),
            (Self::Length, Ok(summary)) => Some(summary.length.clone()),
            (Self::Players, Ok(summary)) => Some(summary.players.clone()),
            (Self::Outcome, Ok(summary)) => Some(summary.outcome.clone()),
            (Self::Build, Ok(summary)) => Some(summary.build.unwrap_or_default().into()),
        }
    }
}

/// `text` cut to one line of at most `most` characters.
fn shortened(text: &str, most: usize) -> String {
    let line = text.lines().next().unwrap_or_default();
    if line.chars().count() <= most {
        return line.to_string();
    }
    line.chars().take(most - 1).chain(['…']).collect()
}

pub struct ScenarioMenuPlugin;
impl Plugin for ScenarioMenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ScenarioMenu>()
            .init_resource::<ScenarioSelection>()
            .add_message::<StartScenario>()
            .add_message::<StartReplay>()
            .configure_sets(
                PreUpdate,
                (MenuInputSet::Keyboard, MenuInputSet::Actions)
                    .chain()
                    .after(InputSystems)
                    .after(UiSystems::Focus),
            )
            .add_systems(PreUpdate, menu_keyboard.in_set(MenuInputSet::Keyboard))
            .add_systems(
                PreUpdate,
                (menu_actions, synchronize_pause)
                    .chain()
                    .in_set(MenuInputSet::Actions),
            )
            .add_systems(PostStartup, setup_menu)
            .add_systems(Update, (refresh_menu, refresh_replay_rows));
    }
}

fn menu_keyboard(
    keys: Res<ButtonInput<KeyCode>>,
    mut menu: ResMut<ScenarioMenu>,
    editor: Option<Res<super::tuning_panel::TuningEditor>>,
    gesture: Option<Res<crate::zones::StrongholdGesture>>,
) {
    menu.blocks_world_input = menu.open;
    if keys.just_pressed(KeyCode::Escape)
        && !editor.is_some_and(|editor| editor.keyboard_captured())
        && !gesture.is_some_and(|gesture| gesture.captures_escape())
    {
        menu.toggle();
    }
    menu.blocks_world_input |= menu.open;
}

#[allow(clippy::too_many_arguments)]
fn menu_actions(
    mut commands: Commands,
    buttons: Query<(&Interaction, &MenuAction), Changed<Interaction>>,
    mut menu: ResMut<ScenarioMenu>,
    mut selection: ResMut<ScenarioSelection>,
    settings: Option<Res<ReplaySettings>>,
    (playback, recorder): (Option<Res<ReplayPlayback>>, Option<Res<MatchRecorder>>),
    mut starts: MessageWriter<StartScenario>,
    mut replays: MessageWriter<StartReplay>,
    mut exit: MessageWriter<AppExit>,
) {
    let session = SessionKind::from_presence(playback.is_some(), recorder.is_some());
    for (interaction, action) in &buttons {
        if *interaction != Interaction::Pressed {
            continue;
        }
        if menu.open && menu.offers(*action, session) {
            menu.notice.clear();
            match action {
                MenuAction::Select(scenario) => {
                    selection.select(*scenario);
                }
                MenuAction::Start => {
                    starts.write(StartScenario(selection.next_launch));
                }
                MenuAction::Quit => {
                    exit.write(AppExit::Success);
                }
                MenuAction::SaveReplay => commands.queue(save_replay),
                MenuAction::WatchAgain => {
                    if let Some(playback) = &playback {
                        replays.write(StartReplay(playback.file().clone()));
                    }
                }
                MenuAction::WatchReplays => {
                    let directories = settings
                        .iter()
                        .flat_map(|settings| [&settings.directory, &settings.extra_directory])
                        .flatten();
                    menu.replays = Some(ReplayLibrary::open(directories.map(PathBuf::as_path)));
                }
                MenuAction::Replay(row) => {
                    let path = menu
                        .replays
                        .as_ref()
                        .and_then(|replays| replays.rows().get(*row))
                        .map(|row| row.path.clone());
                    match path.as_deref().map(ReplayFile::load) {
                        Some(Ok(file)) => {
                            replays.write(StartReplay(file));
                        }
                        Some(Err(error)) => menu.notice = error,
                        None => {}
                    }
                }
                MenuAction::NewerReplays => {
                    if let Some(replays) = &mut menu.replays {
                        replays.show_newer();
                    }
                }
                MenuAction::OlderReplays => {
                    if let Some(replays) = &mut menu.replays {
                        replays.show_older();
                    }
                }
                MenuAction::Back => menu.show_main_page(),
            }
        }
        menu.blocks_world_input = true;
    }
}

fn save_replay(world: &mut World) {
    let notice = match replay::save(world, None) {
        Ok(saved) => format!("Replay saved to {}", saved.path.display()),
        Err((_, message)) => format!("The replay is not saved: {message}"),
    };
    world.resource_mut::<ScenarioMenu>().notice = notice;
}

fn synchronize_pause(mut menu: ResMut<ScenarioMenu>, mut time: ResMut<Time<Virtual>>) {
    if menu.open {
        if menu.was_paused_before_open.is_none() {
            menu.was_paused_before_open = Some(time.is_paused());
        }
        time.pause();
    } else if let Some(was_paused) = menu.was_paused_before_open.take() {
        if was_paused {
            time.pause();
        } else {
            time.unpause();
        }
    }
    // Input runs after the clock update, so discard this frame's already-computed delta.
    if menu.blocks_world_input {
        time.advance_by(std::time::Duration::ZERO);
    }
}

fn menu_text(value: &str, size: f32, font: &Handle<Font>) -> impl Bundle {
    (
        Text::new(value),
        TextFont {
            font: font.clone(),
            font_size: size,
            ..default()
        },
        TextColor(Color::srgb(0.92, 0.95, 1.0)),
    )
}
fn button(action: MenuAction) -> impl Bundle {
    button_with(action, button_node(20.0, 12.0))
}
fn button_node(horizontal_padding: f32, vertical_padding: f32) -> Node {
    Node {
        padding: UiRect::axes(Val::Px(horizontal_padding), Val::Px(vertical_padding)),
        border: UiRect::all(Val::Px(2.0)),
        border_radius: BorderRadius::all(Val::Px(6.0)),
        justify_content: JustifyContent::Center,
        ..default()
    }
}
fn button_with(action: MenuAction, node: Node) -> impl Bundle {
    (
        Button,
        action,
        node,
        BackgroundColor(Color::srgb(0.12, 0.17, 0.24)),
        BorderColor::all(Color::srgb(0.25, 0.34, 0.44)),
    )
}
fn setup_menu(mut commands: Commands, fonts: Option<Res<FontsResource>>) {
    let font = fonts.map(|fonts| fonts.font.clone()).unwrap_or_default();
    commands
        .spawn((
            MenuRoot,
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            GlobalZIndex(100),
            bevy::ui::FocusPolicy::Block,
            BackgroundColor(Color::srgba(0.015, 0.025, 0.04, 0.85)),
        ))
        .with_children(|root| {
            root.spawn((
                MenuPage::Main,
                Node {
                    width: Val::Px(500.0),
                    max_width: Val::Percent(95.0),
                    padding: UiRect::all(Val::Px(28.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(16.0),
                    border_radius: BorderRadius::all(Val::Px(12.0)),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.045, 0.065, 0.095)),
            ))
            .with_children(|panel| {
                panel.spawn((menu_text("Paused", 32.0, &font), MenuLabel::Title));
                panel.spawn((menu_text("", 19.0, &font), MenuLabel::CurrentScenario));
                for (scenario, description) in [
                    (Scenario::Standard, "Standard: Face an advancing opponent"),
                    (Scenario::Sandbox, "Sandbox: Open-ended, no opponent"),
                    (Scenario::AiBattle, "AI Battle: Watch two autonomous swarms"),
                ] {
                    panel
                        .spawn(button(MenuAction::Select(scenario)))
                        .with_children(|b| {
                            b.spawn(menu_text(description, 17.0, &font));
                        });
                }
                panel.spawn((menu_text("", 15.0, &font), MenuLabel::Error));
                panel.spawn(button(MenuAction::Start)).with_children(|b| {
                    b.spawn(menu_text("Start selected scenario", 18.0, &font));
                });
                panel
                    .spawn(Node {
                        column_gap: Val::Px(12.0),
                        ..default()
                    })
                    .with_children(|replays| {
                        for (action, label) in [
                            (MenuAction::SaveReplay, "Save replay"),
                            (MenuAction::WatchAgain, "Watch again"),
                            (MenuAction::WatchReplays, "Watch replay"),
                        ] {
                            // They share the width evenly.
                            let node = Node {
                                flex_grow: 1.0,
                                flex_basis: Val::Px(0.0),
                                ..button_node(12.0, 12.0)
                            };
                            replays.spawn(button_with(action, node)).with_children(|b| {
                                b.spawn(menu_text(label, 18.0, &font));
                            });
                        }
                    });
                panel.spawn((menu_text("", 15.0, &font), MenuLabel::Notice));
                panel.spawn(button(MenuAction::Quit)).with_children(|b| {
                    b.spawn(menu_text("Quit to desktop", 18.0, &font));
                });
            });
            root.spawn((
                MenuPage::Replays,
                Node {
                    max_width: Val::Percent(98.0),
                    padding: UiRect::all(Val::Px(20.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(6.0),
                    border_radius: BorderRadius::all(Val::Px(12.0)),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.045, 0.065, 0.095)),
            ))
            .with_children(|panel| {
                panel.spawn(menu_text("Watch replay", 32.0, &font));
                panel.spawn((menu_text("", 17.0, &font), MenuLabel::ReplayCount));
                for row in 0..REPLAYS_A_PAGE {
                    spawn_replay_row(panel, row, &font);
                }
                panel.spawn((menu_text("", 15.0, &font), MenuLabel::Notice));
                panel
                    .spawn(Node {
                        column_gap: Val::Px(12.0),
                        ..default()
                    })
                    .with_children(|controls| {
                        for (action, label) in [
                            (MenuAction::Back, "Back"),
                            (MenuAction::NewerReplays, "Newer"),
                            (MenuAction::OlderReplays, "Older"),
                        ] {
                            controls.spawn(button(action)).with_children(|b| {
                                b.spawn(menu_text(label, 17.0, &font));
                            });
                        }
                    });
            });
        });
}

fn spawn_replay_row(panel: &mut ChildSpawnerCommands, row: usize, font: &Handle<Font>) {
    let node = Node {
        justify_content: JustifyContent::FlexStart,
        ..button_node(12.0, 6.0)
    };
    panel
        .spawn(button_with(MenuAction::Replay(row), node))
        .with_children(|b| {
            for (column, width) in REPLAY_COLUMNS {
                b.spawn((
                    menu_text("", 15.0, font),
                    TextLayout::new_with_no_wrap(),
                    Node {
                        width: Val::Px(width),
                        ..default()
                    },
                    ReplayCell { row, column },
                ));
            }
        });
}
fn shown(yes: bool) -> Display {
    if yes { Display::Flex } else { Display::None }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn refresh_menu(
    menu: Res<ScenarioMenu>,
    selection: Res<ScenarioSelection>,
    outcome: Option<Res<MatchOutcome>>,
    settings: Option<Res<ReplaySettings>>,
    (playback, recorder): (Option<Res<ReplayPlayback>>, Option<Res<MatchRecorder>>),
    mut pages: Query<(&mut Node, Option<&MenuPage>), Or<(With<MenuRoot>, With<MenuPage>)>>,
    mut labels: Query<
        (&MenuLabel, &mut Text, &mut Node),
        (Without<MenuRoot>, Without<MenuPage>, Without<MenuAction>),
    >,
    mut buttons: Query<
        (
            &MenuAction,
            &Interaction,
            &mut Node,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (Without<MenuRoot>, Without<MenuPage>),
    >,
) {
    let session = SessionKind::from_presence(playback.is_some(), recorder.is_some());
    let page = if menu.replays.is_some() {
        MenuPage::Replays
    } else {
        MenuPage::Main
    };
    for (mut node, of) in &mut pages {
        let display = shown(of.map_or(menu.open, |of| *of == page));
        if node.display != display {
            node.display = display;
        }
    }
    if !menu.open {
        return;
    }
    let complete = outcome.is_some_and(|outcome| *outcome != MatchOutcome::InProgress);
    let replay_ended = playback.is_some_and(|playback| playback.ended());
    for (label, mut text, mut node) in &mut labels {
        let value = match label {
            MenuLabel::Title if replay_ended => "Replay ended".to_owned(),
            MenuLabel::Title if complete => "Match complete".to_owned(),
            MenuLabel::Title => "Paused".to_owned(),
            MenuLabel::CurrentScenario => format!("Current: {}", selection.current.label()),
            MenuLabel::Error => selection.error.clone().unwrap_or_default(),
            MenuLabel::Notice => menu.notice.clone(),
            MenuLabel::ReplayCount => menu
                .replays
                .as_ref()
                .map(|replays| count_text(replays, settings.as_deref()))
                .unwrap_or_default(),
        };
        let display = shown(!value.is_empty());
        if node.display != display {
            node.display = display;
        }
        if text.0 != value {
            text.0 = value;
        }
    }
    for (action, interaction, mut node, mut background, mut border) in &mut buttons {
        let listed = match (action, &menu.replays) {
            (MenuAction::Replay(row), Some(replays)) => *row < replays.rows().len(),
            _ => menu.offers(*action, session),
        };
        if node.display != shown(listed) {
            node.display = shown(listed);
        }
        let selected = *action == MenuAction::Select(selection.next_launch);
        border.set_all(if selected {
            Color::srgb(0.35, 0.8, 0.75)
        } else {
            Color::srgb(0.25, 0.34, 0.44)
        });
        background.0 = match (selected, *interaction == Interaction::Hovered) {
            _ if !menu.offers(*action, session) => Color::srgb(0.06, 0.08, 0.11),
            (true, true) => Color::srgb(0.13, 0.39, 0.42),
            (true, false) => Color::srgb(0.10, 0.31, 0.33),
            (false, true) => Color::srgb(0.20, 0.28, 0.36),
            (false, false) => Color::srgb(0.12, 0.17, 0.24),
        };
    }
}

/// Which replays the page in view shows, or where they would be.
fn count_text(replays: &ReplayLibrary, settings: Option<&ReplaySettings>) -> String {
    if replays.is_empty() {
        let directory = settings.and_then(|settings| settings.directory.as_deref());
        return directory.map_or("No replays".to_string(), |directory| {
            format!(
                "No replays yet. The game saves them to {}",
                directory.display()
            )
        });
    }
    let first = replays.newer();
    format!(
        "{} to {} of {}, newest first",
        first + 1,
        first + replays.rows().len(),
        replays.len()
    )
}

fn refresh_replay_rows(
    menu: Res<ScenarioMenu>,
    mut cells: Query<(&ReplayCell, &mut Text, &mut Node, &mut TextColor)>,
) {
    let Some(replays) = &menu.replays else {
        return;
    };
    for (cell, mut text, mut node, mut color) in &mut cells {
        let Some(row) = replays.rows().get(cell.row) else {
            continue;
        };
        let value = cell.column.text(row);
        if node.display != shown(value.is_some()) {
            node.display = shown(value.is_some());
        }
        let value = value.unwrap_or_default();
        if text.0 != value {
            text.0 = value;
        }
        color.set_if_neq(TextColor(match cell.column {
            _ if row.summary.is_err() => Color::srgb(0.5, 0.53, 0.58),
            ReplayColumn::Build => Color::srgb(1.0, 0.75, 0.4),
            ReplayColumn::Name => Color::srgb(0.62, 0.68, 0.76),
            _ => Color::srgb(0.92, 0.95, 1.0),
        }));
    }
}
