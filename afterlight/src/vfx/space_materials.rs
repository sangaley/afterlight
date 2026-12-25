//! Suns, planets' weather, rings and nebulas: the things in space that aren't
//! ships, drawn by shaders that move on their own clock (assets/shaders/
//! sun, planet_air, planet_ring, nebula). Each is one quad, and only a sun
//! with an eruption running is written to while it plays.

use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{AlphaMode2d, Material2d, Material2dKey};

use crate::celestial::components::{CelestialBody, Planet, PlanetType, StarSizeClass};
use crate::celestial::nebula::{Cloud, CloudKind, LOBES};
use crate::celestial::sun::{SolarWeather, HEAT_REACH, MOST_AT_ONCE, WAVE_REACH};

/// What these shaders return is light plus what it covers: colour already
/// times its cover, and pure light where the cover is 0.
fn light_over(descriptor: &mut RenderPipelineDescriptor) {
    let over = BlendState {
        color: BlendComponent { src_factor: BlendFactor::One, dst_factor: BlendFactor::OneMinusSrcAlpha, operation: BlendOperation::Add },
        alpha: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::One, operation: BlendOperation::Add },
    };
    if let Some(fragment) = descriptor.fragment.as_mut() {
        for target in fragment.targets.iter_mut().flatten() {
            target.blend = Some(over);
        }
    }
}

macro_rules! space_material {
    ($name:ident, $shader:literal) => {
        impl Material2d for $name {
            fn fragment_shader() -> ShaderRef {
                $shader.into()
            }
            fn alpha_mode(&self) -> AlphaMode2d {
                AlphaMode2d::Blend
            }
            fn specialize(descriptor: &mut RenderPipelineDescriptor, _: &MeshVertexBufferLayoutRef, _: Material2dKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
                light_over(descriptor);
                Ok(())
            }
        }
    };
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct SunMaterial {
    #[uniform(0)]
    pub colour: Vec4,
    #[uniform(0)]
    pub shape: Vec4,
    #[uniform(0)]
    pub eruptions: [Vec4; MOST_AT_ONCE],
}
space_material!(SunMaterial, "shaders/sun.wgsl");

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct AirMaterial {
    #[uniform(0)]
    pub air: Vec4,
    #[uniform(0)]
    pub cloud: Vec4,
    #[uniform(0)]
    pub shape: Vec4,
    #[uniform(0)]
    pub moods: Vec4,
}
space_material!(AirMaterial, "shaders/planet_air.wgsl");

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct RingMaterial {
    #[uniform(0)]
    pub colour: Vec4,
    #[uniform(0)]
    pub shape: Vec4,
}
space_material!(RingMaterial, "shaders/planet_ring.wgsl");

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct CloudMaterial {
    #[uniform(0)]
    pub a: Vec4,
    #[uniform(0)]
    pub b: Vec4,
    #[uniform(0)]
    pub shape: Vec4,
    #[uniform(0)]
    pub lobes: [Vec4; LOBES],
}
space_material!(CloudMaterial, "shaders/nebula.wgsl");

/// Half the sun's quad, in star radii: its glow still reaches the stations.
pub const SUN_QUAD: f32 = 3.0;
/// Half a planet's weather quad, in planet radii: past the rim of its air.
pub const AIR_QUAD: f32 = 1.25;
/// The globe in the planet art, as a share of its image (and of the body's
/// radius, which is the whole image): the rest is a soft halo.
pub const GLOBE: f32 = 0.82;

fn linear(r: f32, g: f32, b: f32, w: f32) -> Vec4 {
    let c = Color::srgb(r, g, b).to_linear();
    Vec4::new(c.red, c.green, c.blue, w)
}

pub fn sun_material(class: StarSizeClass, radius: f32, seed: f32) -> SunMaterial {
    let colour = match class {
        StarSizeClass::Dwarf => linear(1.0, 0.52, 0.22, radius),
        StarSizeClass::Main => linear(1.0, 0.80, 0.42, radius),
        StarSizeClass::Giant => linear(1.0, 0.44, 0.16, radius),
        StarSizeClass::Supergiant => linear(0.62, 0.78, 1.0, radius),
    };
    SunMaterial { colour, shape: Vec4::new(SUN_QUAD, HEAT_REACH, WAVE_REACH, seed), eruptions: [Vec4::ZERO; MOST_AT_ONCE] }
}

/// Its weather, by what kind of world it is.
pub fn air_material(planet: &Planet, seed: f32) -> AirMaterial {
    use PlanetType::*;
    // Air's colour and thickness; clouds' colour and cover; pace; moods.
    let (air, cloud, pace, moods) = match planet.planet_type {
        Terran => (linear(0.45, 0.70, 1.0, 0.95), linear(0.95, 0.97, 1.0, 0.55), 1.0, Vec4::new(0.0, 0.0, 0.5, 0.35)),
        Ocean => (linear(0.40, 0.72, 1.0, 1.0), linear(0.92, 0.96, 1.0, 0.68), 1.2, Vec4::new(0.0, 0.0, 0.7, 0.3)),
        Toxic => (linear(0.62, 0.85, 0.25, 1.0), linear(0.74, 0.80, 0.38, 0.85), 1.4, Vec4::new(0.0, 0.3, 1.0, 0.0)),
        Gas => (linear(0.85, 0.72, 0.50, 0.9), linear(0.92, 0.84, 0.70, 0.75), 2.2, Vec4::new(0.0, 1.0, 1.0, 0.4)),
        IceGiant => (linear(0.45, 0.80, 1.0, 1.0), linear(0.80, 0.94, 1.0, 0.55), 1.8, Vec4::new(0.0, 1.0, 0.4, 0.7)),
        Desert => (linear(0.95, 0.72, 0.42, 0.7), linear(0.86, 0.70, 0.48, 0.42), 1.5, Vec4::new(0.0, 0.4, 0.0, 0.0)),
        Volcanic => (linear(1.0, 0.45, 0.20, 0.8), linear(0.32, 0.26, 0.24, 0.60), 0.9, Vec4::new(0.8, 0.0, 0.8, 0.0)),
        Lava => (linear(1.0, 0.40, 0.12, 0.9), linear(0.30, 0.20, 0.17, 0.30), 0.7, Vec4::new(1.3, 0.0, 0.0, 0.0)),
        Ice => (linear(0.70, 0.90, 1.0, 0.6), linear(0.95, 0.98, 1.0, 0.35), 0.7, Vec4::new(0.0, 0.0, 0.0, 0.9)),
        Rocky => (linear(0.60, 0.68, 0.80, 0.4), linear(0.80, 0.80, 0.82, 0.18), 0.8, Vec4::ZERO),
        Barren => (linear(0.60, 0.60, 0.66, 0.12), Vec4::ZERO, 0.5, Vec4::ZERO),
        Shattered => (linear(0.70, 0.45, 0.40, 0.2), Vec4::ZERO, 0.5, Vec4::new(0.5, 0.0, 0.0, 0.0)),
    };
    // An airless one has a night side and nothing else.
    let thin = if planet.has_atmosphere { 1.0 } else { 0.2 };
    let air = air.truncate().extend(air.w * thin);
    let cloud = if planet.has_atmosphere { cloud } else { Vec4::ZERO };
    AirMaterial { air, cloud, shape: Vec4::new(AIR_QUAD, GLOBE, seed, pace), moods }
}

/// Half a ring's quad, in planet radii.
pub const RING_QUAD: f32 = 2.2;

pub fn ring_material(kind: PlanetType, tilt: f32, seed: f32) -> RingMaterial {
    let colour = match kind {
        PlanetType::IceGiant => linear(0.80, 0.90, 1.0, 0.75),
        PlanetType::Shattered => linear(0.62, 0.55, 0.52, 0.85),
        _ => linear(0.88, 0.80, 0.64, 0.75),
    };
    RingMaterial { colour, shape: Vec4::new(tilt, GLOBE / RING_QUAD, seed, 0.0) }
}

/// Behind planets' moons and ships, in front of the sky and the planets.
const CLOUD_Z: f32 = -0.7;
/// Over the hulls, under the light of a fight.
const VEIL_Z: f32 = 4.9;

fn cloud_material(c: &Cloud, veil: bool) -> CloudMaterial {
    let (a, b) = match c.kind {
        CloudKind::Dust => (linear(0.42, 0.35, 0.29, 0.50), linear(0.15, 0.13, 0.15, 0.0)),
        CloudKind::Ion => (linear(0.32, 0.34, 0.62, 0.42), linear(0.10, 0.09, 0.22, 0.0)),
        CloudKind::Gas => (linear(0.56, 0.33, 0.40, 0.36), linear(0.17, 0.12, 0.24, 0.0)),
    };
    let solid = if !veil {
        a.w
    } else if c.kind == CloudKind::Dust {
        0.20
    } else {
        0.10
    };
    CloudMaterial {
        a: a.truncate().extend(solid),
        b: b.truncate().extend(if veil { 1.0 } else { 0.0 }),
        shape: Vec4::new(c.reach, c.seed, c.kind as u8 as f32, 0.0),
        lobes: c.lobes.map(|(at, r)| Vec4::new(at.x, at.y, r, 0.0)),
    }
}

fn draw_clouds(
    mut commands: Commands,
    fresh: Query<(Entity, &Cloud), Added<Cloud>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<CloudMaterial>>,
) {
    for (e, cloud) in &fresh {
        let quad = meshes.add(Rectangle::new(cloud.reach * 2.0, cloud.reach * 2.0));
        for (veil, z) in [(false, CLOUD_Z), (true, VEIL_Z)] {
            let layer = commands
                .spawn((Mesh2d(quad.clone()), MeshMaterial2d(materials.add(cloud_material(cloud, veil))), Transform::from_xyz(0.0, 0.0, z)))
                .id();
            commands.entity(e).add_child(layer);
        }
    }
}

/// Marks a star's quad, for its eruptions.
#[derive(Component)]
pub struct SunFace;

/// Show the eruptions there are on the sun that throws them.
fn show_eruptions(weather: Option<Res<SolarWeather>>, faces: Query<&MeshMaterial2d<SunMaterial>, With<SunFace>>, mut materials: ResMut<Assets<SunMaterial>>, mut shown: Local<bool>) {
    let Some(weather) = weather else { return };
    // Quiet, and already drawn quiet: leave it be.
    if weather.live.is_empty() && !*shown {
        return;
    }
    *shown = !weather.live.is_empty();
    for face in &faces {
        let Some(mut m) = materials.get_mut(&face.0) else { continue };
        m.eruptions = std::array::from_fn(|i| weather.live.get(i).map_or(Vec4::ZERO, |e| Vec4::new(e.angle, e.half_width, e.progress(), e.strength)));
    }
}

/// A seed for a body's looks that is the same every visit.
pub fn looks_seed(body: &CelestialBody) -> f32 {
    let h = body.name.bytes().fold(2_166_136_261u32, |h, b| (h ^ b as u32).wrapping_mul(16_777_619));
    (h % 10_007) as f32 / 10_007.0
}

pub struct SpaceMaterialsPlugin;

impl Plugin for SpaceMaterialsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            bevy::sprite_render::Material2dPlugin::<SunMaterial>::default(),
            bevy::sprite_render::Material2dPlugin::<AirMaterial>::default(),
            bevy::sprite_render::Material2dPlugin::<RingMaterial>::default(),
            bevy::sprite_render::Material2dPlugin::<CloudMaterial>::default(),
        ))
        .add_systems(Update, (draw_clouds, show_eruptions));
    }
}
