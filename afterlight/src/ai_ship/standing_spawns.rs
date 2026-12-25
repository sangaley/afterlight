//! Your reputation follows you around.
//!
//! What a faction thinks of you now decides who comes looking:
//!
//! - **Hunters.** A faction that counts you Hostile, and holds or borders the
//!   system you're in, sends a hunter wing after you every so often: two
//!   ships at the edge of hostility, five and a capital when it truly hates
//!   you. They come in from beyond sight, straight for you, and give up after
//!   a while.
//! - **An escort.** In the space of a faction you're allied with (or of a
//!   trading faction you're allied with, whose ally then flies it), a few of
//!   its line ships form up on you and fight whoever fights you. Its patrols
//!   nearby answer when you're attacked, too.
//! - **A war fleet.** A big blow to a faction (a station, a capital ship: a
//!   drop of 20 standing or more at once) brings a battle group to the
//!   system you're in.
//!
//! All three are ordinary fleets in the world simulation with a mission on
//! them (`fleet::Mission`), so the block budget, saving and off-screen
//! fighting treat them like any other.

use bevy::prelude::*;
use rand::Rng;

use super::components::*;
use super::fleet::{self, FleetKind, FleetMember, Mission};
use crate::components::Ship;
use crate::diplomacy::{FactionStanding, StandingTier};

use super::simulation::{arrival_point, ARRIVAL_RANGE};
/// First hunt after this long in a system with a faction that hates you.
const FIRST_HUNT: f32 = 240.0;
/// Then one every this long, give or take.
const HUNT_EVERY: std::ops::Range<f32> = 360.0..600.0;
/// A hunt or war fleet that hasn't found you by then goes home.
const HUNT_LASTS: f32 = 900.0;
/// A standing drop this big in one go is a provocation.
pub const PROVOCATION: f32 = 20.0;
/// No second war fleet from the same faction within this long.
const WAR_FLEET_COOLDOWN: f32 = 600.0;
/// How fast a fleet sent after (or with) you travels off-screen. It was
/// 150, slower than you drift: a hunt that started 54 km off never closed.
const MISSION_CRUISE: f32 = super::simulation::TRANSIT_CRUISE;
/// An escort holds station this far behind you.
const ESCORT_BEHIND: f32 = 2_500.0;
/// Your distress reaches an ally's ships this far off.
const ALLY_HEARS_YOU: f32 = 12_000.0;

/// An escort ship flying with you.
#[derive(Component, Clone, Copy, Debug)]
pub struct PlayerEscort;

/// A ship of a hunter wing or war fleet: it came for you, so it goes for you
/// whatever its faction's own habits (the Corpse Stars only ram what enters
/// their deep zone, say).
#[derive(Component, Clone, Copy, Debug)]
pub struct Hunter;

#[derive(Resource, Default)]
pub struct StandingSpawns {
    /// Seconds until each faction may hunt you again.
    hunt_clock: Vec<(AiShipType, f32)>,
    war_clock: Vec<(AiShipType, f32)>,
    /// The system an escort was last sent in (one per visit).
    escorted_in: Option<u32>,
    /// The system the clocks were counting for.
    system: Option<u32>,
    /// Factions that would have hunted you in a harbour, and are waiting
    /// for you to leave it: their next hunt comes soon after you do.
    waiting: Vec<AiShipType>,
    /// Factions whose war fleet is owed, the same way.
    war_waiting: Vec<AiShipType>,
}

/// A faction that waited for you outside a harbour hunts you this soon
/// after you come where it can.
const WAITED_HUNT: f32 = 60.0;

/// Who may hunt you here, now. In a harbour, nobody: whoever would have is
/// put on `waiting` instead, to come for you when you leave.
pub fn hunters_here(harbour: bool, hunters: Vec<AiShipType>, waiting: &mut Vec<AiShipType>) -> Vec<AiShipType> {
    if !harbour {
        return hunters;
    }
    for faction in hunters {
        if !waiting.contains(&faction) {
            waiting.push(faction);
        }
    }
    Vec::new()
}

/// How long until a faction's first hunt in a system: the usual wait, or
/// much less for one that has been waiting for you.
pub fn hunt_start(waited: bool, usual: f32) -> f32 {
    if waited { usual.min(WAITED_HUNT) } else { usual }
}

/// AFTERLIGHT_HUNT_FIRST=<seconds>: the first hunt comes this soon (test switch).
fn first_hunt() -> f32 {
    std::env::var("AFTERLIGHT_HUNT_FIRST").ok().and_then(|v| v.parse().ok()).unwrap_or(FIRST_HUNT)
}

fn clock(clocks: &mut Vec<(AiShipType, f32)>, f: AiShipType, start: f32) -> &mut f32 {
    if let Some(i) = clocks.iter().position(|(g, _)| *g == f) {
        return &mut clocks[i].1;
    }
    clocks.push((f, start));
    &mut clocks.last_mut().unwrap().1
}

/// How many hunters a faction sends, and whether a capital leads them:
/// more the more it hates you.
pub fn hunt_size(standing: f32) -> (usize, bool) {
    let hate = ((StandingTier::HOSTILE_BELOW - standing) / 60.0).clamp(0.0, 1.0);
    (2 + (hate * 3.0).round() as usize, hate > 0.7)
}

/// Hunters at most in the space of someone who is your friend, and no capital
/// with them: a warband of five with The Original at its head came for a ship
/// stripping a wreck in friendly Calder, two hours in.
const HUNT_AMONG_FRIENDS: usize = 3;

/// `hunt_size`, in the space of an owner who thinks this of you.
pub fn hunt_size_here(standing: f32, owner: Option<StandingTier>) -> (usize, bool) {
    let (size, capital) = hunt_size(standing);
    match owner {
        Some(StandingTier::Friendly | StandingTier::Allied) => (size.min(HUNT_AMONG_FRIENDS), false),
        _ => (size, capital),
    }
}

/// The hulls of a hunter wing.
fn hunter_hulls(faction: AiShipType, (size, capital): (usize, bool), rng: &mut impl Rng) -> Option<Vec<fleet::Hull>> {
    let mut held = fleet::Held::new();
    let mut hulls = if capital {
        fleet::compose(faction, FleetKind::BattleGroup, rng, &mut held).unwrap_or_default()
    } else {
        Vec::new()
    };
    while hulls.len() < size {
        let more = fleet::compose(faction, FleetKind::Raiders, rng, &mut held)
            .or_else(|| fleet::compose(faction, FleetKind::Patrol, rng, &mut held))?;
        hulls.extend(more);
    }
    hulls.truncate(size.max(if capital { 3 } else { 0 }));
    Some(hulls)
}

/// Where a fleet sent for you comes in: `ARRIVAL_RANGE` off, on the bearing
/// of the sender's own ground in this system if it has any (so a navy comes
/// from its base, not from nowhere), else from any side.
fn comes_from(
    system: Option<&crate::celestial::resources::StarSystemDef>,
    sender: AiShipType,
    you: Vec2,
    rng: &mut impl Rng,
) -> Vec2 {
    let theirs = system.filter(|s| s.faction.is_some_and(|o| o == sender || (o.is_trading() && o.ally() == Some(sender))));
    let bearing = theirs
        .map(|s| crate::celestial::galaxy::faction_cluster_center(s) - you)
        .and_then(|v| v.try_normalize())
        .unwrap_or_else(|| Vec2::from_angle(rng.gen_range(0.0..std::f32::consts::TAU)));
    let want = you + bearing * (ARRIVAL_RANGE + 1_000.0);
    match system {
        Some(system) => arrival_point(system, Some(you), want, 2_500.0),
        None => want,
    }
}

/// Put a mission fleet into the simulation: `hulls` jumping in at `at`,
/// headed for `target`.
pub fn send_fleet(
    sim: &mut WorldSimulation,
    faction: AiShipType,
    kind: FleetKind,
    hulls: &[fleet::Hull],
    system_id: u32,
    target: Vec2,
    at: Vec2,
    mission: Mission,
    rng: &mut impl Rng,
) -> u32 {
    let range = at.distance(target).max(1_000.0);
    sim.flash(system_id, at, true, faction);
    let (mut f, mut members) = fleet::new_fleet(faction, kind, hulls, system_id, at, target, range * 2.0, rng);
    f.heading = (target - at).to_angle();
    f.destination = target;
    f.mission = mission;
    // Sent for you: it comes at speed, not at its patrol pace.
    f.cruise = MISSION_CRUISE;
    if matches!(mission, Mission::Escort) {
        // Behind you, not on top of you: the whole formation sits back.
        for m in &mut members {
            m.slot.x -= ESCORT_BEHIND;
        }
    }
    sim.add_fleet(f, members)
}

/// Hunters and escorts, by standing, in the system you're in.
#[allow(clippy::too_many_arguments)]
pub fn standing_spawns(
    time: Res<Time>,
    mut state: ResMut<StandingSpawns>,
    mut sim: ResMut<WorldSimulation>,
    standing: Res<FactionStanding>,
    galaxy: Res<crate::celestial::resources::GalaxyMap>,
    streaming: Res<crate::celestial::resources::SystemStreamingManager>,
    player: Query<&Transform, With<Ship>>,
    detail_out: Query<(), With<crate::crew::eva_salvage::EvaSalvaging>>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
) {
    let Ok(player) = player.single() else { return };
    let player_pos = player.translation.truncate();
    let Some(system_id) = streaming.loaded_system else { return };
    let Some(system) = galaxy.systems.iter().find(|s| s.id == system_id) else { return };
    // Nobody hunts in the dark.
    if crate::narrative::front::is_taken(system) {
        return;
    }
    let dt = time.delta_secs();
    let mut rng = rand::thread_rng();
    let state: &mut StandingSpawns = &mut state;
    if state.system != Some(system_id) {
        // A new system: the clocks start over, and an escort can be sent.
        state.system = Some(system_id);
        state.hunt_clock.clear();
    }

    // Who's around: the owner and its neighbours. The bosses haunt rather
    // than hunt, and a trading faction hires its hunting out to its ally.
    let mut present: Vec<AiShipType> = system.faction.into_iter().collect();
    present.extend(crate::celestial::territory::border_factions(&galaxy, system_id));
    let hunters: Vec<AiShipType> = present
        .iter()
        .map(|f| f.ally().filter(|_| f.is_trading()).unwrap_or(*f))
        .filter(|f| standing.attacks_player(*f))
        .collect();
    // Not in a harbour: they wait outside it.
    let hunters = hunters_here(super::simulation::safe_harbour(system), hunters, &mut state.waiting);
    for faction in hunters {
        let waited = state.waiting.contains(&faction);
        let t = clock(&mut state.hunt_clock, faction, hunt_start(waited, first_hunt()));
        // The clock stands still while your people are out on a wreck: a haul
        // takes minutes, and every one was cut short by the next wing.
        if !detail_out.is_empty() {
            continue;
        }
        *t -= dt;
        if *t > 0.0 {
            continue;
        }
        *t = rng.gen_range(HUNT_EVERY);
        // One hunt at a time from a faction.
        let hunting = sim.fleets.iter().any(|f| f.faction == faction && matches!(f.mission, Mission::Hunt { .. }));
        if hunting {
            continue;
        }
        let Some(hulls) = hunter_hulls(faction, hunt_size_here(standing.value(faction), system.faction.map(|o| standing.tier(o))), &mut rng) else { continue };
        let at = comes_from(Some(system), faction, player_pos, &mut rng);
        let id = send_fleet(&mut sim, faction, FleetKind::Raiders, &hulls, system_id, player_pos, at, Mission::Hunt { left: HUNT_LASTS }, &mut rng);
        info!("STANDING hunt: {:?} sends fleet {id} ({} ships) at standing {:.0}{}", faction, hulls.len(), standing.value(faction), if waited { ", waited for you" } else { "" });
        state.waiting.retain(|f| *f != faction);
        notes.write(crate::events::ShowNotification {
            message: if waited {
                format!("A {} hunter wing was waiting for you to leave harbour ({} ships)", faction_display_name(faction), hulls.len())
            } else {
                format!("A {} hunter wing is on your trail ({} ships)", faction_display_name(faction), hulls.len())
            },
            notification_type: crate::events::NotificationType::Danger,
            duration: 5.0,
        });
    }

    // An escort, in allied space, once a visit.
    if state.escorted_in != Some(system_id) {
        if let Some(owner) = system.faction.filter(|f| standing.tier(*f) == StandingTier::Allied) {
            let flier = owner.ally().filter(|_| owner.is_trading()).unwrap_or(owner);
            let mut held = fleet::Held::new();
            if let Some(hulls) = fleet::compose(flier, FleetKind::StationGuard, &mut rng, &mut held) {
                let hulls: Vec<_> = hulls.into_iter().take(3).collect();
                state.escorted_in = Some(system_id);
                // From their own ground, a minute off: it was 12 km from
                // you, out of nothing.
                let at = comes_from(Some(system), flier, player_pos, &mut rng);
                let id = send_fleet(&mut sim, flier, FleetKind::Patrol, &hulls, system_id, player_pos, at, Mission::Escort, &mut rng);
                info!("STANDING escort: {:?} sends fleet {id} ({} ships)", flier, hulls.len());
                notes.write(crate::events::ShowNotification {
                    message: format!("{} ships are on their way to form up on you: an escort through their space", faction_display_name(flier)),
                    notification_type: crate::events::NotificationType::Success,
                    duration: 5.0,
                });
            }
        }
    }
}

/// How long you have been noticed in hostile space, and what has been sent.
#[derive(Resource, Default)]
pub struct Alarm {
    system: Option<u32>,
    level: f32,
    sent: usize,
}

/// What a hostile system sends as the alarm grows: (seconds you've been
/// there, what comes). A border sends a patrol, eventually. A capital sends
/// battle groups, and the first within a minute.
pub fn alarm_steps(depth: crate::celestial::territory::Depth) -> &'static [(f32, FleetKind)] {
    use crate::celestial::territory::Depth;
    match depth {
        Depth::Border => &[(150.0, FleetKind::Patrol)],
        Depth::Interior => &[(90.0, FleetKind::Patrol), (240.0, FleetKind::BattleGroup)],
        Depth::Capital => &[(45.0, FleetKind::BattleGroup), (150.0, FleetKind::BattleGroup), (300.0, FleetKind::BattleGroup)],
    }
}

/// In a system whose owner shoots on sight, the longer you stay the more of
/// its fleet comes for you. It forgets you as soon as you leave.
#[allow(clippy::too_many_arguments)]
pub fn raise_alarm(
    time: Res<Time>,
    mut alarm: ResMut<Alarm>,
    mut sim: ResMut<WorldSimulation>,
    standing: Res<FactionStanding>,
    galaxy: Res<crate::celestial::resources::GalaxyMap>,
    streaming: Res<crate::celestial::resources::SystemStreamingManager>,
    player: Query<&Transform, With<Ship>>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
) {
    let dt = time.delta_secs();
    let Ok(player) = player.single() else { return };
    let you = player.translation.truncate();
    if alarm.system != streaming.loaded_system {
        *alarm = Alarm { system: streaming.loaded_system, ..default() };
    }
    let Some(system) = streaming.loaded_system.and_then(|id| galaxy.systems.iter().find(|s| s.id == id)) else { return };
    if super::simulation::safe_harbour(system) || crate::narrative::front::is_taken(system) || crate::demo::skip_ai_ship_spawn() {
        return;
    }
    // Its own navy, or its ally's for a trading house.
    let Some(owner) = system.faction else { return };
    let sender = owner.ally().filter(|_| owner.is_trading()).unwrap_or(owner);
    if !standing.attacks_player(owner) && !standing.attacks_player(sender) {
        alarm.level = (alarm.level - dt).max(0.0);
        return;
    }
    alarm.level += dt;
    let depth = crate::celestial::territory::depth_of(&galaxy, system.id);
    let steps = alarm_steps(depth);
    let mut rng = rand::thread_rng();
    while alarm.sent < steps.len() && alarm.level >= steps[alarm.sent].0 {
        let (_, kind) = steps[alarm.sent];
        alarm.sent += 1;
        let mut held = fleet::held_for(depth);
        let hulls = fleet::compose(sender, kind, &mut rng, &mut held)
            .or_else(|| fleet::compose(sender, FleetKind::Patrol, &mut rng, &mut fleet::held_for(depth)));
        let Some(hulls) = hulls else { continue };
        let at = comes_from(Some(system), sender, you, &mut rng);
        let id = send_fleet(&mut sim, sender, kind, &hulls, system.id, you, at, Mission::Hunt { left: HUNT_LASTS }, &mut rng);
        info!("ALARM {:?} in system {} ({:?}) after {:.0} s: sends fleet {id}, {} ships", sender, system.id, depth, alarm.level, hulls.len());
        notes.write(crate::events::ShowNotification {
            message: if alarm.sent == 1 {
                format!("The {} know you're here: ships are coming ({})", faction_display_name(sender), hulls.len())
            } else {
                format!("More {} ships are coming for you ({})", faction_display_name(sender), hulls.len())
            },
            notification_type: crate::events::NotificationType::Danger,
            duration: 5.0,
        });
    }
}

/// A big blow to a faction brings a war fleet to the system you're in.
pub fn war_fleets(
    time: Res<Time>,
    mut state: ResMut<StandingSpawns>,
    mut sim: ResMut<WorldSimulation>,
    mut standing: ResMut<FactionStanding>,
    streaming: Res<crate::celestial::resources::SystemStreamingManager>,
    galaxy: Res<crate::celestial::resources::GalaxyMap>,
    player: Query<&Transform, With<Ship>>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
) {
    let dt = time.delta_secs();
    for (_, t) in &mut state.war_clock {
        *t -= dt;
    }
    // Only touch standing when there is something to take: a mutable borrow
    // marks it changed, and every frame of that made the diplomacy window
    // rebuild itself every frame.
    if standing.provocations.is_empty() && state.war_waiting.is_empty() {
        return;
    }
    let mut provoked: Vec<AiShipType> =
        if standing.provocations.is_empty() { Vec::new() } else { std::mem::take(&mut standing.provocations) };
    let (Ok(player), Some(system_id)) = (player.single(), streaming.loaded_system) else { return };
    let system = galaxy.systems.iter().find(|s| s.id == system_id);
    // Into the dark, nobody follows.
    if system.is_some_and(crate::narrative::front::is_taken) {
        return;
    }
    // Into a harbour, nobody follows either: the fleet is owed, and comes
    // when you leave.
    if system.is_some_and(super::simulation::safe_harbour) {
        for faction in provoked {
            if !state.war_waiting.contains(&faction) {
                state.war_waiting.push(faction);
            }
        }
        return;
    }
    for faction in std::mem::take(&mut state.war_waiting) {
        if !provoked.contains(&faction) {
            provoked.push(faction);
        }
    }
    let player_pos = player.translation.truncate();
    let mut rng = rand::thread_rng();
    for faction in provoked {
        // A trading faction sends its ally; the bosses don't send anyone.
        let sender = faction.ally().filter(|_| faction.is_trading()).unwrap_or(faction);
        if matches!(sender, AiShipType::EternalHegemony | AiShipType::Shepherd | AiShipType::TheSilence) {
            continue;
        }
        let t = clock(&mut state.war_clock, sender, 0.0);
        if *t > 0.0 {
            continue;
        }
        *t = WAR_FLEET_COOLDOWN;
        let mut held = fleet::Held::new();
        let hulls = fleet::compose(sender, FleetKind::BattleGroup, &mut rng, &mut held).or_else(|| {
            let mut a = fleet::compose(sender, FleetKind::Patrol, &mut rng, &mut held)?;
            a.extend(fleet::compose(sender, FleetKind::Patrol, &mut rng, &mut held)?);
            Some(a)
        });
        let Some(hulls) = hulls else { continue };
        let at = comes_from(system, sender, player_pos, &mut rng);
        let id = send_fleet(&mut sim, sender, FleetKind::BattleGroup, &hulls, system_id, player_pos, at, Mission::Hunt { left: HUNT_LASTS }, &mut rng);
        info!("STANDING war fleet: {:?} sends fleet {id} ({} ships)", sender, hulls.len());
        notes.write(crate::events::ShowNotification {
            message: format!("The {} has sent a war fleet after you", faction_display_name(sender)),
            notification_type: crate::events::NotificationType::Danger,
            duration: 6.0,
        });
    }
}

/// Your escort fights whoever is fighting you, and so do your allies'
/// patrols nearby: any ship engaging you is everyone's target.
pub fn allies_defend_player(
    player: Query<(Entity, &Transform), With<Ship>>,
    mut ships: Query<(Entity, &Transform, &AiShipType, &AiShipBehavior, &AiShipTarget, &mut AiShipState, Has<PlayerEscort>), With<AiShip>>,
    standing: Res<FactionStanding>,
) {
    let Ok((player, player_tf)) = player.single() else { return };
    let player_pos = player_tf.translation.truncate();
    let attacker = ships
        .iter()
        .filter(|(_, _, _, b, t, s, _)| **b == AiShipBehavior::Engaging && t.entity == Some(player) && !s.is_destroyed)
        .min_by(|a, b| a.1.translation.truncate().distance(player_pos).total_cmp(&b.1.translation.truncate().distance(player_pos)))
        .map(|(e, ..)| e);
    let Some(attacker) = attacker else { return };
    for (e, tf, faction, _, _, mut state, escort) in ships.iter_mut() {
        if e == attacker || state.is_destroyed || !faction_fights(*faction) {
            continue;
        }
        let ally = standing.tier(*faction) == StandingTier::Allied;
        let near = tf.translation.truncate().distance(player_pos) < ALLY_HEARS_YOU;
        if escort || (ally && near) {
            state.alert_target = Some(attacker);
            state.alert_timer = state.alert_timer.max(4.0);
        }
    }
}

/// Mission fleets off-screen: hunters and war fleets steer for you and give
/// up in time; an escort keeps with you, and leaves when you leave its space
/// or its faction stops being your ally.
pub fn tick_missions(
    time: Res<Time>,
    mut sim: ResMut<WorldSimulation>,
    standing: Res<FactionStanding>,
    galaxy: Res<crate::celestial::resources::GalaxyMap>,
    streaming: Res<crate::celestial::resources::SystemStreamingManager>,
    player: Query<&Transform, With<Ship>>,
    mut commands: Commands,
    escorts: Query<(Entity, &FleetMember), Or<(With<PlayerEscort>, With<Hunter>)>>,
) {
    let dt = time.delta_secs();
    let player_pos = player.single().ok().map(|t| t.translation.truncate());
    let sim: &mut WorldSimulation = &mut sim;
    let live: std::collections::HashSet<u32> =
        sim.ships.iter().filter(|s| s.spawned && s.fleet != 0).map(|s| s.fleet).collect();
    let mut done: Vec<u32> = Vec::new();
    for f in sim.fleets.iter_mut() {
        match &mut f.mission {
            Mission::None => {}
            Mission::Hunt { left } => {
                *left -= dt;
                if *left <= 0.0 || streaming.loaded_system != Some(f.system_id) {
                    done.push(f.id);
                } else if let Some(p) = player_pos {
                    f.destination = p;
                    f.home_zone = p;
                }
            }
            Mission::Scavenge { left } => {
                *left -= dt;
                if *left <= 0.0 {
                    done.push(f.id);
                }
            }
            Mission::Escort => {
                let owner = galaxy.systems.iter().find(|s| s.id == f.system_id).and_then(|s| s.faction);
                let still = owner.is_some_and(|o| standing.tier(o) == StandingTier::Allied);
                if streaming.loaded_system != Some(f.system_id) || !still {
                    done.push(f.id);
                } else if let Some(p) = player_pos {
                    f.destination = p;
                    f.home_zone = p;
                }
            }
        }
    }
    for id in done {
        if live.contains(&id) {
            // On screen: its business here is done, and it leaves by the
            // nearest jump. It used to become one more fleet of the system,
            // homed on wherever you had last been.
            if let Some(f) = sim.fleets.iter_mut().find(|f| f.id == id) {
                f.mission = Mission::None;
                if let Some(system) = galaxy.systems.iter().find(|s| s.id == f.system_id) {
                    f.depart = Some(super::simulation::depart_point(&galaxy, system, f.position));
                }
            }
            for (e, m) in escorts.iter() {
                if m.fleet == id {
                    commands.entity(e).try_remove::<(PlayerEscort, Hunter)>();
                }
            }
        } else {
            sim.remove_fleet(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunts_grow_with_hate() {
        let (small, cap_small) = hunt_size(-41.0);
        let (big, cap_big) = hunt_size(-100.0);
        assert_eq!((small, cap_small), (2, false));
        assert_eq!((big, cap_big), (5, true));
        // Among friends, fewer come and no capital; anywhere else, all of it.
        assert_eq!(hunt_size_here(-100.0, Some(StandingTier::Friendly)), (3, false));
        assert_eq!(hunt_size_here(-41.0, Some(StandingTier::Allied)), (2, false));
        assert_eq!(hunt_size_here(-100.0, Some(StandingTier::Neutral)), (5, true));
        assert_eq!(hunt_size_here(-100.0, None), (5, true));
    }

    #[test]
    fn a_hunter_wing_is_the_size_its_hate_says() {
        let mut rng = rand::thread_rng();
        for standing in [-45.0, -70.0, -100.0] {
            let hulls = hunter_hulls(AiShipType::TerranHegemony, hunt_size(standing), &mut rng).unwrap();
            let (size, capital) = hunt_size(standing);
            assert!(hulls.len() >= size.min(3) && hulls.len() <= size.max(3), "{standing}: {} hulls", hulls.len());
            if capital {
                assert!(hulls.iter().any(|&(f, c)| fleet::role_of(f, c) == crate::ai_ship::roster::ClassRole::Capital));
            }
        }
    }

    /// In a harbour nobody hunts; whoever would have is remembered, and
    /// comes soon after you leave.
    #[test]
    fn no_hunt_starts_in_a_harbour_and_the_hunters_wait_outside() {
        use AiShipType::*;
        let mut waiting = Vec::new();
        assert!(hunters_here(true, vec![CorpseStars, BrokenChoir], &mut waiting).is_empty());
        assert_eq!(waiting, vec![CorpseStars, BrokenChoir]);
        // Still there a second later: remembered once, not twice.
        assert!(hunters_here(true, vec![CorpseStars], &mut waiting).is_empty());
        assert_eq!(waiting.len(), 2);
        // Out of it, they hunt, and the one that waited comes soon.
        assert_eq!(hunters_here(false, vec![CorpseStars], &mut waiting), vec![CorpseStars]);
        assert_eq!(hunt_start(true, FIRST_HUNT), WAITED_HUNT);
        assert_eq!(hunt_start(false, FIRST_HUNT), FIRST_HUNT);
        // A test run asking for a hunt sooner still gets it sooner.
        assert_eq!(hunt_start(true, 20.0), 20.0);
    }

    /// The deeper in hostile ground, the sooner and the more comes for you.
    #[test]
    fn the_alarm_comes_sooner_and_heavier_the_deeper_you_are() {
        use crate::celestial::territory::Depth;
        let first = |d: Depth| alarm_steps(d)[0].0;
        assert!(first(Depth::Capital) < first(Depth::Interior) && first(Depth::Interior) < first(Depth::Border));
        assert!(first(Depth::Capital) <= 60.0, "a capital takes more than a minute to notice you");
        assert!(alarm_steps(Depth::Capital).len() > alarm_steps(Depth::Border).len());
        assert!(alarm_steps(Depth::Border).iter().all(|(_, k)| *k != FleetKind::BattleGroup), "a border has no battle group to send");
        for d in [Depth::Border, Depth::Interior, Depth::Capital] {
            assert!(alarm_steps(d).windows(2).all(|w| w[0].0 < w[1].0));
        }
    }

    #[test]
    fn an_escort_sits_behind_you() {
        let mut sim = WorldSimulation::default();
        let mut rng = rand::thread_rng();
        let hulls = fleet::hulls_of(AiShipType::TerranHegemony, &[crate::ai_ship::roster::intern("halberd")]);
        let id = send_fleet(&mut sim, AiShipType::TerranHegemony, FleetKind::Patrol, &hulls, 1, Vec2::ZERO, Vec2::new(60_000.0, 0.0), Mission::Escort, &mut rng);
        let ship = sim.ships.iter().find(|s| s.fleet == id).unwrap();
        assert!(ship.slot.x <= -ESCORT_BEHIND);
        assert_eq!(sim.fleet(id).unwrap().destination, Vec2::ZERO);
    }
}
