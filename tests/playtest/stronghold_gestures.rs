//! The player's Stronghold gestures on the mouse: a left press held on a held
//! cell opens the radial menu, a short press and a drag paint, and an Attack
//! is targeted with a click.

use bevy::{
    camera::{CameraProjection, RenderTargetInfo},
    prelude::*,
};
use top_down_2d_rts_prototype_nano_swarm::{
    MAP_HEIGHT, MAP_WIDTH,
    claim::ClaimGrid,
    nanobot::{
        Attacks, HeldGround, MatchOutcome, StrongholdMember, Strongholds, SwarmId,
        allocation::SHARES,
    },
    reachability::SwarmReachabilityMap,
    replay::MatchOrder,
    session::SessionRules,
    session_lifecycle::SessionGeneration,
    tuning::Tuning,
    ui::{UiHandling, check_ui_interaction},
    zones::{
        BrushFeedback, MENU_CHOICES, MenuChoice, PromptTone, StrongholdGesture, menu_segment_at,
        stronghold_gesture_system, targeting_line, zone_brush_system,
    },
};

#[path = "../common/mod.rs"]
mod common;

use common::cell_world_center;

const PLAYER: SwarmId = SwarmId::PLAYER;
/// The player's held cells, west to east.
const HELD: [IVec2; 2] = [IVec2::new(0, 1), IVec2::new(1, 1)];
/// A third held cell, north of the first.
const BEHIND: IVec2 = IVec2::new(0, 2);
/// A cell the opponent holds, east of the player's ground.
const HOSTILE: IVec2 = IVec2::new(2, 1);
/// A cell nobody holds.
const FREE: IVec2 = IVec2::new(0, 5);
const WINDOW: Vec2 = Vec2::new(1280.0, 720.0);
const CENTER: Vec2 = Vec2::new(640.0, 360.0);

struct Scene {
    app: App,
    player_ground: common::HeldCellsFixture,
    camera: Entity,
    window: Entity,
}

fn start() -> Scene {
    let mut app = common::sim_app_with_held_ground();
    let grid = ClaimGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32);
    let reachability = SwarmReachabilityMap::new(&grid, [], [(PLAYER, Vec2::ZERO)])
        .expect("the empty map has a reachable player home");
    app.insert_resource(grid)
        .insert_resource(reachability)
        .insert_resource(UiHandling::default())
        .insert_resource(MatchOutcome::InProgress)
        .insert_resource(SessionRules::default())
        .init_resource::<SessionGeneration>()
        .init_resource::<BrushFeedback>()
        .init_resource::<StrongholdGesture>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_systems(Update, check_ui_interaction)
        .add_systems(
            PostUpdate,
            (stronghold_gesture_system, zone_brush_system).chain(),
        );
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = u32::MAX;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    let player_ground = common::hold_cells(&mut app, swarm, &[HELD[0], HELD[1], BEHIND]);
    common::hold_cells(&mut app, opponent, &[HOSTILE]);
    for _ in 0..12 {
        app.update();
    }
    let window = app
        .world_mut()
        .spawn(Window {
            resolution: (1280, 720).into(),
            ..default()
        })
        .id();
    let camera = app
        .world_mut()
        .spawn((
            Camera2d,
            Transform::from_translation(cell_world_center(HELD[0]).extend(0.0)),
            GlobalTransform::default(),
        ))
        .id();
    let mut entity = app.world_mut().entity_mut(camera);
    let mut camera_component = entity.get_mut::<Camera>().unwrap();
    camera_component.computed.target_info = Some(RenderTargetInfo {
        physical_size: UVec2::new(1280, 720),
        scale_factor: 1.0,
    });
    let mut projection = OrthographicProjection::default_2d();
    projection.update(WINDOW.x, WINDOW.y);
    camera_component.computed.clip_from_view = projection.get_clip_from_view();
    let mut scene = Scene {
        app,
        player_ground,
        camera,
        window,
    };
    scene.cursor(CENTER);
    scene.update(1);
    scene
}

impl Scene {
    fn cursor(&mut self, position: Vec2) {
        self.app
            .world_mut()
            .entity_mut(self.window)
            .get_mut::<Window>()
            .unwrap()
            .set_cursor_position(Some(position));
    }

    /// Put the cursor over the centre of `cell`.
    fn cursor_over(&mut self, cell: IVec2) {
        let looking = self
            .app
            .world()
            .get::<Transform>(self.camera)
            .unwrap()
            .translation
            .truncate();
        let offset = cell_world_center(cell) - looking;
        self.cursor(CENTER + Vec2::new(offset.x, -offset.y));
    }

    fn look_at(&mut self, cell: IVec2) {
        self.app
            .world_mut()
            .get_mut::<Transform>(self.camera)
            .unwrap()
            .translation = cell_world_center(cell).extend(0.0);
        self.cursor(CENTER);
    }

    fn update(&mut self, times: usize) {
        for _ in 0..times {
            self.app.update();
        }
    }

    fn press(&mut self, button: MouseButton) {
        self.app
            .world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(button);
    }

    /// Release `button`, clearing what the previous frame pressed.
    fn release(&mut self, button: MouseButton) {
        self.app
            .world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(button);
    }

    /// Run one frame as the engine does: the "just" sets cover only it.
    fn frame(&mut self) {
        self.app.update();
        self.app
            .world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        self.app
            .world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
    }

    fn frames(&mut self, times: usize) {
        for _ in 0..times {
            self.frame();
        }
    }

    fn claimed(&self, cell: IVec2) -> bool {
        self.app
            .world()
            .resource::<ClaimGrid>()
            .cell(cell)
            .unwrap()
            .is_claimed_by(PLAYER)
    }

    fn gesture(&self) -> &StrongholdGesture {
        self.app.world().resource::<StrongholdGesture>()
    }

    fn share(&self, cell: IVec2) -> Option<u32> {
        self.app
            .world()
            .resource::<Strongholds>()
            .get(PLAYER, cell)
            .map(|stronghold| stronghold.share)
    }

    /// Press on the first held cell and keep the button down until the menu opens.
    fn open_menu(&mut self) {
        self.cursor(CENTER);
        self.press(MouseButton::Left);
        self.frames(30);
        assert!(self.gesture().menu.is_some(), "the menu is open");
    }

    /// Move the cursor over segment `index` of the open menu.
    fn aim_at(&mut self, index: usize) {
        let menu = self.gesture().menu.unwrap();
        let angle = (index as f32 * 60.0).to_radians();
        self.cursor(menu.center + Vec2::new(angle.sin(), -angle.cos()) * 79.0);
        self.frame();
        assert_eq!(self.gesture().hover, Some(index));
    }

    /// Release the left button over segment `index`.
    fn pick(&mut self, index: usize) {
        self.aim_at(index);
        self.release(MouseButton::Left);
        self.frames(2);
    }

    /// Call `count` Defenders to the Stronghold at the first held cell.
    fn call_defenders(&mut self, count: usize) {
        for index in 0..count {
            let defender = common::spawn_stationary_defender_at(
                &mut self.app,
                cell_world_center(HELD[0]) + Vec2::new(index as f32 * 24.0 - 48.0, 0.0),
                PLAYER,
            );
            self.app
                .world_mut()
                .entity_mut(defender)
                .insert(StrongholdMember { cell: HELD[0] });
        }
    }
}

#[test]
fn the_ring_is_cut_into_six_sectors_clockwise_from_the_top() {
    let center = Vec2::new(300.0, 300.0);
    for index in 0..6 {
        let angle = (index as f32 * 60.0).to_radians();
        let at = center + Vec2::new(angle.sin(), -angle.cos()) * 79.0;
        assert_eq!(menu_segment_at(center, at), Some(index));
    }
    assert_eq!(
        menu_segment_at(center, center),
        None,
        "the middle is no segment"
    );
    assert_eq!(
        menu_segment_at(center, center + Vec2::new(0.0, -200.0)),
        None
    );
    assert_eq!(MENU_CHOICES[2], MenuChoice::Share(20));
    assert_eq!(MENU_CHOICES[..4].len(), SHARES.len());
}

#[test]
fn a_press_held_on_a_held_cell_opens_the_menu_and_paints_nothing() {
    let mut scene = start();
    scene.press(MouseButton::Left);
    scene.frames(5);
    assert!(scene.gesture().menu.is_none(), "not yet held long enough");
    scene.frames(25);
    let menu = scene.gesture().menu.expect("the menu opens");
    assert_eq!(menu.cell, HELD[0]);
    assert!(!scene.claimed(HELD[0]), "the press painted nothing");
    scene.release(MouseButton::Left);
    scene.frames(2);
    assert!(scene.gesture().menu.is_none(), "released over no segment");
    assert!(!scene.claimed(HELD[0]));
    assert_eq!(scene.share(HELD[0]), None);
}

#[test]
fn the_hold_time_is_a_tuning_value() {
    let mut scene = start();
    scene
        .app
        .world_mut()
        .resource_mut::<Tuning>()
        .presentation
        .wheel_hold_seconds = 2.0;
    scene.press(MouseButton::Left);
    scene.frames(60);
    assert!(scene.gesture().menu.is_none());
    scene.frames(80);
    assert!(scene.gesture().menu.is_some());
}

#[test]
fn each_segment_does_what_it_shows() {
    for (index, share) in SHARES.into_iter().enumerate() {
        let mut scene = start();
        scene.open_menu();
        scene.pick(index);
        assert_eq!(scene.share(HELD[0]), Some(share));
        assert!(scene.gesture().menu.is_none());
        assert!(!scene.claimed(HELD[0]), "a pick paints nothing");
    }

    // Reset takes the share away.
    let mut scene = start();
    common::record_orders(&mut scene.app);
    scene.open_menu();
    scene.pick(0);
    assert_eq!(scene.share(HELD[0]), Some(5));
    scene.release(MouseButton::Left);
    scene.frames(2);
    scene.open_menu();
    scene.pick(5);
    assert_eq!(scene.share(HELD[0]), None);
    assert_eq!(
        common::logged_orders(&scene.app),
        [
            MatchOrder::Stronghold {
                cell: HELD[0],
                share: 5
            },
            MatchOrder::ClearStronghold(HELD[0]),
        ]
    );

    // Releasing elsewhere changes nothing.
    let mut scene = start();
    scene.open_menu();
    let center = scene.gesture().menu.unwrap().center;
    scene.cursor(center + Vec2::new(250.0, 0.0));
    scene.frame();
    scene.release(MouseButton::Left);
    scene.frames(2);
    assert!(scene.gesture().menu.is_none());
    assert_eq!(scene.share(HELD[0]), None);
}

#[test]
fn a_share_that_would_pass_a_hundred_percent_is_refused_with_a_notice() {
    let mut scene = start();
    scene.look_at(HELD[0]);
    for (cell, share) in [(HELD[1], 50), (BEHIND, 50)] {
        scene
            .app
            .world_mut()
            .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
                strongholds
                    .set(
                        world
                            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>(
                            ),
                        PLAYER,
                        cell,
                        share,
                    )
                    .unwrap();
            });
    }
    scene.open_menu();
    scene.aim_at(0);
    scene.release(MouseButton::Left);
    scene.frame();
    assert_eq!(
        scene.app.world().resource::<BrushFeedback>().notice,
        Some("Shares are at most 100 percent in all")
    );
}

#[test]
fn a_short_press_paints_its_cell() {
    let mut scene = start();
    scene.press(MouseButton::Left);
    scene.frames(3);
    assert!(!scene.claimed(HELD[0]), "it waits for the hold time");
    scene.release(MouseButton::Left);
    scene.frames(2);
    assert!(scene.claimed(HELD[0]));
    assert!(scene.gesture().menu.is_none());
}

#[test]
fn a_drag_from_a_held_cell_paints_that_cell_and_on() {
    let mut scene = start();
    scene.press(MouseButton::Left);
    scene.frames(3);
    assert!(!scene.claimed(HELD[0]));
    scene.cursor_over(HELD[1]);
    scene.frames(2);
    assert!(scene.claimed(HELD[0]), "the pressed cell");
    assert!(scene.claimed(HELD[1]), "and the one the cursor moved to");
    assert!(scene.gesture().menu.is_none());
}

#[test]
fn a_press_on_a_cell_the_player_does_not_hold_paints_at_once() {
    let mut scene = start();
    scene.look_at(FREE);
    scene.press(MouseButton::Left);
    scene.frame();
    assert!(scene.claimed(FREE));
}

#[test]
fn the_right_button_still_releases_and_a_wheel_press_changes_nothing() {
    let mut scene = start();
    scene
        .app
        .world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(HELD[0], PLAYER);
    scene.press(MouseButton::Right);
    scene.frames(2);
    assert!(!scene.claimed(HELD[0]));
    scene.release(MouseButton::Right);
    scene.frames(2);

    scene
        .app
        .world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(HELD[0], PLAYER);
    scene.press(MouseButton::Middle);
    scene.frames(40);
    assert!(scene.claimed(HELD[0]));
    assert!(scene.gesture().menu.is_none());
}

#[test]
fn the_attack_icon_is_refused_while_nobody_stands_in_the_stronghold() {
    let mut scene = start();
    scene.open_menu();
    scene.pick(2);
    assert_eq!(scene.share(HELD[0]), Some(20));
    scene.release(MouseButton::Left);
    scene.frames(2);
    scene.open_menu();
    scene.aim_at(4);
    scene.release(MouseButton::Left);
    scene.frame();
    assert!(scene.gesture().targeting.is_none());
    assert_eq!(
        scene.app.world().resource::<BrushFeedback>().notice,
        Some("No Defender stands in the Stronghold yet: wait for the called ones to walk in")
    );
}

/// A Stronghold at the first held cell with Defenders standing in it, and the
/// Attack icon picked.
fn targeting() -> Scene {
    let mut scene = start();
    scene.open_menu();
    scene.pick(3);
    scene.release(MouseButton::Left);
    scene.call_defenders(4);
    scene.frames(3);
    assert_eq!(
        scene
            .app
            .world()
            .resource::<Strongholds>()
            .get(PLAYER, HELD[0])
            .unwrap()
            .standing,
        4
    );
    scene.open_menu();
    scene.pick(4);
    assert_eq!(scene.gesture().targeting, Some(HELD[0]));
    scene
}

#[test]
fn targeting_shows_what_would_set_out_and_meet_over_a_hostile_cell_and_the_plain_prompt_elsewhere()
{
    let mut scene = targeting();
    scene.release(MouseButton::Left);
    // Three hostile Defenders in the target and one four cells beyond the
    // Threat response reach.
    for at in [HOSTILE, HOSTILE, HOSTILE, HOSTILE + IVec2::new(4, 0)] {
        common::spawn_stationary_defender_at(&mut scene.app, cell_world_center(at), SwarmId(1));
    }
    scene.look_at(HELD[1]);
    scene.cursor_over(HOSTILE);
    scene.frames(2);
    let prompt = scene
        .app
        .world()
        .resource::<BrushFeedback>()
        .prompt
        .clone()
        .unwrap();
    assert_eq!(
        prompt.text,
        "Attack 2,1: 4 set out against 3 nearby: poor odds: 6 needed"
    );
    assert_eq!(prompt.tone, PromptTone::Refusal);

    // A cell the player holds is no target: the instruction stays.
    scene.cursor_over(HELD[1]);
    scene.frames(2);
    let prompt = scene
        .app
        .world()
        .resource::<BrushFeedback>()
        .prompt
        .clone()
        .unwrap();
    assert_eq!(
        prompt.text,
        top_down_2d_rts_prototype_nano_swarm::zones::TARGETING_PROMPT
    );
    assert_eq!(prompt.tone, PromptTone::Plain);
}

#[test]
fn a_cell_that_is_no_target_is_judged_before_any_defender_is_counted() {
    let scene = targeting();
    let world = scene.app.world();
    let tuning = Tuning::default();
    let line = targeting_line(
        (
            world.resource::<Attacks>(),
            world.resource::<Strongholds>(),
            world.resource::<HeldGround>(),
        ),
        &tuning,
        PLAYER,
        HELD[0],
        HELD[1],
        || panic!("a cell the player holds needs no count of Defenders"),
    );
    assert!(line.is_none());
}

#[test]
fn after_the_attack_icon_the_next_click_on_a_hostile_cell_orders_the_attack_and_paints_nothing() {
    let mut scene = targeting();
    common::record_orders(&mut scene.app);
    scene.release(MouseButton::Left);
    scene.frames(2);
    assert_eq!(
        scene
            .app
            .world()
            .resource::<BrushFeedback>()
            .prompt
            .as_ref()
            .map(|prompt| prompt.text.as_str()),
        Some(top_down_2d_rts_prototype_nano_swarm::zones::TARGETING_PROMPT)
    );

    // A click on a cell that is not hostile is refused and keeps targeting.
    scene.cursor_over(HELD[1]);
    scene.press(MouseButton::Left);
    scene.frame();
    assert_eq!(scene.gesture().targeting, Some(HELD[0]));
    assert!(!scene.claimed(HELD[1]), "targeting paints nothing");
    scene.release(MouseButton::Left);
    scene.frames(2);

    scene.look_at(HELD[1]);
    scene.cursor_over(HOSTILE);
    scene.press(MouseButton::Left);
    scene.frames(2);
    assert!(scene.gesture().targeting.is_none());
    let attacks = scene.app.world().resource::<Attacks>();
    assert_eq!(attacks.target_of(PLAYER, HELD[0]), Some(HOSTILE));
    assert!(!scene.claimed(HOSTILE));
    assert!(
        !scene
            .app
            .world()
            .resource::<BrushFeedback>()
            .held_by_another
    );
    scene.release(MouseButton::Left);
    scene.frames(2);
    assert!(
        !scene.claimed(HELD[0]),
        "the ordering click painted nothing"
    );
    assert_eq!(
        common::logged_orders(&scene.app),
        [MatchOrder::Attack {
            from: HELD[0],
            target: HOSTILE
        }]
    );
}

#[test]
fn escape_and_a_right_click_leave_targeting_and_do_nothing_else() {
    let mut scene = targeting();
    scene.release(MouseButton::Left);
    scene.frames(2);
    scene
        .app
        .world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Escape);
    scene.frame();
    assert!(scene.gesture().targeting.is_none());
    assert!(
        !scene.gesture().captures_escape(),
        "the next Escape is the menu's"
    );

    // A right click on a claimed cell leaves targeting and releases no claim.
    let mut scene = targeting();
    scene.release(MouseButton::Left);
    scene.frames(2);
    scene
        .app
        .world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(HELD[0], PLAYER);
    scene.cursor(CENTER);
    scene.press(MouseButton::Right);
    scene.frames(3);
    assert!(scene.gesture().targeting.is_none());
    assert!(scene.claimed(HELD[0]), "the right click released nothing");
    scene.release(MouseButton::Right);
    scene.frames(2);
    scene.press(MouseButton::Right);
    scene.frames(2);
    assert!(
        !scene.claimed(HELD[0]),
        "the next right click releases as before"
    );
}

#[test]
fn a_new_session_closes_the_menu_and_targeting() {
    let mut scene = targeting();
    assert!(scene.gesture().targeting.is_some());
    scene.app.world_mut().resource_mut::<SessionGeneration>().0 += 1;
    scene.release(MouseButton::Left);
    scene.frames(2);
    assert!(scene.gesture().targeting.is_none());
    assert!(scene.gesture().menu.is_none());
}

#[test]
fn a_hold_near_a_window_corner_released_without_moving_picks_nothing() {
    for (corner, expected) in [
        (Vec2::new(70.0, 70.0), "top left"),
        (Vec2::new(WINDOW.x - 70.0, WINDOW.y - 70.0), "bottom right"),
        (Vec2::new(40.0, 360.0), "left edge"),
    ] {
        let mut scene = start();
        // Move the camera so that the first held cell lies under `corner`.
        let offset = corner - CENTER;
        scene
            .app
            .world_mut()
            .get_mut::<Transform>(scene.camera)
            .unwrap()
            .translation =
            (cell_world_center(HELD[0]) - Vec2::new(offset.x, -offset.y)).extend(0.0);
        scene.cursor(corner);
        scene.frame();
        scene.press(MouseButton::Left);
        scene.frames(30);
        let menu = scene
            .gesture()
            .menu
            .unwrap_or_else(|| panic!("{expected}: menu opens"));
        assert!(
            menu_segment_at(menu.center, corner).is_some(),
            "{expected}: the clamped ring lies under the cursor, so a picking release would pick"
        );
        scene.release(MouseButton::Left);
        scene.frames(2);
        assert!(scene.gesture().menu.is_none(), "{expected}");
        assert_eq!(scene.share(HELD[0]), None, "{expected}: nothing picked");
        assert!(!scene.claimed(HELD[0]), "{expected}");
    }
}

#[test]
fn a_right_press_during_a_left_hold_releases_nothing() {
    let mut scene = start();
    scene
        .app
        .world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(HELD[0], PLAYER);
    scene.press(MouseButton::Left);
    scene.frames(3);
    scene.press(MouseButton::Right);
    scene.frames(3);
    assert!(
        scene.claimed(HELD[0]),
        "the cell being pressed stays claimed"
    );
}

#[test]
fn a_hold_on_a_cell_that_is_no_longer_held_paints_it_as_an_ordinary_press() {
    let mut scene = start();
    scene.press(MouseButton::Left);
    scene.frames(3);
    // BEHIND hangs off the first cell, so the first cell is the one to lose.
    scene.player_ground.release(&mut scene.app, HELD[0]);
    scene.frames(30);
    assert!(
        scene.gesture().menu.is_none(),
        "no menu on a cell nobody holds"
    );
    assert!(scene.claimed(HELD[0]), "the press painted the cell instead");
}

#[test]
fn targeting_ends_when_its_stronghold_is_cleared() {
    let mut scene = targeting();
    scene.release(MouseButton::Left);
    scene.frames(2);
    assert_eq!(scene.gesture().targeting, Some(HELD[0]));
    scene
        .app
        .world_mut()
        .resource_mut::<Strongholds>()
        .clear(PLAYER, HELD[0])
        .unwrap();
    scene.frames(2);
    assert!(scene.gesture().targeting.is_none());
    assert_eq!(
        scene.app.world().resource::<BrushFeedback>().prompt,
        None,
        "the prompt goes with it"
    );
}
