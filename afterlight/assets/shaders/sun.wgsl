// A sun (vfx::suns): a boiling disc, a corona that streams off it, and its
// coronal mass ejections: clouds of plasma that tear off one side and swell as
// they go (celestial::sun::Eruption::cloud does the same sum for the damage,
// so what you see is what hits you).
#import bevy_sprite::{
    mesh2d_vertex_output::VertexOutput,
    mesh2d_view_bindings::{view, globals},
}
#ifdef TONEMAP_IN_SHADER
#import bevy_core_pipeline::tonemapping
#endif

struct Sun {
    // Its light, linear; w: the star's radius, world units.
    colour: vec4<f32>,
    // x: the quad's half size in star radii, y: heat's reach, z: waves' reach,
    // w: seed.
    shape: vec4<f32>,
    // Bearing, half width grown (star radii), progress (below 0 building),
    // strength.
    eruptions: array<vec4<f32>, 4>,
};
@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> sun: Sun;

const PI: f32 = 3.14159265;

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

// Noise round the star that has no seam: sampled on a circle.
fn round_noise(angle: f32, turns: f32, out: f32) -> f32 {
    return billow(vec2(cos(angle), sin(angle)) * turns + vec2(out, -out * 0.7) + sun.shape.w * 37.0);
}

fn off_angle(a: f32, b: f32) -> f32 {
    let d = a - b;
    return abs(atan2(sin(d), cos(d)));
}

// A strand of fire `off` its line, `wide` across.
fn strand(off: f32, wide: f32) -> f32 {
    let x = off / wide;
    return exp(-x * x);
}

// One ejection at `p` (star radii from the middle): its light, and in w how
// much it hides. The cloud's own frame, `q`, swells with it, so its threads
// stretch as it goes instead of sliding through it.
fn ejection(p: vec2<f32>, e: vec4<f32>, base: vec3<f32>, t: f32) -> vec4<f32> {
    let axis = vec2(cos(e.x), sin(e.x));
    let along = dot(p, axis) - 1.0;
    let across = dot(p, vec2(-axis.y, axis.x));
    if along < -0.12 || along > sun.shape.z * 1.25 || abs(across) > e.y * 1.5 + 0.06 { return vec4(0.0); }
    let pale = vec3(1.0, 0.92, 0.80);
    let red = base * vec3(1.0, 0.58, 0.44);
    let seed = e.x * 11.0 + sun.shape.w * 53.0;
    var light = vec3(0.0);
    var hides = 0.0;

    if e.z < 0.0 {
        // Building: a rope of fire arches up off the edge, taller and
        // brighter until it goes.
        let b = 1.0 + e.z;
        let wob = (billow(vec2(across * 40.0, along * 40.0 - t * 0.5) + seed) - 0.5) * 0.30;
        for (var k = 0; k < 3; k++) {
            let f = f32(k);
            let arch = vec2(across / (0.045 + 0.018 * f), (along + 0.012) / (0.025 + (0.040 + 0.022 * f) * b));
            light += red * strand(length(arch) - 1.0 + wob, 0.10 + 0.03 * f) * (1.2 - 0.3 * f);
        }
        light = light * b * (0.4 + 0.9 * b) + pale * strand(across, 0.05) * exp(-max(along, 0.0) * 70.0) * b * b * 0.8;
        return vec4(light * e.w, 0.0);
    }

    let go = e.z;
    let front = sun.shape.z * go;
    let back = sun.shape.z * 0.45 * max(go - 0.3, 0.0) / 0.7;
    let middle = (front + back) * 0.5;
    let half_long = max((front - back) * 0.5, 0.004);
    let half_wide = e.y * (0.25 + 0.75 * go);
    let own = vec2((along - middle) / half_long, across / half_wide);
    let churn = vec2(billow(own * 1.7 + seed + t * 0.05), billow(own * 1.7 + seed + 31.0 - t * 0.04)) - 0.5;
    let ragged = vec2(billow(own * 5.0 + seed + 7.0), billow(own * 5.0 + seed + 63.0)) - 0.5;
    let q = own + churn * 0.40 + ragged * 0.07;
    let d = length(q);
    let bearing = atan2(q.y, q.x);
    let ahead = smoothstep(-0.7, 0.5, q.x);

    // The front: matter piled up and drawn out in threads round the cloud,
    // with a thin haze pushed ahead of it.
    let threads = 0.30 + 1.1 * smoothstep(0.38, 0.72, noise(vec2(d * 17.0 + ragged.x * 3.0, bearing * 2.2) + seed));
    let shell = (strand(d - 0.84, 0.15) * 0.75 + strand(d - 0.62, 0.10) * 0.35) * threads * ahead;
    let lip = strand(d - 0.94, 0.045) * ahead * (0.35 + 0.65 * threads);
    let haze = smoothstep(1.35, 0.95, d) * step(0.95, d) * 0.16 * ahead;
    // Hollow behind that, but for a thin glow.
    let hollow = (1.0 - smoothstep(0.75, 1.0, d)) * (0.10 + 0.42 * smoothstep(0.38, 0.75, billow(own * 2.6 + churn * 2.0 + seed + 19.0)));
    // The knot: what the loop was, two strands wound round each other, bowed
    // forward, torn and lumpy.
    let bow = (q - vec2(-0.72, 0.0)) / vec2(0.62, 0.52);
    let turn = atan2(bow.y, bow.x);
    let wind = sin(turn * 7.0 + seed + t * 0.25) * 0.13;
    let lumps = 0.35 + 1.1 * smoothstep(0.35, 0.70, noise(vec2(turn * 4.0, length(bow) * 5.0) + seed + 5.0));
    let rope = (strand(length(bow) - 0.84 - wind, 0.12) + strand(length(bow) - 0.84 + wind, 0.12)) * lumps * smoothstep(-1.0, -0.6, q.x);

    // Its legs, still rooted in the star, that thin and let go.
    let up = clamp(along / max(middle, 0.001), 0.0, 1.0);
    let holds = (1.0 - smoothstep(0.40, 0.78, go)) * step(0.0, along) * (1.0 - smoothstep(0.75, 1.0, up));
    let sway = (billow(vec2(along * 30.0 - t * 0.35, seed)) - 0.5) * 0.030;
    let spread = mix(0.045, half_wide * 0.80, pow(up, 0.85));
    let legs = (strand(abs(across + sway) - spread, 0.0035 + 0.009 * up) + 0.5 * strand(abs(across - sway) - spread * 0.72, 0.003 + 0.007 * up)) * holds;
    // And what it drags out behind it, torn into streaks.
    let streaks = smoothstep(0.42, 0.78, noise(vec2(across / half_wide * 9.0 + churn.x, along * 9.0 - t * 0.10) + seed));
    let wake = strand(across, half_wide * 0.55) * step(0.0, along) * (1.0 - smoothstep(middle * 0.8, middle * 1.05 + 0.001, along)) * streaks * 0.30;

    let first = 1.0 + 1.2 * exp(-go * 14.0);
    let left = e.w * (1.0 - smoothstep(0.75, 1.0, go)) * first;
    light = base * (shell * 1.25 + haze + lip * 0.55 + wake) + red * (rope * 1.15 + legs * 1.1 + hollow * 0.9) + pale * (lip * 0.25 + shell * shell * 0.40 + rope * rope * 0.30);
    hides = clamp(shell * 0.55 + rope * 0.6 + hollow * 0.8 + lip * 0.3, 0.0, 0.85);
    return vec4(light * left, hides * min(left, 1.0));
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let t = globals.time;
    let p = (in.uv * 2.0 - 1.0) * vec2(1.0, -1.0) * sun.shape.x;
    let r = length(p);
    let angle = atan2(p.y, p.x);
    let radius = sun.colour.w;
    let base = sun.colour.rgb;
    let km = p * radius / 1000.0;
    // Kilometres to a pixel: detail finer than that fades out, not shimmers.
    let px = max(fwidth(km.x), 0.0001);

    var light = vec3(0.0);
    var cover = 0.0;

    // The disc: cells boiling at two sizes, dark lanes between them, spots.
    let lip = 0.0035 * (round_noise(angle, 26.0, t * 0.05) - 0.5);
    let edge = fwidth(r) + 0.0008;
    let on = 1.0 - smoothstep(1.0 - edge, 1.0 + edge, r + lip);
    if on > 0.0 {
        let warp = vec2(billow(km / 34.0 + t * 0.020), billow(km / 34.0 + 71.0 - t * 0.017)) - 0.5;
        let big = billow(km / 26.0 + warp * 1.6 + vec2(t * 0.013, -t * 0.009));
        let cells = noise(km / 5.5 + warp * 5.0 + vec2(-t * 0.05, t * 0.06));
        let fine = noise(km / 1.7 + warp * 9.0 + t * 0.12);
        let lanes = pow(abs(big * 2.0 - 1.0), 0.6);
        var heat = 0.62 + (big - 0.5) * 0.75 + (lanes - 0.6) * 0.22;
        heat += (cells - 0.5) * 0.34 * (1.0 - smoothstep(1.2, 5.0, px));
        heat += (fine - 0.5) * 0.20 * (1.0 - smoothstep(0.4, 1.6, px));
        let spot = smoothstep(0.70, 0.80, billow(km / 58.0 + sun.shape.w * 90.0 + t * 0.002));
        heat *= 1.0 - spot * 0.62;
        // Brighter and paler in the middle, deeper toward the edge, and a hot
        // thin rim where the light comes along the surface.
        let mu = sqrt(max(1.0 - r * r, 0.0));
        heat *= 0.62 + 0.45 * mu;
        heat += exp(-pow((1.0 - r) * 46.0, 2.0)) * 0.5;
        // Where an ejection is building, and where it left, it burns white.
        for (var i = 0; i < 4; i++) {
            let e = sun.eruptions[i];
            if e.w <= 0.0 { continue; }
            let off = off_angle(angle, e.x) / (e.y * 0.9);
            let swell = select(exp(-max(e.z, 0.0) * 5.0), 1.0 + e.z, e.z < 0.0);
            let seethe = 0.65 + 0.7 * noise(km / 7.0 - vec2(cos(e.x), sin(e.x)) * t * 0.9);
            heat += e.w * swell * swell * exp(-off * off * 3.0) * exp(-pow((1.0 - r) * 7.0, 2.0)) * seethe * 1.1;
        }
        let deep = base * vec3(0.80, 0.42, 0.30);
        let body = mix(deep, base, smoothstep(0.15, 0.75, heat)) * (0.35 + heat) + vec3(1.0, 0.93, 0.8) * smoothstep(0.75, 1.5, heat) * 0.75;
        light = body * on;
        cover = on;
    }

    let alt = max(r - 1.0, 0.0);
    let out = 1.0 - on;
    if out > 0.0 {
        // The corona: a bright skirt, long streamers wandering round, and a
        // wide glow that you still see from the stations.
        let stream = round_noise(angle + (noise(vec2(alt * 9.0 - t * 0.05, sun.shape.w * 9.0)) - 0.5) * 0.12, 5.0, t * 0.012 - alt * 0.5);
        let wisps = round_noise(angle, 22.0, alt * 7.0 - t * 0.09);
        let skirt = exp(-alt * 24.0) * (0.75 + 0.6 * wisps);
        let rays = exp(-alt * (7.0 - 4.5 * stream)) * (0.10 + 0.50 * smoothstep(0.35, 0.8, stream) * (0.6 + 0.8 * wisps));
        let edge_of_quad = smoothstep(sun.shape.x, sun.shape.x * 0.62, r);
        let far = 0.085 / (1.0 + alt * alt * 7.0) * edge_of_quad;
        light += base * (skirt * 1.15 + rays * 0.62 + far) * out;
        light += vec3(1.0, 0.9, 0.75) * exp(-alt * 90.0) * 0.45 * out;

        // Loops of fire standing off the edge, slowly turning over.
        let cell = floor(angle / (2.0 * PI) * 18.0);
        let mid = (cell + 0.5) / 18.0 * 2.0 * PI;
        let life = fract(t * 0.013 + hash(vec2(cell, 3.7 + sun.shape.w)));
        let tall = 0.030 + 0.055 * hash(vec2(cell, 9.1));
        let q = vec2(off_angle(angle, mid) / 0.062, alt / tall);
        let bow = abs(length(q * vec2(1.0, 0.8)) - 0.8 + (wisps - 0.5) * 0.35);
        let up = sin(life * PI);
        light += base * vec3(1.0, 0.72, 0.6) * exp(-bow * bow * 90.0) * up * up * step(hash(vec2(cell, floor(t * 0.013 + hash(vec2(cell, 3.7 + sun.shape.w))))), 0.45) * 0.9 * out;

        for (var i = 0; i < 4; i++) {
            let e = sun.eruptions[i];
            if e.w <= 0.0 { continue; }
            let fire = ejection(p, e, base, t);
            light = light * (1.0 - fire.w * 0.5) + fire.rgb * out;
            cover = max(cover, fire.w * out);
        }
        // A faint edge where the hull starts to burn.
        light += base * vec3(1.0, 0.5, 0.35) * exp(-pow((alt - sun.shape.y) * 260.0, 2.0)) * 0.05 * (0.5 + 0.5 * step(0.5, fract(angle * 60.0))) * out;
    }

    var c = vec4(light, 1.0);
#ifdef TONEMAP_IN_SHADER
    c = tonemapping::tone_mapping(c, view.color_grading);
#endif
    return vec4(clamp(c.rgb, vec3(0.0), vec3(1.0)), clamp(cover, 0.0, 1.0));
}
