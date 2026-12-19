// The radial menu of a Stronghold: a ring of six sectors, clockwise from the
// top 5%, 10%, 20%, 50%, an Attack icon and a Reset icon. The percent labels
// are text nodes laid over it; the icons are drawn here.
//
// Lengths are in logical pixels from the centre of the node, with y down. They
// match the radii the menu's hit test uses.
#import bevy_ui::ui_vertex_output::UiVertexOutput

// x: hovered sector or -1, y: sector of the Stronghold's share or -1,
// z: 1 when an Attack can be ordered, w: how open the menu is, 0 to 1.
@group(1) @binding(0) var<uniform> state: vec4<f32>;
// The swarm's colour.
@group(1) @binding(1) var<uniform> tint: vec4<f32>;

const PI: f32 = 3.14159265359;
const INNER: f32 = 38.0;
const OUTER: f32 = 120.0;
const HALF_GAP: f32 = 2.0;
const ICON_RADIUS: f32 = 79.0;

fn direction(sector: f32) -> vec2<f32> {
    let angle = sector * PI / 3.0;
    return vec2<f32>(sin(angle), -cos(angle));
}

fn capsule(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, radius: f32) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h) - radius;
}

fn triangle(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> f32 {
    let e0 = b - a;
    let e1 = c - b;
    let e2 = a - c;
    let v0 = p - a;
    let v1 = p - b;
    let v2 = p - c;
    let pq0 = v0 - e0 * clamp(dot(v0, e0) / dot(e0, e0), 0.0, 1.0);
    let pq1 = v1 - e1 * clamp(dot(v1, e1) / dot(e1, e1), 0.0, 1.0);
    let pq2 = v2 - e2 * clamp(dot(v2, e2) / dot(e2, e2), 0.0, 1.0);
    let s = sign(e0.x * e2.y - e0.y * e2.x);
    let d = min(min(
        vec2<f32>(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x)),
        vec2<f32>(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x))),
        vec2<f32>(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x)));
    return -sqrt(d.x) * sign(d.y);
}

// A reticle: a ring with four ticks and a dot, the mark of an Attack.
fn attack_icon(q: vec2<f32>) -> f32 {
    var d = abs(length(q) - 10.0) - 1.9;
    d = min(d, capsule(q, vec2<f32>(0.0, -17.0), vec2<f32>(0.0, -6.5), 1.9));
    d = min(d, capsule(q, vec2<f32>(0.0, 6.5), vec2<f32>(0.0, 17.0), 1.9));
    d = min(d, capsule(q, vec2<f32>(-17.0, 0.0), vec2<f32>(-6.5, 0.0), 1.9));
    d = min(d, capsule(q, vec2<f32>(6.5, 0.0), vec2<f32>(17.0, 0.0), 1.9));
    d = min(d, length(q) - 2.4);
    return d;
}

// A circular arrow.
fn reset_icon(q: vec2<f32>) -> f32 {
    let radius = 13.0;
    let angle = atan2(q.x, -q.y);
    let degrees = (angle * 180.0 / PI + 360.0) % 360.0;
    var arc = abs(length(q) - radius) - 2.4;
    if degrees > 24.0 && degrees < 84.0 {
        arc = 1.0e3;
    }
    let end = 24.0 * PI / 180.0;
    let at = vec2<f32>(sin(end), -cos(end)) * radius;
    let along = vec2<f32>(cos(end), sin(end));
    let across = vec2<f32>(-along.y, along.x);
    let head = triangle(q, at + along * 9.0, at - along * 2.0 + across * 7.0, at - along * 2.0 - across * 7.0);
    return min(arc, head);
}

fn coverage(distance: f32) -> f32 {
    return clamp(0.5 - distance, 0.0, 1.0);
}

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let p = (in.uv - vec2<f32>(0.5)) * in.size;
    let r = length(p);
    let open = clamp(state.w, 0.0, 1.0);

    let angle = atan2(p.x, -p.y);
    let degrees = (angle * 180.0 / PI + 390.0) % 360.0;
    let sector = floor(degrees / 60.0);
    let local = (degrees - sector * 60.0 - 30.0) * PI / 180.0;

    let base = vec3<f32>(0.04, 0.05, 0.065);
    let accent = tint.rgb;
    var rgb = base;
    var alpha = 0.0;

    // The ring, split into sectors by thin gaps.
    let ring = coverage(max(INNER - r, r - OUTER));
    let to_gap = r * sin(PI / 6.0 - abs(local));
    let sector_mask = ring * clamp(to_gap - HALF_GAP + 0.5, 0.0, 1.0);
    let hovered = abs(state.x - sector) < 0.5;
    let current = abs(state.y - sector) < 0.5;
    let attack_off = abs(sector - 4.0) < 0.5 && state.z < 0.5;
    var fill = base * (0.9 + 0.35 * (r - INNER) / (OUTER - INNER));
    if current {
        fill = mix(fill, accent, 0.2);
    }
    if hovered && !attack_off {
        fill = mix(fill, accent, 0.4);
    }
    if attack_off {
        fill = fill * 0.7;
    }
    rgb = fill;
    alpha = 0.94 * sector_mask;

    // Rims at the ring's edges, brighter on the current share and the hovered sector.
    let edge = min(abs(r - OUTER), abs(r - INNER));
    let rim = coverage(edge - 0.8) * sector_mask;
    var rim_strength = 0.35;
    if current {
        rim_strength = 0.9;
    }
    if hovered && !attack_off {
        rim_strength = 1.0;
    }
    rgb = mix(rgb, accent, rim * rim_strength);
    alpha = max(alpha, rim * 0.98);

    // The cell's share sits in the middle, under a disc.
    let disc = coverage(r - (INNER - 6.0));
    let disc_edge = coverage(abs(r - (INNER - 6.0)) - 0.8);
    rgb = mix(rgb, base, disc);
    alpha = max(alpha, 0.92 * disc);
    rgb = mix(rgb, accent, disc_edge * 0.8);
    alpha = max(alpha, disc_edge * 0.95);

    // The Attack and Reset icons.
    let attack_at = p - direction(4.0) * ICON_RADIUS;
    let reset_at = p - direction(5.0) * ICON_RADIUS;
    var attack_color = vec3<f32>(1.0, 0.45, 0.35);
    var attack_alpha = 1.0;
    if state.z < 0.5 {
        attack_color = vec3<f32>(0.55, 0.57, 0.6);
        attack_alpha = 0.4;
    }
    let attack_cover = coverage(attack_icon(attack_at)) * attack_alpha;
    let reset_cover = coverage(reset_icon(reset_at));
    rgb = mix(rgb, attack_color, attack_cover);
    alpha = max(alpha, attack_cover);
    rgb = mix(rgb, vec3<f32>(0.95, 0.96, 0.98), reset_cover);
    alpha = max(alpha, reset_cover);

    return vec4<f32>(rgb, alpha * open);
}
