//! What the player sees and clicks of Strongholds and Attacks: the radial
//! menu a held press opens, and a button above each Stronghold and each
//! attacked cell. All nodes are made once at startup and shown as needed.

use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
    ui::{FocusPolicy, RelativeCursorPosition, UiTransform},
};

use super::ui_setup::FontsResource;
use crate::{
    ZONE_BLOCK_SIZE,
    nanobot::{Attacks, Strongholds, SwarmId, swarm_presentation_color},
    replay::{MatchOrder, MatchRecorder, OrderSource},
    session::SessionRules,
    zones::{
        MENU_CHOICES, MENU_HALF_SIZE, MENU_INNER_RADIUS, MENU_OUTER_RADIUS, MenuChoice,
        StrongholdGesture,
    },
};

const MENU_SHADER: &str = "shaders/stronghold_menu.wgsl";
/// A swarm has at most twenty Strongholds, each at least 5 percent.
const POOL_PER_SWARM: usize = 20;
/// Swarms whose Strongholds a spectator can see at once.
const POOLED_SWARMS: usize = 3;
const POOL_SIZE: usize = POOL_PER_SWARM * POOLED_SWARMS;
/// Seconds the menu takes to fade in.
const MENU_FADE_SECONDS: f32 = 0.12;
const LABEL_SIZE: Vec2 = Vec2::new(56.0, 24.0);
const PILL_HEIGHT: f32 = 28.0;
const PILL_WIDTH_STRONGHOLD: f32 = 84.0;
const PILL_WIDTH_ATTACK: f32 = 94.0;
/// Logical pixels between a cell's top edge and the bottom of its button.
const PILL_LIFT: f32 = 8.0;
const PILL_BACKGROUND: Color = Color::srgba(0.03, 0.04, 0.05, 0.92);
const PILL_HOVERED: Color = Color::srgba(0.16, 0.18, 0.21, 0.97);
const ATTACK_COLOR: Color = Color::srgb(1.0, 0.45, 0.35);

/// The ring of the radial menu, drawn by `stronghold_menu.wgsl`.
#[derive(AsBindGroup, Asset, TypePath, Debug, Clone, PartialEq)]
pub struct RadialMenuMaterial {
    /// The hovered segment or -1, the segment of the current share or -1, 1
    /// when an Attack can be ordered, and how open the menu is.
    #[uniform(0)]
    state: Vec4,
    /// The swarm's colour.
    #[uniform(1)]
    tint: Vec4,
}

impl UiMaterial for RadialMenuMaterial {
    fn fragment_shader() -> ShaderRef {
        MENU_SHADER.into()
    }
}

#[derive(Component)]
pub(super) struct MenuRoot;

#[derive(Component)]
pub(super) struct MenuCentreLabel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillKind {
    /// Shows a Stronghold's share and clears it.
    Stronghold,
    /// Shows an Attack's living members and cancels it.
    Attack,
}

/// A pooled button above a Stronghold or an attacked cell.
#[derive(Component, Debug)]
pub struct Pill {
    pub kind: PillKind,
    pub swarm: SwarmId,
    /// The Stronghold's cell, or the attacked cell.
    pub cell: IVec2,
    label: Entity,
    cross: Entity,
}

fn font(fonts: &FontsResource, size: f32) -> TextFont {
    TextFont {
        font: fonts.font.clone(),
        font_size: size,
        ..default()
    }
}

fn bar(parent: &mut ChildSpawnerCommands, length: f32, thickness: f32, color: Color, degrees: f32) {
    parent.spawn((
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(length),
            height: Val::Px(thickness),
            border_radius: BorderRadius::all(Val::Px(thickness / 2.0)),
            ..default()
        },
        BackgroundColor(color),
        UiTransform::from_rotation(Rot2::degrees(degrees)),
        FocusPolicy::Pass,
    ));
}

/// The mark of an Attack, as the menu's icon draws it: a ring with four ticks
/// and a dot, in a box of `size` pixels.
fn spawn_reticle(parent: &mut ChildSpawnerCommands, size: f32, color: Color) {
    let ring = size * 0.62;
    let tick = size * 0.3;
    parent
        .spawn((
            Node {
                width: Val::Px(size),
                height: Val::Px(size),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            FocusPolicy::Pass,
        ))
        .with_children(|reticle| {
            reticle.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Px(ring),
                    height: Val::Px(ring),
                    border: UiRect::all(Val::Px(1.8)),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BorderColor::all(color),
                FocusPolicy::Pass,
            ));
            reticle.spawn((
                Node {
                    width: Val::Px(2.5),
                    height: Val::Px(2.5),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BackgroundColor(color),
                FocusPolicy::Pass,
            ));
            for (width, height, top, bottom, left, right) in [
                (2.0, tick, Some(0.0), None, None, None),
                (2.0, tick, None, Some(0.0), None, None),
                (tick, 2.0, None, None, Some(0.0), None),
                (tick, 2.0, None, None, None, Some(0.0)),
            ] {
                reticle.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Px(width),
                        height: Val::Px(height),
                        top: top.map_or(Val::Auto, Val::Px),
                        bottom: bottom.map_or(Val::Auto, Val::Px),
                        left: left.map_or(Val::Auto, Val::Px),
                        right: right.map_or(Val::Auto, Val::Px),
                        ..default()
                    },
                    BackgroundColor(color),
                    FocusPolicy::Pass,
                ));
            }
        });
}

/// A cross, drawn as two bars, in a box of `size` pixels.
fn spawn_cross(
    parent: &mut ChildSpawnerCommands,
    size: f32,
    color: Color,
    display: Display,
) -> Entity {
    parent
        .spawn((
            Node {
                display,
                width: Val::Px(size),
                height: Val::Px(size),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            FocusPolicy::Pass,
            PillPart,
        ))
        .with_children(|cross| {
            bar(cross, size * 1.25, 2.0, color, 45.0);
            bar(cross, size * 1.25, 2.0, color, -45.0);
        })
        .id()
}

fn spawn_pill(commands: &mut Commands, fonts: &FontsResource, kind: PillKind) -> Entity {
    let (width, label_text) = match kind {
        PillKind::Stronghold => (PILL_WIDTH_STRONGHOLD, "0%"),
        PillKind::Attack => (PILL_WIDTH_ATTACK, "0/0"),
    };
    let mut label = Entity::PLACEHOLDER;
    let mut cross = Entity::PLACEHOLDER;
    let pill = commands
        .spawn((
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                width: Val::Px(width),
                height: Val::Px(PILL_HEIGHT),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                column_gap: Val::Px(8.0),
                border: UiRect::all(Val::Px(1.5)),
                border_radius: BorderRadius::all(Val::Px(PILL_HEIGHT / 2.0)),
                ..default()
            },
            Button,
            BackgroundColor(PILL_BACKGROUND),
            BorderColor::all(Color::WHITE),
            RelativeCursorPosition::default(),
            GlobalZIndex(6),
        ))
        .with_children(|pill| {
            // A swatch in the swarm's colour, or the Attack's reticle.
            if kind == PillKind::Attack {
                spawn_reticle(pill, 16.0, ATTACK_COLOR);
            } else {
                pill.spawn((
                    Node {
                        width: Val::Px(8.0),
                        height: Val::Px(8.0),
                        border_radius: BorderRadius::all(Val::Px(2.0)),
                        ..default()
                    },
                    BackgroundColor(Color::WHITE),
                    FocusPolicy::Pass,
                ));
            }
            label = pill
                .spawn((
                    Text::new(label_text),
                    font(fonts, 16.0),
                    TextColor(Color::WHITE),
                    FocusPolicy::Pass,
                ))
                .id();
            cross = spawn_cross(pill, 8.0, Color::srgb(0.78, 0.8, 0.84), Display::Flex);
        })
        .id();
    commands.entity(pill).insert(Pill {
        kind,
        swarm: SwarmId::PLAYER,
        cell: IVec2::ZERO,
        label,
        cross,
    });
    pill
}

pub(super) fn setup_stronghold_controls(
    mut commands: Commands,
    fonts: Res<FontsResource>,
    materials: Option<ResMut<Assets<RadialMenuMaterial>>>,
) {
    let mut menu = commands.spawn((
        MenuRoot,
        Name::new("Stronghold menu"),
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            width: Val::Px(MENU_HALF_SIZE * 2.0),
            height: Val::Px(MENU_HALF_SIZE * 2.0),
            ..default()
        },
        GlobalZIndex(12),
        FocusPolicy::Pass,
        super::NoPointerCapture,
    ));
    if let Some(mut materials) = materials {
        menu.insert(MaterialNode(materials.add(RadialMenuMaterial {
            state: Vec4::new(-1.0, -1.0, 0.0, 0.0),
            tint: Vec4::ONE,
        })));
    }
    menu.with_children(|menu| {
        for (index, choice) in MENU_CHOICES.iter().enumerate() {
            let MenuChoice::Share(share) = choice else {
                continue;
            };
            let angle = (index as f32 * 60.0).to_radians();
            let middle = (MENU_INNER_RADIUS + MENU_OUTER_RADIUS) / 2.0;
            let center =
                Vec2::splat(MENU_HALF_SIZE) + Vec2::new(angle.sin(), -angle.cos()) * middle;
            menu.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(center.x - LABEL_SIZE.x / 2.0),
                    top: Val::Px(center.y - LABEL_SIZE.y / 2.0),
                    width: Val::Px(LABEL_SIZE.x),
                    height: Val::Px(LABEL_SIZE.y),
                    ..default()
                },
                Text::new(format!("{share}%")),
                font(&fonts, 20.0),
                TextColor(Color::WHITE),
                TextLayout::new_with_justify(Justify::Center),
            ));
        }
        let middle = Vec2::splat(MENU_HALF_SIZE) - LABEL_SIZE / 2.0;
        menu.spawn((
            MenuCentreLabel,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(middle.x),
                top: Val::Px(middle.y),
                width: Val::Px(LABEL_SIZE.x),
                height: Val::Px(LABEL_SIZE.y),
                ..default()
            },
            Text::new("off"),
            font(&fonts, 16.0),
            TextColor(Color::srgb(0.78, 0.8, 0.84)),
            TextLayout::new_with_justify(Justify::Center),
        ));
    });
    for kind in [PillKind::Stronghold, PillKind::Attack] {
        for _ in 0..POOL_SIZE {
            spawn_pill(&mut commands, &fonts, kind);
        }
    }
}

#[derive(SystemParam)]
pub(super) struct MenuNodes<'w, 's> {
    root: Query<
        'w,
        's,
        (
            &'static mut Node,
            Option<&'static MaterialNode<RadialMenuMaterial>>,
        ),
        With<MenuRoot>,
    >,
    centre: Query<'w, 's, &'static mut Text, With<MenuCentreLabel>>,
    materials: Option<ResMut<'w, Assets<RadialMenuMaterial>>>,
}

/// Shows the radial menu where the gesture opened it.
pub(super) fn update_radial_menu(
    gesture: Res<StrongholdGesture>,
    strongholds: Option<Res<Strongholds>>,
    rules: Res<SessionRules>,
    scale: Option<Res<UiScale>>,
    real: Res<Time<Real>>,
    mut nodes: MenuNodes,
) {
    let Ok((mut node, material)) = nodes.root.single_mut() else {
        return;
    };
    let (Some(open), Some(owner)) = (gesture.menu, rules.player_swarm) else {
        node.display = Display::None;
        return;
    };
    let scale = scale.map_or(1.0, |scale| scale.0);
    let top_left = (open.center - Vec2::splat(MENU_HALF_SIZE)) / scale;
    node.display = Display::Flex;
    node.left = Val::Px(top_left.x);
    node.top = Val::Px(top_left.y);
    let stronghold = strongholds.and_then(|strongholds| strongholds.get(owner, open.cell));
    let current = stronghold.and_then(|stronghold| {
        MENU_CHOICES
            .iter()
            .position(|choice| *choice == MenuChoice::Share(stronghold.share))
    });
    let attack_ready = stronghold.is_some_and(|stronghold| stronghold.standing > 0);
    let opened = ((real.elapsed_secs() - open.opened) / MENU_FADE_SECONDS).clamp(0.0, 1.0);
    let state = Vec4::new(
        gesture.hover.map_or(-1.0, |hover| hover as f32),
        current.map_or(-1.0, |current| current as f32),
        f32::from(u8::from(attack_ready)),
        opened,
    );
    let tint = swarm_presentation_color(owner).to_linear().to_vec4();
    if let (Some(material), Some(materials)) = (material, nodes.materials.as_deref_mut())
        && let Some(current) = materials.get(&material.0)
        && (current.state != state || current.tint != tint)
        && let Some(material) = materials.get_mut(&material.0)
    {
        material.state = state;
        material.tint = tint;
    }
    if let Ok(mut label) = nodes.centre.single_mut() {
        let wanted = stronghold.map_or_else(
            || "off".to_string(),
            |stronghold| format!("{}%", stronghold.share),
        );
        if label.0 != wanted {
            label.0 = wanted;
        }
    }
}

#[derive(SystemParam)]
pub(super) struct PillNodes<'w, 's> {
    pills: Query<
        'w,
        's,
        (
            &'static mut Pill,
            &'static mut Node,
            &'static mut BorderColor,
            &'static mut BackgroundColor,
            &'static Interaction,
        ),
        Without<PillPart>,
    >,
    labels: Query<'w, 's, &'static mut Text, Without<Pill>>,
    crosses: Query<'w, 's, &'static mut Node, With<PillPart>>,
}

/// Marks the nodes inside a pill that this module changes.
#[derive(Component)]
pub(super) struct PillPart;

/// Puts a button above each Stronghold and each attacked cell. The player
/// sees their own, with the cross that clears or cancels; a spectator sees
/// every swarm's, without the cross.
#[allow(clippy::too_many_arguments)]
pub(super) fn update_stronghold_pills(
    rules: Res<SessionRules>,
    strongholds: Option<Res<Strongholds>>,
    attacks: Option<Res<Attacks>>,
    cameras: Query<(&Camera, &Transform)>,
    windows: Query<&Window>,
    scale: Option<Res<UiScale>>,
    mut nodes: PillNodes,
) {
    let scale = scale.map_or(1.0, |scale| scale.0);
    let player = rules.player_swarm;
    let shown = |swarm: SwarmId| player.is_none_or(|player| player == swarm);
    let mut items: Vec<(PillKind, SwarmId, IVec2, String)> = Vec::new();
    if let Some(strongholds) = strongholds.as_deref() {
        for (swarm, cell, stronghold) in strongholds.iter().filter(|item| shown(item.0)) {
            items.push((
                PillKind::Stronghold,
                swarm,
                cell,
                format!("{}%", stronghold.share),
            ));
        }
    }
    if let Some(attacks) = attacks.as_deref() {
        for (swarm, _, attack) in attacks.iter().filter(|item| shown(item.0)) {
            items.push((
                PillKind::Attack,
                swarm,
                attack.target,
                format!("{}/{}", attack.alive, attack.set_out),
            ));
        }
    }
    let camera = cameras.single().ok();
    let window = windows.single().ok();
    let mut next = [0usize; 2];
    for (mut pill, mut node, mut border, mut background, interaction) in &mut nodes.pills {
        let slot = usize::from(pill.kind == PillKind::Attack);
        let item = items
            .iter()
            .filter(|item| item.0 == pill.kind)
            .nth(next[slot]);
        next[slot] += 1;
        let screen = item.and_then(|&(_, _, cell, _)| {
            let (camera, transform) = camera?;
            let top = (cell.as_vec2() + Vec2::new(0.5, 1.0)) * ZONE_BLOCK_SIZE;
            let point = camera
                .world_to_viewport(&GlobalTransform::from(*transform), top.extend(0.0))
                .ok()?;
            let size = window.map_or(Vec2::splat(f32::MAX), Window::size);
            (point.x > -80.0
                && point.y > -80.0
                && point.x < size.x + 80.0
                && point.y < size.y + 80.0)
                .then_some(point / scale)
        });
        let (Some(&(kind, swarm, cell, ref text)), Some(point)) = (item, screen) else {
            node.display = Display::None;
            continue;
        };
        let width = match kind {
            PillKind::Stronghold => PILL_WIDTH_STRONGHOLD,
            PillKind::Attack => PILL_WIDTH_ATTACK,
        };
        node.display = Display::Flex;
        node.left = Val::Px(point.x - width / 2.0);
        node.top = Val::Px(point.y - PILL_LIFT - PILL_HEIGHT);
        pill.swarm = swarm;
        pill.cell = cell;
        let accent = match kind {
            PillKind::Stronghold => swarm_presentation_color(swarm),
            PillKind::Attack => ATTACK_COLOR,
        };
        border.set_if_neq(BorderColor::all(accent));
        let interactive = player == Some(swarm);
        let hovered = interactive && *interaction != Interaction::None;
        background.set_if_neq(BackgroundColor(if hovered {
            PILL_HOVERED
        } else {
            PILL_BACKGROUND
        }));
        if let Ok(mut label) = nodes.labels.get_mut(pill.label)
            && label.0 != *text
        {
            label.0.clone_from(text);
        }
        if let Ok(mut cross) = nodes.crosses.get_mut(pill.cross) {
            let display = if interactive {
                Display::Flex
            } else {
                Display::None
            };
            if cross.display != display {
                cross.display = display;
            }
        }
    }
}

/// A click on the player's own button clears the Stronghold or cancels the
/// Attack.
pub(super) fn stronghold_pill_click_system(
    pills: Query<(&Interaction, &Pill), Changed<Interaction>>,
    rules: Res<SessionRules>,
    mut strongholds: Option<ResMut<Strongholds>>,
    mut attacks: Option<ResMut<Attacks>>,
    mut gesture: ResMut<StrongholdGesture>,
    mut recorder: Option<ResMut<MatchRecorder>>,
) {
    for (interaction, pill) in &pills {
        if *interaction != Interaction::Pressed || rules.player_swarm != Some(pill.swarm) {
            continue;
        }
        let (order, result) = match pill.kind {
            PillKind::Stronghold => (
                MatchOrder::ClearStronghold(pill.cell),
                strongholds.as_deref_mut().map(|strongholds| {
                    strongholds
                        .clear(pill.swarm, pill.cell)
                        .map_err(|refusal| refusal.message())
                }),
            ),
            PillKind::Attack => (
                MatchOrder::CancelAttack(pill.cell),
                attacks.as_deref_mut().map(|attacks| {
                    attacks
                        .cancel(pill.swarm, pill.cell)
                        .map_err(|refusal| refusal.message())
                }),
            ),
        };
        match result {
            Some(Ok(())) => {
                if let Some(recorder) = &mut recorder {
                    recorder.record(pill.swarm, OrderSource::Player, order);
                }
            }
            Some(Err(message)) => gesture.refuse(message),
            None => {}
        }
    }
}
