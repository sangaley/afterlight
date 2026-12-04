//! What drifts between the stars: rogue planets thrown out of their
//! systems, dim stars with nothing round them, and asteroid drifts.
//!
//! They are in no system and on no chart. Too faint for the radar's scan
//! (celestial::radar) and too small for the galaxy map's view of the whole
//! galaxy, they are found by being near them: a blind jump that comes out
//! close to one puts it there, somewhere around you, and flying within
//! `SPOT_RANGE` of it spots it. A spotted one is on the map from then on
//! when you look closer than the whole galaxy, and is kept in a save.
//!
//! Where each one is comes from the galaxy's seed alone, the same every
//! time, so nothing about them is saved but which ones you have spotted.

use bevy::prelude::*;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};

use super::components::StarSystemMember;
use super::resources::{GalaxyMap, SystemStreamingManager};

/// The `StarSystemMember` id open space's bodies carry: no system's.
pub const OPEN_SPACE: u32 = u32::MAX - 7;

/// How many of each there are in a galaxy.
const ROGUE_PLANETS: usize = 55;
const LONE_STARS: usize = 14;
const DRIFTS: usize = 40;
/// Galaxy units a drifter keeps from every system: it is between them.
const CLEAR_OF_SYSTEMS: f32 = 450_000.0;
/// Galaxy units a drifter keeps from another drifter.
const CLEAR_OF_EACH_OTHER: f32 = 160_000.0;
/// A blind jump this near a drifter (galaxy units) comes out near it.
pub const NEAR: f32 = 320_000.0;
/// Local units a galaxy unit of difference puts between it and where you
/// come out: up to about 80 km off.
const LOCAL_PER_GALAXY: f32 = 0.25;
/// Local units you come within to spot one.
pub const SPOT_RANGE: f32 = 30_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DrifterKind {
    RoguePlanet,
    LoneStar,
    Drift,
}

impl DrifterKind {
    pub fn words(self) -> &'static str {
        match self {
            DrifterKind::RoguePlanet => "Rogue planet",
            DrifterKind::LoneStar => "Lone star",
            DrifterKind::Drift => "Asteroid drift",
        }
    }
}

/// One thing between the stars.
#[derive(Clone, Debug, PartialEq)]
pub struct Drifter {
    pub id: u32,
    pub kind: DrifterKind,
    pub galaxy: Vec2,
    pub seed: u64,
}

impl Drifter {
    /// What it is called once spotted: its kind and a catalogue number.
    pub fn name(&self) -> String {
        let tag = match self.kind {
            DrifterKind::RoguePlanet => "RW",
            DrifterKind::LoneStar => "DS",
            DrifterKind::Drift => "AD",
        };
        format!("{} {tag}-{}", self.kind.words(), 100 + self.id * 7 % 900)
    }
}

/// Every drifter of the galaxy with this map, from its seed. Out of reach of
/// every system, and of each other; inside the galaxy's disc.
pub fn drifters_of(map: &GalaxyMap) -> Vec<Drifter> {
    let mut rng = StdRng::seed_from_u64(map.galaxy_seed ^ 0x0D21_F7E5_0A11_CE5D);
    let mut out: Vec<Drifter> = Vec::new();
    let kinds = std::iter::repeat_n(DrifterKind::RoguePlanet, ROGUE_PLANETS)
        .chain(std::iter::repeat_n(DrifterKind::LoneStar, LONE_STARS))
        .chain(std::iter::repeat_n(DrifterKind::Drift, DRIFTS));
    for kind in kinds {
        for _ in 0..60 {
            let angle = rng.gen_range(0.0..std::f32::consts::TAU);
            let r = super::galaxy::GALAXY_RADIUS * 0.95 * rng.gen_range(0.0f32..1.0).sqrt();
            let at = Vec2::from_angle(angle) * r;
            let clear = map.systems.iter().all(|s| s.galaxy_pos.distance(at) >= CLEAR_OF_SYSTEMS)
                && out.iter().all(|d| d.galaxy.distance(at) >= CLEAR_OF_EACH_OTHER);
            if clear {
                out.push(Drifter { id: out.len() as u32, kind, galaxy: at, seed: rng.gen() });
                break;
            }
        }
    }
    out
}

/// The galaxy's drifters, which are out where you are now, and which you
/// have spotted.
#[derive(Resource, Default)]
pub struct OpenSpace {
    pub list: Vec<Drifter>,
    /// The galaxy the list is of.
    seed: Option<u64>,
    /// The blind point whose drifters are put out now.
    here: Option<Vec2>,
    /// Ids spotted (saved).
    pub found: std::collections::HashSet<u32>,
}

impl OpenSpace {
    /// The spotted ones, for the map.
    pub fn spotted(&self) -> impl Iterator<Item = &Drifter> {
        self.list.iter().filter(|d| self.found.contains(&d.id))
    }
}

/// What a save had spotted, for `place_drifters` to take back.
#[derive(Resource)]
pub struct SpottedOnLoad(pub Vec<u32>);

/// A body put out in open space, until it is spotted.
#[derive(Component)]
pub struct Drifting {
    pub id: u32,
}

/// Where a drifter comes out, from where you came out of a blind jump at
/// `point` (galaxy) into `arrival` (local): off on its bearing from you,
/// scaled down, never on top of you.
pub fn local_spot(drifter: Vec2, point: Vec2, arrival: Vec2, keep: f32) -> Vec2 {
    let off = (drifter - point) * LOCAL_PER_GALAXY;
    let dir = off.try_normalize().unwrap_or_else(|| Vec2::from_angle((drifter.x * 0.001).sin() * 6.0));
    arrival + dir * off.length().max(keep)
}

/// Put out the drifters near where a blind jump came out, and take them in
/// again on leaving for a system (or another blind point).
pub fn place_drifters(
    mut commands: Commands,
    mut space: ResMut<OpenSpace>,
    map: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    members: Query<(Entity, &StarSystemMember)>,
    drifting: Query<(), With<Drifting>>,
    loaded: Option<Res<SpottedOnLoad>>,
    asset_server: Res<AssetServer>,
    textures: Res<crate::vfx::procedural_textures::CelestialTextures>,
) {
    if map.systems.is_empty() {
        return;
    }
    if space.seed != Some(map.galaxy_seed) {
        space.list = drifters_of(&map);
        space.seed = Some(map.galaxy_seed);
        space.here = None;
        // Another galaxy: nothing of it spotted yet (a load says otherwise).
        space.found.clear();
    }
    if let Some(loaded) = loaded {
        space.found = loaded.0.iter().copied().collect();
        commands.remove_resource::<SpottedOnLoad>();
    }
    let want = streaming.loaded_system.is_none().then_some(streaming.current_galaxy_pos);
    // Put out already -- unless a new game or a load has cleared them away.
    let out_here = |p: Vec2| space.list.iter().any(|d| d.galaxy.distance(p) <= NEAR);
    if want == space.here && (want.is_none_or(|p| !out_here(p)) || !drifting.is_empty()) {
        return;
    }
    // Leaving: what was out goes.
    for (e, m) in members.iter() {
        if m.system_id == OPEN_SPACE {
            commands.entity(e).try_despawn();
        }
    }
    space.here = want;
    let Some(point) = want else { return };
    let arrival = super::galaxy::blind_point_local_center(point);
    let near: Vec<Drifter> = space.list.iter().filter(|d| d.galaxy.distance(point) <= NEAR).cloned().collect();
    for d in near {
        let mut rng = StdRng::seed_from_u64(d.seed);
        let name = d.name();
        let at = match d.kind {
            DrifterKind::RoguePlanet => {
                let (e, radius) = super::spawning::spawn_lone_planet(&mut commands, &asset_server, &mut rng, name, OPEN_SPACE);
                let at = local_spot(d.galaxy, point, arrival, (radius + 25_000.0).max(SPOT_RANGE + 15_000.0));
                commands.entity(e).insert((Transform::from_xyz(at.x, at.y, -0.9), Drifting { id: d.id }));
                at
            }
            DrifterKind::LoneStar => {
                let (e, radius) = super::spawning::spawn_lone_star(&mut commands, &textures, &mut rng, name, OPEN_SPACE);
                let at = local_spot(d.galaxy, point, arrival, (radius * 4.0).max(SPOT_RANGE + 15_000.0));
                commands.entity(e).insert((Transform::from_xyz(at.x, at.y, -1.0), Drifting { id: d.id }));
                at
            }
            DrifterKind::Drift => {
                // Out of spotting range: you go to it to find it.
                let at = local_spot(d.galaxy, point, arrival, SPOT_RANGE + 15_000.0);
                let count = rng.gen_range(18..34);
                super::spawning::spawn_asteroid_field(&mut commands, &asset_server, at, count, 22_000.0, Some((arrival, 4_000.0)), OPEN_SPACE, &mut rng, 1.0);
                // Something to spot it by: the middle of the drift.
                commands.spawn((Transform::from_xyz(at.x, at.y, 0.0), StarSystemMember { system_id: OPEN_SPACE }, Drifting { id: d.id }));
                at
            }
        };
        info!("OPEN SPACE: {} out here, {:.0} km off", d.name(), at.distance(arrival) / 1000.0);
    }
}

/// Spot what you come near.
pub fn spot_drifters(
    mut space: ResMut<OpenSpace>,
    drifting: Query<(&Transform, &Drifting)>,
    player: Query<&Transform, With<crate::components::Ship>>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
) {
    let Ok(you) = player.single() else { return };
    let you = you.translation.truncate();
    for (tf, d) in drifting.iter() {
        if space.found.contains(&d.id) || tf.translation.truncate().distance(you) > SPOT_RANGE {
            continue;
        }
        space.found.insert(d.id);
        let Some(drifter) = space.list.iter().find(|x| x.id == d.id) else { continue };
        info!("OPEN SPACE: spotted {}", drifter.name());
        let what = match drifter.kind {
            DrifterKind::RoguePlanet => "a rogue planet, thrown out of its system long ago",
            DrifterKind::LoneStar => "a dim star with nothing round it",
            DrifterKind::Drift => "an asteroid drift, ore nobody has charted",
        };
        notes.write(crate::events::ShowNotification {
            message: format!("Spotted {what}: {}", drifter.name()),
            notification_type: crate::events::NotificationType::Info,
            duration: 5.0,
        });
    }
}

#[cfg(test)]
mod open_space_tests {
    use super::*;

    #[test]
    fn drifters_are_between_the_stars_and_the_same_every_time() {
        for seed in [1u64, 42, 99] {
            let map = super::super::galaxy::generate_galaxy_map(seed);
            let list = drifters_of(&map);
            assert_eq!(list, drifters_of(&map), "seed {seed}: not the same twice");
            let count = |k: DrifterKind| list.iter().filter(|d| d.kind == k).count();
            assert!(count(DrifterKind::RoguePlanet) >= 40, "seed {seed}: {} rogue planets", count(DrifterKind::RoguePlanet));
            assert!(count(DrifterKind::LoneStar) >= 8);
            assert!(count(DrifterKind::Drift) >= 25);
            for d in &list {
                assert!(map.systems.iter().all(|s| s.galaxy_pos.distance(d.galaxy) >= CLEAR_OF_SYSTEMS), "seed {seed}: {} in a system", d.name());
                assert!(d.galaxy.length() <= super::super::galaxy::GALAXY_RADIUS);
            }
            // A blind jump into the dark finds something near often enough
            // to be worth trying.
            let mut rng = StdRng::seed_from_u64(seed);
            let tries = 400;
            let found = (0..tries)
                .filter(|_| {
                    let p = Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)) * super::super::galaxy::GALAXY_RADIUS * rng.gen_range(0.0f32..1.0).sqrt();
                    map.systems.iter().all(|s| s.galaxy_pos.distance(p) > 150_000.0) && list.iter().any(|d| d.galaxy.distance(p) <= NEAR)
                })
                .count();
            assert!(found * 100 / tries >= 15, "seed {seed}: only {found} of {tries} blind jumps come out near something");
        }
    }

    #[test]
    fn a_drifter_never_comes_out_on_top_of_you() {
        let arrival = Vec2::new(-200_000.0, -300_000.0);
        let point = Vec2::new(1_000_000.0, 500_000.0);
        for off in [Vec2::ZERO, Vec2::new(1_000.0, 0.0), Vec2::new(300_000.0, -100_000.0)] {
            let at = local_spot(point + off, point, arrival, 60_000.0);
            assert!(at.distance(arrival) >= 60_000.0 - 1.0, "{off}: {}", at.distance(arrival));
            assert!(at.distance(arrival) <= NEAR * LOCAL_PER_GALAXY + 60_000.0);
        }
    }
}
