//! The sun: how much room it needs, the heat close in, and its eruptions.
//!
//! Three rings round every star, all counted from its own radius so a
//! supergiant keeps a supergiant's distance:
//!
//! - inside `heat_edge` the hull burns, plate by plate, on the side facing it;
//! - every so often it throws an eruption: a glowing patch on its edge for a
//!   few seconds, then three crests running outward across a wedge of space as
//!   far as `wave_edge`, weaker the further they get;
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
/// How far past it an eruption gets.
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

// -------------------------------------------------------------- eruptions

/// Seconds an eruption glows on the star's edge before it lets go.
pub const BUILDS_FOR: f32 = 9.0;
/// Seconds its first crest takes to reach `wave_edge`.
pub const RUNS_FOR: f32 = 30.0;
/// Crests in one eruption, and how far each runs behind the last, in radii.
pub const CRESTS: usize = 3;
pub const CREST_GAP: f32 = 0.07;
/// Seconds between eruptions, least and most.
const EVERY: (f32, f32) = (22.0, 55.0);
/// At most this many at once (the shader has room for no more).
pub const MOST_AT_ONCE: usize = 4;

/// One eruption.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eruption {
    /// Bearing from the star's middle, radians.
    pub angle: f32,
    /// Half its width, radians.
    pub half_width: f32,
    /// 0..1.
    pub strength: f32,
    /// Seconds since it let go; below zero it is still building.
    pub t: f32,
}

impl Eruption {
    /// -1..0 while it builds, 0..1 as it runs, more as the last crests go.
    pub fn progress(&self) -> f32 {
        if self.t < 0.0 { self.t / BUILDS_FOR } else { self.t / RUNS_FOR }
    }

    /// How far off its middle `bearing` is, as a share of its half width.
    pub fn across(&self, bearing: f32) -> f32 {
        let d = (bearing - self.angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        d.abs() / self.half_width
    }

    /// How far past the surface crest `k` is on `bearing`, in star radii; None
    /// before it leaves, once it has died out, or off to the side of it.
    /// (assets/shaders/sun.wgsl draws them by the same sum.)
    pub fn crest(&self, bearing: f32, k: usize) -> Option<f32> {
        let off = self.across(bearing);
        if self.t <= 0.0 || off >= 1.0 {
            return None;
        }
        let at = WAVE_REACH * self.progress() * (1.0 - 0.12 * off * off) - k as f32 * CREST_GAP;
        (at > 0.0 && at < WAVE_REACH).then_some(at)
    }

    /// How hard a crest hits at `alt` radii past the surface: nothing at the
    /// end of its reach.
    pub fn force(&self, alt: f32, k: usize) -> f32 {
        self.strength * (1.0 - alt / WAVE_REACH).clamp(0.0, 1.0) * [1.0, 0.6, 0.35][k.min(2)]
    }

    fn over(&self) -> bool {
        self.progress() > 1.0 + (CRESTS - 1) as f32 * CREST_GAP / WAVE_REACH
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
    /// A crest going over you: 1 as it hits, fading.
    pub flash: f32,
}

/// AFTERLIGHT_ERUPT=1: eruptions one after another, at you (checks, filming).
fn erupt_now() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var("AFTERLIGHT_ERUPT").ok().as_deref() == Some("1"))
}

/// Raise eruptions off the star here, and run the ones there are.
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
    let half_width = rng.gen_range(0.32..0.7);
    // Near enough to see it, half of them come off the side you're on.
    let near = you.filter(|v| v.length() < body.radius * 3.0);
    let angle = match near {
        Some(v) if erupt_now() => v.to_angle(),
        Some(v) if rng.gen_bool(0.5) => v.to_angle() + rng.gen_range(-1.2..1.2) * half_width,
        _ => rng.gen_range(-std::f32::consts::PI..std::f32::consts::PI),
    };
    let e = Eruption { angle, half_width, strength: rng.gen_range(0.7..1.0), t: -BUILDS_FOR };
    if let Some(v) = you {
        if v.length() < wave_edge(body.radius) && e.across(v.to_angle()) < 1.1 {
            notices.write(ShowNotification {
                message: "Solar eruption building right below you. Get away from the sun.".into(),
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
/// Share of it a first crest takes at the surface.
const WAVE_BITE: f32 = 0.40;
/// How hard one pushes a ship outward, u/s.
const WAVE_PUSH: f32 = 160.0;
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
    wave: bool,
}

/// Burn ships in the heat, and hit the ones a crest goes over. Every ship,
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
    // (heat tick, seconds to the next warning)
    mut clock: Local<(f32, f32)>,
) {
    let dt = time.delta_secs();
    weather.flash = (weather.flash - dt * 0.8).max(0.0);
    weather.heat = 0.0;
    clock.1 -= dt;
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
            let mut wave = 0.0f32;
            if weather.star == Some(sun) {
                let alt = dist / body.radius - 1.0;
                for e in &weather.live {
                    let before = Eruption { t: e.t - dt, ..*e };
                    for k in 0..CRESTS {
                        let was = before.crest(up.to_angle(), k).unwrap_or(0.0);
                        if e.crest(up.to_angle(), k).is_some_and(|now| was < alt && now >= alt) {
                            wave = wave.max(e.force(alt, k));
                        }
                    }
                }
            }
            if wave > 0.0 {
                bite += wave * WAVE_BITE;
                velocity.0 += up * WAVE_PUSH * wave;
            }
            if yours {
                weather.heat = heat;
                weather.flash = weather.flash.max(wave);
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
                doses.push(Dose { ship, yours, bite, sun: -up, sun_local: turned.truncate().normalize_or(Vec2::X), wave: wave > 0.0 });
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
            if dose.wave {
                out.2.write(ShipDamaged { source: DamageSource::Sun, amount: lost, position: hot.first().copied(), direction: Some(dose.sun), applied: true });
                out.3.write(ShowNotification {
                    message: "Solar eruption: the wave is breaking over the hull!".into(),
                    notification_type: NotificationType::Danger,
                    duration: 3.0,
                });
            }
        }
        commands.queue(crate::vfx::fire_light::Flares(crate::vfx::fire_light::scorching(&hot, -dose.sun, dose.wave, &mut rng)));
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

    #[test]
    fn an_eruptions_crests_go_out_in_turn_and_die_at_their_reach() {
        let mut e = Eruption { angle: 3.0, half_width: 0.5, strength: 1.0, t: -1.0 };
        assert_eq!(e.crest(3.0, 0), None, "it left before it let go");
        e.t = RUNS_FOR * 0.5;
        let at: Vec<f32> = (0..CRESTS).map(|k| e.crest(3.0, k).unwrap()).collect();
        assert!(at[0] > at[1] && at[1] > at[2], "{at:?}");
        // Off to the side, nothing; across the wrap of the circle, still there.
        assert_eq!(e.crest(3.0 + 0.6, 0), None);
        assert!(e.crest(3.0 + 0.3 - std::f32::consts::TAU, 0).is_some());
        assert!(e.force(0.05, 0) > e.force(0.3, 0));
        assert_eq!(e.force(WAVE_REACH, 0), 0.0);
        e.t = RUNS_FOR * 1.01;
        assert_eq!(e.crest(3.0, 0), None);
        assert!(!e.over(), "its last crests are still running");
        e.t = RUNS_FOR * 1.4;
        assert!(e.over());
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
            app.world_mut().resource_mut::<SolarWeather>().live = vec![Eruption { angle: 0.0, half_width: 0.5, strength: 1.0, t: 0.0 }];
        }
        for _ in 0..600 {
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
    fn a_wave_hits_a_ship_it_passes_and_throws_it_out() {
        // Past the heat, inside the waves' reach.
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
