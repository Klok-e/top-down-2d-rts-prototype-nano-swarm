#import bevy_sprite::mesh2d_vertex_output::VertexOutput

@group(2) @binding(2)
var<storage> zone_map: array<u32>;
@group(2) @binding(3)
var<uniform> width: u32;
@group(2) @binding(4)
var<uniform> height: u32;
@group(2) @binding(5)
var<uniform> color: vec4<f32>;
@group(2) @binding(6)
var<uniform> spectator: u32;
// A pending claim's stripe, fill and outline opacities, and the share of the
// stripes' spacing a stripe covers.
@group(2) @binding(7)
var<uniform> pending: vec4<f32>;
// The playable map: centre in xy, half side in z, corner radius in w.
@group(2) @binding(8)
var<uniform> playable: vec4<f32>;

// Coverage of world point `p` by the playable map, a rounded square: one
// inside, zero outside, with an edge a pixel `px` wide.
fn playable_cover(p: vec2<f32>, px: f32) -> f32 {
    let q = abs(p - playable.xy) - vec2<f32>(playable.z - playable.w);
    let distance = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - playable.w;
    return 1.0 - smoothstep(-px * 0.5, px * 0.5, distance);
}

// A cell's word: whether the first swarm claims the cell and whether another
// swarm does (for spectators), and above those whether the first row's swarm
// holds the cell, or a swarm of the second row does, and whether wire cannot
// reach the first row's pending claim.
const FIRST_CLAIMS: u32 = 1u;
const SECOND_CLAIMS: u32 = 2u;
const CLAIMS: u32 = 3u;
const FIRST_HOLDS: u32 = 4u;
const SECOND_HOLDS: u32 = 8u;
const FIRST_BLOCKED: u32 = 16u;

// The warning colour of claims wire cannot reach, the one growth.wgsl edges
// cut-off ground with.
const BLOCKED_EDGE: vec3<f32> = vec3<f32>(1.0, 0.62, 0.12);

// Coverage by the edge between cells whose words differ, `thick` from the
// cell's side.
fn perimeter(value: u32, x: u32, y: u32, local: vec2<f32>, pixel: vec2<f32>, thick: vec2<f32>) -> f32 {
    let outer = thick + pixel * 0.6;
    let soft = pixel * 1.1;
    let low = 1.0 - smoothstep(outer - soft, outer, local);
    let high = 1.0 - smoothstep(outer - soft, outer, 1.0 - local);
    var border = 0.0;
    if low.x > 0.0 && (x == 0u || zone_map[y * width + x - 1u] != value) {
        border = max(border, low.x);
    }
    if high.x > 0.0 && (x + 1u >= width || zone_map[y * width + x + 1u] != value) {
        border = max(border, high.x);
    }
    if low.y > 0.0 && (y == 0u || zone_map[(y - 1u) * width + x] != value) {
        border = max(border, low.y);
    }
    if high.y > 0.0 && (y + 1u >= height || zone_map[(y + 1u) * width + x] != value) {
        border = max(border, high.y);
    }
    return border;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let grid = in.uv * vec2<f32>(f32(width), f32(height));
    let pixel = max(fwidth(grid), vec2<f32>(0.00001));
    let x = min(u32(grid.x), width - 1u);
    let y = min(u32(grid.y), height - 1u);
    let value = zone_map[y * width + x];
    let world = in.world_position.xy;
    let inside = playable_cover(world, length(fwidth(world)) * 0.70710678);
    if (value & CLAIMS) == 0u || inside <= 0.0 {
        return vec4<f32>(0.0);
    }

    // Each swarm gets its own row when both claim the cell.
    let local = clamp(grid - vec2<f32>(f32(x), f32(y)), vec2<f32>(0.0), vec2<f32>(1.0));
    let overlap = (value & FIRST_CLAIMS) != 0u && (value & SECOND_CLAIMS) != 0u;
    let use_second = (value & FIRST_CLAIMS) == 0u || (overlap && local.y >= 0.5);
    let held = (value & select(FIRST_HOLDS, SECOND_HOLDS, use_second)) != 0u;
    let blocked = !use_second && (value & FIRST_BLOCKED) != 0u;
    // Blocked claims are edged as heavily as cut-off ground, so that the edge
    // reads where a cell is a few pixels wide.
    let thick = select(pixel, max(pixel * 2.5, vec2<f32>(0.03)), blocked);
    let border = perimeter(value, x, y, local, pixel, thick);
    let soft = clamp((pixel.x + pixel.y) * 2.0, 0.01, 0.15);

    // A spectator tells the second swarm's pending claim by its stripes
    // running the other way.
    let direction = select(1.0, -1.0, use_second && spectator != 0u);
    var tint = color.rgb;
    var alpha = 0.0;
    if held {
        // On the swarm's own ground a claim leaves the growth untinted: it
        // all but disappears and keeps an outline.
        alpha = border * 0.14;
    } else {
        // A pending claim: hatched, an order still waiting.
        let stripe = abs(fract((local.x + local.y * direction) * 5.0) - 0.5);
        let half_width = pending.w * 0.5;
        let hatch = 1.0 - smoothstep(half_width - soft, half_width + soft, stripe);
        // Zoomed out, where a cell is under about a hundred pixels wide, its
        // outline is dashed, ten pixels on and six off, so that it does not
        // read as held ground's edge.
        let along_pixels = (local.x + local.y) / max(pixel.x, pixel.y);
        let zoomed_out = smoothstep(0.006, 0.012, max(pixel.x, pixel.y));
        let dash = mix(1.0, step(fract(along_pixels / 16.0), 0.625), zoomed_out);
        alpha = max(mix(pending.y, pending.x, hatch), border * pending.z * dash);
        if blocked {
            tint = mix(tint, BLOCKED_EDGE, border);
            alpha = max(mix(pending.y, pending.x, hatch), border * 0.9);
        }
    }
    let divider = select(0.0, 1.0 - smoothstep(pixel.y * 0.55, pixel.y * 1.55, abs(local.y - 0.5)), overlap);
    return vec4<f32>(mix(tint, vec3<f32>(0.72), divider), mix(alpha, 0.48, divider) * inside);
}
