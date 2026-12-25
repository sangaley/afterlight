//! Nebulas: clouds inside a system that you can fly into, each kind doing
//! something to whoever is in it.
//!
//! - A **dust cloud** hides you. Enemies lose you in it unless they are close,
//!   and you can't see what's in there on your scope either. Its dust drags
//!   on fast ships.
//! - An **ion storm** scrambles radar and missile seekers, bleeds shields and
//!   throws lightning at hulls.
//! - A **gas cloud** is fuel: a ship on the move scoops some up, enough to
//!   limp home on, never a full tank.
//!
//! Where a system's clouds lie comes from its seed and nothing else, so they
//! are the same on every visit without being saved. The shader that draws one
//! (assets/shaders/nebula.wgsl) and the rules here use the same lobes.

use bevy::prelude::*;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::resources::{GalaxyMap, StarSystemDef, SystemStreamingManager};
use crate::ai_ship::components::{AiShip, AiShipState};
use crate::combat::shields::ShipShield;
use crate::components::{HullSegment, Ship, Velocity};
use crate::events::{DamageSource, NotificationType, ShipDamaged, ShowNotification};
use crate::vfx::fire_light::{Flares, lightning};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum CloudKind {
    Dust = 0,
    Ion = 1,
    Gas = 2,
}

impl CloudKind {
    pub fn name(self) -> &'static str {
        match self {
            CloudKind::Dust => "Dust cloud",
            CloudKind::Ion => "Ion storm",
            CloudKind::Gas => "Gas cloud",
        }
    }

    /// What it does to you, in one line.
    pub fn does(self) -> &'static str {
        match self {
            CloudKind::Dust => "hides ships, slows fast ones",
            CloudKind::Ion => "jams radar and missiles, drains shields, lightning",
            CloudKind::Gas => "engines scoop fuel on the move",
        }
    }
}

/// Lobes in a cloud (the shader has room for exactly these).
pub const LOBES: usize = 7;

/// One cloud.
#[derive(Clone, Debug, PartialEq, Component)]
pub struct Cloud {
    pub kind: CloudKind,
    pub center: Vec2,
    /// Nothing of it is further out than this.
    pub reach: f32,
    /// Each lobe: from the middle, and its radius.
    pub lobes: [(Vec2, f32); LOBES],
    pub seed: f32,
}

impl Cloud {
    /// How deep in it `at` is: 0 outside, toward 1 in the thick of it.
    pub fn density(&self, at: Vec2) -> f32 {
        let p = at - self.center;
        if p.length_squared() > self.reach * self.reach {
            return 0.0;
        }
        let open: f32 = self
            .lobes
            .iter()
            .map(|(c, r)| {
                let d = (1.0 - p.distance(*c) / r).clamp(0.0, 1.0);
                1.0 - d * d * (3.0 - 2.0 * d)
            })
            .product();
        1.0 - open
    }
}

/// Thin edges don't count as being in one.
const IN_IT: f32 = 0.22;
/// How near something in dust has to be to be seen.
pub const SEEN_IN_DUST: f32 = 9_000.0;

/// The clouds of the system you're in.
#[derive(Resource, Default)]
pub struct Clouds {
    /// Which system they are of: its number and its seed, since another
    /// galaxy has a system of the same number.
    of: Option<(u32, u64)>,
    pub here: Vec<Cloud>,
}

impl Clouds {
    /// The cloud `at` is in, and how deep.
    pub fn at(&self, at: Vec2) -> Option<(&Cloud, f32)> {
        self.here.iter().map(|c| (c, c.density(at))).filter(|(_, d)| *d > IN_IT).max_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn dusty(&self, at: Vec2) -> bool {
        self.here.iter().any(|c| c.kind == CloudKind::Dust && c.density(at) > IN_IT)
    }

    /// Can someone at `from` make out a ship at `to`? Not through dust,
    /// whichever of them is in it, unless they are close.
    pub fn sees(&self, from: Vec2, to: Vec2) -> bool {
        from.distance_squared(to) < SEEN_IN_DUST * SEEN_IN_DUST || !(self.dusty(to) || self.dusty(from))
    }

    pub fn hides(&self, at: Vec2) -> bool {
        self.dusty(at)
    }

    pub fn jams(&self, at: Vec2) -> bool {
        self.here.iter().any(|c| c.kind == CloudKind::Ion && c.density(at) > IN_IT)
    }
}

/// Room kept between a cloud and a station's docks.
const CLEAR_OF_STATIONS: f32 = 12_000.0;

/// The clouds of a system, from its seed. Its own stream of numbers: nothing
/// else in the system moves when this changes.
pub fn clouds_of(def: &StarSystemDef) -> Vec<Cloud> {
    let mut rng = StdRng::seed_from_u64(def.seed ^ 0x6e65_6275_6c61);
    let sites = crate::world::home_base::station_sites(def);
    let count = if def.id == 0 { 3 } else { [1, 2, 2, 3, 3, 4][rng.gen_range(0..6)] };
    let mut clouds: Vec<Cloud> = Vec::new();
    for i in 0..count {
        // Haven has one of each, to learn on.
        let kind = match if def.id == 0 { i } else { rng.gen_range(0..3) } {
            0 => CloudKind::Dust,
            1 => CloudKind::Ion,
            _ => CloudKind::Gas,
        };
        for _ in 0..40 {
            let size = rng.gen_range(26_000.0f32..58_000.0);
            // Near a station half the time, where you'll come across it.
            let center = if !sites.is_empty() && rng.gen_bool(0.5) {
                let site = &sites[rng.gen_range(0..sites.len())];
                let off = crate::world::home_base::station_extent(site.index) + size * 1.6 + rng.gen_range(15_000.0..70_000.0);
                site.pos + Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)) * off
            } else {
                def.local_center + Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)) * super::sun::past_the_sun(def, rng.gen_range(80_000.0..420_000.0))
            };
            // Strung out one way, so it isn't a ball.
            let along = Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::PI));
            let lobes: [(Vec2, f32); LOBES] = std::array::from_fn(|k| {
                let t = (k as f32 / (LOBES - 1) as f32 - 0.5) * 2.0;
                let off = along * t * size * 0.95 + along.perp() * rng.gen_range(-0.42..0.42) * size;
                (off, size * (0.78 - 0.30 * t.abs()) * rng.gen_range(0.8..1.15))
            });
            let reach = lobes.iter().map(|(c, r)| c.length() + r).fold(0.0, f32::max);
            let clear = sites.iter().all(|s| s.pos.distance(center) > crate::world::home_base::station_extent(s.index) + reach + CLEAR_OF_STATIONS)
                && center.distance(def.local_center) > super::sun::past_the_sun(def, reach)
                && clouds.iter().all(|c| c.center.distance(center) > c.reach + reach);
            if clear {
                clouds.push(Cloud { kind, center, reach, lobes, seed: rng.gen() });
                break;
            }
        }
    }
    clouds
}

/// Keep `Clouds`, and the ones drawn (vfx::clouds), to the system you're in.
pub fn follow_system(
    mut commands: Commands,
    streaming: Res<SystemStreamingManager>,
    galaxy: Res<GalaxyMap>,
    mut clouds: ResMut<Clouds>,
    drawn: Query<Entity, With<Cloud>>,
) {
    let def = streaming.loaded_system.and_then(|id| galaxy.systems.iter().find(|s| s.id == id));
    let of = def.map(|d| (d.id, d.seed));
    if clouds.of == of {
        return;
    }
    clouds.of = of;
    for e in &drawn {
        commands.entity(e).try_despawn();
    }
    clouds.here = def.filter(|def| !crate::narrative::front::is_taken(def)).map(clouds_of).unwrap_or_default();
    for c in &clouds.here {
        commands.spawn((c.clone(), Transform::from_translation(c.center.extend(0.0)), Visibility::default()));
    }
}

/// How hard dust drags, a second, per unit of depth, on speed over DUST_PACE.
const DUST_DRAG: f32 = 0.55;
/// Below this speed dust doesn't slow you.
const DUST_PACE: f32 = 150.0;
/// Share of a full shield an ion storm bleeds a second.
const SHIELD_BLEED: f32 = 0.05;
/// Fuel a second scooped at full depth and pace, and the share of the tank it
/// stops at.
const SCOOP: f32 = 1.4;
pub const SCOOP_TO: f32 = 0.4;
/// Seconds between strikes at ships in a storm.
const STRIKES: (f32, f32) = (2.5, 6.0);
/// Share of its full health a struck plate loses, and its neighbours half.
const STRIKE_BITE: f32 = 0.45;

/// What the clouds do to whoever is in them.
#[allow(clippy::too_many_arguments)]
pub fn cloud_effects(
    time: Res<Time>,
    clouds: Res<Clouds>,
    mut ships: Query<(Entity, &Transform, &mut Velocity, Option<&mut ShipShield>, Has<Ship>, Option<&AiShipState>), Or<(With<Ship>, With<AiShip>)>>,
    mut hulls: Query<(&mut HullSegment, &GlobalTransform, &ChildOf)>,
    mut fuel: ResMut<crate::resources::FuelState>,
    debug: Res<crate::debug::DebugTuning>,
    mut notices: MessageWriter<ShowNotification>,
    mut struck: MessageWriter<ShipDamaged>,
    mut commands: Commands,
    mut was_in: Local<Option<CloudKind>>,
    mut next_strike: Local<f32>,
) {
    let dt = time.delta_secs();
    *next_strike -= dt;
    let mut in_storm: Vec<(Entity, bool)> = Vec::new();
    for (ship, tf, mut velocity, shield, yours, state) in &mut ships {
        if state.is_some_and(|s| s.is_destroyed) {
            continue;
        }
        let inside = clouds.at(tf.translation.truncate());
        if yours {
            let kind = inside.map(|(c, _)| c.kind);
            if kind != *was_in {
                if let Some(k) = kind {
                    notices.write(ShowNotification {
                        message: format!("{}: {}", k.name(), k.does()),
                        notification_type: if k == CloudKind::Ion { NotificationType::Warning } else { NotificationType::Info },
                        duration: 5.0,
                    });
                }
                *was_in = kind;
            }
        }
        let Some((cloud, depth)) = inside else { continue };
        match cloud.kind {
            CloudKind::Dust => {
                let speed = velocity.0.length();
                if speed > DUST_PACE {
                    let slower = DUST_PACE + (speed - DUST_PACE) * (-DUST_DRAG * depth * dt).exp();
                    velocity.0 *= slower / speed;
                }
            }
            CloudKind::Ion => {
                if let Some(mut shield) = shield.filter(|s| s.current > 0.0) {
                    shield.current = (shield.current - shield.max * SHIELD_BLEED * depth * dt).max(0.0);
                }
                in_storm.push((ship, yours));
            }
            CloudKind::Gas => {
                if yours && fuel.current_fuel < fuel.max_fuel * SCOOP_TO {
                    let pace = (velocity.0.length() / 200.0).min(1.0);
                    fuel.current_fuel = (fuel.current_fuel + SCOOP * depth * pace * dt).min(fuel.max_fuel * SCOOP_TO);
                }
            }
        }
    }
    if in_storm.is_empty() || *next_strike > 0.0 {
        return;
    }
    let mut rng = rand::thread_rng();
    *next_strike = rng.gen_range(STRIKES.0..STRIKES.1);
    let (ship, yours) = in_storm[rng.gen_range(0..in_storm.len())];
    let plates: Vec<Vec2> = hulls.iter().filter(|(h, _, p)| p.parent() == ship && h.health > 0.0).map(|(_, gt, _)| gt.translation().truncate()).collect();
    if plates.is_empty() {
        return;
    }
    let at = plates[rng.gen_range(0..plates.len())];
    let from = at + Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)) * rng.gen_range(2_500.0..5_000.0);
    commands.queue(Flares(lightning(from, at, &mut rng)));
    if yours && debug.god_mode {
        return;
    }
    let mut lost = 0.0;
    for (mut hull, gt, parent) in &mut hulls {
        let d = gt.translation().truncate().distance(at);
        if parent.parent() != ship || d > 100.0 || hull.health <= 0.0 {
            continue;
        }
        let takes = hull.max_health * STRIKE_BITE * if d < 10.0 { 1.0 } else { 0.5 };
        // It scorches; it never holes a sound hull on its own.
        let left = (hull.health - takes).max(hull.max_health * 0.05).min(hull.health);
        lost += hull.health - left;
        hull.health = left;
    }
    if yours && lost > 0.0 {
        struck.write(ShipDamaged { source: DamageSource::Lightning, amount: lost, position: Some(at), direction: Some((from - at).normalize_or_zero()), applied: true });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haven_has_one_of_each_and_every_system_some() {
        let galaxy = super::super::galaxy::generate_galaxy_map(42);
        let kinds: std::collections::HashSet<CloudKind> = clouds_of(&galaxy.systems[0]).iter().map(|c| c.kind).collect();
        assert_eq!(kinds.len(), 3, "{kinds:?}");
        let with = galaxy.systems.iter().filter(|s| !clouds_of(s).is_empty()).count();
        assert!(with * 10 >= galaxy.systems.len() * 9, "{with} of {}", galaxy.systems.len());
        // The same every time.
        assert_eq!(clouds_of(&galaxy.systems[3]), clouds_of(&galaxy.systems[3]));
    }

    #[test]
    fn no_cloud_is_over_a_station_or_in_a_sun() {
        for seed in [42, 7] {
            let galaxy = super::super::galaxy::generate_galaxy_map(seed);
            for def in &galaxy.systems {
                let sites = crate::world::home_base::station_sites(def);
                for c in clouds_of(def) {
                    assert!(c.center.distance(def.local_center) - c.reach >= super::super::sun::wave_edge(super::super::sun::star_radius(def)) - 1.0, "{}: in its sun", def.name);
                    for s in &sites {
                        for i in 0..24 {
                            let at = s.pos + Vec2::from_angle(i as f32 * 0.262) * crate::world::home_base::station_extent(s.index);
                            assert_eq!(c.density(at), 0.0, "{}: over {}", def.name, s.name);
                        }
                    }
                }
            }
        }
    }

    fn one(kind: CloudKind) -> Cloud {
        Cloud { kind, center: Vec2::ZERO, reach: 30_000.0, lobes: [(Vec2::ZERO, 30_000.0); LOBES], seed: 0.0 }
    }

    #[test]
    fn dust_hides_ships_until_they_are_close() {
        let clouds = Clouds { of: Some((0, 0)), here: vec![one(CloudKind::Dust)] };
        let out = Vec2::new(60_000.0, 0.0);
        assert!(!clouds.sees(out, Vec2::ZERO), "seen in the middle of it from outside");
        assert!(!clouds.sees(Vec2::ZERO, out), "it blinds both ways");
        assert!(clouds.sees(Vec2::new(5_000.0, 0.0), Vec2::ZERO), "hidden at arm's length");
        assert!(clouds.sees(out, out + Vec2::X * 30_000.0), "hidden in clear space");
        let ion = Clouds { of: Some((0, 0)), here: vec![one(CloudKind::Ion)] };
        assert!(ion.sees(out, Vec2::ZERO) && ion.jams(Vec2::ZERO) && !ion.jams(out));
    }

    /// The real system, a minute in the middle of `kind` at `speed`.
    fn minute_in(kind: CloudKind, speed: f32, god: bool) -> (f32, f32, f32) {
        let mut app = App::new();
        app.init_resource::<Time>()
            .insert_resource(Clouds { of: Some((0, 0)), here: vec![one(kind)] })
            .insert_resource(crate::debug::DebugTuning { god_mode: god, ..default() })
            .insert_resource(crate::resources::FuelState { current_fuel: 100.0, max_fuel: 1_000.0, ..default() })
            .add_message::<ShowNotification>()
            .add_message::<ShipDamaged>()
            .add_systems(Update, cloud_effects);
        let ship = app.world_mut().spawn((Ship, Transform::default(), Velocity(Vec2::X * speed))).id();
        for x in 0..12 {
            let hull = HullSegment { grid_position: IVec2::new(x, 0), health: 100.0, max_health: 100.0, ..default() };
            app.world_mut().spawn((hull, GlobalTransform::from_xyz(x as f32 * 66.0, 0.0, 0.0), ChildOf(ship)));
        }
        for _ in 0..1_200 {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(50));
            app.update();
        }
        let health = app.world_mut().query::<&HullSegment>().iter(app.world()).map(|h| h.health).sum();
        (app.world().get::<Velocity>(ship).unwrap().0.length(), app.world().resource::<crate::resources::FuelState>().current_fuel, health)
    }

    #[test]
    fn each_kind_does_its_own_thing_and_no_other() {
        let (speed, fuel, hull) = minute_in(CloudKind::Dust, 900.0, false);
        assert!(speed < 200.0 && speed >= DUST_PACE - 1.0, "dust left it at {speed}");
        assert_eq!((fuel, hull), (100.0, 1_200.0));
        let (speed, fuel, hull) = minute_in(CloudKind::Gas, 300.0, false);
        assert!(fuel > 150.0 && fuel <= 400.0, "scooped to {fuel}");
        assert_eq!((speed, hull), (300.0, 1_200.0));
        let (_, fuel, hull) = minute_in(CloudKind::Ion, 300.0, false);
        assert!(hull < 1_100.0 && hull > 60.0, "lightning left {hull}");
        assert_eq!(fuel, 100.0);
        assert_eq!(minute_in(CloudKind::Ion, 300.0, true).2, 1_200.0, "god mode was struck");
        // Sitting still in gas scoops nothing.
        assert_eq!(minute_in(CloudKind::Gas, 0.0, false).1, 100.0);
    }
}
