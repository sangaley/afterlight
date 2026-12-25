//! Fights and engines as light.
//!
//! Flashes, sparks and explosions used to be sprites: grey puffs tinted
//! orange and laid over the ships like stickers. Fire is light, so it's drawn
//! as light now, added onto the hull it goes off against
//! (assets/shaders/fire_light.wgsl). Every flare on screen is a quad in one
//! mesh rebuilt each frame: a whole fight is one draw call and no entities.
//!
//! Two kinds go in. A `Flare` is let off once and lives out its life
//! (`commands.queue(Flares(..))`, or the recipes below). What burns for as
//! long as it's there -- rounds, missile motors, engines -- is laid afresh
//! each frame by `light_what_burns`.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{AlphaMode2d, Material2d, Material2dKey};
use rand::Rng;

use crate::ai_ship::components::AiShipNav;
use crate::camera::MainCamera;
use crate::combat::new_projectiles::{MissileProjectile, Projectile};
use crate::components::{DestroyedModule, Engine, Module, ModuleType, Ship, ShipPhysics, Velocity};

/// Over the hulls, their turrets and their far pictures, so fire lights the plate under it.
pub const LIGHT_Z: f32 = 5.0;
/// The most flares alive at once; past it new ones are let go unseen.
const MOST: usize = 3000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Glow = 0,
    /// Bright head toward `angle`, tail behind.
    Streak = 1,
    Ring = 2,
    Fire = 3,
    /// Out of `at` along `angle`.
    Plume = 4,
    /// Lit end to end, a hot thread down the middle.
    Beam = 5,
}

/// One piece of light.
#[derive(Clone, Copy, Debug)]
pub struct Flare {
    pub shape: Shape,
    pub at: Vec2,
    pub velocity: Vec2,
    /// How fast it slows, per second.
    pub drag: f32,
    /// Length along `angle`, and width.
    pub size: Vec2,
    /// How many times its size it is by the end.
    pub grow: f32,
    pub angle: f32,
    /// Linear; past 1.0 burns toward white.
    pub colour: Vec3,
    pub life: f32,
    /// Below zero it hasn't gone off yet.
    pub age: f32,
    pub seed: f32,
}

impl Flare {
    pub fn new(shape: Shape, at: Vec2, size: Vec2, colour: Vec3, life: f32) -> Self {
        Self { shape, at, velocity: Vec2::ZERO, drag: 0.0, size, grow: 1.0, angle: 0.0, colour, life, age: 0.0, seed: rand::random() }
    }

    fn moving(mut self, velocity: Vec2, drag: f32) -> Self {
        self.velocity = velocity;
        self.drag = drag;
        self
    }

    fn growing(mut self, grow: f32) -> Self {
        self.grow = grow;
        self
    }

    fn after(mut self, delay: f32) -> Self {
        self.age = -delay;
        self
    }

    fn turned(mut self, angle: f32) -> Self {
        self.angle = angle;
        self
    }

    /// How bright it is at `t` of its life. Fire burns itself out in the
    /// shader, so it holds until the very end.
    fn strength(&self, t: f32) -> f32 {
        match self.shape {
            Shape::Fire => 1.0 - t.powi(4),
            Shape::Streak | Shape::Beam => 1.0 - t * t,
            _ => (1.0 - t) * (1.0 - t),
        }
    }
}

/// Everything alight: `lit` living out its life, `now` for this frame only.
#[derive(Resource, Default)]
pub struct FireLight {
    lit: Vec<Flare>,
    now: Vec<Flare>,
}

/// Let these off: `commands.queue(Flares(..))`.
pub struct Flares(pub Vec<Flare>);

impl Command for Flares {
    type Out = ();
    fn apply(self, world: &mut World) {
        // Tests without the plugin have nowhere to light.
        if let Some(mut light) = world.get_resource_mut::<FireLight>() {
            let room = MOST.saturating_sub(light.lit.len());
            light.lit.extend(self.0.into_iter().take(room));
        }
    }
}

fn linear(colour: Color) -> Vec3 {
    let c = colour.to_linear();
    Vec3::new(c.red, c.green, c.blue)
}

fn whiter(colour: Vec3, by: f32) -> Vec3 {
    colour.lerp(Vec3::splat(colour.max_element().max(0.6)), by)
}

// ---------------------------------------------------------------- recipes

/// Something going off, `radius` its damage radius: a flash that lights
/// what's round it, fire that boils out and breaks up, a shock front, and
/// burning bits that outlast it all. Big ones keep going off for a while.
pub fn explosion(at: Vec2, radius: f32, colour: Color) -> Vec<Flare> {
    let mut rng = rand::thread_rng();
    let c = linear(colour);
    let r = radius.max(8.0);
    let slow = 1.0 + (r / 160.0).min(1.5);
    let mut out = vec![
        Flare::new(Shape::Glow, at, Vec2::splat(r * 6.5), whiter(c, 0.6) * 1.1, 0.12 * slow),
        Flare::new(Shape::Glow, at, Vec2::splat(r * 9.0), c * 0.24, 0.75 * slow),
        Flare::new(Shape::Ring, at, Vec2::splat(r * 1.4), whiter(c, 0.4) * 0.6, 0.34 * slow).growing(3.6),
    ];
    let lobes = (4.0 + r / 22.0).min(9.0) as usize;
    for i in 0..lobes {
        let way = Vec2::from_angle(i as f32 / lobes as f32 * std::f32::consts::TAU + rng.gen_range(-0.5..0.5));
        let off = if i == 0 { 0.0 } else { rng.gen_range(0.15..0.6) };
        out.push(
            Flare::new(Shape::Fire, at + way * r * off, Vec2::splat(r * rng.gen_range(1.3..2.1)), c * rng.gen_range(0.9..1.25), rng.gen_range(0.5..0.95) * slow)
                .moving(way * r * off * 2.2, 2.5)
                .growing(rng.gen_range(1.5..2.0))
                .turned(rng.gen_range(0.0..6.28))
                .after(rng.gen_range(0.0..0.06) * slow),
        );
    }
    for _ in 0..(12.0 + r / 6.0).min(34.0) as usize {
        let way = Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU));
        let quick = rng.gen_range(0.15f32..1.0);
        out.push(
            Flare::new(Shape::Streak, at, Vec2::new(12.0 + r * 0.55 * quick, 3.0 + r * 0.02), whiter(c, quick * 0.6) * 1.5, rng.gen_range(0.3..0.8) * slow)
                .moving(way * (120.0 + r * 11.0 * quick), 3.2)
                .turned(way.to_angle()),
        );
    }
    for _ in 0..(4.0 + r / 14.0).min(12.0) as usize {
        let way = Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU));
        out.push(
            Flare::new(Shape::Glow, at + way * r * 0.4, Vec2::splat(rng.gen_range(5.0..10.0) + r * 0.05), c * 1.4, rng.gen_range(0.9..1.8) * slow)
                .moving(way * r * rng.gen_range(0.5..1.8), 1.1),
        );
    }
    if r > 75.0 {
        for _ in 0..(r / 28.0).min(7.0) as usize {
            let spot = at + Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)) * r * rng.gen_range(0.4..1.1);
            let late = rng.gen_range(0.12..0.75) * slow;
            out.push(Flare::new(Shape::Glow, spot, Vec2::splat(r * 2.4), whiter(c, 0.6) * 1.2, 0.12).after(late));
            out.push(Flare::new(Shape::Fire, spot, Vec2::splat(r * 0.9), c * 1.4, 0.6 * slow).growing(1.7).after(late));
        }
    }
    out
}

/// A gun firing: `size` its flash's width.
pub fn muzzle(at: Vec2, dir: Vec2, size: f32, colour: Color) -> Vec<Flare> {
    let mut rng = rand::thread_rng();
    let c = linear(colour);
    let angle = dir.to_angle();
    let long = 0.07 + (size / 900.0).min(0.08);
    let mut out = vec![
        Flare::new(Shape::Glow, at, Vec2::splat(size * 4.5), whiter(c, 0.7) * 1.3, long),
        // What the plating round the gun catches.
        Flare::new(Shape::Glow, at, Vec2::splat(size * 9.0), c * 0.3, long * 2.6),
        Flare::new(Shape::Plume, at, Vec2::new(size * rng.gen_range(3.2..4.4), size * 1.9), whiter(c, 0.35) * 1.7, long * 1.4).growing(1.2).turned(angle),
    ];
    if size > 26.0 {
        // A big gun's brake throws it out sideways as well, and it lingers.
        for side in [-1.0f32, 1.0] {
            out.push(Flare::new(Shape::Plume, at, Vec2::new(size * 1.8, size), c * 1.3, long * 1.2).turned(angle + side * 1.25));
        }
        out.push(Flare::new(Shape::Fire, at + dir * size * 0.9, Vec2::splat(size * 1.5), c * 1.1, 0.32).moving(dir * size * 5.0, 5.0).growing(1.9).turned(rng.gen_range(0.0..6.28)));
    }
    for _ in 0..(size / 8.0).min(9.0) as usize {
        let way = Vec2::from_angle(rng.gen_range(-0.35..0.35)).rotate(dir);
        out.push(
            Flare::new(Shape::Streak, at, Vec2::new(size * 0.7, 2.6), whiter(c, 0.4) * 1.3, rng.gen_range(0.1..0.3))
                .moving(way * rng.gen_range(300.0..900.0), 4.0)
                .turned(way.to_angle()),
        );
    }
    out
}

/// Metal struck: a hot point, and sparks thrown along `dir`.
pub fn sparks(at: Vec2, dir: Vec2, energy: f32, count: usize) -> Vec<Flare> {
    let mut rng = rand::thread_rng();
    let hot = Vec3::new(1.0, 0.42, 0.09);
    let mut out = vec![
        Flare::new(Shape::Glow, at, Vec2::splat(34.0 + energy * 26.0), whiter(hot, 0.75) * 1.2, 0.09),
        Flare::new(Shape::Glow, at, Vec2::splat(90.0), hot * 0.3, 0.22),
        // The dent stays hot a moment.
        Flare::new(Shape::Glow, at, Vec2::splat(15.0), hot * 0.9, 0.7),
    ];
    for i in 0..count {
        // Grazing hits stay tight to the new heading; blunt ones scatter.
        let way = Vec2::from_angle(rng.gen_range(-0.5..0.5) * (1.4 - energy * 0.9)).rotate(dir);
        let speed = 220.0 + rng.gen_range(0.0..1.0) * (320.0 + energy * 520.0);
        out.push(
            Flare::new(Shape::Streak, at, Vec2::new(10.0 + speed * 0.035, 2.8), whiter(hot, if i % 3 == 0 { 0.8 } else { 0.15 }) * 1.5, rng.gen_range(0.16..0.45))
                .moving(way * speed, 3.0)
                .turned(way.to_angle()),
        );
    }
    out
}

/// A bolt from `from` to `to`: jagged, forked, gone in a blink, and the plate
/// it lands on left hot.
pub fn lightning(from: Vec2, to: Vec2, rng: &mut impl Rng) -> Vec<Flare> {
    let blue = Vec3::new(0.45, 0.62, 1.0);
    let mut lit = vec![
        Flare::new(Shape::Glow, to, Vec2::splat(1_100.0), blue * 0.9, 0.28),
        Flare::new(Shape::Glow, to, Vec2::splat(260.0), Vec3::new(1.0, 0.8, 0.7) * 1.3, 0.6),
        Flare::new(Shape::Glow, (from + to) / 2.0, Vec2::splat(from.distance(to) * 1.3), blue * 0.22, 0.35),
    ];
    let bits = 9;
    let side = (to - from).normalize_or(Vec2::X).perp();
    let mut last = from;
    for i in 1..=bits {
        let t = i as f32 / bits as f32;
        let sway = if i == bits { 0.0 } else { rng.gen_range(-1.0..1.0) * from.distance(to) * 0.055 };
        let next = from.lerp(to, t) + side * sway;
        let leg = next - last;
        lit.push(Flare::new(Shape::Beam, (last + next) / 2.0, Vec2::new(leg.length() * 1.03, 70.0), blue * 1.5, rng.gen_range(0.18..0.30)).turned(leg.to_angle()));
        if i < bits && rng.gen_bool(0.35) {
            let fork = Vec2::from_angle(rng.gen_range(-0.9..0.9)).rotate(leg) * rng.gen_range(0.6..1.4);
            lit.push(Flare::new(Shape::Beam, next + fork / 2.0, Vec2::new(fork.length(), 38.0), blue * 0.9, 0.16).turned(fork.to_angle()));
        }
        last = next;
    }
    lit.extend(sparks(to, -(to - from).normalize_or(Vec2::X), 0.8, 12));
    lit
}

/// Plates at `hot` cooking in a sun: each glows, and now and then one spits
/// embers `out`, away from the star. With `wave`, an eruption is breaking over
/// them and every one of them flares.
pub fn scorching(hot: &[Vec2], out: Vec2, wave: bool, rng: &mut impl Rng) -> Vec<Flare> {
    let orange = Vec3::new(1.0, 0.36, 0.08);
    // A long hull shows as many as a short one can: enough to outline it.
    let most = if wave { 60 } else { 26 };
    let step = (hot.len() / most).max(1);
    let mut lit = Vec::new();
    for at in hot.iter().skip(rng.gen_range(0..step)).step_by(step) {
        let life = rng.gen_range(0.5..0.9);
        lit.push(Flare::new(Shape::Glow, *at, Vec2::splat(rng.gen_range(130.0..210.0)), orange * if wave { 1.3 } else { 0.5 }, life));
        if wave || rng.gen_bool(0.25) {
            let way = Vec2::from_angle(rng.gen_range(-0.7..0.7)).rotate(out);
            lit.push(
                Flare::new(Shape::Streak, *at, Vec2::new(46.0, 5.0), whiter(orange, 0.4) * 1.3, rng.gen_range(0.4..0.9))
                    .moving(way * rng.gen_range(250.0..700.0), 1.6)
                    .turned(way.to_angle()),
            );
        }
        if wave {
            lit.push(Flare::new(Shape::Fire, *at, Vec2::splat(rng.gen_range(120.0..260.0)), orange, rng.gen_range(0.5..1.0)).moving(out * 260.0, 1.5).growing(1.8));
        }
    }
    lit
}

/// A laser from `from` to `to`, `wide` its glow's width.
pub fn beam(from: Vec2, to: Vec2, wide: f32, colour: Color, life: f32) -> Vec<Flare> {
    let c = linear(colour);
    let along = to - from;
    vec![
        Flare::new(Shape::Beam, (from + to) / 2.0, Vec2::new(along.length(), wide), c * 1.2, life).turned(along.to_angle()),
        // The lens, hot.
        Flare::new(Shape::Glow, from, Vec2::splat(wide * 1.8), c * 0.7, life),
    ]
}

/// A bare blip of light, `size` across.
pub fn blip(at: Vec2, size: f32, colour: Color) -> Vec<Flare> {
    let c = linear(colour) * colour.alpha();
    vec![
        Flare::new(Shape::Glow, at, Vec2::splat(size * 1.6), whiter(c, 0.6) * 1.2, 0.1),
        Flare::new(Shape::Glow, at, Vec2::splat(size * 3.0), c * 0.6, 0.22),
    ]
}

// ---------------------------------------------------------------- what burns

/// A lit engine's plume: length and width at full throttle.
fn engine_plume(engine: ModuleType) -> Vec2 {
    match engine {
        ModuleType::SmallEngine => Vec2::new(110.0, 34.0),
        ModuleType::LargeEngine => Vec2::new(260.0, 78.0),
        ModuleType::JetDrive | ModuleType::Afterburner => Vec2::new(300.0, 60.0),
        ModuleType::SilentDrive => Vec2::new(80.0, 40.0),
        _ => Vec2::new(170.0, 52.0),
    }
}

/// Tracers, missile motors and engines, laid for this frame.
/// How much longer and wider each plume burns beside `engines` others: a bank
/// is one flame the size of its ship, not a comb of small ones.
fn bank_burn(engines: f32) -> (f32, f32) {
    (engines.max(1.0).sqrt().min(4.0), (1.0 + 0.1 * (engines - 1.0)).clamp(1.0, 1.9))
}

fn light_what_burns(
    mut light: ResMut<FireLight>,
    rounds: Query<(&Projectile, &Velocity, &Transform, &Sprite)>,
    missiles: Query<(Entity, &MissileProjectile, &Velocity, &Transform), Without<Projectile>>,
    engines: Query<(Entity, &Engine, &Module, &GlobalTransform, &ChildOf), Without<DestroyedModule>>,
    yours: Query<&ShipPhysics, With<Ship>>,
    theirs: Query<&AiShipNav>,
    time: Res<Time>,
) {
    light.now.clear();
    let now = time.elapsed_secs();
    let flicker = |e: Entity, depth: f32| {
        let phase = (e.index_u32() % 97) as f32;
        1.0 - depth * (0.5 + 0.5 * (now * 41.0 + phase).sin() * (now * 23.0 + phase * 1.7).cos())
    };
    for (round, velocity, at, sprite) in &rounds {
        let speed = velocity.0.length();
        if speed < 1.0 {
            continue;
        }
        let dir = velocity.0 / speed;
        let c = linear(sprite.color);
        let at = at.translation.truncate();
        let big = round.caliber.clamp(0.4, 3.4);
        // Never longer than it has flown.
        let flown = (round.max_lifetime - round.lifetime) * speed;
        let long = (speed * 0.022).clamp(24.0, 190.0).min(flown + 12.0) * big.sqrt();
        light.now.push(Flare::new(Shape::Streak, at - dir * long * 0.42, Vec2::new(long, 7.0 * big), c * 1.5, 1.0).turned(dir.to_angle()));
        light.now.push(Flare::new(Shape::Glow, at, Vec2::splat(38.0 * big), c * 0.55, 1.0));
    }
    for (entity, missile, velocity, at) in &missiles {
        if missile.eject_time > 0.0 || missile.burn_fuel <= 0.0 {
            continue;
        }
        let dir = velocity.0.normalize_or_zero();
        if dir == Vec2::ZERO {
            continue;
        }
        let nozzle = at.translation.truncate() - dir * 14.0;
        let k = flicker(entity, 0.3);
        let c = Vec3::new(1.0, 0.44, 0.12);
        let mut plume = Flare::new(Shape::Plume, nozzle, Vec2::new(70.0 * k, 20.0), c * 1.7, 1.0).turned((-dir).to_angle());
        plume.seed = (entity.index_u32() % 97) as f32 / 97.0;
        light.now.push(plume);
        light.now.push(Flare::new(Shape::Glow, nozzle, Vec2::splat(110.0), c * 0.5 * k, 1.0));
    }
    let you = yours.single().ok();
    let mut bank: std::collections::HashMap<Entity, f32> = default();
    for (_, _, module, _, parent) in &engines {
        if module.is_active {
            *bank.entry(parent.parent()).or_default() += 1.0;
        }
    }
    for (entity, _, module, place, parent) in &engines {
        if !module.is_active {
            continue;
        }
        let (throttle, rotation) = match theirs.get(parent.parent()) {
            Ok(p) => (p.throttle, p.rotation),
            Err(_) if yours.contains(parent.parent()) => match you {
                Some(p) => (p.throttle, p.rotation),
                None => continue,
            },
            Err(_) => continue,
        };
        let push = throttle.abs().min(1.0);
        if push < 0.04 {
            continue;
        }
        let back = -Vec2::from_angle(rotation) * throttle.signum();
        let k = flicker(entity, 0.16);
        let (longer, wider) = bank_burn(bank.get(&parent.parent()).copied().unwrap_or(1.0));
        let size = engine_plume(module.module_type) * Vec2::new((0.25 + 0.75 * push) * k * longer, (0.7 + 0.3 * push) * wider);
        let c = Vec3::new(0.16, 0.42, 1.0);
        let at = place.translation().truncate() + back * module.size.max_element() as f32 * crate::building::GRID_SIZE * 0.4;
        let mut plume = Flare::new(Shape::Plume, at, size, c * (0.7 + 0.7 * push), 1.0).turned(back.to_angle());
        plume.seed = (entity.index_u32() % 97) as f32 / 97.0;
        light.now.push(plume);
        light.now.push(Flare::new(Shape::Glow, at + back * size.x * 0.12, Vec2::splat(size.y * 3.4), c * 0.22 * push * k, 1.0));
    }
}

// ---------------------------------------------------------------- drawing

#[derive(Asset, TypePath, AsBindGroup, Clone, Default)]
pub struct FireLightMaterial {}

impl Material2d for FireLightMaterial {
    fn vertex_shader() -> ShaderRef {
        "shaders/fire_light.wgsl".into()
    }

    fn fragment_shader() -> ShaderRef {
        "shaders/fire_light.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }

    fn specialize(descriptor: &mut RenderPipelineDescriptor, layout: &MeshVertexBufferLayoutRef, _key: Material2dKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        // Screen, not add: where twenty fires overlap they stay fire.
        let screen = BlendState {
            color: BlendComponent { src_factor: BlendFactor::One, dst_factor: BlendFactor::OneMinusSrc, operation: BlendOperation::Add },
            alpha: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::One, operation: BlendOperation::Add },
        };
        if let Some(fragment) = descriptor.fragment.as_mut() {
            for target in fragment.targets.iter_mut().flatten() {
                target.blend = Some(screen);
            }
        }
        descriptor.vertex.buffers = vec![layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
            Mesh::ATTRIBUTE_COLOR.at_shader_location(3),
        ])?];
        Ok(())
    }
}

#[derive(Component)]
struct LightLayer;

/// The quads as vertices, round `centre`: world places run to the hundred
/// thousands, and a spark is three units wide.
#[derive(Default)]
struct Quads {
    at: Vec<[f32; 3]>,
    kind: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
    colour: Vec<[f32; 4]>,
}

impl Quads {
    /// Lay `f` if any of it shows in the view, `half` its half size and
    /// `unit` world units to a pixel.
    fn lay(&mut self, f: &Flare, centre: Vec2, half: Vec2, unit: f32) {
        if f.age < 0.0 {
            return;
        }
        let t = (f.age / f.life).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        let mut size = f.size * (1.0 + (f.grow - 1.0) * eased);
        if f.shape == Shape::Streak {
            // From far out a spark is still a line, not a gap.
            size.y = size.y.max(unit * 1.6);
        }
        let along = Vec2::from_angle(f.angle);
        let mut at = f.at - centre;
        if f.shape == Shape::Plume {
            at += along * size.x * 0.5;
        }
        if (at.abs() - Vec2::splat(size.max_element())).cmpgt(half).any() {
            return;
        }
        let (x, y) = (along * size.x * 0.5, along.perp() * size.y * 0.5);
        let c = f.colour * f.strength(t);
        for (corner, uv) in [(-x - y, [0.0, 0.0]), (x - y, [1.0, 0.0]), (x + y, [1.0, 1.0]), (-x + y, [0.0, 1.0])] {
            let p = at + corner;
            self.at.push([p.x, p.y, 0.0]);
            self.kind.push([f.shape as u8 as f32, f.seed, size.x / size.y.max(0.01)]);
            self.uv.push(uv);
            self.colour.push([c.x, c.y, c.z, t]);
        }
    }
}

impl Quads {
    fn fill(self, mesh: &mut Mesh) {
        let count = (self.at.len() / 4) as u32;
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.at);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.kind);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colour);
        mesh.insert_indices(Indices::U32((0..count).flat_map(|q| [0, 1, 2, 0, 2, 3].map(|k| q * 4 + k)).collect()));
    }
}

fn age_flares(mut light: ResMut<FireLight>, time: Res<Time>) {
    let dt = time.delta_secs();
    light.lit.retain_mut(|f| {
        f.age += dt;
        if f.age > 0.0 {
            f.at += f.velocity * dt;
            f.velocity *= (-f.drag * dt).exp();
        }
        f.age < f.life
    });
}

fn draw_light(
    light: Res<FireLight>,
    camera: Query<(&Transform, &Projection), (With<MainCamera>, Without<LightLayer>)>,
    mut layer: Query<(&mut Transform, &mut Visibility, &Mesh2d), With<LightLayer>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<FireLightMaterial>>,
    mut commands: Commands,
) {
    let Ok((mut place, mut shown, mesh)) = layer.single_mut() else {
        if layer.is_empty() {
            // Never empty: a mesh with nothing in it has no place on the GPU
            // to write the first real one to.
            let mut quads = Quads::default();
            quads.lay(&Flare::new(Shape::Glow, Vec2::ZERO, Vec2::ZERO, Vec3::ZERO, 1.0), Vec2::ZERO, Vec2::ONE, 1.0);
            let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
            quads.fill(&mut mesh);
            commands.spawn((
                Mesh2d(meshes.add(mesh)),
                MeshMaterial2d(materials.add(FireLightMaterial {})),
                Transform::from_xyz(0.0, 0.0, LIGHT_Z),
                Visibility::Hidden,
                NoFrustumCulling,
                LightLayer,
            ));
        }
        return;
    };
    let Ok((view, projection)) = camera.single() else { return };
    let Projection::Orthographic(ortho) = projection else { return };
    let centre = view.translation.truncate();
    // The area is in the camera's own space; a shake or turn wants room over.
    let half = ortho.area.half_size() * view.scale.truncate().abs().max(Vec2::splat(0.001)) * 1.15;
    let unit = half.y * 2.0 / 900.0;
    let mut quads = Quads::default();
    for f in light.lit.iter().chain(&light.now) {
        quads.lay(f, centre, half, unit);
    }
    let count = (quads.at.len() / 4) as u32;
    let want = if count == 0 { Visibility::Hidden } else { Visibility::Inherited };
    shown.set_if_neq(want);
    if count == 0 {
        return;
    }
    place.translation = centre.extend(LIGHT_Z);
    let Some(mut mesh) = meshes.get_mut(&mesh.0) else { return };
    quads.fill(&mut mesh);
}

fn put_out(mut light: ResMut<FireLight>, mut layer: Query<&mut Visibility, With<LightLayer>>) {
    light.lit.clear();
    light.now.clear();
    for mut shown in &mut layer {
        *shown = Visibility::Hidden;
    }
}

pub struct FireLightPlugin;

impl Plugin for FireLightPlugin {
    fn build(&self, app: &mut App) {
        use crate::states::GameState;
        app.add_plugins(bevy::sprite_render::Material2dPlugin::<FireLightMaterial>::default())
            .init_resource::<FireLight>()
            .add_systems(
                PostUpdate,
                (age_flares, light_what_burns, draw_light)
                    .chain()
                    .before(bevy::transform::TransformSystems::Propagate)
                    .run_if(in_state(GameState::Exploring)),
            )
            .add_systems(OnExit(GameState::Exploring), put_out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bigger_blast_burns_longer_and_wider() {
        let end = |r| explosion(Vec2::ZERO, r, Color::WHITE).iter().map(|f| f.life - f.age).fold(0.0, f32::max);
        let wide = |r| explosion(Vec2::ZERO, r, Color::WHITE).iter().map(|f| f.size.x).fold(0.0, f32::max);
        assert!(end(200.0) > end(20.0) && wide(200.0) > wide(20.0));
        assert!(explosion(Vec2::ZERO, 5000.0, Color::WHITE).len() < 90, "one blast can't fill the layer");
    }

    #[test]
    fn a_bank_of_engines_burns_as_one() {
        assert_eq!(bank_burn(1.0), (1.0, 1.0));
        let (longer, wider) = bank_burn(10.0);
        assert!(longer > 3.0 && wider > 1.5);
        assert!(bank_burn(500.0).0 <= 4.0);
    }

    #[test]
    fn a_flare_burns_out_and_only_shows_in_view() {
        let mut app = App::new();
        app.init_resource::<FireLight>().init_resource::<Time>().add_systems(Update, age_flares);
        app.world_mut().commands().queue(Flares(blip(Vec2::ZERO, 10.0, Color::WHITE)));
        app.update();
        assert_eq!(app.world().resource::<FireLight>().lit.len(), 2);
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert!(app.world().resource::<FireLight>().lit.is_empty());

        let mut quads = Quads::default();
        let at = |x| Flare::new(Shape::Glow, Vec2::new(x, 0.0), Vec2::splat(10.0), Vec3::ONE, 1.0);
        quads.lay(&at(0.0), Vec2::ZERO, Vec2::splat(100.0), 1.0);
        quads.lay(&at(500.0), Vec2::ZERO, Vec2::splat(100.0), 1.0);
        quads.lay(&at(0.0).after(0.5), Vec2::ZERO, Vec2::splat(100.0), 1.0);
        assert_eq!(quads.at.len(), 4, "one in view, one out of it, one not off yet");
    }
}
