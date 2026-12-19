//! Offscreen evidence of how a long match looks, on real simulation state
//! built directly rather than played out:
//!
//! - `long_match_ground`: two equal blocks of wired ground side by side, from
//!   far out, then with each swarm's Nanobots on it; then the player claims all
//!   forty cells of the Opponent Swarm's block, with its Defenders standing in
//!   them, and a lone pending cell of its own, at close and far zoom.
//! - `claims_at_map_edge`: the player's start with claimed, held and pending
//!   cells that straddle the map's edge. Nothing of them is drawn outside the
//!   playable map.
//! - `first_frame`: the first frame of a Standard match.

use std::path::Path;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    nanobot::{HeldGround, NanobotType},
};

use crate::{
    harness::{SCREENSHOT_DIR, TestContext, TestFlow},
    held_ground_look::{
        Script, Step, cell_centre, cells, clear_scene, drive, layer, nanobot, swarm_entity,
    },
};

/// The player's block, west of the Opponent Swarm's equal block.
const PLAYER_BLOCK: (IVec2, IVec2) = (IVec2::new(2, 9), IVec2::new(9, 13));
const OPPONENT_BLOCK: (IVec2, IVec2) = (IVec2::new(10, 9), IVec2::new(17, 13));
/// A pending claim of the player's beside its own ground: where it grows next.
const BESIDE_PENDING: IVec2 = IVec2::new(1, 11);
/// A pending claim of the player's on its own, away from any ground.
const LONE_PENDING: IVec2 = IVec2::new(5, 7);
/// Simulation seconds after which every cell of both blocks is grown.
const GROWN_AT: f32 = 12.0;
/// Zooms of the views: close, as a player fights; far, as a player surveys
/// a quarter of the map; and the whole map.
const CLOSE: f32 = 1.2;
const FAR: f32 = 8.0;
const WHOLE_MAP: f32 = 13.6;

fn blocks_centre() -> Vec2 {
    (cell_centre(PLAYER_BLOCK.0) + cell_centre(OPPONENT_BLOCK.1)) * 0.5
}

/// Scatter `count` Nanobots of `kinds` over each cell of `block`, by a fixed
/// pattern so that every run shows the same.
fn scatter(
    world: &mut World,
    player: bool,
    block: (IVec2, IVec2),
    kinds: &[NanobotType],
    count: usize,
) {
    let (_, swarm) = swarm_entity(world, player);
    for (index, cell) in cells(block).enumerate() {
        for k in 0..count {
            let seed = (index * count + k) as f32 + if player { 0.0 } else { 0.5 };
            let offset = Vec2::new(
                ((seed * 0.618).fract() - 0.5) * 400.0,
                ((seed * 0.377 + 0.2).fract() - 0.5) * 400.0,
            );
            let kind = kinds[(index + k) % kinds.len()];
            nanobot(world, swarm, kind, cell_centre(cell) + offset, seed * 1.3);
        }
    }
}

fn lay_blocks(world: &mut World) {
    clear_scene(world);
    layer(world, true).comb(PLAYER_BLOCK, 11);
    layer(world, false).comb(OPPONENT_BLOCK, 11);
}

fn populate_blocks(world: &mut World) {
    let workers = [
        NanobotType::Worker,
        NanobotType::Hauler,
        NanobotType::Defender,
    ];
    scatter(world, true, PLAYER_BLOCK, &workers, 2);
    scatter(world, false, OPPONENT_BLOCK, &workers, 2);
}

/// The player claims every cell of the Opponent Swarm's block, where the
/// opponent's Defenders stand, and a lone cell of its own.
fn claim_enemy_block(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    let mut grid = world.resource_mut::<ClaimGrid>();
    for cell in cells(OPPONENT_BLOCK).chain([LONE_PENDING]) {
        grid.claim(cell, player);
    }
    scatter(world, false, OPPONENT_BLOCK, &[NanobotType::Defender], 4);
}

fn claim_beside(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    world
        .resource_mut::<ClaimGrid>()
        .claim(BESIDE_PENDING, player);
}

fn assert_blocks_held(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    let (_, opponent) = swarm_entity(world, false);
    let ground = world.resource::<HeldGround>();
    for (block, swarm) in [(PLAYER_BLOCK, player), (OPPONENT_BLOCK, opponent)] {
        for cell in cells(block) {
            assert!(
                ground.is_live_ground(cell, swarm),
                "{cell} is {swarm:?}'s live ground"
            );
        }
    }
}

fn ground_steps() -> Vec<Step> {
    let centre = blocks_centre();
    let border = cell_centre(IVec2::new(OPPONENT_BLOCK.0.x, 11)) + Vec2::new(200.0, 0.0);
    vec![
        Step::Act(lay_blocks),
        Step::RunUntil(GROWN_AT),
        Step::Act(assert_blocks_held),
        Step::Shot("swarms_far", centre, FAR),
        Step::Shot("swarms_whole_map", Vec2::splat(6400.0), WHOLE_MAP),
        Step::Act(populate_blocks),
        Step::Shot("nanobots_far", centre, FAR),
        Step::Shot("nanobots_whole_map", Vec2::splat(6400.0), WHOLE_MAP),
        Step::Act(claim_beside),
        Step::Shot(
            "beside_default",
            cell_centre(BESIDE_PENDING) + Vec2::new(512.0, 0.0),
            2.0,
        ),
        Step::Shot("beside_far", centre, FAR),
        Step::Act(claim_enemy_block),
        Step::RunUntil(GROWN_AT + 0.5),
        Step::Shot("pending_close", border, CLOSE),
        Step::Shot("pending_far", centre + Vec2::new(0.0, -600.0), FAR),
        Step::Shot("pending_whole_map", Vec2::splat(6400.0), WHOLE_MAP),
    ]
}

pub fn long_match_ground(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |_| Script {
        name: "long_match".into(),
        steps: ground_steps(),
        index: 0,
        settle: 0,
    })
}

/// The screen rectangle, in pixels of a 1280 by 720 frame, of `block` seen
/// from `centre` at `zoom`.
fn screen_rect(
    block: (IVec2, IVec2),
    centre: Vec2,
    zoom: f32,
    size: (u32, u32),
) -> (u32, u32, u32, u32) {
    let to_screen = |world: Vec2| {
        let local = (world - centre) / zoom;
        (
            (size.0 as f32 / 2.0 + local.x).round() as i64,
            (size.1 as f32 / 2.0 - local.y).round() as i64,
        )
    };
    let min = block.0.as_vec2() * ZONE_BLOCK_SIZE;
    let max = (block.1 + IVec2::ONE).as_vec2() * ZONE_BLOCK_SIZE;
    let (x0, y1) = to_screen(min);
    let (x1, y0) = to_screen(max);
    let clamp = |value: i64, limit: u32| value.clamp(0, i64::from(limit)) as u32;
    (
        clamp(x0, size.0),
        clamp(y0, size.1),
        clamp(x1, size.0),
        clamp(y1, size.1),
    )
}

/// A pixel in Oklab: lightness, then the two colour axes.
fn oklab(pixel: [u8; 4]) -> [f32; 3] {
    let linear = |channel: u8| {
        let value = f32::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let [r, g, b] = [0, 1, 2].map(|index| linear(pixel[index]));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// How far the pixels of `rect` lie, on average, from the colour `floor`:
/// in lightness, and in colour.
fn mean_lift(frame: &image::RgbaImage, rect: (u32, u32, u32, u32), floor: [f32; 3]) -> (f32, f32) {
    let (x0, y0, x1, y1) = rect;
    let (mut lightness, mut colour, mut count) = (0.0, 0.0, 0.0_f32);
    for y in y0..y1 {
        for x in x0..x1 {
            let [l, a, b] = oklab(frame.get_pixel(x, y).0);
            lightness += (l - floor[0]).abs();
            colour += (a - floor[1]).hypot(b - floor[2]);
            count += 1.0;
        }
    }
    (lightness / count.max(1.0), colour / count.max(1.0))
}

/// At the far zoom and over the whole map the two swarms' equal ground
/// stands out from the floor by about as much, in lightness and in colour.
pub fn validate_long_match_ground(_last: &Path) -> Result<(), String> {
    for (name, centre, zoom) in [
        ("swarms_far", blocks_centre(), FAR),
        ("swarms_whole_map", Vec2::splat(6400.0), WHOLE_MAP),
    ] {
        let frame = image::open(Path::new(SCREENSHOT_DIR).join(format!("long_match_{name}.png")))
            .map_err(|error| error.to_string())?
            .to_rgba8();
        let size = frame.dimensions();
        let floor = oklab(frame.get_pixel(size.0 / 2, size.1 - 4).0);
        let [player, opponent] = [PLAYER_BLOCK, OPPONENT_BLOCK]
            .map(|block| mean_lift(&frame, screen_rect(block, centre, zoom, size), floor));
        for (aspect, player, opponent) in [
            ("lightness", player.0, opponent.0),
            ("colour", player.1, opponent.1),
        ] {
            let ratio = player / opponent;
            if !(0.8..=1.25).contains(&ratio) {
                return Err(format!(
                    "{name}: the player's ground stands out in {aspect} by {player:.4} and the opponent's by {opponent:.4}"
                ));
            }
        }
    }
    let frame = image::open(Path::new(SCREENSHOT_DIR).join("long_match_nanobots_whole_map.png"))
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let size = frame.dimensions();
    for (block, colour) in [
        (PLAYER_BLOCK, [88, 200, 248]),
        (OPPONENT_BLOCK, [255, 110, 174]),
    ] {
        let (x0, y0, x1, y1) = screen_rect(block, Vec2::splat(6400.0), WHOLE_MAP, size);
        let marked = (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let pixel = frame.get_pixel(x, y).0;
                (0..3).all(|channel| pixel[channel].abs_diff(colour[channel]) < 40)
            })
            .count();
        // Two Nanobots stand in each of the block's forty cells.
        if marked < 80 {
            return Err(format!(
                "over the whole map only {marked} pixels of a block show its Nanobots in their swarm's colour"
            ));
        }
    }
    Ok(())
}

/// Cells of the Claim Grid that straddle the map's south-west edge near the
/// player's start: claimed and still pending.
const EDGE_PENDING: [IVec2; 5] = [
    IVec2::new(-2, -1),
    IVec2::new(-2, 1),
    IVec2::new(-1, -2),
    IVec2::new(0, -2),
    IVec2::new(1, -2),
];
/// Straddles the map's west edge, claimed and held by a Filament on the strip
/// of ground it contains.
const EDGE_HELD: IVec2 = IVec2::new(-2, 0);
const EDGE_VIEW: Vec2 = Vec2::new(-300.0, -200.0);
/// The playable map, inside the border rock: a rounded square.
const PLAYABLE_CENTRE: Vec2 = Vec2::splat(6400.0);
const PLAYABLE_HALF: f32 = 13.65 * ZONE_BLOCK_SIZE;
const PLAYABLE_RADIUS: f32 = 0.5 * ZONE_BLOCK_SIZE;

fn hide_interface(world: &mut World) {
    for entity in world
        .query_filtered::<Entity, With<Node>>()
        .iter(world)
        .collect::<Vec<_>>()
    {
        world.entity_mut(entity).insert(Visibility::Hidden);
    }
}

fn claim_edge(world: &mut World) {
    hide_interface(world);
    let (_, player) = swarm_entity(world, true);
    let mut grid = world.resource_mut::<ClaimGrid>();
    for cell in EDGE_PENDING {
        grid.claim(cell, player);
    }
    layer(world, true).path(&[
        cell_centre(IVec2::new(-1, 0)),
        Vec2::new(-540.0, cell_centre(EDGE_HELD).y),
    ]);
}

fn assert_edge_held(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    assert!(
        world.resource::<HeldGround>().is_held_by(EDGE_HELD, player),
        "{EDGE_HELD} straddles the edge and is held"
    );
}

fn release_edge(world: &mut World) {
    let (_, player) = swarm_entity(world, true);
    let mut grid = world.resource_mut::<ClaimGrid>();
    for cell in EDGE_PENDING.into_iter().chain([EDGE_HELD]) {
        grid.release(cell, player);
    }
}

fn edge_steps() -> Vec<Step> {
    vec![
        Step::Act(claim_edge),
        Step::RunUntil(12.0),
        Step::Act(assert_edge_held),
        Step::Shot("claimed", EDGE_VIEW, 2.0),
        Step::Shot("claimed_far", Vec2::new(2000.0, 1500.0), 8.0),
        Step::Act(release_edge),
        Step::RunUntil(13.0),
        Step::Shot("released", EDGE_VIEW, 2.0),
    ]
}

pub fn claims_at_map_edge(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |_| Script {
        name: "map_edge".into(),
        steps: edge_steps(),
        index: 0,
        settle: 0,
    })
}

fn playable(world: Vec2) -> bool {
    let q = (world - PLAYABLE_CENTRE).abs() - Vec2::splat(PLAYABLE_HALF - PLAYABLE_RADIUS);
    q.max(Vec2::ZERO).length() + q.max_element().min(0.0) < PLAYABLE_RADIUS
}

/// Outside the playable map, the frame with the edge cells claimed and held
/// is the same as the frame with them released: no claim or ground is drawn
/// there.
pub fn validate_claims_at_map_edge(_last: &Path) -> Result<(), String> {
    let [claimed, released] = ["claimed", "released"].map(|name| {
        image::open(Path::new(SCREENSHOT_DIR).join(format!("map_edge_{name}.png")))
            .map(|image| image.to_rgba8())
            .map_err(|error| error.to_string())
    });
    let (claimed, released) = (claimed?, released?);
    let (width, height) = claimed.dimensions();
    let mut differing = 0;
    for y in 0..height {
        for x in 0..width {
            let world = EDGE_VIEW
                + Vec2::new(
                    x as f32 + 0.5 - width as f32 / 2.0,
                    height as f32 / 2.0 - y as f32 - 0.5,
                ) * 2.0;
            // A pixel's footprint is two units wide: keep clear of the edge.
            let inside_margin = playable(world)
                || playable(world + Vec2::splat(4.0))
                || playable(world - Vec2::splat(4.0));
            if !inside_margin
                && claimed
                    .get_pixel(x, y)
                    .0
                    .iter()
                    .zip(released.get_pixel(x, y).0)
                    .any(|(a, b)| a.abs_diff(b) > 2)
            {
                differing += 1;
            }
        }
    }
    if differing > 0 {
        return Err(format!(
            "{differing} pixels outside the playable map show the edge claims"
        ));
    }
    Ok(())
}

pub fn first_frame(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            hide_interface(ctx.world);
            TestFlow::Continue
        }
        1 => {
            assert_start_in_view(ctx.world);
            TestFlow::Screenshot("first_frame".into())
        }
        _ => TestFlow::Exit,
    }
}

/// The start the opening view was framed on lies in the view.
fn assert_start_in_view(world: &mut World) {
    let mut cameras = world.query::<(
        &Camera,
        &Transform,
        &Projection,
        &top_down_2d_rts_prototype_nano_swarm::fly_camera::FlyCamera2d,
    )>();
    let (camera, transform, projection, movement) = cameras.single(world).expect("one main camera");
    let Projection::Orthographic(orthographic) = projection else {
        panic!("the main camera is orthographic");
    };
    let half = camera.logical_viewport_size().expect("a viewport") * orthographic.scale / 2.0;
    let offset = (movement.home - transform.translation.truncate()).abs();
    assert!(
        offset.cmplt(half).all(),
        "the start {} lies outside the opening view around {}",
        movement.home,
        transform.translation.truncate()
    );
}

/// Share of the first frame that shows the black void outside the map.
const MAX_VOID_SHARE: f64 = 0.06;

pub fn validate_first_frame(_last: &Path) -> Result<(), String> {
    let frame = image::open(Path::new(SCREENSHOT_DIR).join("first_frame.png"))
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let void = frame
        .pixels()
        .filter(|pixel| pixel.0[..3].iter().all(|&channel| channel < 16))
        .count();
    let share = void as f64 / f64::from(frame.width() * frame.height());
    if share > MAX_VOID_SHARE {
        return Err(format!(
            "{:.1}% of the first frame is void outside the map",
            share * 100.0
        ));
    }
    Ok(())
}

/// A block of the player's ground whose middle cells are interior: every
/// neighbour is its own ground.
const INTERIOR_BLOCK: (IVec2, IVec2) = (IVec2::new(3, 9), IVec2::new(7, 13));
const INTERIOR_SPINE: i32 = 11;
const INTERIOR_VIEW: Vec2 = Vec2::new(2816.0, 5888.0);
const INTERIOR_ZOOM: f32 = 2.5;
/// World x of the spine wire's samples: in a Border Cell and deep in the
/// interior, clear of the branches that leave the spine.
const BORDER_SAMPLE_X: f32 = 2000.0;
const INTERIOR_SAMPLE_X: f32 = 2700.0;
const INTERIOR_WIRE_DIMMING: f32 = 0.75;

fn lay_interior_block(world: &mut World) {
    clear_scene(world);
    layer(world, true).comb(INTERIOR_BLOCK, INTERIOR_SPINE);
}

fn set_interior_wire_dimming(world: &mut World) {
    world
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::tuning::Tuning>()
        .growth
        .interior_wire_dimming = INTERIOR_WIRE_DIMMING;
}

pub fn interior_dimming(ctx: &mut TestContext) -> TestFlow {
    drive(ctx, |_| Script {
        name: "interior".into(),
        steps: vec![
            Step::Act(lay_interior_block),
            Step::RunUntil(GROWN_AT),
            Step::Shot("off", INTERIOR_VIEW, INTERIOR_ZOOM),
            Step::Act(set_interior_wire_dimming),
            Step::Shot("on", INTERIOR_VIEW, INTERIOR_ZOOM),
        ],
        index: 0,
        settle: 0,
    })
}

/// How far the spine wire at world x `x` stands out from the floor: the
/// brightest pixel of a small window around it, less the floor.
fn wire_lift(frame: &image::RgbaImage, x: f32, floor: f32) -> f32 {
    let (width, height) = frame.dimensions();
    let centre_x = width as f32 / 2.0 + (x - INTERIOR_VIEW.x) / INTERIOR_ZOOM;
    let centre_y = height as f32 / 2.0
        - ((INTERIOR_SPINE as f32 + 0.5) * ZONE_BLOCK_SIZE - INTERIOR_VIEW.y) / INTERIOR_ZOOM;
    let mut brightest = 0.0_f32;
    for dy in -12..=12 {
        for dx in -4..=4 {
            let pixel = frame
                .get_pixel((centre_x as i32 + dx) as u32, (centre_y as i32 + dy) as u32)
                .0;
            brightest = brightest.max(pixel[..3].iter().map(|&c| f32::from(c)).sum());
        }
    }
    brightest - floor
}

/// With the key at 0 the interior wire is as bright as the border wire; with
/// the key on it is markedly darker.
pub fn validate_interior_dimming(_last: &Path) -> Result<(), String> {
    let mut ratios = Vec::new();
    for name in ["off", "on"] {
        let frame = image::open(Path::new(SCREENSHOT_DIR).join(format!("interior_{name}.png")))
            .map_err(|error| error.to_string())?
            .to_rgba8();
        let floor_pixel = frame.get_pixel(4, frame.height() / 2).0;
        let floor = floor_pixel[..3].iter().map(|&c| f32::from(c)).sum();
        let border = wire_lift(&frame, BORDER_SAMPLE_X, floor);
        let interior = wire_lift(&frame, INTERIOR_SAMPLE_X, floor);
        if border < 30.0 {
            return Err(format!("{name}: the border wire hardly shows: {border}"));
        }
        ratios.push(interior / border);
    }
    if !(0.9..=1.1).contains(&ratios[0]) {
        return Err(format!(
            "at no dimming the interior wire stands out {:.2} times as much as the border wire",
            ratios[0]
        ));
    }
    if ratios[1] > 0.7 {
        return Err(format!(
            "dimmed by {INTERIOR_WIRE_DIMMING}, the interior wire still stands out {:.2} times as much as the border wire",
            ratios[1]
        ));
    }
    Ok(())
}
