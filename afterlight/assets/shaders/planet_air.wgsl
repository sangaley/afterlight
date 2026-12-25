// What moves over a planet (vfx::planet_air): its night side, clouds, storms,
// lava, auroras and the rim of its air, laid over the planet's art. The quad
// never turns with the planet; its +x points away from the star.
#import bevy_sprite::{
    mesh2d_vertex_output::VertexOutput,
    mesh2d_view_bindings::{view, globals},
}
#ifdef TONEMAP_IN_SHADER
#import bevy_core_pipeline::tonemapping
#endif

struct Air {
    // The air's colour, linear; w: how thick it is.
    air: vec4<f32>,
    // The clouds' colour; w: how much of the sky they cover.
    cloud: vec4<f32>,
    // x: quad half size in planet radii, y: the globe's radius in the same,
    // z: seed, w: how fast the weather goes.
    shape: vec4<f32>,
    // x: lava, y: banding, z: lightning, w: aurora.
    moods: vec4<f32>,
};
@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> world: Air;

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
    return 0.5 * noise(p) + 0.27 * noise(p * 2.1 + 17.0) + 0.15 * noise(p * 4.3 + 41.0) + 0.08 * noise(p * 8.7 + 7.0);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let t = globals.time * world.shape.w;
    let seed = world.shape.z * 57.0;
    // In globe radii.
    let p = (in.uv * 2.0 - 1.0) * vec2(1.0, -1.0) * world.shape.x / world.shape.y;
    let r = length(p);
    let soft = fwidth(r) + 0.002;
    let on = 1.0 - smoothstep(1.0 - soft, 1.0 + soft, r);
    let sunward = -p.x / max(r, 0.001);

    var light = vec3(0.0);
    var cover = 0.0;

    if on > 0.0 {
        let z = sqrt(max(1.0 - r * r, 0.0));
        // The point on the globe, bulged so things bunch up at the edge.
        let g = p * (1.0 + 0.45 * (1.0 - z));
        let day = -p.x * 0.93 + z * 0.36;
        let night = 1.0 - smoothstep(-0.28, 0.30, day);

        // Clouds: drifting sheets, warped so they curl.
        let bands = world.moods.y;
        let flow = vec2(g.x * mix(1.0, 0.45, bands), g.y * mix(1.0, 2.6, bands));
        let run = t * vec2(0.020 + bands * 0.03 * sin(floor(g.y * 6.0) * 1.7 + seed), 0.004);
        let warp = vec2(billow(flow * 2.3 + run + seed), billow(flow * 2.3 - run * 0.8 + seed + 31.0)) - 0.5;
        let sheet = billow(flow * 3.4 + warp * 1.9 + run * 2.4 + seed);
        let need = mix(0.72, 0.36, world.cloud.w);
        let clouds = smoothstep(need, need + 0.20, sheet) * step(0.001, world.cloud.w);
        // Lit from the sun's side, their far side in their own shade.
        let lean = billow(flow * 3.4 + warp * 1.9 + run * 2.4 + seed + vec2(-0.09, 0.0));
        let lit = clamp(0.80 + (sheet - lean) * 3.0, 0.4, 1.25);
        let white = clouds * 0.62 * smoothstep(0.0, 0.35, z);
        light = world.cloud.rgb * lit * white * (1.0 - night * 0.92);
        cover = white * (1.0 - night * 0.4);

        // Night.
        let dark = night * 0.80;
        light *= 1.0 - dark * 0.3;
        cover = cover + dark * (1.0 - cover);

        // Lava: seams that glow and dim, brightest in the dark.
        if world.moods.x > 0.0 {
            let seam = 1.0 - abs(billow(g * 4.6 + seed) * 2.0 - 1.0);
            let pulse = 0.55 + 0.45 * noise(g * 3.0 + vec2(t * 0.16, -t * 0.11));
            light += vec3(1.0, 0.30, 0.05) * pow(seam, 9.0) * pulse * world.moods.x * (0.35 + night) * smoothstep(0.0, 0.3, z);
        }
        // Lightning in the night's clouds.
        if world.moods.z > 0.0 {
            let beat = floor(globals.time * 3.0);
            let where_to = vec2(hash(vec2(beat, seed)), hash(vec2(seed, beat + 5.0))) * 1.7 - 0.85;
            let goes = step(1.0 - 0.16 * world.moods.z, hash(vec2(beat * 1.3, seed + 2.0)));
            let flick = goes * (1.0 - fract(globals.time * 3.0));
            light += vec3(0.65, 0.75, 1.0) * exp(-dot(p - where_to, p - where_to) * 70.0) * flick * (0.2 + sheet) * night * 0.9;
        }
        // Auroras: a wavering ring round each pole, on the night side.
        if world.moods.w > 0.0 {
            let pole = vec2(p.x * 1.0, (abs(p.y) - 0.80) * 3.4);
            let wave = noise(vec2(p.x * 9.0 + t * 0.35, t * 0.25 + sign(p.y) * 4.0));
            let band = exp(-pow((length(pole) - 0.42 - wave * 0.22) * 8.0, 2.0));
            light += mix(vec3(0.15, 1.0, 0.55), vec3(0.45, 0.35, 1.0), wave) * band * world.moods.w * (0.12 + 0.5 * night) * (0.5 + wave);
        }
        // Its air, thickest along the edge, bright toward the sun.
        let rim = pow(1.0 - z, 2.6) * world.air.w;
        light += world.air.rgb * rim * (0.10 + 0.95 * smoothstep(-0.35, 0.8, sunward)) * 0.8;
        light *= on;
        cover *= on;
    }
    // And the halo of it outside.
    let gone = 1.0 - on;
    if gone > 0.0 {
        let fall = max(1.0 - (r - 1.0) / (world.shape.x / world.shape.y - 1.0), 0.0);
        let halo = pow(fall, 5.0) * 0.42 * world.air.w * (0.07 + 0.93 * smoothstep(-0.45, 0.85, sunward));
        light += world.air.rgb * halo * gone;
    }

    var c = vec4(light, 1.0);
#ifdef TONEMAP_IN_SHADER
    c = tonemapping::tone_mapping(c, view.color_grading);
#endif
    return vec4(clamp(c.rgb, vec3(0.0), vec3(1.0)), clamp(cover, 0.0, 1.0));
}
