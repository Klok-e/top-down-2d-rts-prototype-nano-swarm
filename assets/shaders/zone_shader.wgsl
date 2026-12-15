#import bevy_sprite::mesh2d_vertex_output::VertexOutput

@group(2) @binding(2)
var<storage> zone_map: array<u32>;
@group(2) @binding(3)
var<uniform> width: u32;
@group(2) @binding(4)
var<uniform> height: u32;
@group(2) @binding(5)
var<uniform> palette: array<vec4<f32>, 4>;
@group(2) @binding(6)
var<uniform> spectator: u32;

const GATHER: u32 = 0u;
const BUILD: u32 = 1u;
const DEFEND: u32 = 2u;
// A cell's word: the first swarm's kinds in its lowest bits, every other
// swarm's (for spectators) above them, and above both whether the first
// row's swarm holds the cell, or a swarm of the second row does.
const KINDS: u32 = 15u;
const SECOND_SHIFT: u32 = 4u;
const FIRST_HOLDS: u32 = 256u;
// Most screen pixels from a paint mark's centre to its edge.
const MARK_PX: f32 = 6.0;
const SECOND_HOLDS: u32 = 512u;

struct Swatch {
    kind: u32,
    // Left and right edge of the swatch, as fractions of the cell.
    left: f32,
    right: f32,
}

// The swatch of `layers` under `local_x`: the row is divided into equal
// swatches of its kinds, in palette order.
fn swatch(layers: u32, local_x: f32) -> Swatch {
    let count = countOneBits(layers);
    let slot = min(u32(local_x * f32(count)), count - 1u);
    var remaining = slot;
    for (var kind = 0u; kind < 4u; kind++) {
        if (layers & (1u << kind)) != 0u {
            if remaining == 0u {
                return Swatch(kind, f32(slot) / f32(count), f32(slot + 1u) / f32(count));
            }
            remaining -= 1u;
        }
    }
    return Swatch(0u, 0.0, 1.0);
}

fn perimeter(value: u32, x: u32, y: u32, local: vec2<f32>, pixel: vec2<f32>) -> f32 {
    var border = 0.0;
    if local.x < pixel.x * 1.6 && (x == 0u || zone_map[y * width + x - 1u] != value) {
        border = max(border, 1.0 - smoothstep(pixel.x * 0.5, pixel.x * 1.6, local.x));
    }
    if 1.0 - local.x < pixel.x * 1.6 && (x + 1u >= width || zone_map[y * width + x + 1u] != value) {
        border = max(border, 1.0 - smoothstep(pixel.x * 0.5, pixel.x * 1.6, 1.0 - local.x));
    }
    if local.y < pixel.y * 1.6 && (y == 0u || zone_map[(y - 1u) * width + x] != value) {
        border = max(border, 1.0 - smoothstep(pixel.y * 0.5, pixel.y * 1.6, local.y));
    }
    if 1.0 - local.y < pixel.y * 1.6 && (y + 1u >= height || zone_map[(y + 1u) * width + x] != value) {
        border = max(border, 1.0 - smoothstep(pixel.y * 0.5, pixel.y * 1.6, 1.0 - local.y));
    }
    return border;
}

// A small mark of `kind` centred on `centre`: a disc for Gather, a square
// for Build and a diamond for Corridor. It keeps a small size on screen when
// a cell is large.
fn mark(kind: u32, local: vec2<f32>, centre: vec2<f32>, pixel: vec2<f32>) -> f32 {
    let q = abs(local - centre);
    let size = min(0.045, MARK_PX * max(pixel.x, pixel.y));
    var d = 0.0;
    if kind == GATHER {
        d = length(q) - size;
    } else if kind == BUILD {
        d = max(q.x, q.y) - size * 0.85;
    } else {
        d = (q.x + q.y) - size * 1.2;
    }
    let soft = max(pixel.x, pixel.y);
    return 1.0 - smoothstep(-soft, soft, d);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let grid = in.uv * vec2<f32>(f32(width), f32(height));
    let pixel = max(fwidth(grid), vec2<f32>(0.00001));
    let x = min(u32(grid.x), width - 1u);
    let y = min(u32(grid.y), height - 1u);
    let value = zone_map[y * width + x];
    let first = value & KINDS;
    let second = (value >> SECOND_SHIFT) & KINDS;
    if first == 0u && second == 0u {
        return vec4<f32>(0.0);
    }

    // Each swarm gets its own row when both paint the cell.
    let local = clamp(grid - vec2<f32>(f32(x), f32(y)), vec2<f32>(0.0), vec2<f32>(1.0));
    let overlap = first != 0u && second != 0u;
    let use_second = first == 0u || (overlap && local.y >= 0.5);
    let layers = select(first, second, use_second);
    let held = (value & select(FIRST_HOLDS, SECOND_HOLDS, use_second)) != 0u;
    let sw = swatch(layers, local.x);
    var color = palette[sw.kind].rgb;
    let border = perimeter(value, x, y, local, pixel);
    let soft = clamp((pixel.x + pixel.y) * 2.0, 0.01, 0.15);

    // A spectator tells the second swarm's waiting and switched-off paint
    // by its stripes running the other way.
    let direction = select(1.0, -1.0, use_second && spectator != 0u);
    var alpha = 0.0;
    if held {
        // On the swarm's own ground paint leaves the growth untinted: a held
        // claim all but disappears, and other orders keep an outline and a
        // mark of their kind.
        if sw.kind == DEFEND {
            alpha = border * 0.14;
        } else {
            let row_top = select(0.0, 0.5, overlap && use_second);
            let inset = min(vec2<f32>(0.09), MARK_PX * 2.0 * pixel);
            let centre = vec2<f32>(sw.left + min(inset.x, (sw.right - sw.left) * 0.5), row_top + inset.y);
            alpha = max(border * 0.5, mark(sw.kind, local, centre, pixel) * 0.7);
        }
    } else if sw.kind == DEFEND {
        // A pending claim: hatched, an order still waiting.
        let stripe = abs(fract((local.x + local.y * direction) * 5.0) - 0.5);
        let hatch = 1.0 - smoothstep(0.17 - soft, 0.17 + soft, stripe);
        alpha = max(mix(0.05, 0.24, hatch), border * 0.6);
    } else if sw.kind == GATHER || sw.kind == BUILD {
        // Gather and Build where the swarm holds nothing are switched off:
        // grey, faint and dashed.
        color = mix(color, vec3<f32>(dot(color, vec3<f32>(0.3, 0.55, 0.15))), 0.5) * 0.85;
        let dash = step(0.5, fract((local.x + local.y * direction) * 8.0));
        alpha = max(0.08, border * 0.6 * dash);
    } else {
        alpha = mix(0.11, 0.46, border);
    }
    let divider = select(0.0, 1.0 - smoothstep(pixel.y * 0.55, pixel.y * 1.55, abs(local.y - 0.5)), overlap);
    return vec4<f32>(mix(color, vec3<f32>(0.72), divider), mix(alpha, 0.48, divider));
}
