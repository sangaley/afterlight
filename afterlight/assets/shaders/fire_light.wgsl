// Fights and engines as light (vfx::fire_light): every flash, spark, ring,
// fireball and plume on screen is a quad in one mesh, added onto what's under
// it as a screen: light on light nears full and never burns out to a white
// patch. What a quad is rides on its vertices: colour in rgb, age 0..1 in a, and
// in `kind` the shape, a seed and the quad's length over its width.
#import bevy_sprite::{
    mesh2d_functions as mesh_functions,
    mesh2d_view_bindings::{view, globals},
}
#ifdef TONEMAP_IN_SHADER
#import bevy_core_pipeline::tonemapping
#endif

struct Vertex {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) kind: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
};

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) kind: vec3<f32>,
    @location(2) @interpolate(flat) colour: vec4<f32>,
};

@vertex
fn vertex(v: Vertex) -> Out {
    var out: Out;
    let world = mesh_functions::mesh2d_position_local_to_world(
        mesh_functions::get_world_from_local(v.instance_index),
        vec4<f32>(v.position, 1.0),
    );
    out.position = mesh_functions::mesh2d_position_world_to_clip(world);
    out.uv = v.uv;
    out.kind = v.kind;
    out.colour = v.colour;
    return out;
}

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
    return 0.55 * noise(p) + 0.29 * noise(p * 2.1 + 17.0) + 0.16 * noise(p * 4.3 + 41.0);
}

// Heat to light: its own colour, then white where it's hottest.
fn burn(colour: vec3<f32>, heat: f32) -> vec3<f32> {
    let peak = max(max(colour.r, colour.g), max(colour.b, 0.001));
    return colour * heat + vec3(peak) * smoothstep(0.7, 1.5, heat) * 0.6;
}

@fragment
fn fragment(in: Out) -> @location(0) vec4<f32> {
    let p = in.uv * 2.0 - 1.0; // -1..1, x along the quad
    let age = in.colour.a;
    let seed = in.kind.y;
    let shape = i32(in.kind.x + 0.5);
    var light = vec3(0.0);

    if shape == 0 {
        // A glow: tight heart, long skirt, nothing at the edge.
        let d = length(p);
        let edge = max(1.0 - d, 0.0);
        let g = edge * edge * (0.35 + 0.65 * exp(-d * d * 9.0) * 2.0);
        light = burn(in.colour.rgb, g);
    } else if shape == 1 {
        // A streak: bright head at +x, tapering tail.
        let along = in.uv.x;
        let w = max(along * along, 0.04);
        let across = max(1.0 - abs(p.y) / w, 0.0);
        let cap = smoothstep(1.0, 0.93, along);
        light = burn(in.colour.rgb, across * across * along * along * cap * 1.5);
    } else if shape == 2 {
        // A shock front: thin at its lip, soft behind, uneven round it.
        let d = length(p);
        let lip = exp(-pow((d - 0.86) * 22.0, 2.0)) + 0.35 * smoothstep(0.35, 0.86, d) * step(d, 0.86);
        let ragged = 0.65 + 0.7 * noise(normalize(p + vec2(0.0001)) * 3.0 + seed * 19.0);
        light = in.colour.rgb * lip * ragged * smoothstep(1.0, 0.94, d);
    } else if shape == 3 {
        // Fire: billows that boil outward, break into holes and burn out.
        let d = length(p);
        let at = p * 1.7 + seed * 31.0;
        let roll = billow(at * 1.5 + vec2(age * 1.6, -age * 1.1));
        let detail = billow(at * 3.6 - vec2(age * 2.4, 0.0) + roll * 1.4);
        let body = 1.0 - smoothstep(0.15, 0.95, d + (roll - 0.5) * 0.75);
        let heat = body * (1.45 - age * 1.15) + (detail - 0.5) * (0.5 + age * 1.1) * body - age * age * 0.75;
        let h = max(heat, 0.0) * smoothstep(1.0, 0.8, d);
        // Cools through its own colour to a dull ember.
        let cool = mix(in.colour.rgb, in.colour.rgb * vec3(0.75, 0.3, 0.22), smoothstep(0.25, 0.9, age));
        light = burn(cool, h);
    } else if shape == 5 {
        // A beam: a white-hot thread in its own glow, running with ripples.
        let y = abs(p.y);
        let thread = exp(-y * y * 90.0);
        let halo = pow(max(1.0 - y, 0.0), 3.0) * 0.38;
        let run = 0.86 + 0.28 * noise(vec2(in.uv.x * in.kind.z * 1.3 - globals.time * 26.0, seed * 7.0));
        let ends = smoothstep(0.0, 0.004, in.uv.x) * smoothstep(1.0, 0.996, in.uv.x);
        light = (in.colour.rgb * (halo + thread) + vec3(0.75) * thread * thread) * run * ends;
    } else {
        // A plume: out of the nozzle at uv.x 0, tearing as it goes.
        let along = in.uv.x;
        let flow = billow(vec2(along * in.kind.z * 1.5 - globals.time * 9.0, p.y * 1.6 + seed * 23.0));
        let w = mix(0.62, 0.28, along) + (flow - 0.5) * 0.45 * along;
        let across = max(1.0 - abs(p.y) / max(w, 0.05), 0.0);
        let reach = smoothstep(1.0, 0.15, along + (flow - 0.5) * 0.5);
        let core = exp(-p.y * p.y * 26.0) * exp(-along * 3.4);
        light = burn(in.colour.rgb, across * reach * 0.75 * (1.0 - along * 0.5) + core * 1.1);
        light *= smoothstep(0.0, 0.03, along);
    }

    var c = vec4(light, 1.0);
#ifdef TONEMAP_IN_SHADER
    c = tonemapping::tone_mapping(c, view.color_grading);
#endif
    return vec4(clamp(c.rgb, vec3(0.0), vec3(1.0)), 0.0);
}
