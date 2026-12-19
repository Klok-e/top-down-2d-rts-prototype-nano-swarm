use bevy::prelude::*;

use super::{
    BrushFeedback, BrushHover, ClaimError, StrongholdGesture, apply_player_claim,
    get_zone_pos_from_world,
};
use crate::{
    ZONE_BLOCK_SIZE,
    claim::{ClaimAction, ClaimGrid},
    fly_camera::FlyCamera2d,
    nanobot::{HeldGround, MatchOutcome},
    reachability::SwarmReachabilityMap,
    replay::{MatchOrder, MatchRecorder, OrderSource},
    session::SessionRules,
    ui::{UiHandling, scenario_menu::ScenarioMenu},
};

pub struct BrushSample {
    position: Vec2,
    action: ClaimAction,
    view_revision: u64,
}

/// Claims or releases, by mouse button, the cells crossed by the mouse stroke.
#[allow(clippy::too_many_arguments)]
pub fn zone_brush_system(
    windows: Query<&Window>,
    mouse: Res<ButtonInput<MouseButton>>,
    ui_handling: Res<UiHandling>,
    outcome: Option<Res<MatchOutcome>>,
    cameras: Query<(&Transform, &Camera, Option<&FlyCamera2d>)>,
    mut grid: ResMut<ClaimGrid>,
    (reachability, ground): (Option<Res<SwarmReachabilityMap>>, Option<Res<HeldGround>>),
    menu: Option<Res<ScenarioMenu>>,
    rules: Res<SessionRules>,
    mut previous: Local<Option<BrushSample>>,
    mut feedback: Option<ResMut<BrushFeedback>>,
    mut gesture: Option<ResMut<StrongholdGesture>>,
    mut recorder: Option<ResMut<MatchRecorder>>,
) {
    let previous_sample = previous.take();
    let outcome = outcome.as_deref().copied().unwrap_or_default();
    let enabled = rules.player_swarm.is_some()
        && outcome == MatchOutcome::InProgress
        && !menu.is_some_and(|menu| menu.blocks_world_input);
    if let Some(feedback) = feedback.as_deref_mut() {
        *feedback = BrushFeedback {
            enabled,
            notice: feedback.notice,
            prompt: feedback.prompt.take(),
            ..default()
        };
    }
    if !enabled || ui_handling.is_pointer_over_ui {
        return;
    }
    let (Some(owner), Some(reachability)) = (rules.player_swarm, reachability) else {
        return;
    };
    let (Ok(window), Ok((transform, camera, movement))) = (windows.single(), cameras.single())
    else {
        return;
    };
    // The game camera has no parent. UI layout runs before transform propagation.
    let camera_pose = GlobalTransform::from(*transform);
    let Some(position) = window
        .cursor_position()
        .and_then(|cursor| camera.viewport_to_world_2d(&camera_pose, cursor).ok())
        .filter(|position| position.is_finite())
    else {
        return;
    };
    let cell = get_zone_pos_from_world(position);
    if !grid.in_bounds(cell) {
        return;
    }
    // A press on a cell the player holds waits for a Stronghold gesture to
    // take it or leave it to the brush, which then paints from the press.
    let (blocks_left, blocks_right, paint_from, click) =
        gesture
            .as_deref_mut()
            .map_or((false, false, None, None), |gesture| {
                (
                    gesture.blocks_left(),
                    gesture.blocks_right(),
                    gesture.take_paint_from(),
                    gesture.take_click(),
                )
            });
    let gesture = [
        (MouseButton::Left, ClaimAction::Claim, blocks_left),
        (MouseButton::Right, ClaimAction::Release, blocks_right),
    ]
    .into_iter()
    .find(|(button, _, blocked)| !blocked && mouse.pressed(*button))
    .map(|(button, action, _)| (button, action));
    if let Some(feedback) = feedback.as_deref_mut() {
        feedback.hover = Some(BrushHover {
            cell,
            accepts_action: gesture.is_some_and(|(_, action)| action == ClaimAction::Release)
                || (reachability.contains(owner, cell, &grid)
                    && !ground.as_deref().is_some_and(|ground| {
                        ground.holder(cell).is_some_and(|holder| holder != owner)
                    })),
        });
        feedback.active_gesture = gesture.is_some();
    }
    let mut refusals = Refusals::default();
    let mut apply = |grid: &mut ClaimGrid, cell: IVec2, action: ClaimAction| {
        // The brush edits its cell again every frame. Claiming a cell the swarm
        // claims by itself makes the claim the player's, which changes no owner.
        let claim =
            |grid: &ClaimGrid| (grid.claim_class(owner, cell), grid.is_refused(cell, owner));
        let before = claim(grid);
        refusals.note(apply_player_claim(
            grid,
            &reachability,
            ground.as_deref(),
            outcome,
            *rules,
            cell,
            action,
        ));
        if claim(grid) != before
            && let Some(recorder) = &mut recorder
        {
            let order = match action {
                ClaimAction::Claim => MatchOrder::Claim(cell),
                ClaimAction::Release => MatchOrder::Release(cell),
            };
            recorder.record(owner, OrderSource::Player, order);
        }
    };
    // A press released before the hold time paints its cell.
    if let Some(click) = click {
        apply(
            &mut grid,
            get_zone_pos_from_world(click),
            ClaimAction::Claim,
        );
    }
    if let Some((button, action)) = gesture {
        let view_revision = movement.map_or(0, |movement| movement.view_revision);
        let start = previous_sample
            .filter(|sample| {
                sample.action == action
                    && sample.view_revision == view_revision
                    && !mouse.just_pressed(button)
                    && !reachability.is_changed()
            })
            .map_or(paint_from.unwrap_or(position), |sample| sample.position);
        *previous = Some(BrushSample {
            position,
            action,
            view_revision,
        });
        for cell in crossed_cells(start, position) {
            apply(&mut grid, cell, action);
        }
    }
    if let Some(mut feedback) = feedback {
        feedback.unreachable |= refusals.unreachable;
        feedback.held_by_another |= refusals.held_by_another;
    }
}

#[derive(Default)]
struct Refusals {
    unreachable: bool,
    held_by_another: bool,
}

impl Refusals {
    fn note(&mut self, result: Result<bool, ClaimError>) {
        match result {
            Err(ClaimError::Unreachable) => self.unreachable = true,
            Err(ClaimError::HeldByAnother) => self.held_by_another = true,
            _ => {}
        }
    }
}

fn crossed_cells(start: Vec2, end: Vec2) -> impl Iterator<Item = IVec2> {
    let mut current = get_zone_pos_from_world(start);
    let target = get_zone_pos_from_world(end);
    let step = (target - current).signum();
    let delta = end - start;
    let mut finished = false;
    std::iter::from_fn(move || {
        if finished {
            return None;
        }
        let cell = current;
        finished = current == target;
        if !finished {
            // Compare where the pointer segment crosses the next edge on each axis.
            let next_edge = (current + step.max(IVec2::ZERO)).as_vec2() * ZONE_BLOCK_SIZE;
            let t = (next_edge - start) / delta;
            let x = if current.x == target.x {
                f32::INFINITY
            } else {
                t.x
            };
            let y = if current.y == target.y {
                f32::INFINITY
            } else {
                t.y
            };
            if x <= y {
                current.x += step.x;
            }
            if y <= x {
                current.y += step.y;
            }
        }
        Some(cell)
    })
}
