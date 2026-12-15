// Held ground as a growth. Data layout: src/growth/field.rs.
#import bevy_sprite::mesh2d_vertex_output::VertexOutput

struct GrowthParams {
    cell_rect: vec4<i32>,
    nav_rect: vec4<i32>,
    // Simulation seconds, the same modulo the light's cycle, spread and
    // wither durations.
    clock: vec4<f32>,
    player: vec4<f32>,
    other: vec4<f32>,
    roots: array<vec4<f32>, 4>,
}

@group(2) @binding(0) var<storage, read> cells: array<u32>;
@group(2) @binding(1) var<storage, read> nav: array<u32>;
@group(2) @binding(2) var<storage, read> near: array<u32>;
@group(2) @binding(3) var<uniform> params: GrowthParams;

const CELL: f32 = 512.0;
const NAV: f32 = 72.0;
const LINK_E: u32 = 4u;
const LINK_N: u32 = 8u;
const LINK_W: u32 = 16u;
const LINK_S: u32 = 32u;
const LINKS: u32 = 60u;
const LIVE: u32 = 64u;
const ROOT: u32 = 128u;
const CUT_OFF: u32 = 4u;
const MAX_SEGMENTS: u32 = 12u;

// Light leaves the Root every PERIOD / SPEED seconds; LIGHT_SPEED * 60 is a
// multiple of LIGHT_PERIOD so that the wrapped clock repeats seamlessly.
const LIGHT_SPEED: f32 = 640.0;
const LIGHT_PERIOD: f32 = 960.0;
// Reach of a fully grown cell from its Filaments, in world units.
const FULL_REACH: f32 = 440.0;
// Width of the band in which the threads of two trunks interleave.
const MEET_BAND: f32 = 170.0;

// ---------------------------------------------------------------- lookups

fn cell_index(c: vec2<i32>) -> i32 {
    let l = c - params.cell_rect.xy;
    if any(l < vec2<i32>(0)) || any(l >= params.cell_rect.zw) {
        return -1;
    }
    return l.y * params.cell_rect.z + l.x;
}

fn holder_at(c: vec2<i32>) -> u32 {
    let i = cell_index(c);
    if i < 0 {
        return 0u;
    }
    return cells[u32(i) * 2u] & 3u;
}

fn nav_index(n: vec2<i32>) -> i32 {
    let l = n - params.nav_rect.xy;
    if any(l < vec2<i32>(0)) || any(l >= params.nav_rect.zw) {
        return -1;
    }
    return l.y * params.nav_rect.z + l.x;
}

fn nav_at(n: vec2<i32>) -> u32 {
    let i = nav_index(n);
    if i < 0 {
        return 0u;
    }
    return nav[u32(i)];
}

fn depth_of(v: u32) -> f32 {
    return f32((v >> 8u) & 0xffffu);
}

fn colour_of(slot: u32) -> vec3<f32> {
    return select(params.other.rgb, params.player.rgb, slot == 1u);
}

// ---------------------------------------------------------------- noise

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn hash_i(p: vec2<i32>) -> f32 {
    return f32(pcg(u32(p.x) * 1597334677u ^ pcg(u32(p.y) + 0x9e3779b9u))) / 4294967295.0;
}

fn hash3(a: f32, b: f32, c: f32) -> f32 {
    return hash_i(vec2<i32>(i32(a) * 7919 + i32(c) * 104729, i32(b) * 31 + i32(c)));
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash_i(i);
    let b = hash_i(i + vec2<i32>(1, 0));
    let c = hash_i(i + vec2<i32>(0, 1));
    let d = hash_i(i + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm2(p: vec2<f32>) -> f32 {
    return (vnoise(p) * 0.66 + vnoise(p * 2.03 + vec2<f32>(17.1, 9.7)) * 0.34);
}

fn line_cover(dist: f32, width: f32, px: f32) -> f32 {
    let w = max(width, px);
    return (1.0 - smoothstep(w * 0.5 - px * 0.5, w * 0.5 + px * 0.5, dist)) * min(width / px, 1.0);
}

// Travelling light: a bright head moving toward larger `phase` with a tail.
fn light(phase: f32) -> f32 {
    let q = fract((LIGHT_SPEED * params.clock.y - phase) / LIGHT_PERIOD) * LIGHT_PERIOD;
    return exp(-q / 90.0) * smoothstep(0.0, 14.0, q);
}

// ---------------------------------------------------------------- trunks

struct Segment {
    d: f32,
    // Path length from the Root at the nearest point.
    s: f32,
    // Offset along the trunk beyond the segment's end.
    ext: f32,
    side: f32,
    live: f32,
    pt: vec2<f32>,
    dir: vec2<f32>,
}

struct Trunks {
    // The holder's segments, for the threads.
    own: array<Segment, MAX_SEGMENTS>,
    count: u32,
    // The nearest trunk of any owner, measured from the wobbled point.
    trunk_d: f32,
    trunk_s: f32,
    trunk_live: f32,
    trunk_slot: u32,
    // Distance to the nearest junction.
    knot_d: f32,
}

fn segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, da: f32, db: f32, live: f32) -> Segment {
    let ba = b - a;
    let pa = p - a;
    let t = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-4), 0.0, 1.0);
    let q = pa - ba * t;
    let dir = normalize(ba + vec2<f32>(1e-5, 0.0)) * select(-1.0, 1.0, db >= da);
    return Segment(
        length(q),
        mix(da, db, t) * NAV,
        dot(q, dir),
        select(-1.0, 1.0, dir.x * q.y - dir.y * q.x >= 0.0),
        live,
        a + ba * t,
        dir,
    );
}

// How far a trunk wanders from its Filament's centre line: at most 27
// world units, so that it stays inside the Filament's navigation cells.
fn wobble(p: vec2<f32>) -> vec2<f32> {
    let slow = vec2<f32>(vnoise(p / 190.0), vnoise(p / 190.0 + vec2<f32>(17.3, 5.1))) - 0.5;
    let quick = vec2<f32>(vnoise(p / 70.0 + vec2<f32>(4.1, 9.2)), vnoise(p / 70.0 + vec2<f32>(23.7, 1.9))) - 0.5;
    return slow * 44.0 + quick * 10.0;
}

// Radius of the arc on which a trunk turns a corner: half a navigation cell,
// so that the arc stays inside the corner's own cell.
const BEND: f32 = 36.0;

// The two directions of a node's links if it is a corner: two links at
// right angles and no Root. Zero otherwise.
fn corner_dirs(v: u32) -> vec4<f32> {
    let links = v & LINKS;
    if (v & ROOT) != 0u || countOneBits(links) != 2u || links == (LINK_E | LINK_W)
        || links == (LINK_N | LINK_S) {
        return vec4<f32>(0.0);
    }
    let horizontal = select(vec2<f32>(-1.0, 0.0), vec2<f32>(1.0, 0.0), (links & LINK_E) != 0u);
    let vertical = select(vec2<f32>(0.0, -1.0), vec2<f32>(0.0, 1.0), (links & LINK_N) != 0u);
    return vec4<f32>(horizontal, vertical);
}

fn is_corner(v: u32) -> bool {
    return any(corner_dirs(v) != vec4<f32>(0.0));
}

fn gather(p: vec2<f32>, holder: u32) -> Trunks {
    var out: Trunks;
    out.count = 0u;
    out.trunk_d = 1e5;
    out.trunk_s = 0.0;
    out.trunk_live = 0.0;
    out.trunk_slot = 0u;
    out.knot_d = 1e5;
    let pw = p + wobble(p);
    let home = vec2<i32>(floor(p / NAV));
    let index = nav_index(home);
    if index < 0 {
        return out;
    }
    for (var slot = 0u; slot < 8u; slot++) {
        let byte = (near[u32(index) * 2u + slot / 4u] >> (8u * (slot % 4u))) & 255u;
        if byte == 0u {
            break;
        }
        let n = home + vec2<i32>(i32(byte & 15u) - 8, i32(byte >> 4u) - 8);
        let v = nav_at(n);
        let owner = v & 3u;
        let a = (vec2<f32>(n) + 0.5) * NAV;
        let da = depth_of(v);
        let live_a = f32((v & LIVE) != 0u);
        if countOneBits(v & LINKS) >= 3u || (v & ROOT) != 0u {
            out.knot_d = min(out.knot_d, length(pw - a));
        }
        // A corner turns on a quarter arc.
        let bend = corner_dirs(v);
        let corner = any(bend != vec4<f32>(0.0));
        if corner {
            let d1 = bend.xy;
            let d2 = bend.zw;
            let centre = a + (d1 + d2) * BEND;
            let rel = pw - centre;
            let x1 = dot(rel, -d2);
            let x2 = dot(rel, -d1);
            if x1 >= 0.0 && x2 >= 0.0 {
                let dist = abs(length(rel) - BEND);
                if dist < out.trunk_d {
                    let t = atan2(x2, x1) / 1.5707964;
                    let s1 = mix(da, depth_of(nav_at(n + vec2<i32>(d1))), BEND / NAV) * NAV;
                    let s2 = mix(da, depth_of(nav_at(n + vec2<i32>(d2))), BEND / NAV) * NAV;
                    out.trunk_d = dist;
                    out.trunk_s = mix(s1, s2, t);
                    out.trunk_live = live_a;
                    out.trunk_slot = owner;
                }
            }
        }
        for (var k = 0u; k < 3u; k++) {
            var b = a;
            var db = da;
            var live = live_a;
            // The stretch of trunk drawn: shortened where an end turns on an arc.
            var ta = a;
            var tb = a;
            var tda = da;
            var tdb = da;
            if k < 2u {
                let ahead = select(vec2<i32>(0, 1), vec2<i32>(1, 0), k == 0u);
                if (v & select(LINK_N, LINK_E, k == 0u)) == 0u {
                    continue;
                }
                let w = nav_at(n + ahead);
                b = a + vec2<f32>(ahead) * NAV;
                db = depth_of(w);
                live = live_a * f32((w & LIVE) != 0u);
                let cut = BEND / NAV;
                ta = select(a, mix(a, b, cut), corner);
                tda = select(da, mix(da, db, cut), corner);
                tb = select(b, mix(b, a, cut), is_corner(w));
                tdb = select(db, mix(db, da, cut), is_corner(w));
            } else {
                if (v & LINKS) != 0u {
                    continue;
                }
                b = a + vec2<f32>(0.01, 0.0);
                tb = b;
            }
            let trunk = segment(pw, ta, tb, tda, tdb, live);
            if trunk.d < out.trunk_d {
                out.trunk_d = trunk.d;
                out.trunk_s = trunk.s;
                out.trunk_live = live;
                out.trunk_slot = owner;
            }
            if owner == holder && out.count < MAX_SEGMENTS {
                out.own[out.count] = segment(pw, a, b, da, db, live);
                out.count++;
            }
        }
    }
    return out;
}

// Whether two nearest segments belong to different stretches of trunk, so
// that their threads must interleave rather than continue one another.
fn distinct(a: Segment, b: Segment) -> bool {
    let parallel = abs(dot(a.dir, b.dir)) > 0.9;
    if !parallel {
        return true;
    }
    let gap = b.pt - a.pt;
    let gl = length(gap);
    return gl > 1.0 && abs(dot(gap / gl, a.dir)) < 0.9;
}

// ---------------------------------------------------------------- threads

// Threads are hyphae in a (u, v) frame beside a trunk: `v` is the distance
// from the trunk and `u` runs along it. A root hypha leaves the trunk at its
// own angle and wanders; each hypha forks into thinner side branches that
// leave it at an angle, taper and stop. How many hyphae exist varies from
// clump to bare patchiness.
const ROOT_SPACING: f32 = 64.0;
const LEVELS: u32 = 3u;

struct Hypha {
    u0: f32,
    v0: f32,
    slope: f32,
    len: f32,
    width: f32,
    seed: f32,
    level: u32,
}

fn hypha_u(h: Hypha, v: f32) -> f32 {
    let t = max(v - h.v0, 0.0);
    let n = vnoise(vec2<f32>(v / 80.0 + h.seed * 13.7, h.seed * 7.1)) - 0.5;
    // A branch leaves along its parent and bends away over its first stretch.
    let bend = select(t, t * t / (t + 30.0), h.level > 0u);
    return h.u0 + h.slope * bend + n * 34.0 * smoothstep(0.0, 60.0, t);
}

// How crowded the hyphae are around (u, v): clumps and bare patches.
fn density(u: f32, v: f32, seed: f32) -> f32 {
    let n = vnoise(vec2<f32>(u / 210.0 + seed * 3.0, v / 170.0 + seed));
    return smoothstep(0.22, 0.72, n);
}

fn branch(h: Hypha, k: u32) -> Hypha {
    let seed = fract(h.seed * 7.31 + f32(k) * 0.379 + 0.123) * 1000.0;
    let at = h.len * (0.2 + 0.55 * hash3(seed, 1.0, 3.0));
    let v0 = h.v0 + at;
    let side = select(-1.0, 1.0, k == 0u);
    let turn = side * (0.45 + 0.65 * hash3(seed, 2.0, 5.0));
    return Hypha(
        hypha_u(h, v0),
        v0,
        clamp(h.slope + turn, -1.6, 1.6),
        h.len * (0.4 + 0.45 * hash3(seed, 4.0, 7.0)),
        h.width * 0.68,
        seed,
        h.level + 1u,
    );
}

fn exists(h: Hypha) -> bool {
    return hash3(h.seed, 9.0, 11.0) < mix(0.2, 0.97, density(h.u0, h.v0, fract(h.seed * 0.01)));
}

struct Threads {
    cover: f32,
    // Light carried out along the threads.
    glow: f32,
    // Threads too fine for the zoom, as a mean density.
    fine: f32,
}

// The threads on one `side` of a trunk at frame position (u, v). `meet` is
// how much nearer this trunk is than another whose threads meet these;
// `edge` how far the point lies inside held ground; `s` the path length
// from the Root where the threads leave the trunk.
// How far along the trunk's frame `x` lies, in world units: `u` measures
// path length up to the end at `fan.x` and an angle beyond it, where a unit
// of it spans `fan.y` world units; `fan.z` is the side of the end, or zero
// beside the trunk.
fn frame_world(x: f32, fan: vec3<f32>) -> f32 {
    let beyond = (x - fan.x) * fan.z > 0.0;
    return select(x, fan.x + (x - fan.x) * fan.y, beyond);
}

fn threads(u: f32, v: f32, fan: vec3<f32>, side: f32, s: f32, live: f32, meet: f32, edge: f32, px: f32) -> Threads {
    var out = Threads(0.0, 0.0, 0.0);
    let seed = side * 0.5 + 1.5;
    var stack: array<Hypha, 12>;
    let i0 = floor(u / ROOT_SPACING);
    // Once even the coarsest hyphae have faded out, none would show.
    let shown = smoothstep(4.0, 10.0, ROOT_SPACING / px) > 0.0;
    for (var j = -3; j <= 3; j++) {
        if !shown {
            break;
        }
        let i = i0 + f32(j);
        let h0 = hash3(i, 1.0, seed * 17.0);
        let root = Hypha(
            (i + 0.8 * (hash3(i, 2.0, seed * 17.0) - 0.5)) * ROOT_SPACING,
            h0 * 12.0,
            (hash3(i, 3.0, seed * 17.0) - 0.5) * 1.3,
            170.0 + 230.0 * hash3(i, 4.0, seed * 17.0),
            2.6,
            i * 1.618 + seed * 97.0,
            0u,
        );
        if !exists(root) {
            continue;
        }
        var top = 1;
        stack[0] = root;
        while top > 0 {
            top -= 1;
            let h = stack[top];
            if v < h.v0 {
                continue;
            }
            let spacing = ROOT_SPACING / exp2(f32(h.level));
            let fade = smoothstep(4.0, 10.0, spacing / px);
            let t = v - h.v0;
            let reach = h.len * (1.0 + 1.2 * f32(LEVELS - h.level));
            let c = hypha_u(h, min(v, h.v0 + h.len));
            if abs(u - c) > reach + 30.0 {
                continue;
            }
            if fade > 0.0 && t <= h.len {
                let cw = frame_world(c, fan);
                var d = abs(frame_world(u, fan) - cw);
                if d < 24.0 {
                    let slope = (frame_world(hypha_u(h, v + 2.0), fan) - cw) / 2.0;
                    d = d / sqrt(1.0 + slope * slope);
                }
                let age = t / h.len;
                // Thick where it leaves, hair-fine at its tip.
                let w = h.width * pow(1.0 - age, 1.3) + 0.35;
                // Each hypha ends at its own distance from the meeting line and
                // from the edge of held ground, so neither shows as a crease.
                let r = hash3(h.seed, 5.0, 13.0);
                let cut = (r - 0.5) * MEET_BAND;
                let ends = smoothstep(cut, cut + 14.0, meet)
                    * smoothstep(0.0, 16.0, edge + (hash3(h.seed, 6.0, 17.0) - 0.3) * 70.0);
                let tip = 1.0 - smoothstep(0.85, 1.0, age);
                // Brightest where it leaves the trunk, dim toward its tip.
                let strength = mix(1.0, 0.3, age) * (1.0 - 0.15 * f32(h.level));
                let cover = line_cover(d, w, px) * fade * tip * ends * strength;
                out.cover = max(out.cover, cover);
            }
            if h.level < LEVELS {
                for (var k = 0u; k < 2u; k++) {
                    let child = branch(h, k);
                    if v >= child.v0 && top < 12 && exists(child) {
                        stack[top] = child;
                        top += 1;
                    }
                }
            }
        }
    }
    out.cover *= mix(0.45, 1.0, exp(-v / 260.0));
    out.glow = light(s + v) * out.cover * exp(-v / 260.0) * live;
    // Mean coverage of the hyphae that have faded out at this zoom.
    let coarse = smoothstep(4.0, 10.0, ROOT_SPACING / px);
    let finest = smoothstep(4.0, 10.0, ROOT_SPACING / exp2(f32(LEVELS)) / px);
    out.fine = (1.0 - 0.5 * (coarse + finest)) * 0.2 * density(u, v, seed * 0.01) * exp(-v / 300.0)
        * smoothstep(-20.0, 30.0, meet + MEET_BAND * 0.5);
    return out;
}

// Where a trunk ends, its threads fan out from the end as rays: the frame
// position of a point in the region beyond the end of `seg`.
const FAN_RADIUS: f32 = 140.0;

fn frame_u(seg: Segment) -> f32 {
    let along = abs(seg.ext);
    let lateral = sqrt(max(seg.d * seg.d - along * along, 0.0));
    // Zero beside the segment, where `along` is zero.
    let angle = atan2(along, max(lateral, 1e-3));
    return seg.s + sign(seg.ext) * angle * FAN_RADIUS;
}

// Lateral distance from the line of `seg` beyond its end, growing without
// a step to a large value beside it.
fn fan_lateral(seg: Segment) -> f32 {
    let along = abs(seg.ext);
    let lateral = sqrt(max(seg.d * seg.d - along * along, 0.0));
    return lateral + (1.0 - smoothstep(0.0, 30.0, along)) * (MEET_BAND + 30.0);
}

fn segment_threads(seg: Segment, meet: f32, edge: f32, px: f32) -> Threads {
    let u = frame_u(seg);
    let lateral = fan_lateral(seg);
    // Beside the segment `ext` is zero up to rounding: no fan there.
    let fan = vec3<f32>(
        seg.s,
        clamp(seg.d / FAN_RADIUS, 0.05, 1.0),
        select(0.0, sign(seg.ext), abs(seg.ext) > 0.01),
    );
    if lateral >= MEET_BAND * 0.5 + 14.0 {
        return threads(u, seg.d, fan, seg.side, seg.s, seg.live, meet, edge, px);
    }
    // Straight ahead of a trunk's end the two sides' fans meet; interleave them.
    var th = threads(u, seg.d, fan, seg.side, seg.s, seg.live, min(meet, lateral * 2.0), edge, px);
    let other = threads(u, seg.d, fan, -seg.side, seg.s, seg.live, min(meet, -lateral * 2.0), edge, px);
    th.cover = max(th.cover, other.cover);
    th.glow = max(th.glow, other.glow);
    th.fine = max(th.fine, other.fine);
    return th;
}

// Short hairs out of a trunk at frame position of `seg`, one in each band
// of `HAIR_SPACING` along it, and their mean cover where they are too fine.
const HAIR_SPACING: f32 = 7.0;

fn felt_at(seg: Segment, px: f32) -> f32 {
    let u = frame_u(seg);
    let v = seg.d;
    let side = seg.side * 3.0 + 5.0;
    let visible = smoothstep(1.5, 4.0, HAIR_SPACING / px);
    var hair = 0.0;
    if visible > 0.0 {
        let band = floor(u / HAIR_SPACING);
        for (var j = -1; j <= 1; j++) {
            let k = band + f32(j);
            let len = 16.0 + 46.0 * hash3(k, side, 21.0);
            let along = v - 3.0 * hash3(k, side, 22.0);
            if along <= 0.0 || along >= len {
                continue;
            }
            let slant = (hash3(k, side, 23.0) - 0.5) * 0.9;
            let centre = (k + 0.5 + (hash3(k, side, 24.0) - 0.5) * 0.6) * HAIR_SPACING + slant * along;
            let age = along / len;
            hair = max(hair, line_cover(abs(u - centre), 1.2 * (1.0 - age) + 0.3, px) * (1.0 - age));
        }
    }
    return mix(0.1, hair * 0.45, visible);
}

// ---------------------------------------------------------------- compose

struct Paint {
    col: vec3<f32>,
    a: f32,
}

fn over(dst: Paint, col: vec3<f32>, a: f32) -> Paint {
    let aa = clamp(a, 0.0, 1.0);
    return Paint(col * aa + dst.col * (1.0 - aa), aa + dst.a * (1.0 - aa));
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let p = in.world_position.xy;
    let px = max(length(fwidth(p)) * 0.70710678, 0.01);
    let now = params.clock.x;
    // Detail finer than about two pixels fades out, so the far view is steady.
    let fine_detail = smoothstep(1.5, 4.0, 23.0 / px);
    // Detail drawn close up: full close up, about half at middle zoom, none
    // far out.
    let close = clamp((16.0 / px - 1.0) / 3.0, 0.0, 1.0);

    // Held ground, looked up through a warp so that cell edges are not straight.
    let warp = (vec2<f32>(fbm2(p / 330.0), fbm2(p / 330.0 + vec2<f32>(31.7, 11.3))) - 0.5) * 90.0;
    let q = p + warp;
    let c = vec2<i32>(floor(q / CELL));
    let ci = cell_index(c);
    var word = 0u;
    var since = 0.0;
    if ci >= 0 {
        word = cells[u32(ci) * 2u];
        since = bitcast<f32>(cells[u32(ci) * 2u + 1u]);
    }
    let holder = word & 3u;
    let trunks = gather(p, holder);
    if holder == 0u && trunks.trunk_d > 40.0 && trunks.knot_d > 40.0 {
        return vec4<f32>(0.0);
    }

    var out = Paint(vec3<f32>(0.0), 0.0);
    var glow = vec3<f32>(0.0);

    if holder != 0u {
        let cut_off = (word & CUT_OFF) != 0u;
        let start = f32((word >> 8u) & 255u) / 255.0;
        let age = max(now - since, 0.0);
        var cover = min(start + age / params.clock.z, 1.0);
        if cut_off {
            cover = max(start - age / params.clock.w, 0.0);
        }
        let growing = f32(!cut_off && cover < 1.0);
        let wither = select(0.0, 1.0 - cover, cut_off);

        // Distance inside held ground, and to another swarm's ground.
        let local = q - vec2<f32>(c) * CELL;
        var e_out = 1e4;
        var e_enemy = 1e4;
        var dists = array<f32, 4>(local.x, CELL - local.x, local.y, CELL - local.y);
        var steps = array<vec2<i32>, 4>(vec2<i32>(-1, 0), vec2<i32>(1, 0), vec2<i32>(0, -1), vec2<i32>(0, 1));
        for (var k = 0; k < 4; k++) {
            let n = holder_at(c + steps[k]);
            if n == 0u {
                e_out = min(e_out, dists[k]);
            } else if n != holder {
                e_enemy = min(e_enemy, dists[k]);
            }
        }
        for (var k = 0; k < 4; k++) {
            let o = vec2<i32>(select(-1, 1, (k & 1) == 1), select(-1, 1, k >= 2));
            let corner = vec2<f32>(select(0.0, CELL, o.x > 0), select(0.0, CELL, o.y > 0));
            let n = holder_at(c + o);
            if n == 0u {
                e_out = min(e_out, length(local - corner));
            } else if n != holder {
                e_enemy = min(e_enemy, length(local - corner));
            }
        }
        var frill = 0.0;
        if fine_detail > 0.0 {
            frill = ((vnoise(p / 23.0) - 0.5) * 30.0 + (vnoise(p / 8.0) - 0.5) * 10.0) * fine_detail;
        }
        let edge = e_out + frill;

        // The nearest stretch of the holder's trunk, and the nearest distinct
        // one whose threads meet these.
        var first = 0u;
        var d1 = 1e5;
        for (var k = 0u; k < trunks.count; k++) {
            let s = trunks.own[k];
            if s.d < d1 - 0.05 || (abs(s.d - d1) < 0.05 && abs(s.ext) < abs(trunks.own[first].ext)) {
                d1 = s.d;
                first = k;
            }
        }
        var second = first;
        var d2 = 1e5;
        for (var k = 0u; k < trunks.count; k++) {
            let s = trunks.own[k];
            if k != first && s.d < d2 && distinct(trunks.own[first], s) {
                d2 = s.d;
                second = k;
            }
        }
        let has_trunk = trunks.count > 0u;

        // How far the growth reaches from its trunks: it bulges out while the
        // cell spreads and draws back while it is cut off.
        var reach = FULL_REACH;
        if growing > 0.0 {
            reach = FULL_REACH * (1.0 - (1.0 - cover) * (1.0 - cover));
        }
        if cut_off {
            reach = 24.0 + (FULL_REACH - 24.0) * cover;
        }
        let meniscus = (vnoise(p / 70.0) - 0.5) * 50.0;
        let front = select(-1e4, reach - d1 + meniscus, has_trunk);
        let inside = smoothstep(-px, px, front) * smoothstep(-px, px, edge)
            * smoothstep(6.0 - px, 6.0 + px, e_enemy);

        var base = colour_of(holder);
        let grey = vec3<f32>(dot(base, vec3<f32>(0.3, 0.55, 0.15))) * 0.75 + vec3<f32>(0.08);
        base = mix(base, grey, smoothstep(0.0, 0.2, wither) * (0.55 + 0.45 * wither));
        let decay = 1.0 - 0.6 * wither;

        if inside > 0.0 {
            // Threads, filling in behind the front while the cell spreads.
            var th = Threads(0.0, 0.0, 0.0);
            if has_trunk {
                let behind = mix(1.0, smoothstep(30.0, 110.0, front), growing);
                th = segment_threads(trunks.own[first], d2 - d1, edge, px);
                if d2 - d1 < MEET_BAND * 0.5 + 16.0 {
                    let other = segment_threads(trunks.own[second], d1 - d2, edge, px);
                    th.cover = max(th.cover, other.cover);
                    th.glow = max(th.glow, other.glow);
                    th.fine = max(th.fine, other.fine);
                }
                th.cover *= behind;
                th.glow *= behind;
                th.fine *= behind;
            }
            // Dying threads break apart.
            if cut_off {
                th.cover *= smoothstep(wither * 0.95 - 0.1, wither * 0.95 + 0.05, vnoise(p / 11.0));
            }

            // Depth: the ground darkens under the growth, and a glow in the
            // swarm's colour lies under the threads, strongest beside the
            // trunks and patchy where the threads clump.
            let near_trunk = exp(-d1 / 170.0);
            // Close up, the wash ends in bays and tongues inside the cell
            // while the thread tips run on to its edge.
            var meander = 0.0;
            if close > 0.0 {
                meander = (vnoise(p / 120.0) * 0.7 + vnoise(p / 45.0 + vec2<f32>(7.0, 3.0)) * 0.3)
                    * 70.0 * close;
            }
            let inner = smoothstep(-10.0, 90.0, edge - meander);
            out = over(out, vec3<f32>(0.0), 0.2 * inner * inside);
            let patchiness = 0.6 + 0.8 * vnoise(p / 190.0);
            // Close up the threads and felt carry the shape: the wash thins,
            // most of it kept beside the trunks.
            let wash = mix(0.025 + 0.075 * near_trunk, 0.008 + 0.07 * exp(-d1 / 110.0), close);
            let body = wash * patchiness * inner + th.fine * mix(1.0, 0.45 * inner, close);
            out = over(out, base * 0.75, body * decay * inside);
            // Felt: short hairs standing out from the trunk, dense beside it;
            // where they are finer than the pixels, their mean density.
            if has_trunk && d1 < 80.0 && close > 0.0 {
                // Beside the trunk only: it stops where the trunk ends.
                let felt = felt_at(trunks.own[first], px) * exp(-d1 / 40.0)
                    * (1.0 - smoothstep(0.0, 20.0, abs(trunks.own[first].ext)))
                    * (1.0 - smoothstep(50.0, 80.0, d1)) * smoothstep(0.0, 0.3, close)
                    * mix(1.0, smoothstep(30.0, 110.0, front), growing);
                out = over(out, base * 0.9, felt * decay * inside);
            }
            out = over(out, base * 0.95, th.cover * 0.85 * decay * inside);
            glow += base * th.glow * 1.6 * inside * decay;

            // The spreading front: a bright rim with a soft membrane behind it.
            let rim = exp(-max(front, 0.0) / 6.0) * growing;
            let membrane = exp(-max(front, 0.0) / 55.0) * growing * 0.16;
            out = over(out, mix(base, vec3<f32>(1.0), 0.3), (rim * 0.75 + membrane) * inside);
            glow += base * rim * 0.6 * inside;
        }

        // Where two swarms meet: a dark seam with a thin bright edge.
        if e_enemy < 40.0 {
            let seam = 1.0 - smoothstep(6.0 - px, 6.0 + px, e_enemy);
            out = over(out, vec3<f32>(0.01, 0.012, 0.016), seam * 0.6);
            let edge_line = line_cover(abs(e_enemy - 8.0), 2.2, px) * smoothstep(-px, px, front);
            out = over(out, mix(base * 1.3, vec3<f32>(1.0), 0.35), edge_line * decay);
        }
    }

    // Trunks: grown, wobbling, thickest near the Root, with knots where they
    // join. Bright while live, pale while withering.
    if trunks.trunk_slot != 0u {
        var tcol = colour_of(trunks.trunk_slot);
        let live = trunks.trunk_live;
        tcol = mix(vec3<f32>(dot(tcol, vec3<f32>(0.3, 0.55, 0.15))) * 0.7 + vec3<f32>(0.1), tcol, live);
        // Uneven along its length, swelling where trunks join.
        let swell = 0.55 + 0.9 * vnoise(p / 110.0 + vec2<f32>(3.0, 7.0));
        let joint = exp(-trunks.knot_d * trunks.knot_d / 1600.0);
        let thick = 5.0 * swell * (1.0 + 1.6 * joint)
            * (1.0 + 1.2 * exp(-trunks.trunk_s / 300.0)) * (0.75 + 0.25 * live);
        let width = max(thick, px * 1.4);
        let halo = line_cover(trunks.trunk_d, width + 6.0, px);
        out = over(out, vec3<f32>(0.0), halo * 0.35);
        let trunk = line_cover(trunks.trunk_d, width, px);
        let core = line_cover(trunks.trunk_d, width * 0.35, px);
        var sheen = 1.0;
        if close > 0.0 {
            sheen = 0.8 + 0.2 * vnoise(p / 60.0);
        }
        out = over(out, mix(tcol, vec3<f32>(1.0), 0.15 * live) * sheen, trunk * (0.55 + 0.4 * live));
        out = over(out, mix(tcol, vec3<f32>(1.0), 0.5), core * 0.3 * live * swell);
        let packet = light(trunks.trunk_s) * live;
        // The light swells the trunk as it passes.
        let bead = line_cover(trunks.trunk_d, width + 10.0 * packet, px);
        // Gone before 40 units, past which pixels off held ground are not drawn.
        let aura = exp(-trunks.trunk_d / 16.0) * (1.0 - smoothstep(24.0, 40.0, trunks.trunk_d));
        out = over(out, mix(tcol, vec3<f32>(1.0), 0.5), bead * packet);
        glow += tcol * packet * (bead * 5.0 + aura * 1.4) + tcol * 0.3 * trunk * live;
    }

    // Roots: the heart of the growth, beating with each pulse it sends out.
    for (var k = 0; k < 4; k++) {
        let root = params.roots[k];
        if root.z < 0.5 {
            continue;
        }
        // The heart keeps its size on screen when zoomed out.
        let scale = clamp(px / 2.0, 1.0, 5.0);
        let r = length(p - root.xy) / scale;
        if r > 420.0 {
            continue;
        }
        let rpx = px / scale;
        let rcol = colour_of(u32(root.z + 0.5));
        let operational = root.w;
        let q0 = fract(LIGHT_SPEED * params.clock.y / LIGHT_PERIOD) * LIGHT_PERIOD;
        let beat = exp(-q0 / 110.0);
        let halo = exp(-max(r - 36.0, 0.0) / 110.0) * (0.3 + 0.5 * beat * operational);
        out = over(out, rcol * 0.7, halo * 0.55);
        // Petal-like lobes around the heart, slowly turning.
        let angle = atan2(p.y - root.y, p.x - root.x);
        let lobes = 0.5 + 0.5 * cos(angle * 6.0 + params.clock.y * 0.4);
        let crown_r = 78.0 + 14.0 * lobes;
        let crown = line_cover(abs(r - crown_r), 3.5, rpx);
        let ring = line_cover(abs(r - 50.0), 5.0, rpx);
        out = over(out, mix(rcol, vec3<f32>(1.0), 0.35), max(ring, crown * 0.8) * (0.45 + 0.55 * operational));
        let wave_r = 50.0 + q0 * 0.32;
        let wave = line_cover(abs(r - wave_r), 4.0 + q0 * 0.012, rpx) * exp(-q0 / 300.0) * operational;
        glow += rcol * (wave * 2.5 + (ring + crown) * beat * 2.0 * operational + halo * beat * 0.8 * operational);
    }

    if out.a <= 0.0005 && dot(glow, glow) <= 0.0 {
        return vec4<f32>(0.0);
    }
    let a = clamp(out.a + dot(glow, vec3<f32>(0.33)) * 0.3, 0.0, 1.0);
    if a <= 0.0005 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>((out.col + glow) / a, a);
}
