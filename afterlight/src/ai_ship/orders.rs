//! Fleet orders: what an ordinary fleet is out doing.
//!
//! A fleet used to wander a disc 14 to 35 km across round its holding, at
//! 45 to 140 u/s, in systems 400 km and more across: on the map a dot that
//! sat still, on screen a cluster that never went anywhere. Now every
//! patrol, battle group and raider pack is always out on an order:
//!
//! - **Patrol**: a round of real places in its system -- a station, a jump
//!   point, another of its side's holdings -- at a pace you can see.
//! - **Raid**: pirates, and anyone at war with a trading house, go after a
//!   trader in their system and run it down where it is now.
//! - **Strike**: a side at war goes for an enemy fleet in the same system,
//!   or takes the war across a jump into a hostile neighbour (**Cross**).
//!   What it sinks there, or loses, moves the border (celestial::territory).
//! - **Return**: home to its holding, a rest, then the next order.
//!
//! Guards, traders and their convoys, hunters, escorts and scavengers keep
//! their own business. Off screen the simulation tick flies the order;
//! `AFTERLIGHT_ORDER_TRACE=1` prints `ORDER` lines.

use bevy::prelude::*;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};

use super::fleet::{FleetKind, Mission, SimFleet};
use crate::celestial::resources::{GalaxyMap, StarSystemDef};

/// AFTERLIGHT_ORDER_TRACE=1: print the `ORDER` lines.
pub fn trace() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var("AFTERLIGHT_ORDER_TRACE").ok().as_deref() == Some("1"))
}

/// A place on an order's way, and what it is called on the map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waypoint {
    pub at: Vec2,
    pub what: String,
}

/// What a fleet is out doing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Order {
    /// Flying a round of places, `leg` the one it is making for.
    Patrol { route: Vec<Waypoint>, leg: usize },
    /// Running down the trader fleet `target` (called `name`), for `left`
    /// more seconds.
    Raid { target: u32, name: String, left: f32 },
    /// Going for the enemy fleet `target`, of `foe`, for `left` more seconds.
    Strike { target: u32, foe: super::components::AiShipType, left: f32 },
    /// Making for the jump at `at` into `to` (called `name`), to take the
    /// war to `foe` there; `left` seconds to get there.
    Cross { to: u32, name: String, at: Vec2, foe: super::components::AiShipType, left: f32 },
    /// Home to its holding, then `rest` seconds there.
    Return { rest: f32 },
}

impl Order {
    /// The side it is fighting, for an order that takes it to war.
    pub fn foe(&self) -> Option<super::components::AiShipType> {
        match self {
            Order::Strike { foe, .. } | Order::Cross { foe, .. } => Some(*foe),
            _ => None,
        }
    }
}

/// Where each fleet with a living ship afloat is: (system, position).
pub type Whereabouts = std::collections::HashMap<u32, (u32, Vec2)>;

/// Where the fleets are, for orders that chase one.
pub fn whereabouts(sim: &super::components::WorldSimulation) -> Whereabouts {
    let afloat: std::collections::HashSet<u32> = sim
        .ships
        .iter()
        .filter(|s| s.fleet != 0 && s.behavior != super::components::SimBehavior::Dead && s.moored.is_none())
        .map(|s| s.fleet)
        .collect();
    sim.fleets.iter().filter(|f| afloat.contains(&f.id)).map(|f| (f.id, (f.system_id, f.position))).collect()
}

/// Seconds between handing out orders.
pub const ORDERS_EVERY: f32 = 15.0;
/// Near enough a place to have got there.
pub const ORDER_ARRIVE: f32 = 2_500.0;
/// Seconds a raid goes on before it is given up.
pub const RAID_TIME: f32 = 360.0;
/// How many fleets go after one trader at once.
const RAIDERS_PER_PREY: usize = 2;
/// A trader further off than this is not worth the chase.
const RAID_REACH: f32 = 250_000.0;
/// Seconds a strike goes on before it is given up.
pub const STRIKE_TIME: f32 = 480.0;
/// Seconds a fleet has to reach the jump it is crossing by.
const CROSS_TIME: f32 = 900.0;
/// How many strikes one side has going against another at once.
const STRIKES_PER_PAIR: usize = 2;
/// How many of a side's fleets a crossing may make in one enemy system.
const MOST_ACROSS: usize = 3;
/// An enemy further off than this is left for another day.
const STRIKE_REACH: f32 = 300_000.0;
/// Seconds a fleet rests at home between orders.
const REST: std::ops::Range<f32> = 30.0..90.0;
/// How far off a station's furthest part a patrol passes it.
const STATION_STANDOFF: f32 = 5_000.0;
/// Room a waypoint keeps from the star and the planets' paths.
const PLACE_CLEAR: f32 = 6_000.0;
/// The longest round a patrol is sent on, home and back: about a quarter
/// of an hour at its pace.
const PATROL_REACH: f32 = 450_000.0;
/// Two places nearer than this are the same place.
const SAME_PLACE: f32 = 20_000.0;

/// Whether this fleet is one the orders are for: an ordinary fighting
/// fleet of its system, not a trader, a guard, or one sent on business.
pub fn takes_orders(fleet: &SimFleet) -> bool {
    fleet.mission == Mission::None
        && fleet.trade.is_none()
        && fleet.depart.is_none()
        && matches!(fleet.kind, FleetKind::Patrol | FleetKind::BattleGroup | FleetKind::Raiders)
}

/// How fast a fleet under orders goes off screen: a fleet with somewhere
/// to be, not one drifting about its holding.
pub fn order_pace(kind: FleetKind, rng: &mut impl Rng) -> f32 {
    match kind {
        FleetKind::Raiders => rng.gen_range(500.0..600.0),
        FleetKind::Patrol => rng.gen_range(380.0..480.0),
        FleetKind::BattleGroup => rng.gen_range(250.0..320.0),
        FleetKind::Convoy | FleetKind::StationGuard => rng.gen_range(300.0..380.0),
    }
}

/// How likely a fleet is to go raiding, given a trader to raid: pirates
/// and scrap swarms mostly, a navy now and then, the creature-keepers and
/// the things that haunt the deep never.
pub fn raid_chance(kind: FleetKind, faction: super::components::AiShipType) -> f32 {
    use super::components::AiShipType::*;
    let base: f32 = match faction {
        RecursiveKingdom => 0.6,
        GildedThrone => 0.35,
        CorpseStars | BrokenChoir | SynthesisCollective => 0.3,
        TerranHegemony => 0.2,
        TheSilence => 0.15,
        StellarPreserve => 0.05,
        EternalHegemony | Shepherd | MerchantPrinces | FreeHaulersCompact => 0.0,
    };
    if base > 0.0 && kind == FleetKind::Raiders {
        (base + 0.35).min(0.9)
    } else {
        base
    }
}

/// How likely a fleet is to go after the enemy, given one to go after: the
/// navies and the zealots, more than the pirates; never the bosses, which
/// keep to their haunts, and never the Silence.
pub fn strike_chance(kind: FleetKind, faction: super::components::AiShipType) -> f32 {
    use super::components::AiShipType::*;
    let base: f32 = match faction {
        TerranHegemony | CorpseStars => 0.4,
        BrokenChoir | GildedThrone => 0.35,
        SynthesisCollective => 0.3,
        RecursiveKingdom => 0.15,
        StellarPreserve => 0.1,
        TheSilence | EternalHegemony | Shepherd | MerchantPrinces | FreeHaulersCompact => 0.0,
    };
    if base > 0.0 && kind == FleetKind::BattleGroup {
        base + 0.2
    } else {
        base
    }
}

/// A side that fights the border war: not the bosses, not the traders.
fn at_war(faction: super::components::AiShipType) -> bool {
    use super::components::AiShipType::*;
    !matches!(faction, EternalHegemony | Shepherd | MerchantPrinces | FreeHaulersCompact)
}

/// The places in `system` a fleet with its holding at `home` might patrol
/// to: off each station, at each jump point out, and at the other holdings
/// of its side (`holdings`). Each clear of the star and the planets' paths.
pub fn places_in(galaxy: &GalaxyMap, system: &StarSystemDef, home: Vec2, holdings: &[Vec2]) -> Vec<Waypoint> {
    let clear = |at: Vec2| super::traffic::clear_point(system, at, PLACE_CLEAR);
    let mut out: Vec<Waypoint> = Vec::new();
    for site in crate::world::home_base::station_sites(system) {
        let reach = crate::world::home_base::station_extent(site.index) + STATION_STANDOFF;
        let at = site.pos + (home - site.pos).normalize_or(Vec2::X) * reach;
        out.push(Waypoint { at: clear(at), what: site.name.clone() });
    }
    for id in crate::celestial::galaxy::nearest_neighbors(galaxy, system.id, 3) {
        let Some(other) = galaxy.systems.iter().find(|s| s.id == id) else { continue };
        out.push(Waypoint { at: super::traffic::jump_point(system, other, 1.0), what: format!("the jump to {}", other.name) });
    }
    for &at in holdings {
        if at.distance(home) > SAME_PLACE {
            out.push(Waypoint { at: clear(at), what: "another holding".to_string() });
        }
    }
    // Nowhere it already is.
    out.retain(|p| p.at.distance(home) > SAME_PLACE);
    out
}

/// A round of two to four of `places`, the nearest next each time, from
/// `home`. One of each kind first where there is the choice, so a patrol
/// calls at a station and a jump point rather than three jump points.
pub fn patrol_route(rng: &mut impl Rng, home: Vec2, places: &[Waypoint]) -> Vec<Waypoint> {
    if places.is_empty() {
        return Vec::new();
    }
    // Nearer places first, give or take, so a round stays a round of its
    // own part of the system rather than a tour of all of it.
    let mut pool: Vec<(f32, &Waypoint)> = places.iter().map(|w| (w.at.distance(home) * rng.gen_range(0.7..1.3), w)).collect();
    pool.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut pool: Vec<&Waypoint> = pool.into_iter().map(|(_, w)| w).collect();
    let kind = |w: &Waypoint| {
        if w.what.starts_with("the jump") {
            0
        } else if w.what == "another holding" {
            1
        } else {
            2
        }
    };
    let want = rng.gen_range(2..=4).min(pool.len());
    let mut picked: Vec<&Waypoint> = Vec::new();
    for k in [2, 0, 1] {
        if let Some(i) = pool.iter().position(|w| kind(w) == k) {
            picked.push(pool.remove(i));
        }
    }
    picked.truncate(want);
    while picked.len() < want && !pool.is_empty() {
        picked.push(pool.remove(0));
    }
    // Not further than a fleet goes in a while: the farthest dropped first.
    while picked.len() > 1 && route_length(home, &tour(home, &picked)) > PATROL_REACH {
        let far = picked.iter().enumerate().max_by(|a, b| a.1.at.distance(home).total_cmp(&b.1.at.distance(home))).unwrap().0;
        picked.remove(far);
    }
    tour(home, &picked)
}

/// `places` in the order nearest next, from `home`.
fn tour(home: Vec2, places: &[&Waypoint]) -> Vec<Waypoint> {
    let mut picked: Vec<&Waypoint> = places.to_vec();
    let mut route = Vec::with_capacity(picked.len());
    let mut from = home;
    while !picked.is_empty() {
        let (i, _) = picked.iter().enumerate().min_by(|a, b| a.1.at.distance(from).total_cmp(&b.1.at.distance(from))).unwrap();
        let next = picked.remove(i);
        from = next.at;
        route.push(next.clone());
    }
    route
}

/// How long a route is, home and back.
pub fn route_length(home: Vec2, route: &[Waypoint]) -> f32 {
    let mut from = home;
    let mut sum = 0.0;
    for w in route {
        sum += from.distance(w.at);
        from = w.at;
    }
    sum + from.distance(home)
}

/// Move a fleet's order on: the next leg when it has got where it was
/// going, home when the round is done, the end of the order when it has
/// rested. Returns where it is to make for now -- where it is, while it
/// rests -- or `None` once the order is over.
pub fn advance(fleet: &mut SimFleet, dt: f32, rng: &mut impl Rng, fleets: &Whereabouts) -> Option<Vec2> {
    let at = fleet.position;
    let home = fleet.home_zone;
    let system = fleet.system_id;
    let done = match fleet.order.as_mut()? {
        Order::Raid { target, left, .. } => {
            *left -= dt;
            match fleets.get(target) {
                Some(&(their_system, there)) if their_system == system && *left > 0.0 => return Some(there),
                _ => {
                    if trace() {
                        let why = if *left <= 0.0 { "gave up" } else { "prey gone" };
                        info!("ORDER raid over ({why}) fleet={} faction={:?} sys={}", fleet.id, fleet.faction, fleet.system_id);
                    }
                    fleet.order = Some(Order::Return { rest: rng.gen_range(REST) });
                    return Some(home);
                }
            }
        }
        Order::Patrol { route, leg } => {
            while *leg < route.len() && route[*leg].at.distance(at) <= ORDER_ARRIVE {
                *leg += 1;
            }
            if *leg < route.len() {
                return Some(route[*leg].at);
            }
            fleet.order = Some(Order::Return { rest: rng.gen_range(REST) });
            if trace() {
                info!("ORDER patrolled fleet={} faction={:?} sys={} heading home", fleet.id, fleet.faction, fleet.system_id);
            }
            return Some(home);
        }
        Order::Strike { target, left, .. } => {
            *left -= dt;
            match fleets.get(target) {
                Some(&(their_system, there)) if their_system == system && *left > 0.0 => return Some(there),
                _ => {
                    if trace() {
                        let why = if *left <= 0.0 { "gave up" } else { "enemy gone" };
                        info!("ORDER strike over ({why}) fleet={} faction={:?} sys={}", fleet.id, fleet.faction, fleet.system_id);
                    }
                    fleet.order = Some(Order::Return { rest: rng.gen_range(REST) });
                    return Some(home);
                }
            }
        }
        Order::Cross { at: jump, left, .. } => {
            *left -= dt;
            if *left > 0.0 {
                // Through it once there (`cross_jumps`).
                return Some(*jump);
            }
            fleet.order = Some(Order::Return { rest: rng.gen_range(REST) });
            return Some(home);
        }
        Order::Return { rest } => {
            if at.distance(home) > ORDER_ARRIVE {
                return Some(home);
            }
            *rest -= dt;
            *rest <= 0.0
        }
    };
    if done {
        fleet.order = None;
        fleet.cruise = super::fleet::cruise_for(fleet.kind, rng);
        if trace() {
            info!("ORDER rested fleet={} faction={:?} sys={}", fleet.id, fleet.faction, fleet.system_id);
        }
        return None;
    }
    // Resting: where it is.
    Some(at)
}

/// What a fleet under orders is doing, for the map.
pub fn order_words(order: &Order, at: Vec2, home: Vec2) -> String {
    match order {
        Order::Patrol { route, leg } => match route.get(*leg) {
            Some(w) => format!("Patrolling to {}", w.what),
            None => "Heading home".to_string(),
        },
        Order::Raid { name, .. } => format!("Raiding {name}"),
        Order::Strike { foe, .. } => format!("Striking at the {}", super::components::faction_display_name(*foe)),
        Order::Cross { name, foe, .. } => {
            format!("Crossing to {name}, against the {}", super::components::faction_display_name(*foe))
        }
        Order::Return { .. } if at.distance(home) > ORDER_ARRIVE => "Heading home".to_string(),
        Order::Return { .. } => "Resting at its holding".to_string(),
    }
}

/// Hand out orders: every fleet in a running system that takes orders and
/// has none gets one, on screen or off. `running` says which systems those are.
pub fn assign_orders(
    sim: &mut super::components::WorldSimulation,
    galaxy: &GalaxyMap,
    running: impl Fn(u32) -> bool,
    rng: &mut impl Rng,
) -> usize {
    // Each side's holdings in each running system.
    let mut holdings: std::collections::HashMap<(u32, super::components::AiShipType), Vec<Vec2>> = Default::default();
    for f in sim.fleets.iter().filter(|f| running(f.system_id)) {
        holdings.entry((f.system_id, f.faction)).or_default().push(f.home_zone);
    }
    // Traders under way, and who is after each already.
    let afloat = whereabouts(sim);
    let prey: Vec<(u32, super::components::AiShipType, u32, Vec2)> = sim
        .fleets
        .iter()
        .filter(|f| running(f.system_id) && f.trade.as_ref().is_some_and(|t| t.dwell <= 0.0 && !t.refugees))
        .filter_map(|f| afloat.get(&f.id).map(|&(sys, at)| (f.id, f.faction, sys, at)))
        .collect();
    let mut hunted: std::collections::HashMap<u32, usize> = Default::default();
    for f in &sim.fleets {
        if let Some(Order::Raid { target, .. }) = f.order {
            *hunted.entry(target).or_default() += 1;
        }
    }
    // Fighting fleets that can be struck at, and the strikes under way.
    let warships: Vec<(u32, super::components::AiShipType, u32, Vec2)> = sim
        .fleets
        .iter()
        .filter(|f| running(f.system_id) && f.trade.is_none() && f.mission == Mission::None && at_war(f.faction))
        .filter_map(|f| afloat.get(&f.id).map(|&(sys, at)| (f.id, f.faction, sys, at)))
        .collect();
    let mut strikes: std::collections::HashMap<(super::components::AiShipType, super::components::AiShipType), usize> = Default::default();
    let mut across: std::collections::HashMap<(u32, super::components::AiShipType), usize> = Default::default();
    for f in &sim.fleets {
        if let Some(foe) = f.order.as_ref().and_then(Order::foe) {
            *strikes.entry((f.faction, foe)).or_default() += 1;
        }
        *across.entry((f.system_id, f.faction)).or_default() += 1;
        if let Some(Order::Cross { to, .. }) = f.order {
            *across.entry((to, f.faction)).or_default() += 1;
        }
    }
    let populated = sim.populated.clone();
    let mut given = 0;
    for fleet in sim.fleets.iter_mut() {
        if fleet.order.is_some() || !takes_orders(fleet) || !running(fleet.system_id) {
            continue;
        }
        let Some(system) = galaxy.systems.iter().find(|s| s.id == fleet.system_id) else { continue };
        if super::simulation::safe_harbour(system) {
            continue;
        }
        // The enemy, if it is that kind of side: here, or over the border.
        if at_war(fleet.faction) && rng.gen::<f32>() < strike_chance(fleet.kind, fleet.faction) {
            let free = |foe: super::components::AiShipType| strikes.get(&(fleet.faction, foe)).copied().unwrap_or(0) < STRIKES_PER_PAIR;
            let here = warships
                .iter()
                .filter(|(_, faction, sys, at)| {
                    *sys == fleet.system_id
                        && super::components::factions_hostile(fleet.faction, *faction)
                        && at.distance(fleet.position) < STRIKE_REACH
                        && free(*faction)
                })
                .min_by(|a, b| a.3.distance(fleet.position).total_cmp(&b.3.distance(fleet.position)));
            if let Some(&(target, foe, _, at)) = here {
                if trace() {
                    info!(
                        "ORDER strike fleet={} faction={:?} kind={:?} sys={} at fleet {} ({:?}) {:.0} km off",
                        fleet.id,
                        fleet.faction,
                        fleet.kind,
                        fleet.system_id,
                        target,
                        foe,
                        at.distance(fleet.position) / 1000.0
                    );
                }
                *strikes.entry((fleet.faction, foe)).or_default() += 1;
                fleet.cruise = order_pace(fleet.kind, rng);
                fleet.destination = at;
                fleet.order = Some(Order::Strike { target, foe, left: STRIKE_TIME });
                given += 1;
                continue;
            }
            // Over the border: from its own ground, into a hostile
            // neighbour that is running, peopled, and not a harbour.
            if system.faction == Some(fleet.faction) {
                let mut ways: Vec<(&StarSystemDef, super::components::AiShipType)> = crate::celestial::galaxy::nearest_neighbors(galaxy, system.id, 3)
                    .into_iter()
                    .filter_map(|id| galaxy.systems.iter().find(|s| s.id == id))
                    .filter(|s| running(s.id) && populated.contains(&s.id) && !super::simulation::safe_harbour(s))
                    .filter_map(|s| Some((s, s.faction?)))
                    .filter(|(s, owner)| {
                        at_war(*owner)
                            && super::components::factions_hostile(fleet.faction, *owner)
                            && free(*owner)
                            && across.get(&(s.id, fleet.faction)).copied().unwrap_or(0) < MOST_ACROSS
                    })
                    .collect();
                ways.shuffle(rng);
                if let Some(&(there, foe)) = ways.first() {
                    let at = super::traffic::jump_point(system, there, 1.0);
                    if trace() {
                        info!(
                            "ORDER cross fleet={} faction={:?} kind={:?} sys={} -> {} ({}) against {:?}",
                            fleet.id, fleet.faction, fleet.kind, fleet.system_id, there.id, there.name, foe
                        );
                    }
                    *strikes.entry((fleet.faction, foe)).or_default() += 1;
                    *across.entry((there.id, fleet.faction)).or_default() += 1;
                    fleet.cruise = order_pace(fleet.kind, rng);
                    fleet.destination = at;
                    fleet.order = Some(Order::Cross { to: there.id, name: there.name.clone(), at, foe, left: CROSS_TIME });
                    given += 1;
                    continue;
                }
            }
        }
        // A trader to run down, if it is that kind of fleet.
        if rng.gen::<f32>() < raid_chance(fleet.kind, fleet.faction) {
            let mark = prey
                .iter()
                .filter(|(id, faction, sys, at)| {
                    *sys == fleet.system_id
                        && super::components::factions_hostile(fleet.faction, *faction)
                        && at.distance(fleet.position) < RAID_REACH
                        && hunted.get(id).copied().unwrap_or(0) < RAIDERS_PER_PREY
                })
                .min_by(|a, b| a.3.distance(fleet.position).total_cmp(&b.3.distance(fleet.position)));
            if let Some(&(target, faction, _, at)) = mark {
                let name = super::traffic::trader_name(target, faction);
                if trace() {
                    info!(
                        "ORDER raid fleet={} faction={:?} kind={:?} sys={} on {} ({:?}) {:.0} km off",
                        fleet.id,
                        fleet.faction,
                        fleet.kind,
                        fleet.system_id,
                        name,
                        faction,
                        at.distance(fleet.position) / 1000.0
                    );
                }
                *hunted.entry(target).or_default() += 1;
                fleet.cruise = order_pace(fleet.kind, rng);
                fleet.destination = at;
                fleet.order = Some(Order::Raid { target, name, left: RAID_TIME });
                given += 1;
                continue;
            }
        }
        let theirs = holdings.get(&(fleet.system_id, fleet.faction)).map_or(&[][..], |v| v.as_slice());
        let places = places_in(galaxy, system, fleet.home_zone, theirs);
        let route = patrol_route(rng, fleet.home_zone, &places);
        if route.is_empty() {
            continue;
        }
        if trace() {
            let names: Vec<&str> = route.iter().map(|w| w.what.as_str()).collect();
            info!(
                "ORDER patrol fleet={} faction={:?} kind={:?} sys={} via {} ({:.0} km)",
                fleet.id,
                fleet.faction,
                fleet.kind,
                fleet.system_id,
                names.join(" -> "),
                route_length(fleet.home_zone, &route) / 1000.0
            );
        }
        fleet.cruise = order_pace(fleet.kind, rng);
        fleet.destination = route[0].at;
        fleet.order = Some(Order::Patrol { route, leg: 0 });
        given += 1;
    }
    given
}

/// The fleets on screen out on an order, for the helm: their leader goes at
/// a pace with somewhere to be, and the escorts keep up.
#[derive(Resource, Default)]
pub struct OrderedFleets(pub std::collections::HashSet<u32>);

/// How far a leader's point may be from the order's before it is given the
/// order's again.
const POINT_DRIFT: f32 = 600.0;

/// Fly the orders of the fleets on screen: the leader is given the order's
/// point (as `traffic::run_traffic` does a trader's), and the order is
/// moved on from where the leader is. A leader in a fight is left to it.
pub fn fly_orders(
    time: Res<Time>,
    mut next: Local<f32>,
    mut sim: ResMut<super::components::WorldSimulation>,
    mut ordered: ResMut<OrderedFleets>,
    mut leaders: Query<(&Transform, &mut super::components::AiShipNav, &super::fleet::FleetMember, &super::components::AiShipBehavior, &super::components::AiShipState)>,
    nav_bodies: Option<Res<super::nav::NavBodies>>,
) {
    let now = time.elapsed_secs();
    if now < *next {
        return;
    }
    let _cost = Timer::start();
    *next = now + 1.0;
    let dt = 1.0;
    let bodies: &[super::nav::NavBody] = nav_bodies.as_deref().map_or(&[], |b| b.loaded.as_slice());
    let mut rng = rand::thread_rng();
    let fleets = whereabouts(&sim);
    let mut fold: Vec<u32> = Vec::new();
    ordered.0.clear();
    for (tf, mut nav, member, behavior, state) in leaders.iter_mut() {
        if !member.leader || state.is_destroyed {
            continue;
        }
        let Some(fleet) = sim.fleets.iter_mut().find(|f| f.id == member.fleet) else { continue };
        if fleet.order.is_some() && !takes_orders(fleet) {
            fleet.order = None;
        }
        if fleet.order.is_none() {
            continue;
        }
        let at = tf.translation.truncate();
        fleet.flown += fleet.position.distance(at).min(2_000.0 * dt);
        fleet.position = at;
        ordered.0.insert(fleet.id);
        if *behavior != super::components::AiShipBehavior::Patrolling && *behavior != super::components::AiShipBehavior::Idle {
            continue;
        }
        let Some(to) = advance(fleet, dt, &mut rng, &fleets) else {
            // Done: about its holding until the next order.
            ordered.0.remove(&fleet.id);
            let home = fleet.home_zone;
            nav.waypoints = vec![home];
            nav.current_waypoint = 0;
            nav.destination = Some(home);
            continue;
        };
        // At the jump it is crossing by: off screen, and through it there.
        if let Some(Order::Cross { at: jump, .. }) = fleet.order {
            if at.distance(jump) <= ORDER_ARRIVE {
                fold.push(fleet.id);
                continue;
            }
        }
        let to = super::nav::push_clear(to, 2_500.0, bodies);
        fleet.destination = to;
        if trace() && (now as u32) % 10 == 0 {
            let words = fleet.order.as_ref().map(|o| order_words(o, at, fleet.home_zone)).unwrap_or_default();
            info!("ORDER on screen fleet={} faction={:?} {words}, {:.1} km to go", fleet.id, fleet.faction, at.distance(to) / 1000.0);
        }
        if nav.waypoints.len() != 1 || nav.waypoints[0].distance(to) > POINT_DRIFT {
            nav.waypoints = vec![to];
            nav.current_waypoint = 0;
            nav.destination = Some(to);
        }
    }
    sim.fold_back.extend(fold);
}

/// Take the fleets that have reached the jump they are crossing by through
/// it: out of their system in a flash, in at the matching jump point of the
/// one they are taking the war to, which is their holding from then on.
/// There they go for the nearest of the enemy, or patrol, if there is none.
/// `live` are the fleets on screen (they go once they are off it), `you`
/// where you are in the system you are in.
pub fn cross_jumps(
    sim: &mut super::components::WorldSimulation,
    galaxy: &GalaxyMap,
    live: &std::collections::HashSet<u32>,
    loaded: Option<u32>,
    you: Option<Vec2>,
    rng: &mut impl Rng,
) {
    let going: Vec<(u32, u32, super::components::AiShipType)> = sim
        .fleets
        .iter()
        .filter(|f| !live.contains(&f.id))
        .filter_map(|f| match f.order {
            Some(Order::Cross { to, at, foe, .. }) if f.position.distance(at) <= ORDER_ARRIVE => Some((f.id, to, foe)),
            _ => None,
        })
        .collect();
    if going.is_empty() {
        return;
    }
    let afloat = whereabouts(sim);
    for (id, to, foe) in going {
        let Some(fleet) = sim.fleets.iter().find(|f| f.id == id) else { continue };
        let Some((from, dest)) = galaxy.systems.iter().find(|s| s.id == fleet.system_id).zip(galaxy.systems.iter().find(|s| s.id == to)) else {
            continue;
        };
        let arrive = super::traffic::jump_point(dest, from, 1.0);
        // Not out of nowhere in front of you: it waits a moment.
        if loaded == Some(to) && you.is_some_and(|p| p.distance(arrive) < super::simulation::ARRIVAL_RANGE) {
            continue;
        }
        let (left_from, faction) = (fleet.position, fleet.faction);
        let enemy = sim
            .fleets
            .iter()
            .filter(|f| f.system_id == to && f.faction == foe && f.trade.is_none() && f.mission == Mission::None)
            .filter_map(|f| afloat.get(&f.id).map(|&(_, at)| (f.id, at)))
            .min_by(|a, b| a.1.distance(arrive).total_cmp(&b.1.distance(arrive)));
        sim.flash(from.id, left_from, false, faction);
        sim.flash(to, arrive, true, faction);
        let fleet = sim.fleets.iter_mut().find(|f| f.id == id).unwrap();
        fleet.system_id = to;
        fleet.position = arrive;
        fleet.home_zone = arrive;
        fleet.velocity = Vec2::ZERO;
        fleet.destination = arrive;
        fleet.order = match enemy {
            Some((target, at)) => {
                fleet.destination = at;
                Some(Order::Strike { target, foe, left: STRIKE_TIME })
            }
            None => {
                let places = places_in(galaxy, dest, arrive, &[]);
                let route = patrol_route(rng, arrive, &places);
                (!route.is_empty()).then(|| Order::Patrol { route, leg: 0 })
            }
        };
        if trace() {
            info!(
                "ORDER crossed fleet={id} faction={faction:?} {} -> {} ({}), {}",
                from.id,
                to,
                dest.name,
                if enemy.is_some() { "striking" } else { "patrolling" }
            );
        }
        let at = fleet.position;
        let heading = fleet.heading;
        for ship in sim.ships.iter_mut().filter(|s| s.fleet == id) {
            ship.system_id = to;
            ship.position = at + Vec2::from_angle(heading).rotate(ship.slot);
            ship.destination = at;
            ship.velocity = Vec2::ZERO;
        }
    }
}

static COST_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Times the off-screen war while it lives (`ORDER cost` in the census).
pub struct Timer(std::time::Instant);

impl Timer {
    pub fn start() -> Self {
        Timer(std::time::Instant::now())
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        COST_US.fetch_add(self.0.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
    }
}

/// One more frame gone, for the cost per frame.
pub fn count_frame() {
    FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Seconds between `ORDER census` lines.
pub const CENSUS_S: f32 = 60.0;

/// One line on what the running systems' fleets are doing, and how far
/// they have flown since the last one.
pub fn census(sim: &mut super::components::WorldSimulation, running: impl Fn(u32) -> bool) {
    let (mut patrol, mut raid, mut strike, mut cross, mut home, mut idle, mut km, mut n) = (0, 0, 0, 0, 0, 0, 0.0, 0);
    for f in sim.fleets.iter_mut().filter(|f| running(f.system_id) && takes_orders(f)) {
        match f.order {
            Some(Order::Patrol { .. }) => patrol += 1,
            Some(Order::Raid { .. }) => raid += 1,
            Some(Order::Strike { .. }) => strike += 1,
            Some(Order::Cross { .. }) => cross += 1,
            Some(Order::Return { .. }) => home += 1,
            None => idle += 1,
        }
        km += f.flown / 1000.0;
        n += 1;
        f.flown = 0.0;
    }
    let per = if n > 0 { km / n as f32 } else { 0.0 };
    let us = COST_US.swap(0, std::sync::atomic::Ordering::Relaxed);
    let frames = FRAMES.swap(0, std::sync::atomic::Ordering::Relaxed).max(1);
    info!("ORDER cost {:.3} ms per frame over {frames} frames (simulation tick, orders, wreck sites)", us as f32 / 1000.0 / frames as f32);
    info!("ORDER census fleets={n} patrol={patrol} raid={raid} strike={strike} cross={cross} return={home} idle={idle} km_per_fleet_per_min={:.1}", per * 60.0 / CENSUS_S);
}

#[cfg(test)]
mod order_tests {
    use super::*;
    use crate::ai_ship::components::AiShipType;
    use rand::SeedableRng;

    fn galaxy() -> GalaxyMap {
        crate::celestial::galaxy::generate_galaxy_map(42)
    }

    fn fleet(kind: FleetKind, at: Vec2) -> SimFleet {
        SimFleet::new(kind, AiShipType::CorpseStars, 1, at, at, 20_000.0, 90.0)
    }

    #[test]
    fn only_ordinary_fighting_fleets_take_orders() {
        let at = Vec2::ZERO;
        assert!(takes_orders(&fleet(FleetKind::Patrol, at)));
        assert!(takes_orders(&fleet(FleetKind::BattleGroup, at)));
        assert!(takes_orders(&fleet(FleetKind::Raiders, at)));
        assert!(!takes_orders(&fleet(FleetKind::StationGuard, at)));
        assert!(!takes_orders(&fleet(FleetKind::Convoy, at)));
        let mut hunting = fleet(FleetKind::Patrol, at);
        hunting.mission = Mission::Hunt { left: 60.0 };
        assert!(!takes_orders(&hunting));
        let mut leaving = fleet(FleetKind::Patrol, at);
        leaving.depart = Some(Vec2::X);
        assert!(!takes_orders(&leaving));
    }

    #[test]
    fn patrol_routes_visit_real_places_outside_the_star_and_planets() {
        let map = galaxy();
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        for system in map.systems.iter().filter(|s| s.id != 0) {
            let home = system.local_center + Vec2::new(150_000.0, 40_000.0);
            let places = places_in(&map, system, home, &[]);
            assert!(places.len() >= 3, "system {} has only {} places", system.id, places.len());
            let bodies = crate::ai_ship::nav::system_bodies(system, 0.0, crate::world::home_base::station_extent);
            for p in &places {
                assert!(!crate::ai_ship::nav::in_a_body(p.at, 1_000.0, &bodies), "{} in system {} is inside a star or planet", p.what, system.id);
                for b in bodies.iter().filter(|b| !b.solid) {
                    assert!(p.at.distance(b.center) > b.radius, "{} in system {} is inside a station", p.what, system.id);
                }
            }
            let route = patrol_route(&mut rng, home, &places);
            assert!((1..=4).contains(&route.len()));
            // Out of its own disc, somewhere worth going, but not across the galaxy.
            let length = route_length(home, &route);
            assert!(length > 2.0 * SAME_PLACE, "route in {} only {:.0}", system.id, length);
            assert!(length <= PATROL_REACH || route.len() == 1, "route in {} is {:.0}", system.id, length);
        }
    }

    #[test]
    fn a_patrol_goes_round_then_home_then_rests_then_ends() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(3);
        let home = Vec2::ZERO;
        let mut f = fleet(FleetKind::Patrol, home);
        let a = Waypoint { at: Vec2::new(50_000.0, 0.0), what: "A".into() };
        let b = Waypoint { at: Vec2::new(50_000.0, 50_000.0), what: "B".into() };
        f.order = Some(Order::Patrol { route: vec![a.clone(), b.clone()], leg: 0 });
        assert_eq!(advance(&mut f, 2.0, &mut rng, &Whereabouts::new()), Some(a.at));
        f.position = a.at;
        assert_eq!(advance(&mut f, 2.0, &mut rng, &Whereabouts::new()), Some(b.at));
        f.position = b.at;
        assert_eq!(advance(&mut f, 2.0, &mut rng, &Whereabouts::new()), Some(home));
        assert!(matches!(f.order, Some(Order::Return { .. })));
        assert_eq!(order_words(f.order.as_ref().unwrap(), f.position, home), "Heading home");
        f.position = home;
        let mut steps = 0;
        while advance(&mut f, 2.0, &mut rng, &Whereabouts::new()).is_some() {
            steps += 1;
            assert!(steps < 100, "never stopped resting");
        }
        assert!(f.order.is_none());
        assert!((15..=45).contains(&steps), "rested {steps} ticks");
    }

    #[test]
    fn the_director_gives_every_idle_fleet_a_patrol_and_moves_it() {
        let map = galaxy();
        let mut rng = rand::rngs::StdRng::seed_from_u64(11);
        let system = map.systems.iter().find(|s| s.id == 5).unwrap();
        let mut sim = super::super::components::WorldSimulation::default();
        let home = system.local_center + Vec2::new(160_000.0, 0.0);
        for kind in [FleetKind::Patrol, FleetKind::BattleGroup, FleetKind::Raiders, FleetKind::StationGuard] {
            let mut f = fleet(kind, home);
            f.system_id = 5;
            sim.add_fleet(f, Vec::new());
        }
        let given = assign_orders(&mut sim, &map, |id| id == 5, &mut rng);
        assert_eq!(given, 3);
        assert!(sim.fleets.iter().filter(|f| f.kind == FleetKind::StationGuard).all(|f| f.order.is_none()));
        for f in sim.fleets.iter().filter(|f| f.order.is_some()) {
            assert!(f.cruise >= 250.0, "{:?} goes at {}", f.kind, f.cruise);
            assert!(f.destination.distance(f.home_zone) > SAME_PLACE);
        }
        // Not given twice.
        assert_eq!(assign_orders(&mut sim, &map, |id| id == 5, &mut rng), 0);
    }

    #[test]
    fn pirates_run_down_a_trader_and_give_up_when_it_is_gone() {
        use crate::ai_ship::components::{SimulatedShip, WorldSimulation};
        let map = galaxy();
        let mut rng = rand::rngs::StdRng::seed_from_u64(5);
        let mut sim = WorldSimulation::default();
        let home = Vec2::new(100_000.0, 0.0);
        let ship = |faction: AiShipType, at: Vec2| SimulatedShip::patrolling(5, faction, at, at, 9_000.0, 80.0);
        let mut trader = SimFleet::new(FleetKind::Convoy, AiShipType::MerchantPrinces, 5, Vec2::new(160_000.0, 0.0), Vec2::ZERO, 1.0, 1.0);
        trader.trade = Some(super::super::fleet::TradeRun::default());
        let prey = sim.add_fleet(trader, vec![ship(AiShipType::MerchantPrinces, Vec2::new(160_000.0, 0.0))]);
        // A friend of the trader's never raids it; a pirate pack does.
        let mut navy = fleet(FleetKind::Raiders, home);
        navy.faction = AiShipType::GildedThrone;
        navy.system_id = 5;
        let navy = sim.add_fleet(navy, vec![ship(AiShipType::GildedThrone, home)]);
        let mut pack = fleet(FleetKind::Raiders, home);
        pack.faction = AiShipType::RecursiveKingdom;
        pack.system_id = 5;
        let pack = sim.add_fleet(pack, vec![ship(AiShipType::RecursiveKingdom, home)]);
        let mut raided = false;
        for _ in 0..30 {
            for f in sim.fleets.iter_mut().filter(|f| f.id != prey) {
                f.order = None;
            }
            assign_orders(&mut sim, &map, |id| id == 5, &mut rng);
            assert!(!matches!(sim.fleet(navy).unwrap().order, Some(Order::Raid { .. })), "the Throne raided its own trader");
            if matches!(sim.fleet(pack).unwrap().order, Some(Order::Raid { target, .. }) if target == prey) {
                raided = true;
                break;
            }
        }
        assert!(raided, "the pack never went raiding");
        // It makes for where the trader is now, not where it was.
        sim.fleets.iter_mut().find(|f| f.id == prey).unwrap().position = Vec2::new(170_000.0, 20_000.0);
        let seen = whereabouts(&sim);
        let f = sim.fleets.iter_mut().find(|f| f.id == pack).unwrap();
        assert_eq!(advance(f, 2.0, &mut rng, &seen), Some(Vec2::new(170_000.0, 20_000.0)));
        // Gone: home.
        assert_eq!(advance(f, 2.0, &mut rng, &Whereabouts::new()), Some(home));
        assert!(matches!(f.order, Some(Order::Return { .. })));
    }

    /// Two neighbours held by sides at war with each other.
    fn front(map: &GalaxyMap) -> (u32, AiShipType, u32, AiShipType) {
        for s in map.systems.iter().filter(|s| s.id != 0) {
            let Some(ours) = s.faction.filter(|f| at_war(*f) && strike_chance(FleetKind::BattleGroup, *f) > 0.0) else { continue };
            for n in crate::celestial::galaxy::nearest_neighbors(map, s.id, 3) {
                let there = map.systems.iter().find(|x| x.id == n).unwrap();
                if let Some(theirs) = there.faction.filter(|f| at_war(*f) && crate::ai_ship::components::factions_hostile(ours, *f)) {
                    if !crate::ai_ship::simulation::safe_harbour(there) {
                        return (s.id, ours, n, theirs);
                    }
                }
            }
        }
        panic!("no front in the seed-42 galaxy");
    }

    #[test]
    fn a_navy_takes_the_war_over_the_border_and_strikes_there() {
        use crate::ai_ship::components::{SimulatedShip, WorldSimulation};
        let map = galaxy();
        let (here, ours, there, theirs) = front(&map);
        let def = |id: u32| map.systems.iter().find(|s| s.id == id).unwrap();
        let mut rng = rand::rngs::StdRng::seed_from_u64(9);
        let mut sim = WorldSimulation::default();
        sim.populated.extend([here, there]);
        let home = def(here).local_center + Vec2::new(150_000.0, 0.0);
        let ship = |sys: u32, faction: AiShipType, at: Vec2| SimulatedShip::patrolling(sys, faction, at, at, 9_000.0, 80.0);
        let mut navy = SimFleet::new(FleetKind::BattleGroup, ours, here, home, home, 20_000.0, 60.0);
        navy.system_id = here;
        let navy = sim.add_fleet(navy, vec![ship(here, ours, home)]);
        let far = def(there).local_center + Vec2::new(-150_000.0, 30_000.0);
        let enemy = sim.add_fleet(SimFleet::new(FleetKind::Patrol, theirs, there, far, far, 20_000.0, 90.0), vec![ship(there, theirs, far)]);
        let mut crossing = false;
        for _ in 0..60 {
            sim.fleets.iter_mut().find(|f| f.id == navy).unwrap().order = None;
            assign_orders(&mut sim, &map, |id| id == here || id == there, &mut rng);
            if matches!(sim.fleet(navy).unwrap().order, Some(Order::Cross { to, foe, .. }) if to == there && foe == theirs) {
                crossing = true;
                break;
            }
        }
        assert!(crossing, "the {ours:?} never crossed into {there} against the {theirs:?}");
        assert!(order_words(sim.fleet(navy).unwrap().order.as_ref().unwrap(), home, home).starts_with("Crossing to"));
        // Short of the jump: still here.
        cross_jumps(&mut sim, &map, &Default::default(), None, None, &mut rng);
        assert_eq!(sim.fleet(navy).unwrap().system_id, here);
        // At it: through, and after the enemy there.
        let Some(Order::Cross { at, .. }) = sim.fleet(navy).unwrap().order.clone() else { unreachable!() };
        sim.fleets.iter_mut().find(|f| f.id == navy).unwrap().position = at;
        cross_jumps(&mut sim, &map, &Default::default(), None, None, &mut rng);
        let f = sim.fleet(navy).unwrap();
        assert_eq!(f.system_id, there);
        assert!(matches!(f.order, Some(Order::Strike { target, .. }) if target == enemy), "{:?}", f.order);
        assert!(sim.ships.iter().filter(|s| s.fleet == navy).all(|s| s.system_id == there));
        assert_eq!(sim.jumps.len(), 2, "a flash out and a flash in");
        // Nothing gets through a jump it is on screen at.
        let mut sim2 = WorldSimulation::default();
        let mut f = SimFleet::new(FleetKind::BattleGroup, ours, here, at, home, 20_000.0, 60.0);
        f.order = Some(Order::Cross { to: there, name: String::new(), at, foe: theirs, left: 60.0 });
        let id = sim2.add_fleet(f, vec![ship(here, ours, at)]);
        cross_jumps(&mut sim2, &map, &[id].into_iter().collect(), None, None, &mut rng);
        assert_eq!(sim2.fleet(id).unwrap().system_id, here);
    }

    #[test]
    fn strikes_go_for_the_enemy_in_the_same_system_and_never_the_harbour() {
        use crate::ai_ship::components::{SimulatedShip, WorldSimulation};
        let map = galaxy();
        let (here, ours, _, theirs) = front(&map);
        let def = |id: u32| map.systems.iter().find(|s| s.id == id).unwrap();
        let mut rng = rand::rngs::StdRng::seed_from_u64(4);
        let mut sim = WorldSimulation::default();
        let at = def(here).local_center + Vec2::new(150_000.0, 0.0);
        let ship = |sys: u32, faction: AiShipType, at: Vec2| SimulatedShip::patrolling(sys, faction, at, at, 9_000.0, 80.0);
        let navy = sim.add_fleet(SimFleet::new(FleetKind::BattleGroup, ours, here, at, at, 20_000.0, 60.0), vec![ship(here, ours, at)]);
        let them = at + Vec2::new(60_000.0, 0.0);
        let enemy = sim.add_fleet(SimFleet::new(FleetKind::Patrol, theirs, here, them, them, 20_000.0, 90.0), vec![ship(here, theirs, them)]);
        let mut struck = false;
        for _ in 0..60 {
            for f in sim.fleets.iter_mut() {
                f.order = None;
            }
            assign_orders(&mut sim, &map, |id| id == here, &mut rng);
            if let Some(Order::Strike { target, .. }) = sim.fleet(navy).unwrap().order {
                assert_eq!(target, enemy);
                struck = true;
                break;
            }
        }
        assert!(struck);
        // Haven's system: nobody is given anything there.
        let haven = map.systems.iter().find(|s| crate::ai_ship::simulation::safe_harbour(s)).unwrap();
        let mut sim = WorldSimulation::default();
        let a = haven.local_center + Vec2::new(150_000.0, 0.0);
        sim.add_fleet(SimFleet::new(FleetKind::BattleGroup, ours, haven.id, a, a, 20_000.0, 60.0), vec![ship(haven.id, ours, a)]);
        assert_eq!(assign_orders(&mut sim, &map, |id| id == haven.id, &mut rng), 0);
    }

    #[test]
    fn an_old_save_with_no_order_loads() {
        let f = fleet(FleetKind::Patrol, Vec2::ZERO);
        let mut json = serde_json::to_value(&f).unwrap();
        json.as_object_mut().unwrap().remove("order");
        let back: SimFleet = serde_json::from_value(json).unwrap();
        assert!(back.order.is_none());
    }
}
