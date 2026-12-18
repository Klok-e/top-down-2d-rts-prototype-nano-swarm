//! The player's Stronghold controls on the mouse: a left press held on a cell
//! the player holds opens a radial menu, and a menu pick sets or clears the
//! cell's share or begins targeting an Attack.

use bevy::{ecs::system::SystemParam, prelude::*};

use super::{BrushFeedback, Prompt, PromptTone, get_zone_pos_from_world};
use crate::{
    nanobot::{
        AttackOdds, AttackRefusal, Attacks, Health, HeldGround, MatchOutcome, Nanobot, NanobotType,
        SHARES, StrongholdRefusal, Strongholds, SwarmId, SwarmMember, Verdict,
        defender_strength_multiplier, hostile_defender_cells, hostile_defenders_near,
    },
    session::SessionRules,
    session_lifecycle::SessionGeneration,
    tuning::Tuning,
    ui::{UiHandling, scenario_menu::ScenarioMenu},
};

/// The segments of the radial menu, clockwise from the top.
pub const MENU_CHOICES: [MenuChoice; 6] = [
    MenuChoice::Share(SHARES[0]),
    MenuChoice::Share(SHARES[1]),
    MenuChoice::Share(SHARES[2]),
    MenuChoice::Share(SHARES[3]),
    MenuChoice::Attack,
    MenuChoice::Reset,
];
/// Logical pixels from the menu's centre to the ring's inner and outer edges.
pub const MENU_INNER_RADIUS: f32 = 38.0;
pub const MENU_OUTER_RADIUS: f32 = 120.0;
/// Logical pixels from the menu's centre to the edge of its node.
pub const MENU_HALF_SIZE: f32 = 128.0;

pub const TARGETING_PROMPT: &str =
    "Click a cell another swarm holds to attack it. Esc or a right click leaves";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuChoice {
    /// Give the Stronghold this percent of the swarm's Defenders.
    Share(u32),
    /// Choose the cell to attack from the Stronghold.
    Attack,
    /// Take the Stronghold's share away.
    Reset,
}

/// A radial menu open on a cell the player holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadialMenu {
    pub cell: IVec2,
    /// Its centre in logical window pixels.
    pub center: Vec2,
    /// The cursor where it opened.
    pub cursor: Vec2,
    /// The real time at which it opened, in seconds.
    pub opened: f32,
}

/// The segment of a menu centred at `center` that `cursor` is over: the
/// segments are sixty-degree sectors of the ring, the first centred on the top.
pub fn menu_segment_at(center: Vec2, cursor: Vec2) -> Option<usize> {
    let offset = cursor - center;
    let distance = offset.length();
    if !(MENU_INNER_RADIUS..=MENU_OUTER_RADIUS).contains(&distance) {
        return None;
    }
    let clockwise_from_up = offset.x.atan2(-offset.y).to_degrees().rem_euclid(360.0);
    Some((((clockwise_from_up + 30.0) % 360.0) / 60.0) as usize)
}

#[derive(Debug, Clone, Copy)]
struct Press {
    cell: IVec2,
    world: Vec2,
    since: f32,
}

/// The state of the player's Stronghold gestures, which the brush reads to
/// leave alone the buttons a gesture has taken.
#[derive(Resource, Debug, Default)]
pub struct StrongholdGesture {
    press: Option<Press>,
    pub menu: Option<RadialMenu>,
    /// The menu segment under the cursor.
    pub hover: Option<usize>,
    /// The Stronghold whose Attack the next click on a hostile cell orders.
    pub targeting: Option<IVec2>,
    ignore_left: bool,
    ignore_right: bool,
    /// Whether the cursor has moved since the menu opened, so a release that
    /// has not moved picks nothing.
    menu_moved: bool,
    /// A refusal from a button click, shown by the next frame's notice.
    pending_notice: Option<&'static str>,
    /// Whether each button was down at the previous frame, so a press is
    /// the frame it is first seen down however the input reached the game.
    left_was_down: bool,
    right_was_down: bool,
    /// Where a left press that began on a held cell starts painting, once the
    /// cursor leaves the cell.
    paint_from: Option<Vec2>,
    /// Where a left press released before the hold time paints.
    click_at: Option<Vec2>,
}

impl StrongholdGesture {
    /// The brush leaves the left button alone: a press on a held cell is
    /// waiting, a menu is open, or targeting has taken the button.
    pub fn blocks_left(&self) -> bool {
        self.press.is_some() || self.menu.is_some() || self.targeting.is_some() || self.ignore_left
    }

    pub fn blocks_right(&self) -> bool {
        self.press.is_some() || self.menu.is_some() || self.targeting.is_some() || self.ignore_right
    }

    /// Tell the player of a refusal, at the next frame.
    pub fn refuse(&mut self, message: &'static str) {
        self.pending_notice = Some(message);
    }

    /// Escape closes the menu or leaves targeting, and does nothing else.
    pub fn captures_escape(&self) -> bool {
        self.menu.is_some() || self.targeting.is_some()
    }

    pub(super) fn take_paint_from(&mut self) -> Option<Vec2> {
        self.paint_from.take()
    }

    pub(super) fn take_click(&mut self) -> Option<Vec2> {
        self.click_at.take()
    }

    fn close(&mut self) {
        self.menu = None;
        self.hover = None;
        self.targeting = None;
        self.press = None;
    }
}

/// The line the targeting mode shows while the cursor is over `cell`: what an
/// Attack ordered now from `from` would set out and meet, or `None` when the
/// cell is no legal target. `hostiles` gives each cell the hostile Defenders
/// stand in, with their count; `None` when the player cannot see them.
pub fn targeting_line(
    (attacks, strongholds, ground): (&Attacks, &Strongholds, &HeldGround),
    tuning: &Tuning,
    owner: SwarmId,
    from: IVec2,
    cell: IVec2,
    hostiles: Option<&[(IVec2, u32)]>,
) -> Option<Prompt> {
    attacks.check(strongholds, ground, owner, from, cell).ok()?;
    let (set_out, walking) = attacks.crowd(strongholds, owner, from)?;
    let hostile = hostiles.map(|hostiles| {
        hostile_defenders_near(
            cell,
            tuning.combat.threat_response_reach_cells,
            hostiles.iter().copied(),
        )
    });
    let odds = AttackOdds::new(
        set_out,
        walking,
        hostile,
        f64::from(defender_strength_multiplier(true, tuning)),
    );
    let tone = match odds.verdict {
        Some(Verdict::Good) => PromptTone::Good,
        Some(Verdict::Even) => PromptTone::Warning,
        Some(Verdict::Poor) => PromptTone::Refusal,
        None => PromptTone::Plain,
    };
    Some(Prompt {
        text: odds.line(cell),
        tone,
    })
}

#[derive(SystemParam)]
pub struct GestureWorld<'w, 's> {
    nanobots: Query<
        'w,
        's,
        (
            &'static NanobotType,
            &'static SwarmMember,
            &'static Transform,
            Option<&'static Health>,
        ),
        With<Nanobot>,
    >,
    ground: Option<Res<'w, HeldGround>>,
    strongholds: Option<ResMut<'w, Strongholds>>,
    attacks: Option<ResMut<'w, Attacks>>,
    tuning: Option<Res<'w, Tuning>>,
}

/// Opens the radial menu on a held press, and takes its pick and a targeting
/// click. Runs before the brush.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn stronghold_gesture_system(
    windows: Query<&Window>,
    cameras: Query<(&Transform, &Camera)>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    real: Res<Time<Real>>,
    (ui_handling, rules, outcome, menu): (
        Res<UiHandling>,
        Res<SessionRules>,
        Option<Res<MatchOutcome>>,
        Option<Res<ScenarioMenu>>,
    ),
    mut gesture: ResMut<StrongholdGesture>,
    mut world: GestureWorld,
    mut feedback: Option<ResMut<BrushFeedback>>,
    generation: Option<Res<SessionGeneration>>,
    mut session: Local<u64>,
) {
    let generation = generation.map_or(0, |generation| generation.0);
    if *session != generation {
        *session = generation;
        *gesture = StrongholdGesture::default();
    }
    gesture.paint_from = None;
    gesture.click_at = None;
    if let Some(feedback) = feedback.as_deref_mut() {
        feedback.notice = None;
        feedback.prompt = None;
    }
    let outcome = outcome.as_deref().copied().unwrap_or_default();
    let owner = rules.player_swarm;
    let enabled = owner.is_some()
        && outcome == MatchOutcome::InProgress
        && !menu.is_some_and(|menu| menu.blocks_world_input);
    let (Some(owner), true) = (owner, enabled) else {
        *gesture = StrongholdGesture::default();
        return;
    };
    let (Some(ground), Some(strongholds), Some(attacks)) = (
        world.ground.as_deref(),
        world.strongholds.as_deref_mut(),
        world.attacks.as_deref_mut(),
    ) else {
        return;
    };

    let left_down = mouse.pressed(MouseButton::Left);
    let right_down = mouse.pressed(MouseButton::Right);
    let left_began = left_down && !gesture.left_was_down;
    let right_began = right_down && !gesture.right_was_down;
    gesture.left_was_down = left_down;
    gesture.right_was_down = right_down;
    if !left_down {
        gesture.ignore_left = false;
    }
    if !right_down {
        gesture.ignore_right = false;
    }
    let mut notice = gesture.pending_notice.take();
    // A press that began on a button of the overlay is the button's: neither
    // the brush nor a gesture takes it, even once the button is gone.
    if left_began && ui_handling.is_pointer_over_ui {
        gesture.ignore_left = true;
    }
    // Targeting ends with its Stronghold.
    if let Some(from) = gesture.targeting
        && strongholds.get(owner, from).is_none()
    {
        gesture.targeting = None;
    }

    let window = windows.single().ok();
    let cursor = window.and_then(Window::cursor_position);
    let cursor_world =
        cursor
            .zip(cameras.single().ok())
            .and_then(|(cursor, (transform, camera))| {
                camera
                    .viewport_to_world_2d(&GlobalTransform::from(*transform), cursor)
                    .ok()
                    .filter(|position| position.is_finite())
            });
    let cursor_cell = cursor_world.map(get_zone_pos_from_world);

    if keys.just_pressed(KeyCode::Escape) && gesture.captures_escape() {
        gesture.close();
        gesture.ignore_left = mouse.pressed(MouseButton::Left);
    } else if gesture.menu.is_some() {
        if right_began {
            gesture.close();
            gesture.ignore_left = true;
            gesture.ignore_right = true;
        } else if let Some(open) = gesture.menu {
            // The cursor is where the press put it until it has moved: a
            // release that has not moved picks nothing.
            gesture.menu_moved |= cursor.is_some_and(|cursor| cursor != open.cursor);
            let hover = cursor
                .filter(|_| gesture.menu_moved)
                .and_then(|cursor| menu_segment_at(open.center, cursor));
            gesture.hover = hover;
            if !mouse.pressed(MouseButton::Left) {
                gesture.close();
                if let Some(choice) = hover.map(|segment| MENU_CHOICES[segment]) {
                    match choice {
                        MenuChoice::Share(share) => {
                            if let Err(refusal) = strongholds.set(ground, owner, open.cell, share) {
                                notice = Some(refusal.message());
                            }
                        }
                        MenuChoice::Reset => {
                            if let Err(StrongholdRefusal::NotAStronghold) =
                                strongholds.clear(owner, open.cell)
                            {
                                notice = Some(StrongholdRefusal::NotAStronghold.message());
                            }
                        }
                        MenuChoice::Attack => {
                            if strongholds
                                .get(owner, open.cell)
                                .is_some_and(|stronghold| stronghold.standing > 0)
                            {
                                gesture.targeting = Some(open.cell);
                            } else {
                                notice = Some(AttackRefusal::NobodyStanding.message());
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(from) = gesture.targeting {
        if right_began {
            gesture.targeting = None;
            gesture.ignore_right = true;
        } else if left_began && !ui_handling.is_pointer_over_ui {
            gesture.ignore_left = true;
            if let Some(cell) = cursor_cell {
                match attacks.order(strongholds, ground, owner, from, cell) {
                    Ok(()) => gesture.targeting = None,
                    Err(refusal) => notice = Some(refusal.message()),
                }
            }
        }
    } else if let Some(press) = gesture.press {
        let hold = world
            .tuning
            .as_deref()
            .map_or(0.35, |tuning| tuning.presentation.wheel_hold_seconds);
        if right_began {
            gesture.ignore_right = true;
        }
        if !mouse.pressed(MouseButton::Left) {
            gesture.press = None;
            gesture.click_at = Some(press.world);
        } else if cursor_cell != Some(press.cell) || !ground.is_held_by(press.cell, owner) {
            gesture.press = None;
            gesture.paint_from = Some(press.world);
        } else if real.elapsed_secs() - press.since >= hold
            && let Some(cursor) = cursor
        {
            // The whole ring stays inside the window.
            let low = Vec2::splat(MENU_HALF_SIZE);
            let high = window.map_or(cursor, Window::size) - low;
            let center = cursor.clamp(low, high.max(low));
            gesture.press = None;
            gesture.ignore_left = true;
            gesture.menu = Some(RadialMenu {
                cell: press.cell,
                center,
                cursor,
                opened: real.elapsed_secs(),
            });
            gesture.menu_moved = false;
            gesture.hover = None;
        }
    } else if left_began
        && !gesture.ignore_left
        && !ui_handling.is_pointer_over_ui
        && let (Some(cell), Some(world_position)) = (cursor_cell, cursor_world)
        && ground.is_held_by(cell, owner)
    {
        gesture.press = Some(Press {
            cell,
            world: world_position,
            since: real.elapsed_secs(),
        });
    }

    if let Some(feedback) = feedback.as_deref_mut() {
        feedback.notice = notice;
        if let Some(from) = gesture.targeting {
            let tuning = world.tuning.as_deref().cloned().unwrap_or_default();
            // The hostile Defenders by cell, only while the cursor is over a
            // cell that could be a target.
            let line = cursor_cell.and_then(|cell| {
                let hostiles = hostile_defender_cells(owner, world.nanobots.iter());
                targeting_line(
                    (&*attacks, &*strongholds, ground),
                    &tuning,
                    owner,
                    from,
                    cell,
                    Some(&hostiles),
                )
            });
            feedback.prompt = Some(line.unwrap_or_else(|| Prompt::plain(TARGETING_PROMPT)));
        }
    }
}
