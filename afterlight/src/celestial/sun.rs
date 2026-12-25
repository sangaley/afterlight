//! The sun: how much room it needs, the heat close in, and its eruptions.
//!
//! Three rings round every star, all counted from its own radius so a
//! supergiant keeps a supergiant's distance:
//!
//! - inside `heat_edge` the hull burns, plate by plate, on the side facing it;
//! - every so often it throws a coronal mass ejection: a loop of fire builds
//!   on its edge for a few seconds, tears loose, and a cloud of plasma goes
//!   out one way, swelling as it goes, as far as `wave_edge`. It burns and
//!   shoves what it goes over, and nothing beside it;
//! - nothing lives inside `wave_edge`: stations, planets, asteroids, wrecks
//!   and the places ships fly between are all laid out beyond it.

use bevy::prelude::*;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::collections::HashMap;

use super::components::{CelestialBody, Star};
use super::resources::StarSystemDef;
use crate::components::{DestroyedModule, HullSegment, Module, Ship, Velocity};
use crate::events::{DamageSource, HullBreached, NotificationType, RoomDepressurized, ShipDamaged, ShowNotification};

/// How far past a star's surface the hull burns, in star radii.
pub const HEAT_REACH: f32 = 0.35;
/// How far past it an ejection gets before it has thinned out to nothing.
pub const WAVE_REACH: f32 = 0.5;

/// Where the heat stops, from a star's middle.
pub fn heat_edge(radius: f32) -> f32 {
    radius * (1.0 + HEAT_REACH)
}

/// Where the last of an eruption dies out, from a star's middle.
pub fn wave_edge(radius: f32) -> f32 {
    radius * (1.0 + WAVE_REACH)
}

/// Open space between a star's surface and the first planet's orbit, before
/// the planet's own gap: the eruptions' reach, and room past it for a
/// station and the asteroid field.
pub fn room_round(radius: f32) -> f32 {
    radius * WAVE_REACH + 100_000.0
}

/// The radius of a system's star, from its seed, without rolling the rest.
pub fn star_radius(def: &StarSystemDef) -> f32 {
    super::spawning::roll_star_class(&mut StdRng::seed_from_u64(def.seed)).radius()
}

/// `beyond` past the reach of this system's star, from its middle.
pub fn past_the_sun(def: &StarSystemDef, beyond: f32) -> f32 {
    wave_edge(star_radius(def)) + beyond
}

// ------------------------------------------------------------ older saves

/// The save version that has the big suns (`SaveData::version`).
pub const BIG_SUNS: u32 = 2;

/// Where something at `pos` in this system belongs now the suns are bigger,
/// for a save made before they were. Stations went straight out from their
/// star by the same amount, so this carries whoever was beside one with it.
/// Haven's station stayed where it was and its sun moved off instead.
pub fn moved_out(def: &StarSystemDef, pos: Vec2) -> Vec2 {
    let at = if def.id == 0 {
        pos
    } else {
        let out = pos - def.local_center;
        let further = past_the_sun(def, crate::world::home_base::STATIONS_FROM) - 180_000.0;
        def.local_center + out + out.normalize_or(Vec2::X) * further
    };
    crate::ai_ship::traffic::clear_point(def, at, 6_000.0)
}

// -------------------------------------------- coronal mass ejections

/// Seconds the loop builds on the star's edge before it tears loose.
pub const BUILDS_FOR: f32 = 12.0;
/// Seconds the cloud's front takes to reach `wave_edge`, where it is gone.
pub const RUNS_FOR: f32 = 34.0;
/// Seconds between ejections, least and most.
const EVERY: (f32, f32) = (35.0, 80.0);
/// At most this many at once (the shader has room for no more).
pub const MOST_AT_ONCE: usize = 4;

/// One coronal mass ejection. The cloud is worked out the same way in
/// assets/shaders/sun.wgsl, so what you see is what hits you: change one,
/// change both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eruption {
    /// Bearing from the star's middle, radians: the way it goes.
    pub angle: f32,
    /// Half the cloud's width once it has swelled, in star radii.
    pub half_width: f32,
    /// 0..1.
    pub strength: f32,
    /// Seconds since it tore loose; below zero it is still building.
    pub t: f32,
}

/// Where a cloud is: lengths in star radii, `middle` along its bearing past
/// the surface.
#[derive(Clone, Copy, Debug)]
pub struct Plasma {
    pub middle: f32,
    pub half_length: f32,
    pub half_width: f32,
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Eruption {
    /// -1..0 while it builds, 0..1 on its way out.
    pub fn progress(&self) -> f32 {
        if self.t < 0.0 { self.t / BUILDS_FOR } else { self.t / RUNS_FOR }
    }

    /// The cloud now: its front goes out steadily, its back holds on to the
    /// star for the first third and then follows slower, so it swells.
    pub fn cloud(&self) -> Option<Plasma> {
        if self.t <= 0.0 || self.over() {
            return None;
        }
        let p = self.progress();
        let front = WAVE_REACH * p;
        let back = WAVE_REACH * 0.45 * (p - 0.3).max(0.0) / 0.7;
        Some(Plasma {
            middle: (front + back) * 0.5,
            half_length: ((front - back) * 0.5).max(0.004),
            half_width: self.half_width * (0.25 + 0.75 * p),
        })
    }

    /// How thick the plasma is at `at`, from the star's middle in star radii:
    /// 0 outside the cloud, thickest in its front and in the knot behind it,
    /// all of it thinning out at the end of its reach.
    pub fn plasma(&self, at: Vec2) -> f32 {
        let Some(cloud) = self.cloud() else { return 0.0 };
        let own = Vec2::from_angle(-self.angle).rotate(at) - Vec2::X;
        let q = Vec2::new((own.x - cloud.middle) / cloud.half_length, own.y / cloud.half_width);
        let d = q.length();
        if d >= 1.0 {
            return 0.0;
        }
        let shell = smoothstep(0.6, 0.86, d) * smoothstep(-0.7, 0.5, q.x);
        let knot = (-((q.x + 0.35).powi(2) + q.y * q.y) * 5.0).exp();
        self.strength * (0.25 + 0.75 * shell.max(knot)) * (1.0 - smoothstep(0.75, 1.0, self.progress()))
    }

    /// Whether something at `at` (star radii from its middle) is in its way.
    fn heads_for(&self, at: Vec2) -> bool {
        let own = Vec2::from_angle(-self.angle).rotate(at);
        own.x > 0.0 && own.y.abs() < self.half_width * 1.2 && at.length() < 1.0 + WAVE_REACH
    }

    fn over(&self) -> bool {
        self.progress() >= 1.0
    }
}

/// What the loaded star is up to, and what your ship feels of it.
#[derive(Resource, Default)]
pub struct SolarWeather {
    star: Option<Entity>,
    pub live: Vec<Eruption>,
    next: f32,
    /// How deep in the heat you are, 0..1.
    pub heat: f32,
    /// The plasma going over you: how thick, fading once you're out of it.
    pub flash: f32,
}

/// AFTERLIGHT_ERUPT=1: ejections one after another, at you (checks, filming).
fn erupt_now() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var("AFTERLIGHT_ERUPT").ok().as_deref() == Some("1"))
}

/// Raise ejections off the star here, and run the ones there are.
pub fn run_eruptions(
    time: Res<Time>,
    mut weather: ResMut<SolarWeather>,
    stars: Query<(Entity, &Transform, &CelestialBody, &Star)>,
    ship: Query<&Transform, With<Ship>>,
    mut notices: MessageWriter<ShowNotification>,
) {
    // A star past flaring (open space's dim ones) never does.
    let star = stars.iter().find(|(.., s)| s.flare_threshold < 1.0 && !s.is_dying);
    let Some((entity, tf, body, _)) = star else {
        *weather = SolarWeather::default();
        return;
    };
    let mut rng = rand::thread_rng();
    if weather.star != Some(entity) {
        *weather = SolarWeather { star: Some(entity), next: rng.gen_range(6.0..20.0), ..default() };
    }
    let dt = time.delta_secs();
    for e in &mut weather.live {
        e.t += dt;
    }
    weather.live.retain(|e| !e.over());
    weather.next -= dt;
    if weather.next > 0.0 || weather.live.len() >= MOST_AT_ONCE {
        return;
    }
    weather.next = if erupt_now() { 14.0 } else { rng.gen_range(EVERY.0..EVERY.1) };
    let you = ship.single().ok().map(|t| (t.translation - tf.translation).truncate());
    let half_width = rng.gen_range(0.17..0.30);
    // Near enough to see it, half of them come off the side you're on.
    let near = you.filter(|v| v.length() < body.radius * 3.0);
    let angle = match near {
        Some(v) if erupt_now() => v.to_angle(),
        Some(v) if rng.gen_bool(0.5) => v.to_angle() + rng.gen_range(-1.2..1.2) * half_width,
        _ => rng.gen_range(-std::f32::consts::PI..std::f32::consts::PI),
    };
    let e = Eruption { angle, half_width, strength: rng.gen_range(0.7..1.0), t: -BUILDS_FOR };
    if let Some(v) = you {
        if e.heads_for(v / body.radius) {
            notices.write(ShowNotification {
                message: "Coronal mass ejection building right below you. Get out of its way.".into(),
                notification_type: NotificationType::Danger,
                duration: 6.0,
            });
        }
    }
    weather.live.push(e);
}

// ----------------------------------------------------------------- damage

/// Share of a plate's full health the heat takes a second, at the surface.
const HEAT_PER_S: f32 = 0.10;
/// Share of it the thickest plasma takes a second.
const PLASMA_PER_S: f32 = 0.07;
/// How hard that shoves a ship the way it's going, u/s².
const PLASMA_PUSH: f32 = 60.0;
/// Seconds between bites of heat.
const HEAT_TICK: f32 = 0.5;

/// How hot it is `from_middle` of a star of `radius`: 0 at the edge of the
/// heat, 1 at the surface, climbing slowly and then fast.
pub fn heat_at(from_middle: f32, radius: f32) -> f32 {
    let alt = (from_middle - radius) / (radius * HEAT_REACH);
    (1.0 - alt).clamp(0.0, 1.0).powi(2)
}

/// How much of the sun each block takes, for blocks at `cells` with the sun
/// toward `sun` (the ship's own frame): the outermost ones on that side take
/// all of it and shade the rest, three deep.
pub fn exposure(cells: &[IVec2], sun: Vec2) -> Vec<f32> {
    let side = sun.perp();
    let lane = |c: &IVec2| c.as_vec2().dot(side).round() as i32;
    let mut front: HashMap<i32, f32> = HashMap::new();
    for c in cells {
        let along = c.as_vec2().dot(sun);
        let f = front.entry(lane(c)).or_insert(f32::MIN);
        *f = f.max(along);
    }
    cells
        .iter()
        .map(|c| match front[&lane(c)] - c.as_vec2().dot(sun) {
            d if d < 0.9 => 1.0,
            d if d < 1.9 => 0.5,
            d if d < 2.9 => 0.2,
            _ => 0.0,
        })
        .collect()
}

/// What a ship near the star takes this frame.
struct Dose {
    ship: Entity,
    yours: bool,
    /// Share of full health for a block out in front.
    bite: f32,
    /// Toward the star, in the world and in the ship's own frame.
    sun: Vec2,
    sun_local: Vec2,
    plasma: bool,
}

/// Burn ships in the heat, and the ones a cloud goes over. Every ship,
/// not only yours: whoever follows you down there burns too.
#[allow(clippy::too_many_arguments)]
pub fn sun_hurts(
    time: Res<Time>,
    mut weather: ResMut<SolarWeather>,
    stars: Query<(Entity, &Transform, &CelestialBody), (With<Star>, Without<Ship>, Without<crate::ai_ship::components::AiShip>)>,
    mut ships: Query<(Entity, &Transform, &mut Velocity, Has<Ship>), Or<(With<Ship>, With<crate::ai_ship::components::AiShip>)>>,
    mut hulls: Query<(Entity, &mut HullSegment, &GlobalTransform, &ChildOf)>,
    mut modules: Query<(&mut Module, &ChildOf), Without<DestroyedModule>>,
    debug: Res<crate::debug::DebugTuning>,
    rooms: Res<crate::building::rooms::RoomMap>,
    mut death: ResMut<crate::resources::DeathCause>,
    mut out: (MessageWriter<HullBreached>, MessageWriter<RoomDepressurized>, MessageWriter<ShipDamaged>, MessageWriter<ShowNotification>),
    mut commands: Commands,
    // (tick, seconds to the next heat warning, and to the next plasma one)
    mut clock: Local<(f32, f32, f32)>,
) {
    let dt = time.delta_secs();
    weather.flash = (weather.flash - dt * 0.8).max(0.0);
    weather.heat = 0.0;
    clock.1 -= dt;
    clock.2 -= dt;
    clock.0 += dt;
    let burns = clock.0 >= HEAT_TICK;
    if burns {
        clock.0 -= HEAT_TICK;
    }
    let mut doses: Vec<Dose> = Vec::new();
    for (sun, star, body) in stars.iter() {
        for (ship, tf, mut velocity, yours) in ships.iter_mut() {
            let off = (tf.translation - star.translation).truncate();
            let dist = off.length();
            if dist > wave_edge(body.radius) || dist < 1.0 {
                continue;
            }
            let up = off / dist;
            let heat = heat_at(dist, body.radius);
            let mut bite = if burns { heat * HEAT_PER_S * HEAT_TICK } else { 0.0 };
            let mut plasma = 0.0f32;
            if weather.star == Some(sun) {
                for e in &weather.live {
                    let thick = e.plasma(off / body.radius);
                    if thick > 0.0 {
                        plasma = plasma.max(thick);
                        velocity.0 += Vec2::from_angle(e.angle) * PLASMA_PUSH * thick * dt;
                    }
                }
            }
            if burns {
                bite += plasma * PLASMA_PER_S * HEAT_TICK;
            }
            if yours {
                weather.heat = heat;
                weather.flash = weather.flash.max(plasma);
                if heat > 0.0 && clock.1 <= 0.0 {
                    clock.1 = 7.0;
                    out.3.write(ShowNotification {
                        message: format!("Hull burning: {:.0} km from the sun. Turn away.", ((dist - body.radius) / 1000.0).max(0.0)),
                        notification_type: NotificationType::Danger,
                        duration: 4.0,
                    });
                }
            }
            if bite > 0.0 {
                let turned = tf.rotation.inverse() * (-up).extend(0.0);
                doses.push(Dose { ship, yours, bite, sun: -up, sun_local: turned.truncate().normalize_or(Vec2::X), plasma: plasma > 0.0 });
            }
        }
    }
    if doses.is_empty() {
        return;
    }
    let mut rng = rand::thread_rng();
    for dose in doses {
        if dose.yours && debug.god_mode {
            continue;
        }
        let mine = |p: &ChildOf| p.parent() == dose.ship;
        let mut cells: Vec<IVec2> = hulls.iter().filter(|(.., p)| mine(p)).map(|(_, h, ..)| h.grid_position).collect();
        let plates = cells.len();
        cells.extend(modules.iter().filter(|(_, p)| mine(p)).map(|(m, _)| m.grid_position));
        let share = exposure(&cells, dose.sun_local);
        let (mut lost, mut hot) = (0.0, Vec::new());
        for ((entity, mut hull, gt, _), s) in hulls.iter_mut().filter(|(.., p)| mine(p)).zip(&share[..plates]) {
            if *s <= 0.0 || hull.health <= 0.0 {
                continue;
            }
            let takes = hull.max_health * dose.bite * s;
            hull.health = (hull.health - takes).max(0.0);
            lost += takes;
            if *s >= 1.0 {
                hot.push(gt.translation().truncate());
            }
            if dose.yours && hull.health < hull.max_health * 0.3 && !hull.is_depressurized {
                hull.is_depressurized = true;
                let severity = 1.0 - hull.health / hull.max_health.max(1.0);
                out.0.write(HullBreached { segment: entity, severity });
                if let Some(&room_id) = rooms.tile_to_room.get(&hull.grid_position) {
                    out.1.write(RoomDepressurized { room_id, severity });
                }
            }
        }
        for ((mut module, _), s) in modules.iter_mut().filter(|(_, p)| mine(p)).zip(&share[plates..]) {
            // Machinery behind its casing takes less of it than bare plate.
            module.health = (module.health - module.max_health * dose.bite * s * 0.6).max(0.0);
        }
        if dose.yours && lost > 0.0 {
            death.last_damage = Some(("the heat of the sun".to_string(), time.elapsed_secs_f64()));
            if dose.plasma {
                out.2.write(ShipDamaged { source: DamageSource::Sun, amount: lost, position: hot.first().copied(), direction: Some(dose.sun), applied: true });
                if clock.2 <= 0.0 {
                    clock.2 = 20.0;
                    out.3.write(ShowNotification {
                        message: "You're in the ejection: the plasma is burning the hull. Get out to the side.".into(),
                        notification_type: NotificationType::Danger,
                        duration: 5.0,
                    });
                }
            }
        }
        commands.queue(crate::vfx::fire_light::Flares(crate::vfx::fire_light::scorching(&hot, -dose.sun, dose.plasma, &mut rng)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_burns_harder_the_closer_you_get_and_not_at_all_outside() {
        let r = 120_000.0;
        assert_eq!(heat_at(heat_edge(r), r), 0.0);
        assert_eq!(heat_at(r * 3.0, r), 0.0);
        assert!((heat_at(r, r) - 1.0).abs() < 1e-5);
        assert!(heat_at(r * 1.1, r) > heat_at(r * 1.2, r) && heat_at(r * 1.2, r) > 0.0);
    }

    /// The side toward the sun burns; what's behind it is in its shade.
    #[test]
    fn the_near_side_shades_the_rest() {
        let cells: Vec<IVec2> = (0..5).flat_map(|x| (0..3).map(move |y| IVec2::new(x, y))).collect();
        let share = exposure(&cells, Vec2::X);
        for (c, s) in cells.iter().zip(&share) {
            let want = [0.0, 0.0, 0.2, 0.5, 1.0][c.x as usize];
            assert_eq!(*s, want, "{c}");
        }
        // Lose the front plate and the one behind it is out in the open.
        let holed: Vec<IVec2> = cells.iter().copied().filter(|c| *c != IVec2::new(4, 1)).collect();
        let share = exposure(&holed, Vec2::X);
        let at = holed.iter().position(|c| *c == IVec2::new(3, 1)).unwrap();
        assert_eq!(share[at], 1.0);
    }

    /// It goes out one way, swelling, and is gone at the end of its reach. A
    /// ship beside its path, or on the other side of the star, is never in it.
    #[test]
    fn an_ejection_is_a_cloud_that_swells_and_goes_one_way() {
        let mut e = Eruption { angle: 3.0, half_width: 0.25, strength: 1.0, t: -1.0 };
        let on = |bearing: f32, alt: f32| Vec2::from_angle(bearing) * (1.0 + alt);
        assert!(e.cloud().is_none(), "it left before it tore loose");
        let mut last: Option<Plasma> = None;
        let mut hit = 0;
        for step in 1..34 {
            e.t = step as f32;
            let cloud = e.cloud().unwrap();
            assert!(cloud.middle + cloud.half_length <= WAVE_REACH + 1e-4, "it outran its reach");
            if let Some(last) = last {
                assert!(cloud.middle > last.middle && cloud.half_width > last.half_width);
            }
            last = Some(cloud);
            hit += usize::from(e.plasma(on(3.0, 0.2)) > 0.0);
            // To either side of it (across the wrap of the circle), and behind.
            for bearing in [3.0 + 0.4, 3.0 - 0.4, 3.0 + 0.4 - std::f32::consts::TAU, 0.0] {
                assert_eq!(e.plasma(on(bearing, 0.2)), 0.0);
            }
            assert_eq!(e.plasma(on(3.0, WAVE_REACH + 0.001)), 0.0);
        }
        assert!((8..26).contains(&hit), "over a ship in its way for {hit} s");
        assert!(e.plasma(on(3.0, last.unwrap().middle)) < 0.1, "it stops dead instead of thinning out");
        e.t = RUNS_FOR;
        assert!(e.over() && e.cloud().is_none());
    }

    /// A ship that sees it building and flies across its path is out before
    /// it comes, in the slowest thing you'd take there.
    #[test]
    fn there_is_time_to_get_out_of_the_way() {
        let radius = 120_000.0;
        let e = Eruption { angle: 0.0, half_width: 0.30, strength: 1.0, t: -BUILDS_FOR };
        assert!(e.heads_for(Vec2::new(1.3, 0.1)) && !e.heads_for(Vec2::new(-1.3, 0.1)) && !e.heads_for(Vec2::new(1.3, 0.5)));
        // From the middle of its path, well up in the heat's edge.
        let arrives = (0..340).map(|i| i as f32 * 0.1).find(|t| Eruption { t: *t, ..e }.plasma(Vec2::new(1.36, 0.0)) > 0.0).unwrap();
        let wide = Eruption { t: arrives, ..e }.cloud().unwrap().half_width * radius;
        let speed = wide / (BUILDS_FOR + arrives);
        eprintln!("{:.0} s of warning, {:.0} km to clear: {speed:.0} u/s", BUILDS_FOR + arrives, wide / 1000.0);
        assert!(speed < 900.0, "nobody gets clear at {speed:.0} u/s");
    }

    /// Run the real system: your ship in the heat loses plate on the near
    /// side, one out by the stations loses nothing, and nor does one with
    /// god mode on.
    fn burn(from_middle: f32, erupting: bool, god: bool) -> (Vec<f32>, f32) {
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<SolarWeather>()
            .insert_resource(crate::debug::DebugTuning { god_mode: god, ..default() })
            .init_resource::<crate::building::rooms::RoomMap>()
            .init_resource::<crate::resources::DeathCause>()
            .add_message::<HullBreached>()
            .add_message::<RoomDepressurized>()
            .add_message::<ShipDamaged>()
            .add_message::<ShowNotification>()
            .add_systems(Update, sun_hurts);
        let radius = 120_000.0;
        let class = super::super::components::StarSizeClass::Dwarf;
        let sun = app.world_mut().spawn((
            Transform::default(),
            CelestialBody { body_type: super::super::components::CelestialBodyType::Star, mass: 1.0, radius, name: "Sun".into() },
            Star { luminosity: 1.0, radiation_output: 1.0, size_class: class, flare_buildup: 0.0, flare_threshold: 0.8, is_dying: false, death_timer: 1.0 },
        )).id();
        app.world_mut().resource_mut::<SolarWeather>().star = Some(sun);
        // The sun lies to the ship's west.
        let ship = app.world_mut().spawn((Ship, Transform::from_xyz(from_middle, 0.0, 0.0), Velocity(Vec2::ZERO))).id();
        let plates: Vec<Entity> = (0..6)
            .map(|x| {
                let hull = HullSegment { grid_position: IVec2::new(x, 0), health: 100.0, max_health: 100.0, ..default() };
                app.world_mut().spawn((hull, GlobalTransform::default(), ChildOf(ship))).id()
            })
            .collect();
        if erupting {
            app.world_mut().resource_mut::<SolarWeather>().live = vec![Eruption { angle: 0.0, half_width: 0.25, strength: 1.0, t: 0.0 }];
        }
        for _ in 0..680 {
            let dt = std::time::Duration::from_millis(50);
            app.world_mut().resource_mut::<Time>().advance_by(dt);
            for e in &mut app.world_mut().resource_mut::<SolarWeather>().live {
                e.t += 0.05;
            }
            app.update();
        }
        let left = plates.iter().map(|e| app.world().get::<HullSegment>(*e).unwrap().health).collect();
        (left, app.world().get::<Velocity>(ship).unwrap().0.x)
    }

    #[test]
    fn a_ship_in_the_heat_burns_from_the_sunward_side() {
        let (left, _) = burn(130_000.0, false, false);
        assert!(left[0] < 40.0, "half a minute near the surface left {:.0} of 100", left[0]);
        assert!(left[5] == 100.0, "the far side burned: {left:?}");
        assert!(burn(heat_edge(120_000.0) + 1_000.0, false, false).0.iter().all(|h| *h == 100.0));
        assert!(burn(130_000.0, false, true).0.iter().all(|h| *h == 100.0), "god mode burned");
    }

    #[test]
    fn an_ejection_burns_a_ship_it_goes_over_and_shoves_it_out() {
        // Past the heat, inside an ejection's reach.
        let (left, pushed) = burn(120_000.0 * 1.38, true, false);
        assert!(left[0] < 95.0 && left[0] > 50.0, "{left:?}");
        assert!(pushed > 10.0, "pushed {pushed}");
        let (left, pushed) = burn(120_000.0 * 1.55, true, false);
        assert!(left.iter().all(|h| *h == 100.0) && pushed == 0.0, "it reached past its edge");
    }

    /// A save from before: whoever was at a station is still near one, and
    /// nobody comes back inside a sun.
    #[test]
    fn an_older_saves_ships_come_out_by_their_stations_and_never_in_a_sun() {
        let galaxy = super::super::galaxy::generate_galaxy_map(42);
        for def in &galaxy.systems {
            let r = star_radius(def);
            for i in 0..12 {
                for out in [45_000.0, 180_000.0, 400_000.0] {
                    let at = moved_out(def, def.local_center + Vec2::from_angle(i as f32 * 0.52) * out);
                    assert!(at.distance(def.local_center) >= wave_edge(r), "{}: inside its sun's reach", def.name);
                }
            }
        }
    }
}
