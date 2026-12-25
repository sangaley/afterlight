//! Small signs of life in empty space: rocks tumble and glint, wrecks and
//! waystations blink, anomalies breathe, the brighter stars twinkle, and now
//! and then something burns up a long way off.

use bevy::prelude::*;
use rand::Rng;

use super::fire_light::{Flare, Flares, Shape};
use super::procedural_textures::CelestialTextures;
use super::starfield::StarfieldStar;
use crate::camera::MainCamera;
use crate::celestial::components::{CelestialBody, CelestialBodyType};
use crate::celestial::poi::{SpacePoi, SpacePoiType};

/// How fast a rock turns, radians a second: its own rate, either way, the
/// big ones slower.
pub fn tumble(entity: Entity, radius: f32) -> f32 {
    let n = entity.index_u32().wrapping_mul(2_654_435_761) >> 16;
    let share = (n % 1000) as f32 / 1000.0;
    let way = if n & 1024 == 0 { 1.0 } else { -1.0 };
    way * (0.025 + 0.085 * share) * (200.0 / radius.max(60.0)).clamp(0.25, 1.6)
}

/// What the camera sees: its middle, and half its size.
fn seen(camera: &Query<(&Transform, &Projection), (With<MainCamera>, Without<CelestialBody>, Without<SpacePoi>, Without<Meteor>)>) -> Option<(Vec2, Vec2)> {
    let (tf, projection) = camera.single().ok()?;
    let Projection::Orthographic(o) = projection else { return None };
    Some((tf.translation.truncate(), o.area.half_size()))
}

type Eye<'w, 's> = Query<'w, 's, (&'static Transform, &'static Projection), (With<MainCamera>, Without<CelestialBody>, Without<SpacePoi>, Without<Meteor>)>;

/// Rocks in view turn, and one of them catches the light now and then.
fn tumble_rocks(
    time: Res<Time>,
    camera: Eye,
    mut rocks: Query<(Entity, &CelestialBody, &mut Transform)>,
    mut commands: Commands,
    mut next: Local<f32>,
) {
    let Some((centre, half)) = seen(&camera) else { return };
    let dt = time.delta_secs();
    let mut near: Vec<(Vec2, f32)> = Vec::new();
    for (e, body, mut tf) in &mut rocks {
        if body.body_type != CelestialBodyType::Asteroid {
            continue;
        }
        let at = tf.translation.truncate();
        if ((at - centre).abs() - Vec2::splat(body.radius)).cmpgt(half).any() {
            continue;
        }
        tf.rotate_z(tumble(e, body.radius) * dt);
        near.push((at, body.radius));
    }
    *next -= dt;
    if *next > 0.0 || near.is_empty() {
        return;
    }
    let mut rng = rand::thread_rng();
    *next = rng.gen_range(0.5..1.6);
    let (at, radius) = near[rng.gen_range(0..near.len())];
    let spot = at + Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)) * radius * rng.gen_range(0.2..0.7);
    let size = (radius * 0.5).max(half.y * 0.012);
    let pale = Vec3::new(0.75, 0.9, 1.0);
    commands.queue(Flares(vec![
        Flare::new(Shape::Glow, spot, Vec2::splat(size), pale * 0.5, 0.7),
        Flare::new(Shape::Beam, spot, Vec2::new(size * 1.6, size * 0.10), pale * 0.4, 0.45),
    ]));
}

/// Wrecks, waystations and anomalies in view: a light that blinks, by what
/// it is. An anomaly turns, and swells and shrinks.
fn light_places(
    time: Res<Time>,
    camera: Eye,
    mut places: Query<(Entity, &SpacePoi, &mut Transform), Without<CelestialBody>>,
    mut commands: Commands,
) {
    let Some((centre, half)) = seen(&camera) else { return };
    let (now, dt) = (time.elapsed_secs(), time.delta_secs());
    for (e, poi, mut tf) in &mut places {
        let at = tf.translation.truncate();
        if ((at - centre).abs() - Vec2::splat(1_500.0)).cmpgt(half).any() {
            continue;
        }
        let phase = (e.index_u32() % 83) as f32 / 83.0;
        // Once a beat, on its own beat.
        let beat = |every: f32| ((now / every + phase).fract() < dt / every).then_some(());
        let far = (half.y * 0.02).max(60.0);
        match poi.poi_type {
            SpacePoiType::Anomaly => {
                tf.rotate_z(0.35 * dt);
                let k = 1.0 + 0.10 * (now * 1.7 + phase * 6.3).sin();
                tf.scale = Vec3::new(k, k, 1.0);
                if beat(1.1).is_some() && !poi.looted {
                    let c = Vec3::new(0.55, 0.30, 1.0);
                    commands.queue(Flares(vec![
                        Flare::new(Shape::Glow, at, Vec2::splat(700.0 + far * 4.0), c * 0.5, 1.6),
                        Flare { grow: 5.0, ..Flare::new(Shape::Ring, at, Vec2::splat(260.0), c * 0.5, 2.0) },
                    ]));
                }
            }
            SpacePoiType::DerelictShip => {
                // Dead but for one failing lamp; gone out once stripped.
                if !poi.looted && beat(2.3).is_some() && rand::random::<f32>() < 0.75 {
                    commands.queue(Flares(vec![Flare::new(Shape::Glow, at, Vec2::splat(far * 3.0), Vec3::new(1.0, 0.22, 0.10) * 0.9, 0.5)]));
                }
            }
            SpacePoiType::AsteroidNode => {}
            _ => {
                if beat(1.6).is_some() {
                    commands.queue(Flares(vec![Flare::new(Shape::Glow, at, Vec2::splat(far * 3.0), Vec3::new(0.35, 0.85, 1.0) * 0.8, 0.6)]));
                }
            }
        }
    }
}

/// How bright a twinkling star is against its own brightness.
pub fn twinkle(now: f32, seed: f32) -> f32 {
    let a = (now * (0.9 + seed * 1.9) + seed * 40.0).sin();
    let b = (now * (2.3 + seed * 2.7) + seed * 91.0).sin();
    (0.80 + 0.22 * a * b + 0.10 * a).clamp(0.35, 1.1)
}

/// The nearer stars twinkle; the thousand faint ones behind stay put.
fn twinkle_stars(time: Res<Time>, mut stars: Query<(Entity, &StarfieldStar, &mut Sprite), Without<super::starfield::BackgroundPlanet>>, mut own: Local<std::collections::HashMap<Entity, f32>>) {
    let now = time.elapsed_secs();
    for (e, star, mut sprite) in &mut stars {
        if star.parallax > 0.7 {
            continue;
        }
        let base = *own.entry(e).or_insert_with(|| sprite.color.alpha());
        let seed = (e.index_u32() % 211) as f32 / 211.0;
        sprite.color.set_alpha((base * twinkle(now, seed)).min(1.0));
    }
}

/// Something burning up far behind everything.
#[derive(Component)]
pub struct Meteor {
    /// Across the view, in view heights a second.
    speed: Vec2,
    /// Where it is, from the camera, in view half-heights.
    at: Vec2,
    age: f32,
    life: f32,
}

fn fly_meteors(
    time: Res<Time>,
    camera: Eye,
    textures: Option<Res<CelestialTextures>>,
    mut commands: Commands,
    mut meteors: Query<(Entity, &mut Meteor, &mut Transform, &mut Sprite), (Without<CelestialBody>, Without<SpacePoi>)>,
    mut next: Local<f32>,
) {
    let (Some((centre, half)), Some(textures)) = (seen(&camera), textures) else { return };
    let dt = time.delta_secs();
    for (e, mut m, mut tf, mut sprite) in &mut meteors {
        m.age += dt;
        if m.age >= m.life {
            commands.entity(e).try_despawn();
            continue;
        }
        let step = m.speed * dt;
        m.at += step;
        let t = m.age / m.life;
        tf.translation = (centre + m.at * half.y).extend(-490.0);
        sprite.custom_size = Some(Vec2::new(0.42, 0.007) * half.y * (0.4 + 0.6 * (t * 3.0).min(1.0)));
        sprite.color.set_alpha(0.55 * (t * 6.0).min(1.0) * (1.0 - t));
    }
    *next -= dt;
    if *next > 0.0 {
        return;
    }
    let mut rng = rand::thread_rng();
    // None as the game opens.
    let first = *next < -dt * 2.0;
    *next = rng.gen_range(9.0..30.0);
    if first {
        return;
    }
    let way = Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU));
    let life = rng.gen_range(0.7..1.5);
    commands.spawn((
        Sprite { image: textures.glow.clone(), color: Color::srgba(0.8, 0.9, 1.0, 0.0), custom_size: Some(Vec2::ONE), ..default() },
        Transform::from_translation(centre.extend(-490.0)).with_rotation(Quat::from_rotation_z(way.to_angle())),
        Meteor { speed: way * rng.gen_range(0.7..1.3), at: Vec2::new(rng.gen_range(-1.5..1.5), rng.gen_range(-0.8..0.8)), age: 0.0, life },
    ));
}

pub struct SpaceLifePlugin;

impl Plugin for SpaceLifePlugin {
    fn build(&self, app: &mut App) {
        use crate::states::GameState;
        app.add_systems(Update, (tumble_rocks, light_places).run_if(in_state(GameState::Exploring)))
            .add_systems(Update, (twinkle_stars, fly_meteors).run_if(not(in_state(GameState::Loading))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rocks_turn_slowly_each_its_own_way() {
        let rates: Vec<f32> = (1..60).map(|i| tumble(Entity::from_raw_u32(i).unwrap(), 200.0)).collect();
        assert!(rates.iter().all(|r| r.abs() > 0.01 && r.abs() < 0.2), "{rates:?}");
        assert!(rates.iter().any(|r| *r > 0.0) && rates.iter().any(|r| *r < 0.0));
        let e = Entity::from_raw_u32(5).unwrap();
        assert!(tumble(e, 800.0).abs() < tumble(e, 100.0).abs(), "a big one turns as fast as a small one");
    }

    #[test]
    fn stars_twinkle_but_never_go_out() {
        let all: Vec<f32> = (0..4_000).map(|i| twinkle(i as f32 * 0.05, 0.37)).collect();
        let (lo, hi) = all.iter().fold((9.0f32, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(lo >= 0.35 && hi <= 1.1 && hi - lo > 0.2, "{lo}..{hi}");
    }

    /// Bevy checks a system's queries against each other when it first runs.
    #[test]
    fn the_systems_run_together() {
        let mut app = App::new();
        app.init_resource::<Time>().add_systems(Update, (tumble_rocks, light_places, twinkle_stars, fly_meteors));
        app.update();
    }
}
