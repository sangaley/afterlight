//! Battle wreck sites: what the fleets' war leaves in the system you are in.
//!
//! Off screen a battle is arithmetic and a lost hull is a record marked
//! dead. In the system you are in, those losses now leave a site: come
//! within range of it and the hulls are there, dead in space, to salvage.
//! A site holds at most `MOST_HULLS` and is gone after `SITE_LIFE` seconds
//! if nobody comes.

use bevy::prelude::*;
use rand::Rng;

use super::components::{AiShipState, AiShipType, AiShipWreck};
use super::fleet::Loss;
use crate::celestial::components::StarSystemMember;
use crate::components::{Module, PoiType, PointOfInterest, Ship, Velocity, Wreck};

/// Losses this near a site's middle are the same fight.
const SITE_JOIN: f32 = 10_000.0;
/// Most hulls one site keeps.
pub const MOST_HULLS: usize = 12;
/// Seconds a site waits for you before it is gone.
pub const SITE_LIFE: f32 = 1_200.0;
/// How near you come before its hulls are put there: out of sight still.
const SITE_SHOW: f32 = 40_000.0;
/// Most sites kept at once.
const MOST_SITES: usize = 24;

/// Where the fleets' war has left hulls that you haven't come to yet.
#[derive(Resource, Default)]
pub struct WreckSites {
    pub sites: Vec<Site>,
}

pub struct Site {
    pub system: u32,
    pub at: Vec2,
    pub hulls: Vec<(AiShipType, Option<&'static str>, Vec2)>,
    pub age: f32,
}

impl WreckSites {
    /// Put a lost hull on a site: the one its fight is already making, or
    /// a new one.
    pub fn lay(&mut self, loss: &Loss) {
        match self.sites.iter_mut().find(|s| s.system == loss.system && s.at.distance(loss.at) < SITE_JOIN) {
            Some(site) if site.hulls.len() < MOST_HULLS => site.hulls.push((loss.faction, loss.class, loss.at)),
            Some(_) => {}
            None => {
                self.sites.push(Site { system: loss.system, at: loss.at, hulls: vec![(loss.faction, loss.class, loss.at)], age: 0.0 });
                let over = self.sites.len().saturating_sub(MOST_SITES);
                self.sites.drain(..over);
            }
        }
    }

    /// Age the sites by `dt`, and forget those nobody came to.
    pub fn age(&mut self, dt: f32) {
        for s in &mut self.sites {
            s.age += dt;
        }
        self.sites.retain(|s| s.age < SITE_LIFE);
    }

    /// Take the sites in `system` within reach of `you` (their hulls are to
    /// be put there now).
    pub fn reached(&mut self, system: u32, you: Vec2) -> Vec<Site> {
        let (near, far): (Vec<Site>, Vec<Site>) =
            std::mem::take(&mut self.sites).into_iter().partition(|s| s.system == system && s.at.distance(you) < SITE_SHOW);
        self.sites = far;
        near
    }
}

/// A hull put down at a wreck site, until it has become a wreck.
#[derive(Component)]
pub struct BattleHulk;

/// Lay the hulls lost off screen in the system you are in on their sites,
/// and put a site's hulls there when you come near it.
#[allow(clippy::too_many_arguments)]
pub fn lay_wreck_sites(
    mut commands: Commands,
    time: Res<Time>,
    mut sim: ResMut<super::components::WorldSimulation>,
    mut sites: ResMut<WreckSites>,
    streaming: Res<crate::celestial::resources::SystemStreamingManager>,
    player: Query<&Transform, With<Ship>>,
    registry: Res<crate::building::registry::ModuleRegistry>,
    asset_server: Res<AssetServer>,
) {
    super::orders::count_frame();
    let _cost = super::orders::Timer::start();
    sites.age(time.delta_secs());
    for loss in std::mem::take(&mut sim.fallen) {
        sites.lay(&loss);
    }
    let (Some(system), Ok(you)) = (streaming.loaded_system, player.single()) else { return };
    if sites.sites.is_empty() {
        return;
    }
    let mut rng = rand::thread_rng();
    for site in sites.reached(system, you.translation.truncate()) {
        if super::orders::trace() {
            info!("ORDER wreck site sys={system} at {:.0},{:.0}: {} hulls", site.at.x, site.at.y, site.hulls.len());
        }
        for (faction, class, at) in site.hulls {
            // Where it fell, give or take what the fight did to it after.
            let at = at + Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)) * rng.gen_range(0.0..1_500.0);
            let facing = rng.gen_range(0.0..std::f32::consts::TAU);
            let e = super::spawner::spawn_ai_ship_class(faction, class, at, &mut commands, &registry, &asset_server);
            commands.entity(e).try_insert((
                BattleHulk,
                StarSystemMember { system_id: system },
                Transform::from_xyz(at.x, at.y, 0.0).with_rotation(Quat::from_rotation_z(facing)),
            ));
        }
    }
}

/// A hulk becomes a wreck as soon as it has blocks: dead power, no shield,
/// what salvage a ship of its side carries.
pub fn still_battle_hulks(
    mut commands: Commands,
    mut fresh: Query<(Entity, &mut AiShipState, &AiShipType, &Children, &mut Velocity), (With<BattleHulk>, Without<AiShipWreck>)>,
    mut modules: Query<&mut Module>,
    mut shields: Query<&mut crate::combat::shields::ShipShield>,
) {
    for (e, mut state, faction, children, mut v) in fresh.iter_mut() {
        if children.is_empty() {
            continue;
        }
        state.is_destroyed = true;
        v.0 = Vec2::ZERO;
        for c in children.iter() {
            if let Ok(mut m) = modules.get_mut(c) {
                m.is_active = false;
            }
        }
        if let Ok(mut s) = shields.get_mut(e) {
            s.enabled = false;
            s.current = 0.0;
        }
        let loot = super::wreck::base_loot(*faction);
        commands.entity(e).try_insert((
            AiShipWreck { cargo: None, ship_type: *faction, loot_remaining: loot, intact_frac: 0.6 },
            PointOfInterest { poi_type: PoiType::Wreck, discovered: false },
            Wreck { loot_remaining: loot, is_explored: false },
        ));
    }
}

#[cfg(test)]
mod wreck_site_tests {
    use super::*;

    fn loss(system: u32, at: Vec2) -> Loss {
        Loss { system, at, faction: AiShipType::CorpseStars, class: None, by: AiShipType::TerranHegemony }
    }

    #[test]
    fn losses_in_one_fight_make_one_site_of_at_most_twelve() {
        let mut sites = WreckSites::default();
        for k in 0..20 {
            sites.lay(&loss(3, Vec2::new(100_000.0 + k as f32 * 200.0, 0.0)));
        }
        sites.lay(&loss(3, Vec2::new(300_000.0, 0.0)));
        sites.lay(&loss(4, Vec2::new(100_000.0, 0.0)));
        assert_eq!(sites.sites.len(), 3);
        assert_eq!(sites.sites[0].hulls.len(), MOST_HULLS);
        // Reached from near one: only that one, and it is taken.
        let got = sites.reached(3, Vec2::new(110_000.0, 0.0));
        assert_eq!(got.len(), 1);
        assert_eq!(sites.sites.len(), 2);
        // Nobody came: gone.
        sites.age(SITE_LIFE + 1.0);
        assert!(sites.sites.is_empty());
    }
}
