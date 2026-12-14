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
@group(2) @binding(7)
var<uniform> holder_palette: array<vec4<f32>, 2>;

const PAINT_BITS: u32 = 255u;
const HELD_ALPHA: f32 = 0.16;

fn intent_color(layers: u32, local_x: f32) -> vec3<f32> {
    let count = countOneBits(layers);
    var remaining = min(u32(local_x * f32(count)), count - 1u);
    for (var kind = 0u; kind < 4u; kind++) {
        if (layers & (1u << kind)) != 0u {
            if remaining == 0u {
                return palette[kind].rgb;
            }
            remaining -= 1u;
        }
    }
    return vec3<f32>(0.0);
}

fn paint_at(index: u32) -> u32 {
    return zone_map[index] & PAINT_BITS;
}

fn perimeter(value: u32, x: u32, y: u32, local: vec2<f32>, pixel: vec2<f32>) -> f32 {
    var border = 0.0;
    if local.x < pixel.x * 1.6 && (x == 0u || paint_at(y * width + x - 1u) != value) {
        border = max(border, 1.0 - smoothstep(pixel.x * 0.5, pixel.x * 1.6, local.x));
    }
    if 1.0 - local.x < pixel.x * 1.6 && (x + 1u >= width || paint_at(y * width + x + 1u) != value) {
        border = max(border, 1.0 - smoothstep(pixel.x * 0.5, pixel.x * 1.6, 1.0 - local.x));
    }
    if local.y < pixel.y * 1.6 && (y == 0u || paint_at((y - 1u) * width + x) != value) {
        border = max(border, 1.0 - smoothstep(pixel.y * 0.5, pixel.y * 1.6, local.y));
    }
    if 1.0 - local.y < pixel.y * 1.6 && (y + 1u >= height || paint_at((y + 1u) * width + x) != value) {
        border = max(border, 1.0 - smoothstep(pixel.y * 0.5, pixel.y * 1.6, 1.0 - local.y));
    }
    return border;
}

/// Paint of one cell; transparent where the viewer sees none.
fn paint(value: u32, x: u32, y: u32, grid: vec2<f32>, pixel: vec2<f32>) -> vec4<f32> {
    if value == 0u {
        return vec4<f32>(0.0);
    }
    // Kind masks: the first swarm's in bits 0..=3 and, for spectators, every
    // other swarm's in bits 4..=7.
    let first = value & 15u;
    let second = value >> 4u;

    // Each swarm gets its own row when both paint the cell. Divide each row
    // into equal swatches of its active kinds, in palette order.
    let local = clamp(grid - vec2<f32>(f32(x), f32(y)), vec2<f32>(0.0), vec2<f32>(1.0));
    let overlap = first != 0u && second != 0u;
    let use_second = first == 0u || (overlap && local.y >= 0.5);
    let color = intent_color(select(first, second, use_second), local.x);

    // A player sees only their own orders, as solid fill. Spectators see both
    // swarms hatched in opposite directions.
    var fill = 0.11;
    if spectator != 0u {
        let direction = select(-1.0, 1.0, use_second);
        let stripe = abs(fract((local.x + local.y * direction) * 4.0) - 0.5);
        let softness = clamp((pixel.x + pixel.y) * 2.0, 0.01, 0.15);
        let hatch = 1.0 - smoothstep(0.21 - softness, 0.21 + softness, stripe);
        fill = mix(0.038, 0.17, hatch);
    }
    let alpha = mix(fill, 0.46, perimeter(value, x, y, local, pixel));
    let divider = select(0.0, 1.0 - smoothstep(pixel.y * 0.55, pixel.y * 1.55, abs(local.y - 0.5)), overlap);
    return vec4<f32>(mix(color, vec3<f32>(0.72), divider), mix(alpha, 0.48, divider));
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let grid = in.uv * vec2<f32>(f32(width), f32(height));
    let pixel = max(fwidth(grid), vec2<f32>(0.00001));
    let x = min(u32(grid.x), width - 1u);
    let y = min(u32(grid.y), height - 1u);
    let word = zone_map[y * width + x];
    let painted = paint(word & PAINT_BITS, x, y, grid, pixel);

    // Held ground lies under the paint as a plain tint in its holder's colour:
    // bit 8 for the player swarm, bit 9 for any other.
    let held = (word >> 8u) & 3u;
    if held == 0u {
        return painted;
    }
    let tint = holder_palette[select(0u, 1u, held == 2u)].rgb;
    let alpha = painted.a + HELD_ALPHA * (1.0 - painted.a);
    let color = (painted.rgb * painted.a + tint * HELD_ALPHA * (1.0 - painted.a)) / alpha;
    return vec4<f32>(color, alpha);
}
