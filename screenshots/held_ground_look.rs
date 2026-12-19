//! Offscreen evidence of the look of held ground on real simulation state.
//!
//! - `still_ground`: two swarms' unchanging ground, drawn five simulated
//!   seconds apart, gives identical frames.
//! - `held_ground_look_<setting>`: the same four scenes under each of three
//!   settings of the growth's tuning keys, from the quietest to the strongest:
//!   live ground close up with Workers, Haulers and Defenders on it, the two
//!   swarms' ground meeting at a front from far out, a cell part-way through
//!   capture, and a cut-off group part-way through withering beside live
//!   ground. The frames are `held_ground_look_<setting>_<scene>.png`.

use std::{collections::HashSet, path::Path};

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z, ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    fly_camera::CameraZoom2d,
    growth::GroundHistory,
    nanobot::{
        Commitment, Filament, Health, HeldCell, HeldGround, Nanobot, NanobotType, OwnerSwarm,
        PlannedKind, StrategicController, Structure, StructureKind, Swarm, SwarmId, SwarmMember,
        VelocityComponent, nav_cell_center, world_to_cell,
    },
    navigation::CELL_WIDTH,
    terrain::RockFormation,
    tuning::{GrowthTuning, Tuning},
    ui::match_banner::MatchBannerRoot,
};

use crate::harness::{
    SCREENSHOT_DIR, TestContext, TestFlow, clear_claims, clear_nanobots_and_sprite_entities,
};

/// The player's block of live ground, west of the front.
pub(crate) const PLAYER_BLOCK: (IVec2, IVec2) = (IVec2::new(3, 4), IVec2::new(7, 7));
/// The Opponent Swarm's block, east of the front.
pub(crate) const OPPONENT_BLOCK: (IVec2, IVec2) = (IVec2::new(8, 4), IVec2::new(11, 7));
/// Joined to the player's block by its south cell, until that cell's claim
/// is released and the group is cut off.
pub(crate) const CUT_GROUP: [IVec2; 3] = [IVec2::new(5, 8), IVec2::new(5, 9), IVec2::new(6, 9)];
/// Claimed and held part-way through the scene.
const CAPTURED: IVec2 = IVec2::new(3, 8);
/// Claimed when the captured cell is, and still pending.
const PENDING: IVec2 = IVec2::new(3, 9);
/// Ticks a withering Filament lasts in the look scenes, fewer than in a
/// match so that the scenes run quickly.
const WITHER_TICKS: u32 = 2400;
/// How far through capture and withering the frames are taken.
const CAPTURE_SHOWN: f32 = 0.4;
const WITHER_SHOWN: f32 = 0.5;
/// Simulation seconds between the two frames of still ground.
const STILL_GAP: f32 = 5.0;

/// The three settings the maintainer chooses among; the middle one ships.
const SETTINGS: [(&str, GrowthTuning); 3] = [
    (
        "quiet",
        GrowthTuning {
            thread_brightness: 0.15,
            wash_brightness: 0.03,
            wire_brightness: 0.25,
            withering_wire_brightness: 0.1,
            capture_seconds: 16.0,
            capture_strength: 0.02,
            wither_strength: 0.5,
            interior_wire_dimming: 0.0,
            interior_growth_dimming: 0.0,
            cut_off_edge_brightness: 0.7,
            cut_off_pulse_strength: 0.2,
            cut_off_pulse_seconds: 2.0,
        },
    ),
    (
        "middle",
        GrowthTuning {
            thread_brightness: 0.35,
            wash_brightness: 0.06,
            wire_brightness: 0.45,
            withering_wire_brightness: 0.2,
            capture_seconds: 10.0,
            capture_strength: 0.05,
            wither_strength: 0.8,
            interior_wire_dimming: 0.0,
            interior_growth_dimming: 0.0,
            cut_off_edge_brightness: 0.7,
            cut_off_pulse_strength: 0.2,
            cut_off_pulse_seconds: 2.0,
        },
    ),
    (
        "strong",
        GrowthTuning {
            thread_brightness: 0.7,
            wash_brightness: 0.12,
            wire_brightness: 0.8,
            withering_wire_brightness: 0.35,
            capture_seconds: 6.0,
            capture_strength: 0.1,
            wither_strength: 1.0,
            interior_wire_dimming: 0.0,
            interior_growth_dimming: 0.0,
            cut_off_edge_brightness: 0.7,
            cut_off_pulse_strength: 0.2,
            cut_off_pulse_seconds: 2.0,
        },
    ),
];

/// How far east of the cell's centre column `x`'s branch runs: the wire a
/// group joins to the comb starts there.
pub(crate) fn branch_offset(x: i32) -> Vec2 {
    Vec2::new(if x % 2 == 0 { -110.0 } else { 120.0 }, 0.0)
}

pub(crate) fn cell_centre(cell: IVec2) -> Vec2 {
    (cell.as_vec2() + 0.5) * ZONE_BLOCK_SIZE
}

fn nav(point: Vec2) -> IVec2 {
    (point / CELL_WIDTH).floor().as_ivec2()
}

pub(crate) fn cells((min, max): (IVec2, IVec2)) -> impl Iterator<Item = IVec2> {
    (min.y..=max.y).flat_map(move |y| (min.x..=max.x).map(move |x| IVec2::new(x, y)))
}

/// Lays a swarm's completed Filaments along four-connected paths, each
/// navigation cell once, and claims the cells they stand in.
pub(crate) struct Layer<'w> {
    world: &'w mut World,
    owner: Entity,
    swarm: SwarmId,
    laid: HashSet<IVec2>,
}

impl Layer<'_> {
    pub(crate) fn filament(&mut self, cell: IVec2) {
        if !self.laid.insert(cell) {
            return;
        }
        let tuning = self.world.resource::<Tuning>().clone();
        let centre = nav_cell_center(cell);
        self.world
            .resource_mut::<ClaimGrid>()
            .claim(world_to_cell(centre), self.swarm);
        self.world.spawn((
            Filament,
            OwnerSwarm(self.owner),
            Structure::with_tuning(StructureKind::Filament, &tuning),
            PlannedKind::Filament.footprint_transform(centre.extend(GAMEPLAY_SPRITE_Z)),
            Visibility::default(),
        ));
    }

    /// Along `points`, columns first at each turn.
    pub(crate) fn path(&mut self, points: &[Vec2]) {
        for pair in points.windows(2) {
            let (mut at, to) = (nav(pair[0]), nav(pair[1]));
            self.filament(at);
            while at != to {
                let delta = to - at;
                at += if delta.y != 0 {
                    IVec2::new(0, delta.y.signum())
                } else {
                    IVec2::new(delta.x.signum(), 0)
                };
                self.filament(at);
            }
        }
    }

    /// A spine along row `spine` of `block`, with a branch up and down each
    /// column, so that every cell of the block holds a Filament.
    pub(crate) fn comb(&mut self, block: (IVec2, IVec2), spine: i32) {
        let (min, max) = block;
        let at = |x, y| cell_centre(IVec2::new(x, y));
        self.path(&[at(min.x, spine), at(max.x, spine)]);
        for x in min.x..=max.x {
            let offset = branch_offset(x);
            self.path(&[at(x, spine), at(x, spine) + offset, at(x, max.y) + offset]);
            self.path(&[at(x, spine), at(x, min.y) - offset * 0.5]);
        }
    }
}

pub(crate) fn swarm_entity(world: &mut World, player: bool) -> (Entity, SwarmId) {
    world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find(|(_, id)| id.is_player() == player)
        .map(|(entity, id)| (entity, *id))
        .expect("the default scenario has a player and an opponent swarm")
}

pub(crate) fn layer(world: &mut World, player: bool) -> Layer<'_> {
    let (owner, swarm) = swarm_entity(world, player);
    Layer {
        world,
        owner,
        swarm,
        laid: HashSet::new(),
    }
}

/// An empty map without rock, Nanobots, structures, claims, interface or
/// controllers.
pub(crate) fn clear_scene(world: &mut World) {
    clear_nanobots_and_sprite_entities(world);
    for entity in world
        .query_filtered::<Entity, Or<(With<RockFormation>, With<MatchBannerRoot>)>>()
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
    clear_claims(world);
}

/// Both swarms' blocks of ground meeting at a front, and the cut-off group
/// still joined, on an empty map with nobody to change it.
pub(crate) fn lay_ground(world: &mut World) {
    clear_scene(world);
    let mut player = layer(world, true);
    player.comb(PLAYER_BLOCK, 5);
    let at = cell_centre;
    player.path(&[
        at(IVec2::new(5, 7)) + branch_offset(5),
        at(CUT_GROUP[0]),
        at(CUT_GROUP[1]) + Vec2::new(0.0, 60.0),
        at(CUT_GROUP[2]) + Vec2::new(80.0, 60.0),
    ]);
    let mut opponent = layer(world, false);
    opponent.comb(OPPONENT_BLOCK, 6);
}

fn release(world: &mut World, cell: IVec2) {
    let (_, swarm) = swarm_entity(world, true);
    world.resource_mut::<ClaimGrid>().release(cell, swarm);
}

fn capture(world: &mut World) {
    let (_, swarm) = swarm_entity(world, true);
    world.resource_mut::<ClaimGrid>().claim(PENDING, swarm);
    layer(world, true).path(&[
        cell_centre(IVec2::new(3, 7)) + branch_offset(3),
        cell_centre(CAPTURED) + Vec2::new(-90.0, 0.0),
        cell_centre(CAPTURED) + Vec2::new(140.0, 0.0),
    ]);
}

pub(crate) fn nanobot(
    world: &mut World,
    swarm: SwarmId,
    kind: NanobotType,
    at: Vec2,
    heading: f32,
) -> Entity {
    world
        .spawn((
            Nanobot {},
            kind,
            Commitment::Working,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(swarm),
            Transform::from_translation(at.extend(GAMEPLAY_SPRITE_Z))
                .with_rotation(Quat::from_rotation_z(heading)),
        ))
        .id()
}

/// Workers, Haulers and Defenders over the player's ground, and both swarms'
/// Defenders along the front. Placed by a fixed pattern, so every setting
/// shows the same Nanobots.
fn spawn_nanobots(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    let (_, opponent) = swarm_entity(world, false);
    let kinds = [
        NanobotType::Worker,
        NanobotType::Hauler,
        NanobotType::Worker,
        NanobotType::Defender,
    ];
    for (index, cell) in cells(PLAYER_BLOCK)
        .chain([CAPTURED, CUT_GROUP[0], CUT_GROUP[2]])
        .enumerate()
    {
        for k in 0..3 {
            let seed = (index * 3 + k) as f32;
            let offset = Vec2::new(
                ((seed * 0.618).fract() - 0.5) * 380.0,
                ((seed * 0.377 + 0.2).fract() - 0.5) * 380.0,
            );
            let kind = kinds[(index + k) % kinds.len()];
            nanobot(world, player, kind, cell_centre(cell) + offset, seed * 1.3);
        }
    }
    let front = OPPONENT_BLOCK.0.x as f32 * ZONE_BLOCK_SIZE;
    for row in OPPONENT_BLOCK.0.y..=OPPONENT_BLOCK.1.y {
        for (k, dy) in [-150.0, -50.0, 60.0, 160.0].into_iter().enumerate() {
            let y = (row as f32 + 0.5) * ZONE_BLOCK_SIZE + dy;
            let depth = 50.0 + 40.0 * (k % 2) as f32;
            nanobot(
                world,
                player,
                NanobotType::Defender,
                Vec2::new(front - depth, y),
                0.0,
            );
            nanobot(
                world,
                opponent,
                NanobotType::Defender,
                Vec2::new(front + depth, y),
                std::f32::consts::PI,
            );
        }
    }
    for (index, cell) in cells(OPPONENT_BLOCK).enumerate().step_by(2) {
        let seed = index as f32;
        let offset = Vec2::new(
            ((seed * 0.618).fract() - 0.3) * 300.0,
            ((seed * 0.377).fract() - 0.5) * 300.0,
        );
        nanobot(
            world,
            opponent,
            [NanobotType::Worker, NanobotType::Hauler][index % 2],
            cell_centre(cell) + offset,
            seed,
        );
    }
}

/// Both blocks are live ground and fully grown.
fn assert_still_ground(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    let (_, opponent) = swarm_entity(world, false);
    let now = world.resource::<Time<Fixed>>().elapsed_secs();
    let ground = world.resource::<HeldGround>();
    let history = world.resource::<GroundHistory>();
    for (block, swarm) in [(PLAYER_BLOCK, player), (OPPONENT_BLOCK, opponent)] {
        for cell in cells(block) {
            assert_eq!(
                ground.cell(cell),
                Some(HeldCell {
                    holder: swarm,
                    cut_off: false
                }),
                "{cell}"
            );
            assert_eq!(history.cover(cell, now), Some(1.0), "{cell} is grown");
        }
    }
}

/// Besides still ground, the cut-off group withers and the captured cell
/// fills in, each about as far as the scene shows it, and the pending cell
/// is not held.
fn assert_look_scene(world: &mut World) {
    assert_still_ground(world);
    let (_, player) = swarm_entity(world, true);
    let now = world.resource::<Time<Fixed>>().elapsed_secs();
    let ground = world.resource::<HeldGround>();
    let history = world.resource::<GroundHistory>();
    for cell in CUT_GROUP {
        assert_eq!(
            ground.cell(cell),
            Some(HeldCell {
                holder: player,
                cut_off: true
            }),
            "{cell}"
        );
        let cover = history.cover(cell, now).unwrap();
        assert!(
            (cover - (1.0 - WITHER_SHOWN)).abs() < 0.05,
            "{cell} withers: {cover}"
        );
    }
    assert!(ground.is_live_ground(CAPTURED, player));
    let cover = history.cover(CAPTURED, now).unwrap();
    assert!(
        (cover - CAPTURE_SHOWN).abs() < 0.05,
        "the captured cell fills in: {cover}"
    );
    assert_eq!(ground.cell(PENDING), None, "the pending cell is not held");
}

pub(crate) fn focus_camera(world: &mut World, centre: Vec2, scale: f32) {
    let mut camera = world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>();
    for (mut transform, mut projection, mut zoom) in camera.iter_mut(world) {
        transform.translation.x = centre.x;
        transform.translation.y = centre.y;
        zoom.zoom = scale;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = scale;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Step {
    /// Run the simulation until this many simulated seconds have passed.
    RunUntil(f32),
    Act(fn(&mut World)),
    Shot(&'static str, Vec2, f32),
}

#[derive(Resource)]
pub(crate) struct Script {
    /// The name the frames start with.
    pub(crate) name: String,
    pub(crate) steps: Vec<Step>,
    pub(crate) index: usize,
    pub(crate) settle: u32,
}

/// The front between the two blocks.
fn front() -> Vec2 {
    Vec2::new(
        OPPONENT_BLOCK.0.x as f32,
        (PLAYER_BLOCK.0.y + PLAYER_BLOCK.1.y + 1) as f32 * 0.5,
    ) * ZONE_BLOCK_SIZE
}

/// `capture_seconds` is the active tuning's, so every cell is grown before
/// the first frame.
fn still_steps(capture_seconds: f32) -> Vec<Step> {
    let grown = capture_seconds + 1.0;
    let close = cell_centre(IVec2::new(7, 5)) + Vec2::new(256.0, 0.0);
    let mut steps = vec![
        Step::Act(lay_ground),
        Step::RunUntil(grown),
        Step::Act(assert_still_ground),
    ];
    for (index, at) in [grown, grown + STILL_GAP].into_iter().enumerate() {
        steps.push(Step::RunUntil(at));
        steps.extend([
            Step::Shot(["close_0", "close_1"][index], close, 1.0),
            Step::Shot(["middle_0", "middle_1"][index], front(), 3.0),
        ]);
    }
    steps
}

fn look_steps(look: &GrowthTuning) -> Vec<Step> {
    // Every cell is grown before the group is cut.
    let cut_at = look.capture_seconds + 1.0;
    let shot_at = cut_at + WITHER_SHOWN * WITHER_TICKS as f32 / 60.0;
    vec![
        Step::Act(lay_ground),
        Step::RunUntil(cut_at),
        Step::Act(|world| release(world, CUT_GROUP[0])),
        Step::RunUntil(shot_at - CAPTURE_SHOWN * look.capture_seconds),
        Step::Act(capture),
        Step::RunUntil(shot_at),
        Step::Act(assert_look_scene),
        Step::Act(spawn_nanobots),
        Step::Shot(
            "close",
            cell_centre(IVec2::new(5, 5)) + Vec2::new(0.0, 256.0),
            1.2,
        ),
        Step::Shot("far", front(), 6.0),
        Step::Shot(
            "capture",
            (cell_centre(CAPTURED) + cell_centre(PENDING)) * 0.5,
            1.4,
        ),
        Step::Shot(
            "withering",
            (cell_centre(CUT_GROUP[0]) + cell_centre(CUT_GROUP[2])) * 0.5,
            2.2,
        ),
    ]
}

pub(crate) fn drive(ctx: &mut TestContext, start: impl FnOnce(&mut World) -> Script) -> TestFlow {
    let world = &mut *ctx.world;
    if ctx.frame == 0 {
        let script = start(world);
        world.insert_resource(script);
    }
    let mut script = world
        .remove_resource::<Script>()
        .expect("held ground look script");
    let flow = advance(world, &mut script);
    world.insert_resource(script);
    flow
}

fn advance(world: &mut World, script: &mut Script) -> TestFlow {
    loop {
        let Some(&step) = script.steps.get(script.index) else {
            return TestFlow::Exit;
        };
        match step {
            Step::RunUntil(seconds) => {
                let now = world.resource::<Time<Fixed>>().elapsed_secs();
                // Close to the mark, step one fixed tick per update.
                let speed = if seconds - now > 1.0 { 4.0 } else { 1.0 };
                let mut time = world.resource_mut::<Time<Virtual>>();
                time.set_relative_speed(speed);
                if now + 1e-3 < seconds {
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
            Step::Shot(scene, centre, scale) => {
                world.resource_mut::<Time<Virtual>>().pause();
                if script.settle == 0 {
                    focus_camera(world, centre, scale);
                }
                script.settle += 1;
                if script.settle < 5 {
                    return TestFlow::Continue;
                }
                script.settle = 0;
                script.index += 1;
                return TestFlow::Screenshot(format!("{}_{scene}", script.name));
            }
        }
    }
}

pub fn still_ground(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |world| Script {
        name: "still_ground".into(),
        steps: still_steps(world.resource::<Tuning>().growth.capture_seconds),
        index: 0,
        settle: 0,
    })
}

/// Share of a still-ground frame that must show held ground: pixels in a
/// swarm's colour rather than the grey floor.
const MIN_COLOURED_SHARE: f64 = 0.01;

/// Pixels whose channels differ by more than the grey floor's do.
fn coloured_share(frame: &image::RgbaImage) -> f64 {
    let coloured = frame
        .pixels()
        .filter(|pixel| {
            let [r, g, b, _] = pixel.0;
            r.max(g).max(b) - r.min(g).min(b) > 30
        })
        .count();
    coloured as f64 / (frame.width() * frame.height()) as f64
}

/// Each pair of still-ground frames shows held ground and is identical.
pub fn validate_still_ground(_last: &Path) -> Result<(), String> {
    for view in ["close", "middle"] {
        let [first, second] = [0, 1].map(|frame| {
            image::open(Path::new(SCREENSHOT_DIR).join(format!("still_ground_{view}_{frame}.png")))
                .map(|image| image.to_rgba8())
                .map_err(|error| format!("{view} frame {frame}: {error}"))
        });
        let (first, second) = (first?, second?);
        let shown = coloured_share(&first);
        if shown < MIN_COLOURED_SHARE {
            return Err(format!(
                "the {view} view shows no held ground: {:.2}% coloured pixels",
                shown * 100.0
            ));
        }
        let differing = first
            .pixels()
            .zip(second.pixels())
            .filter(|(a, b)| a != b)
            .count();
        if differing > 0 {
            return Err(format!(
                "{differing} pixels of the {view} view changed over {STILL_GAP} simulated seconds"
            ));
        }
    }
    Ok(())
}

fn look(ctx: &mut TestContext, setting: usize) -> TestFlow {
    drive(ctx, |world| {
        let (name, look) = &SETTINGS[setting];
        assert_eq!(
            SETTINGS[1].1,
            GrowthTuning::default(),
            "the middle setting ships"
        );
        let mut tuning = world.resource_mut::<Tuning>();
        tuning.growth = look.clone();
        tuning.filament.wither_ticks = WITHER_TICKS;
        Script {
            name: format!("held_ground_look_{name}"),
            steps: look_steps(look),
            index: 0,
            settle: 0,
        }
    })
}

pub fn look_quiet(ctx: &mut TestContext) -> TestFlow {
    look(ctx, 0)
}

pub fn look_middle(ctx: &mut TestContext) -> TestFlow {
    look(ctx, 1)
}

pub fn look_strong(ctx: &mut TestContext) -> TestFlow {
    look(ctx, 2)
}
