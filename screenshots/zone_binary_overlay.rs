//! Offscreen evidence for binary zone presence, colours, overlap, and which
//! swarms' orders a player and a spectator see, on ground nobody holds and on
//! ground each painting swarm holds.

use std::path::Path;

use bevy::{prelude::*, render::storage::ShaderStorageBuffer};
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    fly_camera::CameraZoom2d,
    intent::{IntentGrid, IntentKind},
    nanobot::{Nanobot, NanobotVisual, SwarmId},
    zones::{ZoneMaterial, ZoneMaterialHandleComponent, ZonePointData},
};

use crate::harness::{TestContext, TestFlow};

const PRESENT_CELLS: [IVec2; 4] = [
    IVec2::new(-3, 5),
    IVec2::new(-2, 5),
    IVec2::new(-1, 5),
    IVec2::new(0, 5),
];
const OVERLAP_CELL: IVec2 = IVec2::new(2, 5);
const ABSENT_CELL: IVec2 = IVec2::new(4, 5);
const ENEMY_CELL: IVec2 = IVec2::new(6, 5);
const ENEMY: SwarmId = SwarmId(9);
// Player and enemy orders in each display cell, from left to right: absent,
// player Gather, enemy Build, both swarms' Defend, player Corridor, all four
// player layers, and player Gather beside enemy Gather, Build, and Defend.
const DISPLAY_CELLS: [(&[IntentKind], &[IntentKind]); 7] = [
    (&[], &[]),
    (&[IntentKind::Gather], &[]),
    (&[], &[IntentKind::Build]),
    (&[IntentKind::Defend], &[IntentKind::Defend]),
    (&[IntentKind::Corridor], &[]),
    (&IntentKind::ALL, &[]),
    (
        &[IntentKind::Gather],
        &[IntentKind::Gather, IntentKind::Build, IntentKind::Defend],
    ),
];
// Strips from top to bottom: a player and a spectator where nobody holds
// ground, then both where each painted cell is held.
const PLAYER_VIEW: f32 = 0.0;
const SPECTATOR_VIEW: f32 = 1.0;
const PLAYER_HELD_VIEW: f32 = 2.0;
const SPECTATOR_HELD_VIEW: f32 = 3.0;
const STRIPS: f32 = 4.0;
const BACKGROUND: [u8; 3] = [20, 20, 26];
const CAPTURE_FRAME: u32 = 60;
const FRAMING_SCALE: f32 = 2.8;
const STRIP_HEIGHT: f32 = ZONE_BLOCK_SIZE * 0.75;
const PATCH_SIZE: u32 = 24;
const PIXEL_TOLERANCE: u8 = 9;
const MIN_SOLID_MATCHING_PIXELS: usize = 530;
const MIN_STRIPE_MATCHING_PIXELS: usize = 106;

pub fn zone_binary_overlay(ctx: &mut TestContext) -> TestFlow {
    if ctx.frame == 2 {
        focus_camera(ctx.world);
        hide_existing_scene(ctx.world);
        paint_examples(ctx.world);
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

    // Where nobody holds ground: Gather and Build are switched off, a claim
    // waits hatched, and a Corridor keeps its fill.
    let inactive_gather = [60, 40, 41];
    let inactive_build = [58, 43, 55];
    let corridor = [83, 71, 34];
    let pending = ([29, 43, 65], [49, 84, 128]);
    for (row, viewer) in [(PLAYER_VIEW, "player"), (SPECTATOR_VIEW, "spectator")] {
        require_solid_patch(
            &image,
            position(row, 0.0, 0.5, 0.5),
            BACKGROUND,
            &format!("{viewer}: absent zone"),
        )?;
        require_solid_patch(
            &image,
            position(row, 1.0, 0.5, 0.5),
            inactive_gather,
            &format!("{viewer}: switched-off Gather"),
        )?;
        require_solid_patch(
            &image,
            position(row, 4.0, 0.5, 0.5),
            corridor,
            &format!("{viewer}: Corridor"),
        )?;
        for (kind, label) in ["Gather", "Build", "Defend", "Corridor"]
            .into_iter()
            .enumerate()
        {
            let at = position(row, 5.0, (kind as f32 + 0.5) / 4.0, 0.5);
            let label = format!("{viewer}: {label} beside every other kind");
            match kind {
                0 => require_solid_patch(&image, at, inactive_gather, &label)?,
                1 => require_solid_patch(&image, at, inactive_build, &label)?,
                2 => require_striped_patch(&image, at, pending.0, pending.1, &label)?,
                _ => require_solid_patch(&image, at, corridor, &label)?,
            }
        }
    }

    require_solid_patch(
        &image,
        position(PLAYER_VIEW, 2.0, 0.5, 0.5),
        BACKGROUND,
        "enemy Build is hidden from the player",
    )?;
    for v in [0.25, 0.5, 0.75] {
        require_striped_patch(
            &image,
            position(PLAYER_VIEW, 3.0, 0.5, v),
            pending.0,
            pending.1,
            "the player sees only their own pending claim",
        )?;
        require_solid_patch(
            &image,
            position(PLAYER_VIEW, 6.0, 0.5, v),
            inactive_gather,
            "the player sees only their own Gather",
        )?;
    }

    require_solid_patch(
        &image,
        position(SPECTATOR_VIEW, 2.0, 0.5, 0.5),
        inactive_build,
        "the spectator sees enemy Build",
    )?;
    for (v, label) in [
        (0.25, "shared pending claim, player"),
        (0.75, "shared pending claim, enemy"),
    ] {
        require_striped_patch(
            &image,
            position(SPECTATOR_VIEW, 3.0, 0.5, v),
            pending.0,
            pending.1,
            label,
        )?;
    }
    require_solid_patch(
        &image,
        position(SPECTATOR_VIEW, 6.0, 0.5, 0.25),
        inactive_gather,
        "player Gather keeps its row under overlap",
    )?;
    for (kind, label) in ["enemy Gather", "enemy Build"].into_iter().enumerate() {
        let expected = [inactive_gather, inactive_build][kind];
        let at = position(SPECTATOR_VIEW, 6.0, (kind as f32 + 0.5) / 3.0, 0.75);
        require_solid_patch(&image, at, expected, label)?;
    }
    require_striped_patch(
        &image,
        position(SPECTATOR_VIEW, 6.0, 2.5 / 3.0, 0.75),
        pending.0,
        pending.1,
        "enemy pending claim",
    )?;

    let separator = pixel(position(SPECTATOR_VIEW, 6.0, 0.5, 0.5));
    if separator[1] < 85 || separator[0].abs_diff(separator[2]) > 12 {
        return Err(format!(
            "overlapping orders need a visible neutral separator: {separator:?}"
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

    let fill = rgb(position(PLAYER_VIEW, 1.0, 0.5, 0.5));
    let border = (6..15)
        .map(|v| rgb(position(PLAYER_VIEW, 1.0, 0.004, v as f32 / 20.0)))
        .collect::<Vec<_>>();
    let dashes = border
        .iter()
        .filter(|pixel| pixel[0] >= fill[0] + 35)
        .count();
    if dashes == 0 || dashes == border.len() {
        return Err(format!(
            "switched-off Gather needs a dashed border: border={border:?}, fill={fill:?}"
        ));
    }

    // Where each painted cell is held, paint leaves the ground untinted.
    for (row, viewer) in [
        (PLAYER_HELD_VIEW, "player"),
        (SPECTATOR_HELD_VIEW, "spectator"),
    ] {
        for (cell, label) in [
            (1.0, "held Gather"),
            (2.0, "enemy Build"),
            (4.0, "held Corridor"),
            (5.0, "every held kind"),
        ] {
            require_solid_patch(
                &image,
                position(row, cell, 0.5, 0.5),
                BACKGROUND,
                &format!("{viewer}: {label} has no fill"),
            )?;
        }
        require_solid_patch(
            &image,
            position(row, 3.0, 0.5, 0.25),
            BACKGROUND,
            &format!("{viewer}: held claim has no fill"),
        )?;
        let claim_border = rgb(position(row, 3.0, 0.004, 0.25));
        if claim_border
            .iter()
            .zip(BACKGROUND)
            .any(|(actual, background)| actual.abs_diff(background) > 70)
        {
            return Err(format!(
                "{viewer}: a held claim must all but disappear: border={claim_border:?}"
            ));
        }
        let gather_border = rgb(position(row, 1.0, 0.004, 0.5));
        if gather_border[0] < BACKGROUND[0] + 100 {
            return Err(format!(
                "{viewer}: held Gather keeps its outline: border={gather_border:?}"
            ));
        }
        for (cell, label) in [
            (1.0, "Gather"),
            (4.0, "Corridor"),
            (5.0, "Gather among all kinds"),
        ] {
            let mark = rgb(position(row, cell, 0.09, 0.09));
            if mark[0] < 150 {
                return Err(format!("{viewer}: held {label} needs its mark: {mark:?}"));
            }
        }
    }
    let enemy_mark = rgb(position(PLAYER_HELD_VIEW, 2.0, 0.09, 0.09));
    if enemy_mark != BACKGROUND {
        return Err(format!(
            "the player must see no mark of enemy Build: {enemy_mark:?}"
        ));
    }
    let build_mark = rgb(position(SPECTATOR_HELD_VIEW, 2.0, 0.09, 0.09));
    if build_mark[2] < 130 || build_mark[0] < 150 {
        return Err(format!(
            "the spectator sees the mark of the enemy's held Build: {build_mark:?}"
        ));
    }

    // Each swarm's paint is judged against its own ground: the player holds
    // the shared cells, so only the enemy's row there still waits.
    require_striped_patch(
        &image,
        position(SPECTATOR_HELD_VIEW, 3.0, 0.5, 0.75),
        pending.0,
        pending.1,
        "the enemy's claim on the player's ground is pending",
    )?;
    require_solid_patch(
        &image,
        position(SPECTATOR_HELD_VIEW, 6.0, 0.5, 0.25),
        BACKGROUND,
        "player Gather on the player's ground",
    )?;
    require_solid_patch(
        &image,
        position(SPECTATOR_HELD_VIEW, 6.0, 0.5 / 3.0, 0.75),
        inactive_gather,
        "enemy Gather on the player's ground is switched off",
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
    let first_matching = matching_pixels(&pixels, first);
    let second_matching = matching_pixels(&pixels, second);
    if first_matching < MIN_STRIPE_MATCHING_PIXELS || second_matching < MIN_STRIPE_MATCHING_PIXELS {
        return Err(format!(
            "{label} did not render both stripe colors: expected at least {MIN_STRIPE_MATCHING_PIXELS}/{} pixels near {first:?} and {second:?} within ±{PIXEL_TOLERANCE}, got {first_matching} and {second_matching}",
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

fn paint_examples(world: &mut World) {
    let mut grid = world.resource_mut::<IntentGrid>();
    for (cell, kind) in PRESENT_CELLS.into_iter().zip(IntentKind::ALL) {
        grid.paint(cell, kind, SwarmId::PLAYER);
    }
    for kind in IntentKind::ALL {
        grid.paint(OVERLAP_CELL, kind, SwarmId::PLAYER);
        grid.paint(OVERLAP_CELL, kind, ENEMY);
        grid.paint(ENEMY_CELL, kind, ENEMY);
    }
}

/// Show the display cells to `viewer`, the player swarm as in Standard or a
/// spectator (`None`) as in AI Battle. With `held`, the player holds every
/// cell they paint and the enemy every other painted cell.
fn spawn_binary_display(world: &mut World, y: f32, viewer: Option<SwarmId>, held: bool) {
    let mut grid = IntentGrid::new(DISPLAY_CELLS.len() as i32, 1);
    let mut holders = Vec::new();
    for (x, (player, enemy)) in (-(DISPLAY_CELLS.len() as i32) / 2..).zip(DISPLAY_CELLS) {
        let cell = IVec2::new(x, 0);
        for &kind in player {
            grid.paint(cell, kind, SwarmId::PLAYER);
        }
        for &kind in enemy {
            grid.paint(cell, kind, ENEMY);
        }
        if !player.is_empty() {
            holders.push((cell, SwarmId::PLAYER));
        } else if !enemy.is_empty() {
            holders.push((cell, ENEMY));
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
        Transform::from_xyz(0.0, y, 0.0),
    ));
    world.spawn((
        Mesh2d(mesh),
        MeshMaterial2d(material),
        Transform::from_xyz(0.0, y, 1.0).with_scale(Vec3::new(width, STRIP_HEIGHT, 1.0)),
    ));
}

/// Standard's own overlay shows the player only their own orders.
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
    let own = |kinds: &[IntentKind]| {
        Some(ZonePointData {
            first: kinds.iter().fold(0, |mask, kind| mask | kind.bit()),
            second: 0,
        })
    };

    for (cell, kind) in PRESENT_CELLS.into_iter().zip(IntentKind::ALL) {
        assert_eq!(material.shown_at(cell), own(&[kind]));
    }
    assert_eq!(material.shown_at(OVERLAP_CELL), own(&IntentKind::ALL));
    assert_eq!(material.shown_at(ENEMY_CELL), own(&[]));
    assert_eq!(material.shown_at(ABSENT_CELL), own(&[]));
}

fn focus_camera(world: &mut World) {
    let mut query = world.query::<(&mut Transform, &mut Projection, &mut CameraZoom2d)>();
    for (mut transform, mut projection, mut zoom) in query.iter_mut(world) {
        transform.translation.x = 0.0;
        transform.translation.y = 0.0;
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
