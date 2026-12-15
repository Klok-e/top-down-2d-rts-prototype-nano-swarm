//! Offscreen evidence of held ground drawn as a growth, on real simulation
//! state: the player's ground around its Root with a cell that is still
//! spreading, a one-cell line whose last two cells are cut off early and late
//! in their withering, the Opponent Swarm's ground meeting it along a seam,
//! paint, structures and Nanobots on top, at close, middle and far zoom, and
//! four frames a quarter of a second apart.

use std::path::Path;

use bevy::prelude::*;
use image::{GenericImage, RgbaImage};
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    fly_camera::CameraZoom2d,
    growth::{GroundHistory, GrowthField},
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Filament, HeldCell, HeldGround, OwnerSwarm, PlannedKind, Root, StrategicController,
        Structure, StructureKind, Swarm, SwarmId, footprint_cells, nav_cell_center, world_to_cell,
    },
    navigation::CELL_WIDTH,
    resources::ResourceDeposit,
    scenario::cell_origin,
    session::SessionRules,
    ui::match_banner::MatchBannerRoot,
    zones::{ZoneMaterial, ZoneMaterialHandleComponent},
};

use crate::harness::{SCREENSHOT_DIR, TestContext, TestFlow};

const OPPONENT: SwarmId = SwarmId(1);
/// The player's line of ground north of its home; its last two cells are cut off.
const EARLY_CUT: IVec2 = IVec2::new(0, 5);
const LATE_CUT: IVec2 = IVec2::new(0, 6);
/// Joined to the player's ground just before the captures.
const SPREADING: IVec2 = IVec2::new(2, 1);
/// The Opponent Swarm's cells beside the player's line.
const OPPONENT_CELLS: [IVec2; 6] = [
    IVec2::new(1, 3),
    IVec2::new(1, 4),
    IVec2::new(2, 3),
    IVec2::new(2, 4),
    IVec2::new(3, 3),
    IVec2::new(3, 4),
];

/// Paint the swarms hold nothing under: a pending claim and Gather and Build
/// paint that is switched off.
const UNHELD_PAINT: [(SwarmId, IVec2, IntentKind); 5] = [
    (SwarmId::PLAYER, IVec2::new(1, -1), IntentKind::Gather),
    (SwarmId::PLAYER, IVec2::new(2, -1), IntentKind::Build),
    (SwarmId::PLAYER, IVec2::new(3, -1), IntentKind::Defend),
    (OPPONENT, IVec2::new(5, 3), IntentKind::Defend),
    (OPPONENT, IVec2::new(4, 5), IntentKind::Build),
];

/// Simulation seconds of each event.
const LATE_CUT_AT: f32 = 2.0;
const EARLY_CUT_AT: f32 = 44.0;
const JOIN_AT: f32 = 50.0;
const CAPTURE_AT: f32 = 51.5;
const STRIP_FRAMES: usize = 4;
const MAP_CENTRE: Vec2 = Vec2::new(6144.0, 6144.0);
const STRIP_STEP: f32 = 0.25;

fn centre(x: i32, y: i32) -> Vec2 {
    cell_origin(IVec2::new(x, y))
}

fn nav_cell(position: Vec2) -> IVec2 {
    (position / CELL_WIDTH).floor().as_ivec2()
}

/// Lays completed Filaments along four-connected paths, with the paint they
/// need, skipping navigation cells other structures or deposits occupy.
struct Layer<'w> {
    world: &'w mut World,
    owner: Entity,
    swarm: SwarmId,
}

impl Layer<'_> {
    fn occupied(&mut self, cell: IVec2) -> bool {
        let structures = self
            .world
            .query_filtered::<&Transform, With<Structure>>()
            .iter(self.world)
            .any(|transform| footprint_cells(transform).any(|other| other == cell));
        let deposits = self
            .world
            .query_filtered::<&Transform, With<ResourceDeposit>>()
            .iter(self.world)
            .any(|transform| {
                transform
                    .translation
                    .truncate()
                    .distance(nav_cell_center(cell))
                    < 90.0
            });
        structures || deposits
    }

    fn filament(&mut self, cell: IVec2) {
        if self.occupied(cell) {
            return;
        }
        self.world.resource_mut::<IntentGrid>().paint(
            world_to_cell(nav_cell_center(cell)),
            PlannedKind::Filament.placement_intent(),
            self.swarm,
        );
        self.world.spawn((
            Filament,
            OwnerSwarm(self.owner),
            Structure::new(StructureKind::Filament),
            PlannedKind::Filament
                .footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z)),
            Visibility::default(),
        ));
    }

    fn path(&mut self, points: &[Vec2]) {
        for pair in points.windows(2) {
            let (mut at, to) = (nav_cell(pair[0]), nav_cell(pair[1]));
            self.filament(at);
            while at != to {
                let delta = to - at;
                at += if delta.x != 0 {
                    IVec2::new(delta.x.signum(), 0)
                } else {
                    IVec2::new(0, delta.y.signum())
                };
                self.filament(at);
            }
        }
    }
}

fn swarm(world: &mut World, id: SwarmId) -> (Entity, Vec2) {
    let owner = world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find_map(|(entity, swarm)| (*swarm == id).then_some(entity))
        .expect("both swarms start");
    let root = world
        .query_filtered::<(&OwnerSwarm, &Transform), With<Root>>()
        .iter(world)
        .find_map(|(root_owner, transform)| {
            (root_owner.0 == owner).then_some(transform.translation.truncate())
        })
        .expect("every swarm starts with a Root");
    (owner, root)
}

fn setup_scene(world: &mut World) {
    for entity in world
        .query_filtered::<Entity, With<MatchBannerRoot>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.despawn(entity);
    }
    for entity in world
        .query_filtered::<Entity, With<Node>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.entity_mut(entity).insert(Visibility::Hidden);
    }
    for controller in world
        .query_filtered::<Entity, With<StrategicController>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.entity_mut(controller).remove::<StrategicController>();
    }
    let (owner, root) = swarm(world, SwarmId::PLAYER);
    let c = centre;
    let mut player = Layer {
        world,
        owner,
        swarm: SwarmId::PLAYER,
    };
    for path in [
        vec![root, c(0, 0)],
        vec![c(0, 0), c(-1, 0), c(-1, -1)],
        vec![c(0, 0), c(0, -1)],
        vec![c(0, 0), c(1, 0)],
        vec![
            c(0, 0),
            c(0, 1),
            c(0, 2),
            c(0, 3),
            c(0, 4),
            c(0, 5),
            c(0, 6),
        ],
        vec![c(0, 1), c(-1, 1)],
        vec![c(0, 1), c(1, 1)],
        vec![c(1, 0), c(1, 0) + Vec2::new(0.0, -200.0)],
        vec![c(-1, 1), c(-1, 1) + Vec2::new(0.0, 180.0)],
        vec![c(0, 2), c(0, 2) + Vec2::new(-170.0, 0.0)],
        vec![c(-1, 0), c(-1, 0) + Vec2::new(0.0, -150.0)],
    ] {
        player.path(&path);
    }

    let (owner, root) = swarm(world, OPPONENT);
    let mut opponent = Layer {
        world,
        owner,
        swarm: OPPONENT,
    };
    let corner = Vec2::new(c(2, 3).x, root.y);
    for path in [
        vec![root, corner, c(2, 3)],
        vec![c(2, 3), c(1, 3), c(1, 4)],
        vec![c(2, 3), c(2, 4)],
        vec![c(2, 3), c(3, 3), c(3, 4)],
        vec![c(2, 4), c(2, 4) + Vec2::new(0.0, 150.0)],
        vec![c(1, 3), c(1, 3) + Vec2::new(0.0, -160.0)],
    ] {
        opponent.path(&path);
    }
    let mut grid = world.resource_mut::<IntentGrid>();
    for (swarm, cell, kind) in UNHELD_PAINT {
        grid.paint(cell, kind, swarm);
    }
}

fn set_viewer(world: &mut World, viewer: Option<SwarmId>) {
    world.resource_mut::<SessionRules>().player_swarm = viewer;
}

/// Erase the paint under the player's Filaments in `cell`, so they stop
/// being operational and the line beyond is cut off from the Root.
fn cut(world: &mut World, cell: IVec2) {
    world.resource_mut::<IntentGrid>().erase(
        cell,
        PlannedKind::Filament.placement_intent(),
        SwarmId::PLAYER,
    );
}

fn join(world: &mut World) {
    let owner = swarm(world, SwarmId::PLAYER).0;
    Layer {
        world,
        owner,
        swarm: SwarmId::PLAYER,
    }
    .path(&[centre(1, 1), centre(SPREADING.x, SPREADING.y)]);
}

fn assert_scene(world: &mut World) {
    let root = nav_cell(swarm(world, SwarmId::PLAYER).1);
    let ground = world.resource::<HeldGround>();
    let held = |holder, cut_off| Some(HeldCell { holder, cut_off });
    for cell in [IVec2::ZERO, IVec2::new(0, 4), IVec2::new(-1, -1), SPREADING] {
        assert_eq!(ground.cell(cell), held(SwarmId::PLAYER, false), "{cell}");
    }
    for cell in [EARLY_CUT, LATE_CUT] {
        assert_eq!(ground.cell(cell), held(SwarmId::PLAYER, true), "{cell}");
    }
    for cell in OPPONENT_CELLS {
        assert_eq!(ground.cell(cell), held(OPPONENT, false), "{cell}");
    }
    let now = world.resource::<Time<Fixed>>().elapsed_secs();
    let history = world.resource::<GroundHistory>();
    let cover = |cell| history.cell(cell).expect("held").cover(now);
    assert!(
        cover(LATE_CUT) < 0.25,
        "late in its withering: {}",
        cover(LATE_CUT)
    );
    assert!(
        cover(EARLY_CUT) > 0.8,
        "early in its withering: {}",
        cover(EARLY_CUT)
    );
    assert!(
        (0.2..0.8).contains(&cover(SPREADING)),
        "still spreading: {}",
        cover(SPREADING)
    );
    let field = world.resource::<GrowthField>();
    assert!(
        field
            .trunk_at(root)
            .is_some_and(|trunk| trunk.root && trunk.live)
    );

    let handle = world
        .query::<&ZoneMaterialHandleComponent>()
        .single(world)
        .unwrap()
        .handle
        .clone();
    let paint = world
        .resource::<Assets<ZoneMaterial>>()
        .get(&handle)
        .unwrap();
    for (cell, kind, held) in [
        (IVec2::new(0, 2), IntentKind::Defend, true),
        (IVec2::new(-1, -1), IntentKind::Gather, true),
        (IVec2::ZERO, IntentKind::Build, true),
        (IVec2::new(3, -1), IntentKind::Defend, false),
        (IVec2::new(1, -1), IntentKind::Gather, false),
        (IVec2::new(2, -1), IntentKind::Build, false),
    ] {
        assert!(
            paint.shown_at(cell).unwrap().first & kind.bit() != 0,
            "{kind:?} at {cell}"
        );
        assert_eq!(paint.rows_held_at(cell), Some((held, false)), "{cell}");
    }
}

fn focus_camera(world: &mut World, center: Vec2, scale: f32) {
    let mut camera = world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>();
    for (mut transform, mut projection, mut zoom) in camera.iter_mut(world) {
        transform.translation.x = center.x;
        transform.translation.y = center.y;
        zoom.zoom = scale;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = scale;
        }
    }
}

enum Step {
    /// Run the simulation until this many simulated seconds have passed.
    RunUntil(f32),
    Act(fn(&mut World)),
    Shot(String, Vec2, f32),
}

fn steps() -> Vec<Step> {
    let mut steps = vec![
        Step::Act(setup_scene),
        Step::RunUntil(LATE_CUT_AT),
        Step::Act(|world| cut(world, LATE_CUT)),
        Step::RunUntil(EARLY_CUT_AT),
        Step::Act(|world| cut(world, EARLY_CUT)),
        Step::RunUntil(JOIN_AT),
        Step::Act(join),
        Step::RunUntil(CAPTURE_AT),
        Step::Act(assert_scene),
        Step::Shot("growth_close".into(), Vec2::new(420.0, 520.0), 2.3),
        Step::Shot("growth_paint_player".into(), Vec2::new(900.0, 120.0), 2.0),
        Step::Shot(
            "growth_cut_off_and_seam".into(),
            Vec2::new(700.0, 2700.0),
            2.6,
        ),
        Step::Shot("growth_root".into(), Vec2::new(300.0, 330.0), 1.0),
        Step::Shot("growth_middle".into(), Vec2::new(1000.0, 1800.0), 6.0),
        Step::Shot("growth_far".into(), MAP_CENTRE, 21.0),
        Step::Shot(
            "growth_paint_far_player".into(),
            Vec2::new(900.0, 1000.0),
            9.0,
        ),
        Step::Act(|world| set_viewer(world, None)),
        Step::Shot(
            "growth_paint_spectator".into(),
            Vec2::new(900.0, 120.0),
            2.0,
        ),
        Step::Shot(
            "growth_seam_spectator".into(),
            Vec2::new(1300.0, 2300.0),
            2.6,
        ),
        Step::Shot(
            "growth_paint_far_spectator".into(),
            Vec2::new(900.0, 1000.0),
            9.0,
        ),
        Step::Shot("growth_far_spectator".into(), MAP_CENTRE, 21.0),
        Step::Act(|world| set_viewer(world, Some(SwarmId::PLAYER))),
    ];
    for frame in 0..STRIP_FRAMES {
        steps.push(Step::RunUntil(CAPTURE_AT + STRIP_STEP * frame as f32));
        steps.push(Step::Shot(
            format!("growth_strip_{frame}"),
            centre(SPREADING.x, SPREADING.y) - Vec2::new(200.0, 0.0),
            1.3,
        ));
    }
    steps
}

#[derive(Resource)]
struct Script {
    steps: Vec<Step>,
    index: usize,
    settle: u32,
}

pub fn growth(ctx: &mut TestContext) -> TestFlow {
    let world = &mut *ctx.world;
    if ctx.frame == 0 {
        world.insert_resource(Script {
            steps: steps(),
            index: 0,
            settle: 0,
        });
    }
    let mut script = world.remove_resource::<Script>().expect("growth script");
    let flow = advance(world, &mut script);
    world.insert_resource(script);
    flow
}

fn advance(world: &mut World, script: &mut Script) -> TestFlow {
    loop {
        let Some(step) = script.steps.get(script.index) else {
            return TestFlow::Exit;
        };
        match step {
            Step::RunUntil(seconds) => {
                let now = world.resource::<Time<Fixed>>().elapsed_secs();
                // Close to the mark, step one fixed tick per update.
                let speed = if seconds - now > 1.0 { 4.0 } else { 1.0 };
                let mut time = world.resource_mut::<Time<Virtual>>();
                time.set_relative_speed(speed);
                if now + 1e-3 < *seconds {
                    time.unpause();
                    return TestFlow::Continue;
                }
                time.pause();
                script.index += 1;
            }
            Step::Act(act) => {
                act(world);
                script.index += 1;
            }
            Step::Shot(name, centre, scale) => {
                world.resource_mut::<Time<Virtual>>().pause();
                if script.settle == 0 {
                    focus_camera(world, *centre, *scale);
                }
                script.settle += 1;
                if script.settle < 3 {
                    return TestFlow::Continue;
                }
                script.settle = 0;
                script.index += 1;
                return TestFlow::Screenshot(name.clone());
            }
        }
    }
}

/// Lay the four strip frames side by side in `growth_strip.png`.
pub fn compose_strip(_last: &Path) -> Result<(), String> {
    let frames = (0..STRIP_FRAMES)
        .map(|frame| {
            image::open(Path::new(SCREENSHOT_DIR).join(format!("growth_strip_{frame}.png")))
                .map(|image| image.to_rgba8())
                .map_err(|error| format!("strip frame {frame}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (width, height) = frames[0].dimensions();
    let crop = 640.min(width);
    let gap = 6;
    let mut strip = RgbaImage::from_pixel(
        crop * STRIP_FRAMES as u32 + gap * (STRIP_FRAMES as u32 - 1),
        height,
        image::Rgba([255, 255, 255, 255]),
    );
    for (index, frame) in frames.iter().enumerate() {
        let view = image::imageops::crop_imm(frame, (width - crop) / 2, 0, crop, height).to_image();
        strip
            .copy_from(&view, index as u32 * (crop + gap), 0)
            .map_err(|error| error.to_string())?;
    }
    strip
        .save(Path::new(SCREENSHOT_DIR).join("growth_strip.png"))
        .map_err(|error| error.to_string())
}
