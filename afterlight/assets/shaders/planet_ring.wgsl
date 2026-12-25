// A planet's rings (vfx::planet_air): bands of ice and rock going round, the
// near side passing in front of the globe and the far side behind it.
#import bevy_sprite::{
    mesh2d_vertex_output::VertexOutput,
    mesh2d_view_bindings::{view, globals},
}
#ifdef TONEMAP_IN_SHADER
#import bevy_core_pipeline::tonemapping
#endif

struct Ring {
    // Colour, linear; w: how solid.
    colour: vec4<f32>,
    // x: how flat it lies, y: the globe's radius over the ring's outer one,
    // z: seed.
    shape: vec4<f32>,
};
@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> ring: Ring;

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

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // On the ring's own plane: a circle again.
    let p = (in.uv * 2.0 - 1.0) * vec2(1.0, -1.0);
    let r = length(p);
    let px = fwidth(r);
    // On the screen, in the same units: the globe hides the far half.
    let seen = vec2(p.x, p.y * ring.shape.x);
    let globe = ring.shape.y;
    let behind = select(0.0, 1.0 - smoothstep(globe * 0.985, globe * 1.005, length(seen)), p.y > 0.0);

    let across = (r - 0.56) / 0.44;
    let within = smoothstep(0.0, 0.05, across) * smoothstep(1.0, 0.93, across);
    if within * (1.0 - behind) <= 0.0 { discard; }
    // Bands, with two proper gaps.
    var band = 0.45 + 0.55 * noise(vec2(across * 34.0, ring.shape.z * 40.0));
    band *= 0.75 + 0.25 * noise(vec2(across * 120.0, 3.0));
    band *= 1.0 - 0.85 * exp(-pow((across - 0.34) * 26.0, 2.0));
    band *= 1.0 - 0.75 * exp(-pow((across - 0.71) * 40.0, 2.0));
    // Clumps going round, the inner ones faster.
    let turn = atan2(p.y, p.x) + globals.time * 0.020 / pow(r, 1.5);
    let dir = vec2(cos(turn), sin(turn));
    let clumps = noise(dir * 17.0 + across * 5.0) * 0.6 + noise(dir * 60.0 + across * 21.0) * 0.4;
    let grit = step(0.93, noise(dir * 330.0 * r + 11.0)) * (1.0 - smoothstep(0.002, 0.007, px));
    let solid = within * band * (0.62 + 0.65 * clumps) * ring.colour.w * (1.0 - behind);

    var c = vec4(ring.colour.rgb * (0.7 + 0.5 * clumps + grit * 0.9), 1.0);
#ifdef TONEMAP_IN_SHADER
    c = tonemapping::tone_mapping(c, view.color_grading);
#endif
    let a = clamp(solid, 0.0, 1.0);
    return vec4(clamp(c.rgb, vec3(0.0), vec3(1.0)) * a, a);
}
