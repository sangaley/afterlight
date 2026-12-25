// A cloud you can fly into (vfx::clouds): lobes of gas (the same ones
// celestial::nebula measures for its effects), eaten into by drifting noise.
// Drawn twice: the body behind the ships, and a thin veil in front of them.
#import bevy_sprite::{
    mesh2d_vertex_output::VertexOutput,
    mesh2d_view_bindings::{view, globals},
}
#ifdef TONEMAP_IN_SHADER
#import bevy_core_pipeline::tonemapping
#endif

struct Cloud {
    // Two colours, linear. a.w: how solid; b.w: 1 for the veil in front.
    a: vec4<f32>,
    b: vec4<f32>,
    // x: the quad's half size, world units, y: seed, z: kind (0 dust, 1 ion,
    // 2 gas).
    shape: vec4<f32>,
    // Each lobe: centre xy from the cloud's middle, radius.
    lobes: array<vec4<f32>, 7>,
};
@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> cloud: Cloud;

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(i), hash(i + vec2(1.0, 0.0)), u.x),
        mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), u.x),
        u.y,
    );
}

fn billow(p: vec2<f32>) -> f32 {
    return 0.5 * noise(p) + 0.26 * noise(p * 2.1 + 17.0) + 0.15 * noise(p * 4.3 + 41.0) + 0.09 * noise(p * 8.9 + 5.0);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let t = globals.time;
    let p = (in.uv * 2.0 - 1.0) * vec2(1.0, -1.0) * cloud.shape.x;
    var open = 1.0;
    for (var i = 0; i < 7; i++) {
        let l = cloud.lobes[i];
        let d = clamp(1.0 - distance(p, l.xy) / max(l.z, 1.0), 0.0, 1.0);
        open *= 1.0 - d * d * (3.0 - 2.0 * d);
    }
    let thick = 1.0 - open;
    if thick <= 0.004 { discard; }

    let seed = cloud.shape.y * 71.0;
    let veil = cloud.b.w;
    let q = p / 9000.0 + seed;
    let warp = vec2(billow(q * 0.55 + t * 0.006), billow(q * 0.55 + 33.0 - t * 0.005)) - 0.5;
    let body = billow(q + warp * 2.6 + veil * 9.0 + vec2(t * 0.010, -t * 0.007) * (1.0 + veil * 1.5));
    let wisp = billow(q * 3.1 + warp * 4.0 - vec2(t * 0.02, t * 0.013));
    // Noise eats the thin parts first, so its edge is torn, not round.
    let dense = clamp((thick * 1.55 + (body - 0.5) * 1.3 - 0.28) * (0.75 + 0.5 * wisp), 0.0, 1.0);
    // Light catches one side of each fold.
    let fold = body - billow(q + warp * 2.6 + veil * 9.0 + vec2(t * 0.010, -t * 0.007) * (1.0 + veil * 1.5) + vec2(0.16, -0.12));
    let bright = clamp(0.62 + fold * 3.4 + (wisp - 0.5) * 0.5, 0.12, 1.6);
    var light = mix(cloud.b.rgb, cloud.a.rgb, smoothstep(0.25, 0.75, body + (wisp - 0.5) * 0.4)) * bright;
    var solid = dense * cloud.a.w;

    if cloud.shape.z > 0.5 && cloud.shape.z < 1.5 {
        // The storm: sheets of light going off inside it.
        for (var k = 0; k < 3; k++) {
            let beat = floor(t * 1.4 + f32(k) * 0.37);
            let part = fract(t * 1.4 + f32(k) * 0.37);
            let at = (vec2(hash(vec2(beat, f32(k) + seed)), hash(vec2(f32(k) + 9.0, beat + seed))) - 0.5) * cloud.shape.x * 1.3;
            let goes = step(0.55, hash(vec2(beat * 0.7 + f32(k) * 3.0, seed)));
            let d = distance(p, at) / 11000.0;
            light += vec3(0.65, 0.75, 1.25) * exp(-d * d) * goes * (1.0 - part) * (0.5 + 0.5 * sin(part * 40.0)) * (0.3 + body) * 1.6;
        }
    } else if cloud.shape.z > 1.5 {
        // Gas lit from inside: bright filaments.
        let thread = pow(1.0 - abs(body * 2.0 - 1.0), 7.0);
        light += cloud.a.rgb * thread * (0.45 + 0.5 * wisp);
    }
    solid = clamp(solid, 0.0, 1.0);

    var c = vec4(light, 1.0);
#ifdef TONEMAP_IN_SHADER
    c = tonemapping::tone_mapping(c, view.color_grading);
#endif
    return vec4(clamp(c.rgb, vec3(0.0), vec3(1.0)) * solid, solid);
}
