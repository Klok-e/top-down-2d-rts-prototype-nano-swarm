use bevy::{prelude::*, ui::FocusPolicy};

use crate::{ZONE_BLOCK_SIZE, ui::NoPointerCapture};

const UNREACHABLE_NOTICE: &str = "Cannot paint an unreachable cell";
const HELD_BY_ANOTHER_NOTICE: &str = "Cannot paint a cell another swarm holds";
const PROMPT_COLOR: Color = Color::WHITE;
/// The colours of an Attack's verdict: those of a victory banner, a warning
/// and a defeat banner.
const GOOD_COLOR: Color = Color::srgb(0.35, 0.95, 0.55);
const WARNING_COLOR: Color = Color::srgb(1.0, 0.68, 0.40);
const REFUSAL_COLOR: Color = Color::srgb(1.0, 0.35, 0.35);
const UNREACHABLE_COLOR: Color = Color::srgb(1.0, 0.73, 0.38);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushHover {
    pub cell: IVec2,
    pub accepts_action: bool,
}

/// How a prompt is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptTone {
    Plain,
    Good,
    Warning,
    Refusal,
}

impl PromptTone {
    fn color(self) -> Color {
        match self {
            Self::Plain => PROMPT_COLOR,
            Self::Good => GOOD_COLOR,
            Self::Warning => WARNING_COLOR,
            Self::Refusal => REFUSAL_COLOR,
        }
    }
}

/// A line that stays while the player is in a mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub tone: PromptTone,
}

impl Prompt {
    pub fn plain(text: &str) -> Self {
        Self {
            text: text.to_string(),
            tone: PromptTone::Plain,
        }
    }
}

#[derive(Default, Resource)]
pub struct BrushFeedback {
    pub(super) enabled: bool,
    pub hover: Option<BrushHover>,
    pub unreachable: bool,
    /// A claim on a cell another swarm holds was refused this frame.
    pub held_by_another: bool,
    /// A refusal to tell the player this frame, in the notice's place.
    pub notice: Option<&'static str>,
    /// A line that stays while the player is in a mode, such as choosing the
    /// cell to attack.
    pub prompt: Option<Prompt>,
    pub(crate) active_gesture: bool,
}

#[derive(Component)]
pub(super) struct BrushOutline;

#[derive(Component)]
pub(super) struct BrushNotice;

#[derive(Component)]
pub(super) struct BrushNoticeText;

pub(super) fn setup_brush_feedback(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn((
        BrushOutline,
        NoPointerCapture,
        FocusPolicy::Pass,
        ZIndex(-1),
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            border: UiRect::all(Val::Px(2.0)),
            ..default()
        },
        BorderColor::all(Color::WHITE),
        Outline::new(Val::Px(1.0), Val::Px(0.0), Color::BLACK),
    ));
    commands
        .spawn((
            BrushNotice,
            NoPointerCapture,
            FocusPolicy::Pass,
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(20.0),
                width: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|parent| {
            parent
                .spawn((
                    Node {
                        padding: UiRect::axes(Val::Px(12.0), Val::Px(6.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.04, 0.05, 0.06, 0.95)),
                ))
                .with_child((
                    BrushNoticeText,
                    Text::new(UNREACHABLE_NOTICE),
                    TextFont {
                        font: assets.load("fonts/fira_sans/FiraSans-Bold.ttf"),
                        font_size: 16.0,
                        ..default()
                    },
                    TextColor(UNREACHABLE_COLOR),
                ));
        });
}

fn show_notice(
    text: &mut Query<(&mut Text, &mut TextColor), With<BrushNoticeText>>,
    message: &str,
    color: Color,
) {
    if let Ok((mut text, mut text_color)) = text.single_mut() {
        if text.0 != message {
            text.0 = message.to_string();
        }
        text_color.set_if_neq(TextColor(color));
    }
}

#[allow(clippy::type_complexity)]
pub(super) fn update_brush_feedback(
    feedback: Res<BrushFeedback>,
    time: Res<Time<Real>>,
    scale: Res<UiScale>,
    cameras: Query<(&Camera, &Transform)>,
    mut outline: Query<(&mut Node, &mut BorderColor, &mut Visibility), With<BrushOutline>>,
    (mut notice, mut notice_text): (
        Query<&mut Visibility, (With<BrushNotice>, Without<BrushOutline>)>,
        Query<(&mut Text, &mut TextColor), With<BrushNoticeText>>,
    ),
    mut notice_seconds: Local<f32>,
) {
    let rect = feedback.hover.and_then(|hover| {
        let (camera, transform) = cameras.single().ok()?;
        let camera_pose = GlobalTransform::from(*transform);
        let origin = hover.cell.as_vec2() * ZONE_BLOCK_SIZE;
        let a = camera
            .world_to_viewport(&camera_pose, origin.extend(0.0))
            .ok()?;
        let b = camera
            .world_to_viewport(
                &camera_pose,
                (origin + Vec2::splat(ZONE_BLOCK_SIZE)).extend(0.0),
            )
            .ok()?;
        Some((
            a.min(b) / scale.0,
            (b - a).abs() / scale.0,
            hover.accepts_action,
        ))
    });
    if let Ok((mut node, mut color, mut visibility)) = outline.single_mut() {
        if let Some((origin, size, accepts_action)) = rect {
            let bounds = (
                Val::Px(origin.x),
                Val::Px(origin.y),
                Val::Px(size.x),
                Val::Px(size.y),
            );
            if (node.left, node.top, node.width, node.height) != bounds {
                (node.left, node.top, node.width, node.height) = bounds;
            }
            color.set_if_neq(BorderColor::all(if accepts_action {
                Color::WHITE
            } else {
                UNREACHABLE_COLOR
            }));
            visibility.set_if_neq(Visibility::Inherited);
        } else {
            visibility.set_if_neq(Visibility::Hidden);
        }
    }

    if !feedback.enabled {
        *notice_seconds = 0.0;
    } else if let Some(message) = feedback.notice {
        *notice_seconds = 2.0;
        show_notice(&mut notice_text, message, UNREACHABLE_COLOR);
    } else if feedback.unreachable || feedback.held_by_another {
        *notice_seconds = 2.0;
        let message = if feedback.held_by_another {
            HELD_BY_ANOTHER_NOTICE
        } else {
            UNREACHABLE_NOTICE
        };
        show_notice(&mut notice_text, message, UNREACHABLE_COLOR);
    } else if let Some(prompt) = &feedback.prompt {
        *notice_seconds = 0.01;
        show_notice(&mut notice_text, &prompt.text, prompt.tone.color());
    } else {
        *notice_seconds -= time.delta_secs();
    }
    if let Ok(mut visibility) = notice.single_mut() {
        visibility.set_if_neq(if *notice_seconds > 0.0 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}
