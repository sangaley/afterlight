use bevy::prelude::*;
use crate::components::{Ship, Velocity};
use crate::events::{ShowNotification, NotificationType};
use crate::resources::FuelState;
use super::components::*;
use super::resources::*;
use super::events::*;
use super::far_end::CHARGE_S;
use super::galaxy;

// Interstellar warp cost, scaled by galaxy-map distance (t = dist /
// GALAXY_RADIUS, 0..1) — deliberately separate from the G-key local warp
// dash (ui/mod.rs's WARP_DASH_* constants): that's a same-system reposition
// bounded by a ~600k-unit local map, this is a jump across the whole
// galaxy, orders of magnitude larger. Strawman numbers, tune by feel.
// Cost rises with the SQUARE of distance, and a full-radius jump deliberately
// costs more than a full tank.
//
// It used to be linear and capped at 500 of a 1500 tank, which meant a
// minute-one player could click the far edge of the galaxy map, wait four
// seconds, and arrive parked beside a station in the hardest territory in the
// game. Crossing the galaxy was not a cost, it was a menu.
//
// Squared keeps neighbours cheap and makes the edge unreachable in one go:
//   t=0.2  ->  144 fuel      a hop to a neighbour, trivial
//   t=0.5  ->  480 fuel      a real commitment, a third of a tank
//   t=0.8  -> 1104 fuel      most of everything you have
//   t=1.0  -> 1680 fuel      more than a tank: impossible in one jump
// So reaching the far systems means staging through the middle ones, which
// are exactly the ones that get progressively more dangerous.

// How long a jump charges is not a matter of distance: it lasts as long as
// the place it goes to takes to load (celestial::far_end), and at least
// far_end::CHARGE_S.
//
// It has been tuned by distance several times -- 6-60s, 1-4s, 1-8s, 4-18s --
// and every one of them either made you wait for a place that was ready or
// put you out in one that wasn't. What is kept from that: the shortest jump
// is longer than the longest dash (`ui::WARP_DASH_MAX_CHARGE`, 3s), or the
// two drives would invert. `ui::warp_pacing_tests` pins it.
pub(crate) const INTERSTELLAR_BASE_FUEL: f32 = 80.0;
pub(crate) const INTERSTELLAR_MAX_EXTRA_FUEL: f32 = 1600.0;

// pub(crate): reused by the galaxy map's cost preview, so the sidebar shows
// the exact number the jump will actually use.
pub(crate) fn interstellar_fuel_cost(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    INTERSTELLAR_BASE_FUEL + t * t * INTERSTELLAR_MAX_EXTRA_FUEL
}

pub(crate) fn target_galaxy_pos(galaxy_map: &GalaxyMap, target: GalaxyWarpTarget) -> Option<Vec2> {
    match target {
        GalaxyWarpTarget::System(id) => galaxy_map.systems.iter().find(|s| s.id == id).map(|s| s.galaxy_pos),
        GalaxyWarpTarget::BlindPoint(pos) => Some(pos),
    }
}

/// The warp key (G, or V -- `ui::warp_key_pressed`) charges a jump toward
/// whatever the galaxy map has set as the pending target
/// (PendingGalaxyWarpTarget) — a known system, or a blind point in space
/// with nothing confirmed there (the galaxy map is clickable anywhere, not
/// just discovered pips — see ui/mod.rs). With no galaxy target the same key
/// dashes within the system instead (ui::warp_dash_input). Press once and
/// the charge runs on its own, until the far end has mostly loaded
/// (celestial::far_end); press again to cancel early. Fuel cost scales with
/// galaxy-map distance to the target.
/// How far past a station's structure a warp drops your ship's root.
///
/// Must stay inside `home_base::DOCK_MARGIN` or arriving "at a station" means
/// arriving next to one you still have to fly to — which is the whole point
/// of landing here. Enough standoff that the hull doesn't materialise inside
/// the structure: the starter's hull reaches ~1,100 from its root.
pub const STATION_ARRIVAL_STANDOFF: f32 = 1_400.0;

pub fn warp_input_system(
    mut commands: Commands,
    keyboard: Res<ButtonInput<KeyCode>>,
    time: Res<Time<Virtual>>,
    galaxy_map: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    pending: Res<PendingGalaxyWarpTarget>,
    mut fuel_state: ResMut<FuelState>,
    ship_query: Query<(Entity, Has<crate::ui::MapWarpCharging>), (With<Ship>, Without<WarpCharging>)>,
    mut charging_query: Query<(Entity, &mut WarpCharging), With<Ship>>,
    mut notifications: MessageWriter<ShowNotification>,
    mut jump_events: MessageWriter<WarpJumpStarted>,
    (ward, overheard): (Option<Res<crate::narrative::ward::WardState>>, Option<ResMut<crate::narrative::news::Overheard>>),
    preload: Option<ResMut<WarpPreload>>,
    site: Option<Res<crate::narrative::site::SitePlace>>,
    docking: Option<Res<crate::world::docking::Docking>>,
    mut go: ResMut<crate::ui::WarpGo>,
) {
    let bringing_in = docking.is_some_and(|d| d.bringing_in());
    // The map's Jump button, or G at a berth, is the same as pressing the key.
    let asked = go.0 && pending.0.is_some();
    if asked {
        go.0 = false;
    }
    // The key starts the charge and it runs on its own from there — no need
    // to hold it through the whole charge. A second press while
    // already charging cancels instead.
    if crate::ui::warp_key_pressed(&keyboard) || asked {
        if let Ok((entity, _)) = charging_query.single() {
            commands.entity(entity).remove::<WarpCharging>();
            notifications.write(ShowNotification {
                message: "Warp cancelled.".into(),
                notification_type: NotificationType::Info,
                duration: 2.0,
            });
        } else if let Ok((ship_entity, dash_charging)) = ship_query.single() {
            // No star picked, or a dash already spinning up: the key is the
            // local dash's (ui::warp_dash_input), and so is "no destination".
            let Some(target) = pending.0.filter(|_| !dash_charging) else { return };
            if bringing_in {
                notifications.write(ShowNotification {
                    message: "No jump while the station brings the ship in - F skips to the berth.".into(),
                    notification_type: NotificationType::Warning,
                    duration: 3.0,
                });
                return;
            }
            let Some(target_pos) = target_galaxy_pos(&galaxy_map, target) else { return };
            // Into the dark only with a working Dark Ward aboard.
            if let GalaxyWarpTarget::System(id) = target {
                if !crate::narrative::ward::may_enter(&galaxy_map, id, ward.as_ref().is_some_and(|w| w.aboard)) {
                    // The drive finds out before you do: if you hadn't heard,
                    // this is how (narrative::news).
                    let sys = galaxy_map.systems.iter().find(|s| s.id == id);
                    let unheard = sys.is_some_and(|s| s.heard.taken_at.is_none());
                    let message = match sys {
                        Some(s) if unheard => format!("The drive won't take you. Something is wrong at {}.", s.name),
                        _ => format!("The warp drive won't jump into the dark. {}", crate::narrative::ward::missing(ward.as_deref())),
                    };
                    if unheard {
                        if let Some(mut heard) = overheard {
                            heard.0.push(id);
                        }
                    }
                    notifications.write(ShowNotification {
                        message,
                        notification_type: NotificationType::Warning,
                        duration: 5.0,
                    });
                    return;
                }
            }

            // The summit site is in the dark as well, though it is open
            // space: the same rule (narrative::site).
            if !crate::narrative::site::may_jump(site.as_ref().and_then(|s| s.0), target, ward.as_ref().is_some_and(|w| w.aboard)) {
                notifications.write(ShowNotification {
                    message: format!("The warp drive won't jump into the tear. {}", crate::narrative::ward::missing(ward.as_deref())),
                    notification_type: NotificationType::Warning,
                    duration: 5.0,
                });
                return;
            }

            let dist = streaming.current_galaxy_pos.distance(target_pos);
            // The drive goes so far and no further: a far place takes several
            // jumps, through other people's space. One tank used to reach
            // nine tenths of the galaxy, a hostile capital included.
            let reach = drive_reach(fuel_state.drive, &galaxy_map);
            if dist > reach {
                notifications.write(ShowNotification {
                    message: format!(
                        "Beyond the jump drive's reach ({:.1} of {:.1}). Go by way of a nearer system, or refit the drive at a shipyard.",
                        dist / 1_000_000.0,
                        reach / 1_000_000.0
                    ),
                    notification_type: NotificationType::Warning,
                    duration: 4.0,
                });
                return;
            }
            if dist < 1.0 {
                notifications.write(ShowNotification {
                    message: "Already there.".into(),
                    notification_type: NotificationType::Info,
                    duration: 2.5,
                });
                return;
            }

            let t = dist / galaxy::GALAXY_RADIUS;
            let fuel_cost = interstellar_fuel_cost(t);
            if fuel_state.current_fuel < fuel_cost {
                notifications.write(ShowNotification {
                    message: format!("Not enough fuel for the jump ({:.0} needed, {:.0} available).", fuel_cost, fuel_state.current_fuel),
                    notification_type: NotificationType::Warning,
                    duration: 3.0,
                });
                return;
            }
            let target_desc = match target {
                GalaxyWarpTarget::System(id) => galaxy_map.systems.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default(),
                GalaxyWarpTarget::BlindPoint(_) => "uncharted space".to_string(),
            };

            commands.entity(ship_entity).insert(WarpCharging {
                target,
                fuel_cost,
                charge_timer: Timer::from_seconds(CHARGE_S, TimerMode::Once),
                until_loaded: true,
            });

            notifications.write(ShowNotification {
                message: format!("Warp drive charging toward {target_desc}... (G again to cancel)"),
                notification_type: NotificationType::Info,
                duration: CHARGE_S + 1.0,
            });
        }
    }

    // Tick charge timer
    if let Ok((entity, mut charging)) = charging_query.single_mut() {
        // Called in to a berth while it charged: the jump is off, and costs
        // nothing.
        if bringing_in {
            commands.entity(entity).remove::<WarpCharging>();
            notifications.write(ShowNotification {
                message: "Jump cancelled: the station has the ship.".into(),
                notification_type: NotificationType::Info,
                duration: 3.0,
            });
            return;
        }
        let before = charging.charge_timer.fraction();
        let done = match preload.as_ref().filter(|_| charging.until_loaded) {
            // As far along as the loading at the far end, which starts to be
            // counted once the preload has this jump in hand.
            Some(p) if p.target == Some(charging.target) => {
                let at = p.far.charge(before, super::far_end::real_seconds(&time));
                charging.charge_timer.set_elapsed(std::time::Duration::from_secs_f32(at * CHARGE_S));
                at >= 1.0
            }
            Some(_) => false,
            None => {
                charging.charge_timer.tick(time.delta());
                charging.charge_timer.is_finished()
            }
        };

        // Progress notification, once: on the frame the charge crosses half.
        // It was a 50-55% window, which every frame inside it re-announced --
        // a dozen "Warp drive at 50%..." per jump stacked up the notices.
        let pct = charging.charge_timer.fraction();
        if crossed_halfway(before, pct) {
            notifications.write(ShowNotification {
                message: "Warp drive at 50%...".into(),
                notification_type: NotificationType::Warning,
                duration: 1.5,
            });
        }

        // Jump when charge completes
        if done {
            let target = charging.target;
            fuel_state.current_fuel = (fuel_state.current_fuel - charging.fuel_cost).max(0.0);
            commands.entity(entity).remove::<WarpCharging>();
            if let Some(mut preload) = preload {
                preload.jumping = true;
            }

            jump_events.write(WarpJumpStarted { target });
        }
    }
}

/// Execute the warp jump. A System target loads that system deterministically
/// (as before). A BlindPoint target either snaps to arriving at a real
/// system if one is within SNAP_TOLERANCE of it, or lands in genuinely
/// empty space — nothing spawns, loaded_system becomes None, but the
/// player still has a real local position and Warm neighbors keep ticking
/// based on proximity to that point. Either way, unloads the old system
/// first and refreshes Warm neighbors around the new position.
pub fn execute_warp_jump(
    mut commands: Commands,
    fx: Res<crate::vfx::effect_textures::EffectTextures>,
    mut jump_events: MessageReader<WarpJumpStarted>,
    mut galaxy: ResMut<GalaxyState>,
    mut galaxy_map: ResMut<GalaxyMap>,
    mut streaming: ResMut<SystemStreamingManager>,
    // The galaxy-map target, and the local G-dash target: a point in the
    // system being left, meaningless in the one arrived at.
    pending: (ResMut<PendingGalaxyWarpTarget>, ResMut<crate::ui::PendingWarpTarget>),
    celestial_query: Query<(Entity, &StarSystemMember)>,
    mut ship_query: Query<(&mut Transform, &mut Velocity), With<Ship>>,
    mut notifications: MessageWriter<ShowNotification>,
    mut completed_events: MessageWriter<WarpJumpCompleted>,
    spawn_assets: (Res<crate::vfx::procedural_textures::CelestialTextures>, Res<AssetServer>, Res<LootedPois>),
    time: Res<Time>,
    mut sim: ResMut<crate::ai_ship::components::WorldSimulation>,
    standing: Res<crate::diplomacy::FactionStanding>,
    preload: Option<ResMut<WarpPreload>>,
) {
    let mut no_preload = WarpPreload::default();
    let mut preload_res = preload;
    let preload: &mut WarpPreload = match preload_res.as_deref_mut() {
        Some(p) => p,
        None => &mut no_preload,
    };
    let (mut pending, mut dash_target) = pending;
    let (textures, asset_server, looted) = spawn_assets;
    for event in jump_events.read() {
        let Ok((mut ship_transform, mut ship_velocity)) = ship_query.single_mut() else {
            continue;
        };

        let now = time.elapsed_secs_f64();

        // Loaded while the drive charged (preload_warp_destination): where
        // to come out, and the system already spawned. Otherwise worked out
        // and loaded now.
        let ready = (preload.target == Some(event.target) && preload.arrival.is_some()).then(|| std::mem::take(preload));
        *preload = WarpPreload::default();
        let (resolved_system_id, arrival_pos, ready_info) = match ready {
            Some(p) => (p.system, p.arrival.unwrap_or_default(), p.info),
            None => {
                let from = streaming.current_galaxy_pos;
                let (id, at) = plan_arrival(&galaxy_map, event.target, |d| d.faction.is_some_and(|f| standing.attacks_player(f)), from);
                (id, at, None)
            }
        };

        if let Some(old_id) = streaming.loaded_system.filter(|old| Some(*old) != resolved_system_id) {
            galaxy::unload_system(&mut commands, &celestial_query, &mut galaxy_map, old_id, now);
        }

        let (new_galaxy_pos, arrival_name) = if let Some(new_id) = resolved_system_id {
            let system_info = match ready_info {
                Some(info) => info,
                None => {
                    let Some(info) = galaxy::load_system(&mut commands, &asset_server, &textures, &mut galaxy_map, new_id, now, &looted) else {
                        continue;
                    };
                    info
                }
            };
            let Some(def) = galaxy_map.systems.iter().find(|s| s.id == new_id) else { continue };
            let galaxy_pos = def.galaxy_pos;
            let name = def.name.clone();
            ship_transform.translation.x = arrival_pos.x;
            ship_transform.translation.y = arrival_pos.y;

            streaming.loaded_system = Some(new_id);
            galaxy.systems.push(system_info);
            galaxy.current_system = new_id;

            (galaxy_pos, name)
        } else {
            // Genuinely empty space — nothing to spawn, nothing to load.
            let GalaxyWarpTarget::BlindPoint(pos) = event.target else { continue };
            ship_transform.translation.x = arrival_pos.x;
            ship_transform.translation.y = arrival_pos.y;
            streaming.loaded_system = None;

            (pos, "uncharted space".to_string())
        };

        ship_velocity.0 = Vec2::ZERO; // Kill momentum on arrival
        streaming.current_galaxy_pos = new_galaxy_pos;
        streaming.warm_systems = galaxy::nearest_neighbors_to_pos(&galaxy_map, new_galaxy_pos, streaming.loaded_system, galaxy::WARM_NEIGHBOR_COUNT);
        pending.0 = None;
        // Left set, the next G press dashed toward a point that only meant
        // something in the old system -- across the new one, or into its sun.
        dash_target.0 = None;

        // First-ever visit populates a system's faction ships; a repeat
        // visit leaves whatever's left (however depleted by earlier combat)
        // exactly as it is — see ensure_system_population's doc comment.
        if let Some(new_id) = streaming.loaded_system {
            crate::ai_ship::simulation::ensure_system_population(&mut sim, &galaxy_map, new_id);
        }
        // The new neighbours are populated over the next frames, one a
        // frame (ai_ship::simulation::populate_warm_systems): all at once
        // they made the arrival frame 50+ ms.

        // Arrival burst. The departure end is in a system that is about to be
        // unloaded, so only this one is ever actually seen -- the jump itself
        // is a translation write, and without this the whole manoeuvre reads
        // as the starfield suddenly being different.
        let at = ship_transform.translation.truncate();
        crate::vfx::particles::spawn_warp_flash(
            &mut commands, &fx, at, 260.0, Color::srgb(0.45, 0.70, 1.0),
        );

        completed_events.write(WarpJumpCompleted { system_id: streaming.loaded_system });

        let hostile = streaming.loaded_system
            .and_then(|id| galaxy_map.systems.iter().find(|s| s.id == id))
            .is_some_and(|s| standing.system_hostile(s));
        notifications.write(if hostile {
            ShowNotification {
                message: format!("Arrived at {arrival_name} - HOSTILE SPACE, they attack on sight"),
                notification_type: NotificationType::Danger,
                duration: 6.0,
            }
        } else {
            ShowNotification {
                message: format!("Warp complete! Arrived at {}", arrival_name),
                notification_type: NotificationType::Success,
                duration: 4.0,
            }
        });
    }
}

/// Where a jump to `target` comes out: the system it lands in (a blind point
/// close enough to a system snaps onto it) and the point. Decided when the
/// charge starts, so the destination can be loaded while the drive spools.
///
/// At a station, inside docking range, where the system has one -- every
/// system carries STATIONS_PER_SYSTEM full stations (world::home_base), so a
/// jump lands somewhere you can refit rather than somewhere you have to
/// survive. (A "land the player IN the fight" drop it replaced put you 5k
/// from a live faction ship on every arrival.) Otherwise in the faction's
/// population cluster, clear of the star, or clear of the star in a safe
/// system; a blind point with nothing there is empty space.
pub(crate) fn plan_arrival(
    galaxy_map: &GalaxyMap,
    target: GalaxyWarpTarget,
    hostile: impl Fn(&super::resources::StarSystemDef) -> bool,
    from: Vec2,
) -> (Option<u32>, Vec2) {
    let resolved = match target {
        GalaxyWarpTarget::System(id) => Some(id),
        GalaxyWarpTarget::BlindPoint(pos) => galaxy::system_within_snap_tolerance(galaxy_map, pos),
    };
    let a = rand::random::<f32>() * std::f32::consts::TAU;
    let dir = Vec2::new(a.cos(), a.sin());
    let Some(def) = resolved.and_then(|id| galaxy_map.systems.iter().find(|s| s.id == id)) else {
        let at = match target {
            GalaxyWarpTarget::BlindPoint(pos) => galaxy::blind_point_local_center(pos),
            GalaxyWarpTarget::System(_) => Vec2::ZERO,
        };
        return (resolved, at);
    };
    // Into the space of someone who shoots on sight: the drive puts you at
    // the edge, on the side you came from, not in their docking lane.
    if hostile(def) {
        return (resolved, hostile_arrival(def, from));
    }
    if let Some(site) = crate::world::home_base::station_sites(def).first() {
        // Out in its docking lane (east, kept clear for the berths), a little
        // to one side: a random bearing put the ship on top of a starport's
        // piers, for collision to shove it off. Still inside docking range.
        return (resolved, in_the_lane(site));
    }
    let at = if def.faction.is_some() {
        let cluster_center = galaxy::faction_cluster_center(def);
        let territory_radius = def
            .faction
            .and_then(|f| crate::ai_ship::components::faction_territories().into_iter().find(|t| t.faction == f))
            .map(|t| t.radius)
            .unwrap_or(30_000.0);
        cluster_center + dir * territory_radius * 0.5
    } else {
        def.local_center + dir * super::sun::past_the_sun(def, 60_000.0)
    };
    (resolved, at)
}

/// Off a station, out in its docking lane: where a jump or a dash to it comes
/// out, inside docking range.
pub fn in_the_lane(site: &crate::world::home_base::StationSite) -> Vec2 {
    let across = (rand::random::<f32>() - 0.5) * 3_000.0;
    site.pos + Vec2::new(site.radius() + STATION_ARRIVAL_STANDOFF * 2.5, across)
}

/// How far past the reach of a hostile system's star the drive puts you:
/// past the jump points, short of its stations.
const HOSTILE_EDGE: f32 = 125_000.0;

/// Where a jump from `from` (galaxy position) into the hostile system `def`
/// comes out: on the side you came from, clear of the star and the planets.
pub fn hostile_arrival(def: &super::resources::StarSystemDef, from: Vec2) -> Vec2 {
    let side = (from - def.galaxy_pos).normalize_or(Vec2::X);
    crate::ai_ship::traffic::clear_point(def, def.local_center + side * super::sun::past_the_sun(def, HOSTILE_EDGE), 8_000.0)
}

/// The jump drive's reach, by refit, before the galaxy has its say.
pub const DRIVE_REACH: [f32; 3] = [1_800_000.0, 2_800_000.0, 4_200_000.0];
/// What each refit costs, at a shipyard.
pub const DRIVE_REFIT_COST: [u32; 2] = [3_000, 7_000];

/// How far a jump drive with `refits` reaches in one jump. Never less than
/// the longest single jump needed to get everywhere by hops: no system may
/// be cut off by an unlucky galaxy.
pub fn drive_reach(refits: u8, galaxy: &GalaxyMap) -> f32 {
    DRIVE_REACH[(refits as usize).min(DRIVE_REACH.len() - 1)].max(longest_hop(galaxy) * 1.02)
}

/// The longest jump there is no way round: the hop every route to some
/// system needs at least (the widest link of a minimum spanning tree).
pub fn longest_hop(galaxy: &GalaxyMap) -> f32 {
    let n = galaxy.systems.len();
    if n < 2 {
        return 0.0;
    }
    let mut joined = vec![false; n];
    let mut best = vec![f32::MAX; n];
    best[0] = 0.0;
    let mut widest: f32 = 0.0;
    for _ in 0..n {
        let Some(i) = (0..n).filter(|&i| !joined[i]).min_by(|&a, &b| best[a].total_cmp(&best[b])) else { break };
        joined[i] = true;
        widest = widest.max(best[i]);
        for j in 0..n {
            if !joined[j] {
                let d = galaxy.systems[i].galaxy_pos.distance(galaxy.systems[j].galaxy_pos);
                best[j] = best[j].min(d);
            }
        }
    }
    widest
}

/// Load where a charging warp is going while the drive spools: a jump
/// between stars spawns the system it lands in (planets, star, its stations
/// via world::home_base, its population on the warm list) once the charge is
/// a little way in; any warp, a dash too, has the ships near where it comes
/// out brought in (ai_ship::simulation treats that point as somewhere you
/// are). Called off, it's all taken away again.
#[allow(clippy::too_many_arguments)]
pub fn preload_warp_destination(
    mut commands: Commands,
    mut preload: ResMut<WarpPreload>,
    mut galaxy_map: ResMut<GalaxyMap>,
    mut streaming: ResMut<SystemStreamingManager>,
    mut sim: ResMut<crate::ai_ship::components::WorldSimulation>,
    ship: Query<(Option<&WarpCharging>, Option<&crate::ui::MapWarpCharging>), With<Ship>>,
    members: Query<(Entity, &StarSystemMember)>,
    spawn_assets: (Res<crate::vfx::procedural_textures::CelestialTextures>, Res<AssetServer>, Res<LootedPois>),
    time: Res<Time>,
    standing: Res<crate::diplomacy::FactionStanding>,
) {
    let (stars, dash) = ship.single().map_or((None, None), |(s, d)| (s, d));
    let now = time.elapsed_secs_f64();
    if let Some(charge) = stars {
        if preload.target != Some(charge.target) {
            call_off(&mut commands, &mut preload, &mut galaxy_map, &mut streaming, &members, now);
            let from = streaming.current_galaxy_pos;
            let (system, arrival) = plan_arrival(&galaxy_map, charge.target, |d| d.faction.is_some_and(|f| standing.attacks_player(f)), from);
            *preload = WarpPreload { target: Some(charge.target), system, arrival: Some(arrival), ..default() };
            // Its starport's city laid out while the drive charges.
            if let Some(def) = system.and_then(|id| galaxy_map.systems.iter().find(|s| s.id == id)) {
                if let Some((owner, plan)) = def.faction.and_then(|f| Some((f, crate::diplomacy::stations::station_plan(f)?))) {
                    crate::world::starport_raft::plan_ahead(def.id, owner, plan.key);
                }
            }
        }
        // A little way in, so a jump called off at once costs nothing.
        let due = if charge.until_loaded { preload.far.waited >= 0.5 } else { charge.charge_timer.duration().as_secs_f32() - charge.charge_timer.elapsed_secs() < 3.0 };
        if let (Some(id), None, true) = (preload.system, preload.info.as_ref(), due) {
            if streaming.loaded_system != Some(id) {
                let was = galaxy_map.systems.iter().find(|s| s.id == id).map(|s| s.discovery);
                let (textures, assets, looted) = (&spawn_assets.0, &spawn_assets.1, &spawn_assets.2);
                preload.info = galaxy::load_system(&mut commands, assets, textures, &mut galaxy_map, id, now, looted);
                preload.was = was;
                crate::ai_ship::simulation::ensure_system_population(&mut sim, &galaxy_map, id);
                if !streaming.warm_systems.contains(&id) {
                    streaming.warm_systems.push(id);
                    preload.warmed = true;
                }
                info!("WARP preload: system {id} loaded ahead");
            }
        }
        return;
    }
    if let Some(dash) = dash {
        if preload.arrival != Some(dash.target_pos) {
            *preload = WarpPreload { arrival: Some(dash.target_pos), ..default() };
        }
        return;
    }
    // Nothing charging. Jumped: the jump takes it. Called off: put it back.
    if !preload.jumping && preload.arrival.is_some() {
        call_off(&mut commands, &mut preload, &mut galaxy_map, &mut streaming, &members, now);
    }
}

/// A preloaded destination taken away again: its contents despawned, the map
/// as it was, the warm list as it was.
fn call_off(
    commands: &mut Commands,
    preload: &mut WarpPreload,
    galaxy_map: &mut GalaxyMap,
    streaming: &mut SystemStreamingManager,
    members: &Query<(Entity, &StarSystemMember)>,
    now: f64,
) {
    if let (Some(id), Some(_)) = (preload.system, preload.info.as_ref()) {
        if streaming.loaded_system != Some(id) {
            galaxy::unload_system(commands, members, galaxy_map, id, now);
            if let (Some(def), Some(was)) = (galaxy_map.systems.iter_mut().find(|s| s.id == id), preload.was) {
                def.discovery = was;
            }
            if preload.warmed {
                streaming.warm_systems.retain(|w| *w != id);
            }
        }
    }
    *preload = WarpPreload::default();
}

/// When warp completes, notify the player about the new system (skipped
/// for a blind landing in empty space — nothing to scan).
pub fn on_warp_complete(
    mut completed_events: MessageReader<WarpJumpCompleted>,
    galaxy: Res<GalaxyState>,
    mut notifications: MessageWriter<ShowNotification>,
) {
    for event in completed_events.read() {
        let Some(system_id) = event.system_id else { continue };
        if let Some(system) = galaxy.systems.iter().find(|s| s.id == system_id) {
            let planet_count = system.planet_entities.len();
            notifications.write(ShowNotification {
                message: format!("System scan: {} planets detected. Proceed with caution.", planet_count),
                notification_type: NotificationType::Info,
                duration: 5.0,
            });
        }
    }
}

#[cfg(test)]
mod arrival_tests {
    use super::*;

    /// The first drive gets you everywhere, a hop at a time, in any galaxy;
    /// it doesn't get you across the galaxy in one; each refit goes further.
    #[test]
    fn the_drive_reaches_everywhere_by_hops_and_nowhere_in_one() {
        for seed in [42, 7, 1_234, 99_999, 5_148_093_764_381_399_055] {
            let map = galaxy::generate_galaxy_map(seed);
            let reach = drive_reach(0, &map);
            // Everyone reachable from Haven by hops of at most `reach`.
            let mut seen = vec![false; map.systems.len()];
            let mut todo = vec![0usize];
            seen[0] = true;
            while let Some(i) = todo.pop() {
                for j in 0..map.systems.len() {
                    if !seen[j] && map.systems[i].galaxy_pos.distance(map.systems[j].galaxy_pos) <= reach {
                        seen[j] = true;
                        todo.push(j);
                    }
                }
            }
            assert!(seen.iter().all(|s| *s), "seed {seed}: a system no hops reach");
            let furthest = map.systems.iter().map(|s| s.galaxy_pos.distance(map.systems[0].galaxy_pos)).fold(0.0, f32::max);
            assert!(reach < furthest * 0.6, "seed {seed}: one jump reaches {:.0}% of the way to the furthest", reach / furthest * 100.0);
            assert!(drive_reach(1, &map) >= reach && drive_reach(2, &map) > drive_reach(1, &map));
            assert_eq!(drive_reach(9, &map), drive_reach(2, &map));
        }
    }

    /// Into hostile space you come out at the edge, on your side, clear of
    /// the star, the planets and the stations; into friendly space, at a station.
    #[test]
    fn into_hostile_space_you_arrive_at_the_edge() {
        let map = galaxy::generate_galaxy_map(42);
        for def in map.systems.iter().filter(|s| s.faction.is_some()).take(12) {
            let from = def.galaxy_pos + Vec2::new(-900_000.0, 300_000.0);
            let (id, at) = plan_arrival(&map, GalaxyWarpTarget::System(def.id), |_| true, from);
            assert_eq!(id, Some(def.id));
            let roll = galaxy::system_roll(def);
            let planets = roll.planet_paths();
            let keep = crate::celestial::poi::KeepClear { center: def.local_center, star_radius: roll.star_radius(), planets: &planets };
            assert!(keep.is_clear(at), "{}: came out in something", def.name);
            for site in crate::world::home_base::station_sites(def) {
                assert!(at.distance(site.pos) > site.radius() * 1.9 + 20_000.0, "{}: came out by {}", def.name, site.name);
            }
            let side = (at - def.local_center).dot((from - def.galaxy_pos).normalize());
            assert!(side > 0.0, "{}: came out on the far side", def.name);
            let (_, friendly) = plan_arrival(&map, GalaxyWarpTarget::System(def.id), |_| false, from);
            let station = crate::world::home_base::station_sites(def)[0].pos;
            assert!(friendly.distance(station) < at.distance(station));
        }
    }

    /// Warping into a system has to leave you able to press F. These two
    /// constants live in different files, so nothing but this connects them.
    #[test]
    fn arrival_standoff_is_inside_docking_range() {
        // The farthest plan_arrival puts you: out along the lane, off to one side.
        assert!(
            (STATION_ARRIVAL_STANDOFF * 2.5).hypot(1_500.0) < crate::world::home_base::DOCK_MARGIN,
            "arriving {STATION_ARRIVAL_STANDOFF} past a {} docking margin means you land next to a station you still have to fly to",
            crate::world::home_base::DOCK_MARGIN
        );
    }

    /// ...and every system really does have a station to arrive at, so the
    /// fallback path is genuinely only for uncharted space.
    #[test]
    fn every_system_has_somewhere_to_arrive() {
        for seed in [1u64, 42, 7_777] {
            for def in &galaxy::generate_galaxy_map(seed).systems {
                let sites = crate::world::home_base::station_sites(def);
                assert!(!sites.is_empty(), "seed {seed}: {} has no station to warp to", def.name);
            }
        }
    }
}

#[cfg(test)]
mod cost_tests {
    use super::*;

    /// A neighbour must stay cheap, or ordinary play becomes a fuel chore.
    #[test]
    fn short_hops_are_affordable() {
        assert!(interstellar_fuel_cost(0.2) < 200.0);
    }

    /// And the far edge must not be reachable in one jump from a full tank.
    /// That is the whole point: staging through the middle systems is what
    /// turns distance into a difficulty ramp instead of a menu choice.
    #[test]
    fn the_far_edge_cannot_be_reached_in_one_jump() {
        const TANK: f32 = 1500.0; // FuelState::default max_fuel
        assert!(
            interstellar_fuel_cost(1.0) > TANK,
            "a full-radius jump costs {} of a {TANK} tank — the player can \
             still skip straight to the hardest content",
            interstellar_fuel_cost(1.0)
        );
        // Half way must still be possible, or the galaxy is unreachable.
        assert!(interstellar_fuel_cost(0.5) < TANK);
    }

    /// Cost must rise faster than distance, or halving the range halves the
    /// price and staging buys the player nothing.
    #[test]
    fn cost_is_superlinear() {
        let half = interstellar_fuel_cost(0.5) - INTERSTELLAR_BASE_FUEL;
        let full = interstellar_fuel_cost(1.0) - INTERSTELLAR_BASE_FUEL;
        assert!(full > half * 2.0, "half={half} full={full}");
    }
}

/// True only on the tick that carries a charge from below half to half or more.
fn crossed_halfway(before: f32, after: f32) -> bool {
    before < 0.5 && after >= 0.5
}

#[cfg(test)]
mod halfway_tests {
    use super::*;

    /// A four-second charge at 60fps passes through 50-55% over a dozen
    /// frames; it is announced on exactly one of them.
    #[test]
    fn halfway_is_announced_once() {
        let frames: Vec<f32> = (0..=240).map(|i| i as f32 / 240.0).collect();
        let hits = frames.windows(2).filter(|w| crossed_halfway(w[0], w[1])).count();
        assert_eq!(hits, 1);
    }
}
