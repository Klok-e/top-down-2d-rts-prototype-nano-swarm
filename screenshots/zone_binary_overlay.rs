//! Offscreen evidence for the claim overlay: a claim's presence, a pending claim
//! against a held one, overlap, and which swarms' claims a player and a
//! spectator see, on ground nobody holds and on ground each claiming swarm
//! holds. A held claim is told from a pending one by its fill and hatching, not
//! by text.

use std::path::Path;

use bevy::{prelude::*, render::storage::ShaderStorageBuffer};
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    fly_camera::CameraZoom2d,
    nanobot::{Nanobot, NanobotVisual, SwarmId},
    tuning::Tuning,
    zones::{ZoneMaterial, ZoneMaterialHandleComponent, ZonePointData},
};

use crate::harness::{TestContext, TestFlow};

// Whether the player and the enemy claim each display cell, from left to
// right: neither, the player, the enemy, both.
const DISPLAY_CELLS: [(bool, bool); 4] =
    [(false, false), (true, false), (false, true), (true, true)];
const PLAYER_CELL: IVec2 = IVec2::new(-3, 5);
const OVERLAP_CELL: IVec2 = IVec2::new(-1, 5);
const ABSENT_CELL: IVec2 = IVec2::new(4, 5);
const ENEMY_CELL: IVec2 = IVec2::new(6, 5);
const ENEMY: SwarmId = SwarmId(9);
// Strips from top to bottom: a player and a spectator where nobody holds
// ground, then both where each painted cell is held.
const PLAYER_VIEW: f32 = 0.0;
const SPECTATOR_VIEW: f32 = 1.0;
const PLAYER_HELD_VIEW: f32 = 2.0;
const SPECTATOR_HELD_VIEW: f32 = 3.0;
const STRIPS: f32 = 4.0;
/// Where the strips are shown: well inside the playable map, outside which
/// the claim overlay draws nothing.
const DISPLAY_CENTRE: Vec2 = Vec2::new(4096.0, 4096.0);
const BACKGROUND: [u8; 3] = [20, 20, 26];
const CAPTURE_FRAME: u32 = 60;
const FRAMING_SCALE: f32 = 2.8;
const STRIP_HEIGHT: f32 = ZONE_BLOCK_SIZE * 0.75;
const PATCH_SIZE: u32 = 24;
const PIXEL_TOLERANCE: u8 = 9;
const MIN_SOLID_MATCHING_PIXELS: usize = 530;

pub fn zone_binary_overlay(ctx: &mut TestContext) -> TestFlow {
    if ctx.frame == 2 {
        focus_camera(ctx.world);
        hide_existing_scene(ctx.world);
        claim_examples(ctx.world);
        for (row, viewer, held) in [
            (PLAYER_VIEW, Some(SwarmId::PLAYER), false),
            (SPECTATOR_VIEW, None, false),
            (PLAYER_HELD_VIEW, Some(SwarmId::PLAYER), true),
            (SPECTATOR_HELD_VIEW, None, true),
        ] {
            let y = (STRIPS / 2.0 - row - 0.5) * STRIP_HEIGHT;
            spawn_binary_display(ctx.world, y, viewer, held);
        }
        return TestFlow::Continue;
    }
    if ctx.frame < CAPTURE_FRAME {
        return TestFlow::Continue;
    }
    if ctx.frame == CAPTURE_FRAME {
        assert_mirror(ctx.world);
        return TestFlow::Screenshot("zone_binary_overlay".to_string());
    }
    TestFlow::Exit
}

pub fn validate_zone_binary_overlay(path: &Path) -> Result<(), String> {
    let image = image::open(path)
        .map_err(|error| format!("decode zone screenshot {}: {error}", path.display()))?
        .to_rgba8();
    let cell_width = ZONE_BLOCK_SIZE / FRAMING_SCALE;
    let strip_height = STRIP_HEIGHT / FRAMING_SCALE;
    let display_width = DISPLAY_CELLS.len() as f32 * cell_width;
    let left = (image.width() as f32 - display_width) / 2.0;
    let top = image.height() as f32 / 2.0 - STRIPS / 2.0 * strip_height;
    let position = |row: f32, cell: f32, u: f32, v: f32| {
        Vec2::new(
            left + (cell + u) * cell_width,
            top + (row + v) * strip_height,
        )
    };

    let pixel = |pos: Vec2| image.get_pixel(pos.x as u32, pos.y as u32).0;
    let rgb = |pos: Vec2| {
        let [r, g, b, _] = pixel(pos);
        [r, g, b]
    };

    // Where nobody holds ground a claim waits, hatched.
    let pending = ([24, 31, 46], [35, 57, 87]);
    for (row, viewer) in [(PLAYER_VIEW, "player"), (SPECTATOR_VIEW, "spectator")] {
        require_solid_patch(
            &image,
            position(row, 0.0, 0.5, 0.5),
            BACKGROUND,
            &format!("{viewer}: absent claim"),
        )?;
        require_striped_patch(
            &image,
            position(row, 1.0, 0.5, 0.5),
            pending.0,
            pending.1,
            &format!("{viewer}: the player's pending claim"),
        )?;
    }
    for v in [0.25, 0.5, 0.75] {
        require_striped_patch(
            &image,
            position(PLAYER_VIEW, 3.0, 0.5, v),
            pending.0,
            pending.1,
            "the player sees only their own pending claim, over the whole cell",
        )?;
    }
    require_solid_patch(
        &image,
        position(PLAYER_VIEW, 2.0, 0.5, 0.5),
        BACKGROUND,
        "the enemy's claim is hidden from the player",
    )?;
    require_striped_patch(
        &image,
        position(SPECTATOR_VIEW, 2.0, 0.5, 0.5),
        pending.0,
        pending.1,
        "the spectator sees the enemy's pending claim",
    )?;
    for (v, label) in [
        (0.25, "shared claim, player"),
        (0.75, "shared claim, enemy"),
    ] {
        require_striped_patch(
            &image,
            position(SPECTATOR_VIEW, 3.0, 0.5, v),
            pending.0,
            pending.1,
            label,
        )?;
    }

    let separator = pixel(position(SPECTATOR_VIEW, 3.0, 0.5, 0.5));
    if separator[1] < 85 || separator[0].abs_diff(separator[2]) > 12 {
        return Err(format!(
            "overlapping claims need a visible neutral separator: {separator:?}"
        ));
    }

    let first_on = pixel(position(SPECTATOR_VIEW, 3.0, 0.2, 0.1))[2];
    let first_off = pixel(position(SPECTATOR_VIEW, 3.0, 0.2, 0.2))[2];
    let second_off = pixel(position(SPECTATOR_VIEW, 3.0, 0.2, 0.6))[2];
    let second_on = pixel(position(SPECTATOR_VIEW, 3.0, 0.2, 0.7))[2];
    if first_on < first_off.saturating_add(25) || second_on < second_off.saturating_add(25) {
        return Err("spectator swarms need opposing hatch directions".into());
    }
    if first_on.abs_diff(second_on) > 9 || first_off.abs_diff(second_off) > 9 {
        return Err("spectator swarms must have equal hatch contrast".into());
    }

    // Where each claimed cell is held, a claim leaves the ground untinted and
    // keeps only a faint outline.
    for (row, viewer) in [
        (PLAYER_HELD_VIEW, "player"),
        (SPECTATOR_HELD_VIEW, "spectator"),
    ] {
        require_solid_patch(
            &image,
            position(row, 1.0, 0.5, 0.5),
            BACKGROUND,
            &format!("{viewer}: a held claim has no fill"),
        )?;
        let claim_border = rgb(position(row, 1.0, 0.004, 0.5));
        if claim_border
            .iter()
            .zip(BACKGROUND)
            .any(|(actual, background)| actual.abs_diff(background) > 90)
        {
            return Err(format!(
                "{viewer}: a held claim must all but disappear: border={claim_border:?}"
            ));
        }
    }
    require_solid_patch(
        &image,
        position(PLAYER_HELD_VIEW, 2.0, 0.5, 0.5),
        BACKGROUND,
        "the enemy's held claim is hidden from the player",
    )?;
    require_solid_patch(
        &image,
        position(SPECTATOR_HELD_VIEW, 2.0, 0.5, 0.5),
        BACKGROUND,
        "the enemy's held claim has no fill",
    )?;

    // Each swarm's claim is judged against its own ground: the player holds
    // the shared cell, so only the enemy's row there still waits.
    require_solid_patch(
        &image,
        position(SPECTATOR_HELD_VIEW, 3.0, 0.5, 0.25),
        BACKGROUND,
        "the player's claim on its own ground is held",
    )?;
    require_striped_patch(
        &image,
        position(SPECTATOR_HELD_VIEW, 3.0, 0.5, 0.75),
        pending.0,
        pending.1,
        "the enemy's claim on the player's ground is pending",
    )?;
    Ok(())
}

fn require_solid_patch(
    image: &image::RgbaImage,
    center: Vec2,
    expected: [u8; 3],
    label: &str,
) -> Result<(), String> {
    let pixels = patch_pixels(image, center);
    let matching = matching_pixels(&pixels, expected);
    if matching < MIN_SOLID_MATCHING_PIXELS {
        return Err(format!(
            "{label} rendered the wrong color: expected at least {MIN_SOLID_MATCHING_PIXELS}/{} pixels near {expected:?} within ±{PIXEL_TOLERANCE}, got {matching}",
            pixels.len()
        ));
    }
    Ok(())
}

fn require_striped_patch(
    image: &image::RgbaImage,
    center: Vec2,
    first: [u8; 3],
    second: [u8; 3],
    label: &str,
) -> Result<(), String> {
    let pixels = patch_pixels(image, center);
    // The stripe colour covers the shipped stripe width's share of a patch,
    // about 69 of its 576 pixels. Pixels on the antialiased edges of a
    // stripe fall outside the tolerance, so at least 60% of that must match.
    let stripe_width = Tuning::default().claim_look.stripe_width;
    let min_stripe_matching = (pixels.len() as f32 * stripe_width * 0.6) as usize;
    let first_matching = matching_pixels(&pixels, first);
    let second_matching = matching_pixels(&pixels, second);
    if first_matching < min_stripe_matching || second_matching < min_stripe_matching {
        return Err(format!(
            "{label} did not render both stripe colors: expected at least {min_stripe_matching}/{} pixels near {first:?} and {second:?} within ±{PIXEL_TOLERANCE}, got {first_matching} and {second_matching}",
            pixels.len()
        ));
    }
    Ok(())
}

fn patch_pixels(image: &image::RgbaImage, center: Vec2) -> Vec<[u8; 3]> {
    let left = center.x.round() as u32 - PATCH_SIZE / 2;
    let top = center.y.round() as u32 - PATCH_SIZE / 2;
    (top..top + PATCH_SIZE)
        .flat_map(|y| {
            (left..left + PATCH_SIZE).map(move |x| {
                let pixel = image.get_pixel(x, y).0;
                [pixel[0], pixel[1], pixel[2]]
            })
        })
        .collect()
}

fn matching_pixels(pixels: &[[u8; 3]], expected: [u8; 3]) -> usize {
    pixels
        .iter()
        .filter(|pixel| {
            pixel
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= PIXEL_TOLERANCE)
        })
        .count()
}

fn claim_examples(world: &mut World) {
    let mut grid = world.resource_mut::<ClaimGrid>();
    grid.claim(PLAYER_CELL, SwarmId::PLAYER);
    grid.claim(OVERLAP_CELL, SwarmId::PLAYER);
    grid.claim(OVERLAP_CELL, ENEMY);
    grid.claim(ENEMY_CELL, ENEMY);
}

/// Show the display cells to `viewer`, the player swarm as in Standard or a
/// spectator (`None`) as in AI Battle. With `held`, the player holds every
/// cell they claim and the enemy every other claimed cell.
fn spawn_binary_display(world: &mut World, y: f32, viewer: Option<SwarmId>, held: bool) {
    let mut grid = ClaimGrid::new(DISPLAY_CELLS.len() as i32, 1);
    let mut holders = Vec::new();
    for (x, (player, enemy)) in (-(DISPLAY_CELLS.len() as i32) / 2..).zip(DISPLAY_CELLS) {
        let cell = IVec2::new(x, 0);
        if player {
            grid.claim(cell, SwarmId::PLAYER);
            holders.push((cell, SwarmId::PLAYER));
        }
        if enemy {
            grid.claim(cell, ENEMY);
            if !player {
                holders.push((cell, ENEMY));
            }
        }
    }
    let material = {
        let mut buffers = world.resource_mut::<Assets<ShaderStorageBuffer>>();
        let mut material = ZoneMaterial::new(DISPLAY_CELLS.len() as u32, 1, &mut buffers);
        if held {
            material.show_held(holders);
        }
        material.rebuild(&grid, viewer);
        material.upload(&mut buffers);
        material
    };
    let material = world.resource_mut::<Assets<ZoneMaterial>>().add(material);
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Mesh::from(Rectangle::default()));
    let width = DISPLAY_CELLS.len() as f32 * ZONE_BLOCK_SIZE;

    world.spawn((
        Sprite::from_color(Color::srgb(0.08, 0.08, 0.1), Vec2::new(width, STRIP_HEIGHT)),
        Transform::from_xyz(DISPLAY_CENTRE.x, DISPLAY_CENTRE.y + y, 0.0),
    ));
    world.spawn((
        Mesh2d(mesh),
        MeshMaterial2d(material),
        Transform::from_xyz(DISPLAY_CENTRE.x, DISPLAY_CENTRE.y + y, 1.0).with_scale(Vec3::new(
            width,
            STRIP_HEIGHT,
            1.0,
        )),
    ));
}

/// Standard's own overlay shows the player only their own claims.
fn assert_mirror(world: &mut World) {
    let handle = world
        .query::<&ZoneMaterialHandleComponent>()
        .iter(world)
        .next()
        .expect("zone material handle must exist")
        .handle
        .clone();
    let materials = world.resource::<Assets<ZoneMaterial>>();
    let material = materials.get(&handle).expect("zone material must exist");
    let own = |claimed: bool| {
        Some(ZonePointData {
            first: claimed,
            second: false,
        })
    };

    assert_eq!(material.shown_at(PLAYER_CELL), own(true));
    assert_eq!(material.shown_at(OVERLAP_CELL), own(true));
    assert_eq!(material.shown_at(ENEMY_CELL), own(false));
    assert_eq!(material.shown_at(ABSENT_CELL), own(false));
}

fn focus_camera(world: &mut World) {
    let mut query = world.query::<(&mut Transform, &mut Projection, &mut CameraZoom2d)>();
    for (mut transform, mut projection, mut zoom) in query.iter_mut(world) {
        transform.translation.x = DISPLAY_CENTRE.x;
        transform.translation.y = DISPLAY_CENTRE.y;
        zoom.zoom = FRAMING_SCALE;
        if let Projection::Orthographic(ortho) = &mut *projection {
            ortho.scale = FRAMING_SCALE;
        }
    }
}

fn hide_existing_scene(world: &mut World) {
    let terrain_entities = world
        .query_filtered::<Entity, Or<(
            With<top_down_2d_rts_prototype_nano_swarm::resources::ResourceDeposit>,
            With<top_down_2d_rts_prototype_nano_swarm::terrain::RockFormation>,
        )>>()
        .iter(world)
        .collect::<Vec<_>>();
    let mesh_entities = world
        .query_filtered::<Entity, With<Mesh2d>>()
        .iter(world)
        .collect::<Vec<_>>();
    let nanobot_entities = world
        .query_filtered::<Entity, With<Nanobot>>()
        .iter(world)
        .collect::<Vec<_>>();
    let sprite_entities = world
        .query_filtered::<Entity, (With<Sprite>, Without<NanobotVisual>)>()
        .iter(world)
        .collect::<Vec<_>>();
    let ui_entities = world
        .query_filtered::<Entity, With<Node>>()
        .iter(world)
        .collect::<Vec<_>>();
    for entity in terrain_entities
        .into_iter()
        .chain(mesh_entities)
        .chain(nanobot_entities)
        .chain(sprite_entities)
        .chain(ui_entities)
    {
        world.entity_mut(entity).insert(Visibility::Hidden);
    }
}
