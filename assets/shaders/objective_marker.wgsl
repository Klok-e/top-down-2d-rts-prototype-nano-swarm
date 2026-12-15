#import bevy_sprite::mesh2d_vertex_output::VertexOutput
#import bevy_sprite::mesh2d_view_bindings::globals

struct MarkerParams {
    color: vec4<f32>,
    contested_color: vec4<f32>,
    // x: 0 for an Objective, 1 for a Muster Cell; y: 1 while contested, 2
    // while a Wave is out against it; z: the side of the cell as a fraction
    // of the marker's side.
    shape: vec4<f32>,
    // xy: for a Muster Cell, the direction of its Objective.
    toward: vec4<f32>,
}

@group(2) @binding(0) var<uniform> params: MarkerParams;

struct Paint {
    color: vec3<f32>,
    a: f32,
}

fn over(below: Paint, color: vec3<f32>, alpha: f32) -> Paint {
    let a = clamp(alpha, 0.0, 1.0);
    let out_a = a + below.a * (1.0 - a);
    let out_c = (color * a + below.color * below.a * (1.0 - a)) / max(out_a, 1e-5);
    return Paint(out_c, out_a);
}

fn line(dist: f32, width: f32, px: f32) -> f32 {
    let w = max(width, px);
    return (1.0 - smoothstep(w * 0.5 - px * 0.5, w * 0.5 + px * 0.5, dist)) * min(width / px, 1.0);
}

fn segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let ba = b - a;
    let t = clamp(dot(p - a, ba) / max(dot(ba, ba), 1e-8), 0.0, 1.0);
    return length(p - a - ba * t);
}

// A line in `color` over a dark shadow, so it reads over bright growth.
fn stroke(out: Paint, dist: f32, width: f32, px: f32, color: vec3<f32>, alpha: f32) -> Paint {
    var o = over(out, vec3<f32>(0.0), line(dist, width + 3.0 * px, px) * 0.45 * alpha);
    return over(o, color, line(dist, width, px) * alpha);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let cell = params.shape.z;
    // Cell units around the cell's centre: the cell spans -0.5..0.5.
    let p = (in.uv - vec2<f32>(0.5)) * vec2<f32>(1.0, -1.0) / cell;
    let px = max(fwidth(p.x), 1e-5);
    let t = globals.time;
    let base = params.color.rgb;
    let bright = mix(base, vec3<f32>(1.0), 0.45);
    let lw = max(2.2 * px, 0.006);
    // The glyph keeps a readable size on screen at every zoom.
    let r = clamp(0.075, 15.0 * px, 40.0 * px);
    let edge = 0.5 - 2.0 * lw;
    let box_d = abs(max(abs(p.x), abs(p.y)) - edge);
    let radius = length(p);
    var out = Paint(vec3<f32>(0.0), 0.0);

    if params.shape.x < 0.5 {
        let contested = params.shape.y > 0.5;
        let wave_out = params.shape.y > 1.5;
        let clash = params.contested_color.rgb;
        // Corner brackets: the cell the swarm grows into.
        let reach = max(0.16, 14.0 * px);
        let corner = step(edge - reach, min(abs(p.x), abs(p.y)));
        if contested {
            // Hazard-striped brackets, doubled: the cell is fought over.
            let stripe = step(0.5, fract((p.x + p.y) / max(0.05, 10.0 * px)));
            let hazard = mix(clash, vec3<f32>(0.05), stripe);
            out = stroke(out, box_d, lw * 2.6, px, hazard, corner);
            let inner = abs(max(abs(p.x), abs(p.y)) - (edge - 4.0 * lw));
            out = stroke(out, inner, lw, px, clash, corner * 0.85);
            out = over(out, clash, line(box_d, lw * 0.6, px) * 0.55);
        } else {
            out = stroke(out, box_d, lw * 1.4, px, bright, corner);
            out = over(out, base, line(box_d, lw * 0.6, px) * 0.25);
        }

        // The sprout: a seed with shoots reaching outward, and a ring that
        // spreads from it.
        out = over(out, vec3<f32>(0.0), (1.0 - smoothstep(r * 1.1, r * 1.5, radius)) * 0.35);
        let seed = 1.0 - smoothstep(r * 0.28 - px, r * 0.28 + px, radius);
        out = over(out, bright, seed);
        var shoots = 1e5;
        for (var k = 0; k < 6; k++) {
            let angle = f32(k) * 1.0471976 + 0.2617994;
            let dir = vec2<f32>(cos(angle), sin(angle));
            shoots = min(shoots, segment(p, dir * r * 0.45, dir * r * 1.05));
        }
        if contested {
            // Shoots crossed by the clash: an X over the seed.
            var cross = 1e5;
            for (var k = 0; k < 2; k++) {
                let angle = 0.7853982 + f32(k) * 1.5707964;
                let dir = vec2<f32>(cos(angle), sin(angle));
                cross = min(cross, segment(p, -dir * r * 1.1, dir * r * 1.1));
            }
            out = stroke(out, shoots, lw, px, base, 0.8);
            out = stroke(out, cross, lw * 1.3, px, clash, 1.0);
        } else {
            out = stroke(out, shoots, lw, px, bright, 1.0);
            let phase = fract(t * 0.5);
            let wave = line(abs(radius - r * (0.4 + 0.9 * phase)), lw, px) * (1.0 - phase);
            out = over(out, bright, wave * 0.8);
        }
        if wave_out {
            // A Wave is in: arrowheads from all four sides sweep onto the
            // seed.
            let phase = fract(t * 1.2);
            var arrows = 1e5;
            for (var k = 0; k < 4; k++) {
                let angle = f32(k) * 1.5707964 + 0.7853982;
                let inward = -vec2<f32>(cos(angle), sin(angle));
                let side = vec2<f32>(-inward.y, inward.x);
                for (var j = 0; j < 2; j++) {
                    let travel = fract(phase + f32(j) * 0.5);
                    let apex = -inward * r * (2.3 - 1.0 * travel);
                    let back = apex - inward * r * 0.45;
                    arrows = min(
                        arrows,
                        min(segment(p, back + side * r * 0.45, apex), segment(p, back - side * r * 0.45, apex)),
                    );
                }
            }
            out = stroke(out, arrows, lw * 1.5, px, clash, 1.0);
        }
    } else {
        // A dashed frame and chevrons closing in: the Reserve gathers here.
        let along = select(p.y, p.x, abs(p.y) > abs(p.x));
        let dash = step(0.5, fract(along * 10.0 + 0.25));
        out = stroke(out, box_d, lw, px, base, dash * 0.8);

        // The glyph stands toward the Objective while the cell is large, so
        // that a structure at the cell's centre does not hide it.
        let q = p - params.toward.xy * max(0.0, 0.3 - r * 1.4);
        let q_radius = length(q);
        let phase = fract(t * 0.6);
        var chevrons = 1e5;
        for (var k = 0; k < 4; k++) {
            let angle = f32(k) * 1.5707964;
            let inward = -vec2<f32>(cos(angle), sin(angle));
            let side = vec2<f32>(-inward.y, inward.x);
            let at = -inward * r * (1.15 - 0.35 * phase);
            let apex = at + inward * r * 0.32;
            chevrons = min(
                chevrons,
                min(segment(q, at + side * r * 0.4, apex), segment(q, at - side * r * 0.4, apex)),
            );
        }
        out = over(out, vec3<f32>(0.0), (1.0 - smoothstep(r * 1.2, r * 1.6, q_radius)) * 0.35);
        out = stroke(out, chevrons, lw * 1.2, px, bright, 1.0);
        out = stroke(out, abs(q_radius - r * 0.3), lw, px, bright, 1.0);
    }

    if out.a <= 0.002 {
        discard;
    }
    return vec4<f32>(out.color, out.a);
}
