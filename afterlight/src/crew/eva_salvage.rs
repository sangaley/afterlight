use bevy::prelude::*;
use rand::Rng;
use std::collections::{HashMap, HashSet};

use super::eva_route::{go_along, plan_route};
use super::navigation::{find_suited_path, NavGrid};
use super::walking::CREW_Z;
use crate::building::{grid_to_local, local_to_grid, GRID_SIZE};
use crate::components::*;
use crate::events::*;
use crate::resources::*;
use crate::ai_ship::components::AiShipWreck;

// ============================================================================
// EVA SALVAGE — Cosmoteer-style crew looting.
// F near a wreck dispatches a detail of idle crew. Each crew member
// runs to the nearest airlock, CLAIMS A SPECIFIC BLOCK on the hulk (the
// nearest one with open space beside it, so the wreck is eaten from the
// ship's side in), flies to it around the hulls as they really are
// (crew::eva_route), spends a moment prying it loose — the block is
// physically removed, chunks fly — then ferries the haul back to the lock.
// Trip after trip until the wreck's loot is stripped or they're recalled
// (F again), when they come in by the lock and walk back to their posts.
// Loot only banks when a crew member makes it back aboard; a death
// mid-ferry loses the carried haul, and wreck explosions (death
// rattles, hot-wreck cook-offs) hurt crew working the hulk.
// ============================================================================

/// How close the ship must be to a wreck's NEAREST BLOCK to dispatch a
/// detail — root-origin distance made big hulks (whose origin sits far
/// from their rim) demand parking inside the wreck.
// Ship root to nearest wreck block. Hulls are solid now (see ship::collision),
// so a big ship parked against a wreck can still have its root ~500+ units
// from the contact point — 500 made dispatch unreachable nose-on.
const ORDER_RANGE: f32 = 3000.0;
/// How many gun posts the default skeleton crew holds back when a detail goes
/// out. Enough to answer something that wanders in, few enough that the wreck
/// still gets stripped at a sensible rate.
const SKELETON_GUNS: usize = 2;
/// Ship drifting further than this from the worksite recalls the detail.
/// Scales WITH ORDER_RANGE — if recall is tighter than dispatch, a detail sent
/// out at the limit gets called straight back and salvage reads as broken.
///
/// It did exactly that. ORDER_RANGE went to 3000, measured to the nearest
/// block, while this stayed at 1800 measured to the wreck's centre -- so any
/// order given from between those two was dispatched and recalled in the same
/// frame ("Salvage detail EVA: 4 crew" and "breaking off - out of range" on
/// one tick). It is what stalled the salvage step of flight training. Both are
/// now measured to the wreck's rim (`worksite_distance`), and this sits a
/// margin past the order range so a little drift after the order is free.
const BREAK_RANGE: f32 = ORDER_RANGE + 1500.0;
/// Crew stranded further than this from the ship emergency-board instantly.
/// Past the break range plus the span of a big hulk, so nobody working the
/// far side of a wreck within range gets yanked home mid-trip.
const TELEPORT_RANGE: f32 = BREAK_RANGE + 2000.0;
const EVA_SPEED: f32 = 130.0;
const GRAB_SECONDS: f32 = 1.2;
/// How fast they go for the lock, inside: the run of someone called out.
const RUN_SPEED: f32 = 125.0;
/// Ways worked out in one frame, at most: a whole detail setting out at once
/// waits its turn over a few frames.
const ROUTES_A_FRAME: usize = 3;
/// The ship moving this far under someone coming home has them think again.
const REPLAN_DRIFT: f32 = 300.0;
/// Blocks this near one somebody else is on are left for later, if there are
/// others about as near: elbow room.
const ELBOW: f32 = 130.0;
const ELBOW_WORTH: f32 = 200.0;
/// Blast radius/scale for wreck explosions hitting EVA crew. Suits soak
/// half the blast — a final-boom at point blank hurts badly but is
/// survivable for a healthy crew member.
const BLAST_RADIUS: f32 = 90.0;
const BLAST_SCALE: f32 = 0.5;

/// Height over the ship's own, outside: above its hull.
const EVA_Z: f32 = CREW_Z + 1.0;

const EVA_TINT: Color = Color::srgb(0.75, 0.85, 1.0);
/// Slightly amber while hauling a block home — reads as "carrying".
const CARRY_TINT: Color = Color::srgb(1.0, 0.85, 0.55);

pub enum EvaPhase {
    /// Running through the ship to the lock: the way there in ship-local
    /// points, and which is next.
    ToLock { way: Vec<Vec2>, next: usize },
    Outbound,
    Grabbing(Timer),
    Returning,
}

/// A crew member currently on salvage EVA. While this is present the
/// normal in-ship crew systems (needs, room mapping, AI, reparenting)
/// leave the crew member alone — the suit keeps them alive out there.
#[derive(Component)]
pub struct EvaSalvaging {
    pub wreck: Entity,
    /// The specific block this crew member has claimed for dismantling
    /// (the wreck root as fallback for block-less world wrecks). Other
    /// crew skip claimed blocks, so everyone works their own corner.
    pub grab_target: Entity,
    pub phase: EvaPhase,
    pub carrying: Option<ItemType>,
    pub recalled: bool,
    /// Local transform aboard ship, restored when they board.
    pub home_local: Vec3,
    pub base_color: Color,
    /// The lock they went out by, ship-local: where they come back to. None
    /// on a ship with no deck to walk (or in a test).
    pub lock: Option<Vec2>,
    /// The way they're on, worked out once a leg.
    pub leg: Option<Leg>,
}

/// One flight, out or home. Its points are kept in the frame of what it ends
/// at -- the wreck's, or the ship's -- so either can drift under it.
pub struct Leg {
    points: Vec<Vec2>,
    next: usize,
    /// Where the ship was when it was worked out.
    ship_at: Vec2,
}

type BlockQuery<'w, 's> = Query<
    'w,
    's,
    (&'static GlobalTransform, &'static Sprite),
    (Or<(With<Module>, With<HullSegment>)>, Without<CrewMember>),
>;

/// Within this of a wreck (to its nearest block, from the ship's root), F
/// salvages it even inside a station's docking range: about a hull-length,
/// alongside it.
pub const ALONGSIDE: f32 = 1_500.0;

/// Inside a station's docking range, whether F docks rather than sending a
/// detail to a wreck `wreck_dist` off, with the station's structure `edge`
/// away.
///
/// F docks, unless the ship is alongside the wreck and nearer to it than to
/// the station. Plain "nearer wins" was fine with 1.8 km of docking range;
/// at 7 km it gave F to any wreck within 3 km, and round Haven, whose
/// approach is full of chunk-layer wrecks, F almost never docked. Nearer
/// still matters alongside, or parking on a wreck beside a station would
/// berth the ship with the detail on the hull.
pub fn station_takes_the_press(edge: f32, wreck_dist: f32) -> bool {
    wreck_dist > ALONGSIDE || edge < wreck_dist
}

/// F key: dispatch a salvage detail at the nearest lootable wreck in
/// range, or recall the detail that's already out.
pub fn order_salvage_detail(
    mut press: ResMut<crate::resources::InteractPress>,
    stations: Res<crate::world::home_base::SystemStations>,
    mut commands: Commands,
    ship_query: Query<(Entity, &GlobalTransform, Option<&NavGrid>), With<Ship>>,
    wreck_query: Query<(Entity, &GlobalTransform, &Wreck, &PointOfInterest)>,
    mut active_eva: Query<&mut EvaSalvaging>,
    mut crew_query: Query<
        (Entity, &mut CrewMember, &mut Transform, &GlobalTransform, &mut Sprite),
        Without<EvaSalvaging>,
    >,
    mut station_query: Query<(Entity, &mut CrewStation)>,
    station_info: Query<(&Module, Has<KeepManned>), With<CrewStation>>,
    reactor_marker: Query<(), With<Reactor>>,
    children_query: Query<&Children>,
    block_query: BlockQuery,
    airlocks: Query<(&Module, &AirlockComp, &ChildOf), Without<DestroyedModule>>,
    already_suited: Query<
        (),
        (With<Suited>, Without<crate::ai_ship::components::OwnedByAiShip>),
    >,
    mut notifications: MessageWriter<ShowNotification>,
    faction_stations: Query<
        (&GlobalTransform, &crate::diplomacy::stations::StationAnchor),
        With<crate::diplomacy::stations::StationCore>,
    >,
) {
    if !press.pending() {
        return;
    }

    // A detail is already out - F recalls it, ahead of every other use of the
    // key. Crew on the hull outrank anything else the press could mean.
    if !active_eva.is_empty() {
        if !press.claim() {
            return;
        }
        for mut eva in active_eva.iter_mut() {
            eva.recalled = true;
        }
        notifications.write(ShowNotification {
            message: "Salvage detail recalled.".into(),
            notification_type: NotificationType::Info,
            duration: 2.0,
        });
        return;
    }

    let Ok((ship_entity, ship_gt, nav)) = ship_query.single() else { return };
    let ship_pos = ship_gt.translation().truncate();

    // Nearest wreck in dispatch range — distance measured to whichever
    // of its blocks is closest, not to the root origin.
    let mut best: Option<(Entity, Vec2, f32)> = None;
    let mut nearest_any = f32::INFINITY;
    for (entity, gt, wreck, poi) in wreck_query.iter() {
        if poi.poi_type != PoiType::Wreck {
            continue;
        }
        // Worth a detail while it has cargo OR plating to break into scrap --
        // the same test run_salvage_detail uses to send crew back for another
        // trip. Requiring cargo here meant a gutted hulk (loot spent, hull
        // still there) couldn't be ordered at all, and F said nothing.
        let has_blocks = children_query
            .get(entity)
            .is_ok_and(|children| children.iter().any(|c| block_query.get(c).is_ok()));
        if wreck.loot_remaining == 0 && !has_blocks {
            continue;
        }
        let root_pos = gt.translation().truncate();
        let mut dist = ship_pos.distance(root_pos);
        if let Ok(children) = children_query.get(entity) {
            for child in children.iter() {
                if let Ok((block_gt, _)) = block_query.get(child) {
                    dist = dist.min(ship_pos.distance(block_gt.translation().truncate()));
                }
            }
        }
        nearest_any = nearest_any.min(dist);
        if dist < ORDER_RANGE && best.map_or(true, |(_, _, d)| dist < d) {
            best = Some((entity, root_pos, dist));
        }
    }
    let Some((wreck_entity, wreck_center, wreck_dist)) = best else {
        // A wreck just past reach used to swallow F without a word: no
        // detail, no reason. Say how far, and leave the press for a dock or
        // settlement that may want it -- unless a station is in range, whose
        // own prompt is already the one on screen.
        if nearest_any < ORDER_RANGE * 5.0 && stations.nearest_in_range(ship_pos).is_none() {
            notifications.write(ShowNotification {
                message: format!(
                    "Wreck out of reach ({}) - close within {} to send a detail.",
                    crate::ui::format_range_km(nearest_any),
                    crate::ui::format_range_km(ORDER_RANGE),
                ),
                notification_type: NotificationType::Info,
                duration: 2.5,
            });
        }
        return;
    };

    // Yield to docking when a station can take the press (see
    // `station_takes_the_press`). Only to a station actually in range,
    // though, or F would do nothing at all between the two.
    if let Some(site) = stations.nearest_in_range(ship_pos) {
        // To the station's edge, not its centre: stations are kilometres
        // across, and their centre is "farther" than a wreck the ship is
        // nowhere near.
        let edge = (ship_pos.distance(site.pos) - site.radius()).max(0.0);
        if station_takes_the_press(edge, wreck_dist) {
            return;
        }
    }
    // The same courtesy to a faction station you're beside.
    for (gt, anchor) in faction_stations.iter() {
        let edge = (ship_pos.distance(gt.translation().truncate()) - anchor.extent).max(0.0);
        if edge < crate::diplomacy::stations::DOCK_MARGIN && station_takes_the_press(edge, wreck_dist) {
            return;
        }
    }
    if !press.claim() {
        return;
    }

    // Which posts keep their operator? Player-pinned stations
    // (right-click a crew station to toggle), or the default skeleton
    // crew when nothing is pinned: helm + one reactor — a gunner is no
    // use if the unmanned reactor can't power the gun.
    let mut pinned_posts: Vec<Entity> = Vec::new();
    let mut default_helm: Option<Entity> = None;
    let mut default_reactor: Option<Entity> = None;
    let mut default_weapons: Vec<Entity> = Vec::new();
    if let Ok(children) = children_query.get(ship_entity) {
        for child in children.iter() {
            if let Ok((module, is_pinned)) = station_info.get(child) {
                if is_pinned {
                    pinned_posts.push(child);
                }
                if default_helm.is_none() && module.module_type == ModuleType::HelmStation {
                    default_helm = Some(child);
                }
                if default_reactor.is_none() && reactor_marker.get(child).is_ok() {
                    default_reactor = Some(child);
                }
                if module.module_type.category() == ModuleCategory::Weapons {
                    default_weapons.push(child);
                }
            }
        }
    }
    if pinned_posts.is_empty() {
        pinned_posts.extend(default_helm.into_iter().chain(default_reactor));
        // ...and leave the battery crewed. A gun IS its own crew station, so
        // a helm-and-reactor skeleton emptied every one of them: a fully
        // crewed warship would sit at 1/20 posts with all guns silent
        // (combat::weapon_is_crewed) the whole time a detail was out, which
        // made stripping a wreck the most dangerous thing you could do.
        // Two posts is enough to answer a scavenger without gutting the
        // detail; pin more by hand to keep them.
        pinned_posts.extend(default_weapons.into_iter().take(SKELETON_GUNS));
    }

    // Manually-assigned crew hold their posts. Auto-assigned crew are fair
    // game — the auto-assigner staffs every free hand within seconds, so
    // "unassigned idler" is an empty set on any crewed ship. Pull them the
    // way emergency dispatch does; auto-assign restaffs once they board.
    let mut manual: HashSet<Entity> = HashSet::new();
    let mut auto_assigned: std::collections::HashMap<Entity, Entity> = std::collections::HashMap::new();
    for (station_entity, station) in station_query.iter() {
        if let Some(crew_entity) = station.assigned_crew {
            if station.manually_assigned {
                manual.insert(crew_entity);
            } else {
                auto_assigned.insert(crew_entity, station_entity);
            }
        }
    }

    // Crew reserved to man the pinned posts. Keep whoever's already
    // there; an unstaffed pinned post claims an idle hand on the spot
    // so the reserve is real, not aspirational.
    let mut reserved: HashSet<Entity> = HashSet::new();
    for &post in &pinned_posts {
        if let Ok((_, station)) = station_query.get(post) {
            if let Some(crew_entity) = station.assigned_crew {
                reserved.insert(crew_entity);
            }
        }
    }
    let mut idle_pool: Vec<Entity> = crew_query
        .iter()
        .filter(|(entity, crew, ..)| {
            crew.health > 0.0
                && crew.state == CrewState::Idle
                && !manual.contains(entity)
                && !reserved.contains(entity)
        })
        .map(|(entity, ..)| entity)
        .collect();
    for &post in &pinned_posts {
        let Ok((_, mut station)) = station_query.get_mut(post) else { continue };
        if station.assigned_crew.is_none() {
            if let Some(crew_entity) = idle_pool.pop() {
                station.assigned_crew = Some(crew_entity);
                reserved.insert(crew_entity);
            }
        }
    }

    // Nobody goes outside without a suit on.
    //
    // The fiction always said they had one -- eva_salvage's own comment says
    // "the suit keeps them alive out there" and the tutorial says crew suit up
    // before crossing -- but nothing backed it. Now the same rack that keeps
    // people alive through a breach is what a salvage detail draws from, so one
    // rule covers both instead of two contradictory ones.
    let mut locks: Vec<(IVec2, u32)> = airlocks
        .iter()
        .filter(|(module, _, parent)| {
            parent.parent() == ship_entity && module.is_active && module.health > 0.0
        })
        .map(|(module, rack, _)| (module.grid_position, rack.suits))
        .collect();
    let racked: u32 = locks.iter().map(|(_, suits)| suits).sum();
    // The lock nearest the wreck first; when its suits are gone, the next.
    let wreck_local = ship_gt.affine().inverse().transform_point3(wreck_center.extend(0.0)).truncate();
    locks.sort_by(|a, b| grid_to_local(a.0).distance(wreck_local).total_cmp(&grid_to_local(b.0).distance(wreck_local)));
    let mut free_suits = racked.saturating_sub(already_suited.iter().count() as u32);
    if free_suits == 0 {
        // The press was claimed above. Claiming it a second time here always
        // failed and returned first, so "no suits" was never said -- F just
        // did nothing.
        notifications.write(ShowNotification {
            message: if racked == 0 {
                "No airlock aboard - nowhere to suit up for EVA.".into()
            } else {
                format!("All {racked} suits are already out. Nobody can go EVA.")
            },
            notification_type: NotificationType::Warning,
            duration: 3.0,
        });
        return;
    }

    // Everyone not holding a post ships out.
    let mut dispatched = 0usize;
    let (mut panicking, mut busy, mut held) = (0u32, 0u32, 0u32);
    for (entity, mut crew, mut transform, gt, mut sprite) in crew_query.iter_mut() {
        if crew.health <= 0.0 {
            continue;
        }
        if free_suits == 0 {
            break; // rack is empty; the rest stay aboard
        }
        // Tally WHY nobody is available — a bare "no idle crew" hides
        // whether the problem is panic, emergencies, or manned posts.
        if crew.state == CrewState::Panicking || crew.state == CrewState::Unconscious {
            panicking += 1;
            continue;
        }
        if manual.contains(&entity) || reserved.contains(&entity) {
            held += 1;
            continue;
        }
        if crew.state != CrewState::Idle {
            busy += 1;
            continue;
        }
        if let Some(&station_entity) = auto_assigned.get(&entity) {
            if let Ok((_, mut station)) = station_query.get_mut(station_entity) {
                station.assigned_crew = None;
            }
        }

        let home_local = transform.translation;
        let lock = locks.iter_mut().find(|(_, suits)| *suits > 0).map(|(cell, suits)| {
            *suits -= 1;
            *cell
        });
        let (lock, way) = way_to_lock(nav, home_local.truncate(), lock);
        let world = gt.translation();
        transform.translation = world;
        transform.rotation = gt.rotation();
        crew.state = CrewState::Salvaging;
        crew.oxygen = 100.0;
        commands.entity(entity).try_insert(Suited);
        free_suits -= 1;
        let base_color = sprite.color;
        sprite.color = EVA_TINT;

        commands
            .entity(entity)
            .try_remove::<ChildOf>()
            .try_remove::<CrewRoomLocation>()
            .try_insert(EvaSalvaging {
                wreck: wreck_entity,
                // Picked at the lock, on the way out.
                grab_target: wreck_entity,
                phase: EvaPhase::ToLock { way, next: 0 },
                carrying: None,
                recalled: false,
                home_local,
                base_color,
                lock,
                leg: None,
            });
        dispatched += 1;
    }

    if dispatched > 0 {
        // F docks too, and goes to whichever is nearer. Beside a station with
        // a fresh kill next to it, a player pressing F to dock got a detail
        // out, then a recall, then another detail -- and never docked, with
        // "press F to dock" still on screen. Say why it wasn't a dock.
        let (message, duration) = match stations.nearest_in_range(ship_pos) {
            Some(site) => (
                format!(
                    "Salvage detail EVA: {} crew - you're alongside a wreck. F recalls them; pull off it to dock at {}.",
                    dispatched, site.name
                ),
                5.0,
            ),
            None => (format!("Salvage detail EVA: {} crew (F to recall)", dispatched), 2.5),
        };
        notifications.write(ShowNotification {
            message,
            notification_type: NotificationType::Info,
            duration,
        });
    } else {
        notifications.write(ShowNotification {
            message: format!(
                "No crew free for salvage ({} panicking, {} busy, {} at manned posts).",
                panicking, busy, held
            ),
            notification_type: NotificationType::Warning,
            duration: 3.0,
        });
    }
}

/// The way through the ship from `from` to the airlock at `lock`, ship-local,
/// and where that lock is stood in. A deck cut in two (or no deck at all) is
/// a straight line: the detail still goes.
fn way_to_lock(nav: Option<&NavGrid>, from: Vec2, lock: Option<IVec2>) -> (Option<Vec2>, Vec<Vec2>) {
    let Some(lock) = lock else { return (None, Vec::new()) };
    let Some((nav, to)) = nav.and_then(|n| Some((n, n.nearest_passable(lock)?))) else {
        return (Some(grid_to_local(lock)), vec![grid_to_local(lock)]);
    };
    let way = nav
        .nearest_passable(local_to_grid(from))
        .and_then(|from| find_suited_path(nav, from, to))
        .map(|cells| cells.into_iter().map(grid_to_local).collect())
        .unwrap_or_else(|| vec![grid_to_local(to)]);
    (Some(grid_to_local(to)), way)
}

/// Flies each EVA crew member through their trip loop: run to the lock →
/// round the hulls to their claimed block → pry it loose (block pops off as
/// debris) → haul it back to the lock → deposit → claim the next block.
pub fn run_salvage_detail(
    fx: Res<crate::vfx::effect_textures::EffectTextures>,
    time: Res<Time>,
    mut commands: Commands,
    ship_query: Query<(Entity, &GlobalTransform), With<Ship>>,
    mut eva_query: Query<(Entity, &mut Transform, &mut CrewMember, &mut EvaSalvaging, &mut Sprite)>,
    mut wreck_query: Query<(&GlobalTransform, &mut Wreck, &mut PointOfInterest, Option<&AiShipWreck>)>,
    children_query: Query<&Children>,
    block_query: BlockQuery,
    mut inventory: ResMut<Inventory>,
    mut statistics: ResMut<Statistics>,
    mut notifications: MessageWriter<ShowNotification>,
) {
    if eva_query.is_empty() {
        return;
    }
    let Ok((ship_entity, ship_gt)) = ship_query.single() else { return };
    let ship_pos = ship_gt.translation().truncate();
    let dt = time.delta_secs();
    let mut rng = rand::thread_rng();

    // Blocks already claimed by someone — nobody double-books.
    let mut reserved: HashSet<Entity> = eva_query.iter().map(|(.., eva, _)| eva.grab_target).collect();
    // Where each wreck being worked is, looked up once a frame however many
    // hands are on it; its blocks and the ship's, only when a way is wanted.
    let mut bounds_of: HashMap<Entity, Option<(Vec2, f32)>> = HashMap::new();
    let mut hulks: HashMap<Entity, Hull> = HashMap::new();
    let mut own: Option<Hull> = None;
    let mut routes_left = ROUTES_A_FRAME;

    let generic_loot = [
        ItemType::ScrapMetal,
        ItemType::Crystal,
        ItemType::FuelCell,
        ItemType::RareAlloy,
        ItemType::AmmoCrate,
    ];

    // One break-off is one event, not one per spacewalker. The recall check
    // below runs per crew member, so a four-hand detail used to fire four
    // identical warnings for a single drift-out -- the noisiest message in the
    // game by a wide margin.
    let mut announced_break_off = false;

    for (entity, mut transform, mut crew, eva, mut sprite) in eva_query.iter_mut() {
        let eva = eva.into_inner();
        if crew.health <= 0.0 {
            continue; // death event handling despawns them
        }
        let mut pos = transform.translation.truncate();

        // Where the wreck is and how far it reaches (None once it's gone)
        let bounds = *bounds_of.entry(eva.wreck).or_insert_with(|| {
            wreck_query
                .get(eva.wreck)
                .ok()
                .map(|(gt, ..)| wreck_bounds(gt, eva.wreck, &children_query, &block_query))
        });

        // Ship drifted too far from the worksite — break off.
        if !eva.recalled {
            if let Some((center, radius)) = bounds {
                if worksite_distance(ship_pos, center, radius) > BREAK_RANGE {
                    eva.recalled = true;
                    if !announced_break_off {
                        announced_break_off = true;
                        notifications.write(ShowNotification {
                            message: "The wreck has drifted out of reach - salvage detail coming home. Close in and press F to send them back.".into(),
                            notification_type: NotificationType::Warning,
                            duration: 5.0,
                        });
                    }
                }
            }
        }

        match &mut eva.phase {
            EvaPhase::ToLock { way, next } => {
                // Carried by the ship: the running is done in its own frame.
                let inverse = ship_gt.affine().inverse();
                let mut local = inverse.transform_point3(transform.translation).truncate();
                let (there, heading) = go_along(&mut local, way, next, RUN_SPEED * dt);
                let turn = ship_gt.rotation();
                transform.translation = ship_gt.transform_point(local.extend(CREW_Z));
                if let Some(h) = heading {
                    transform.rotation = turn * facing(h);
                }
                if eva.recalled || bounds.is_none() {
                    // Not out yet: they stop where they are.
                    board_crew(&mut commands, ship_entity, entity, eva, Some(local), &mut transform, &mut crew, &mut sprite);
                } else if there {
                    // Out of the lock, over the hull.
                    transform.translation.z = ship_gt.translation().z + EVA_Z;
                    eva.phase = EvaPhase::Outbound;
                    eva.leg = None;
                }
            }
            EvaPhase::Outbound => {
                if bounds.is_none() || eva.recalled {
                    eva.phase = EvaPhase::Returning;
                    eva.leg = None;
                    continue;
                }
                let Ok((wreck_gt, ..)) = wreck_query.get(eva.wreck) else { continue };
                let wreck_gt = *wreck_gt;
                // Nothing claimed yet, or it's gone (burned, popped,
                // dismantled by a faster colleague): claim a fresh one.
                let claimed = eva.grab_target != eva.wreck && block_query.contains(eva.grab_target);
                if !claimed || eva.leg.is_none() {
                    if routes_left == 0 {
                        continue; // next frame
                    }
                    routes_left -= 1;
                    let hulk = hulks.entry(eva.wreck).or_insert_with(|| Hull::look(&wreck_gt, eva.wreck, &children_query, &block_query));
                    if !claimed {
                        // The root itself only for block-less world wrecks,
                        // which still carry abstract cargo.
                        eva.grab_target = hulk.nearest_open(pos, &reserved).unwrap_or(eva.wreck);
                        reserved.insert(eva.grab_target);
                    }
                    let to = hulk.at(eva.grab_target).unwrap_or(wreck_gt.translation().truncate());
                    let own = own.get_or_insert_with(|| Hull::look(ship_gt, ship_entity, &children_query, &block_query));
                    let inverse = wreck_gt.affine().inverse();
                    let points = plan_route(pos, to, &own.cells, &hulk.cells);
                    eva.leg = Some(Leg::new(points, &inverse, ship_pos));
                }
                let Some(leg) = eva.leg.as_mut() else { continue };
                let there = leg.fly(&mut pos, &mut transform, &wreck_gt, dt);
                if there {
                    eva.phase = EvaPhase::Grabbing(Timer::from_seconds(GRAB_SECONDS, TimerMode::Once));
                    eva.leg = None;
                }
            }
            EvaPhase::Grabbing(timer) => {
                timer.tick(time.delta());
                if !timer.is_finished() {
                    continue;
                }
                if let Ok((_, mut wreck, mut poi, ai_wreck)) = wreck_query.get_mut(eva.wreck) {
                    let dismantling_block = eva.grab_target != eva.wreck;

                    if wreck.loot_remaining > 0 {
                        wreck.loot_remaining -= 1;
                        eva.carrying = Some(match ai_wreck {
                            Some(aw) => crate::ai_ship::wreck::loot_from(aw, &mut rng),
                            None => generic_loot[rng.gen_range(0..generic_loot.len())],
                        });

                        if wreck.loot_remaining == 0 {
                            poi.discovered = true;
                            wreck.is_explored = true;
                            statistics.wrecks_salvaged += 1;
                            notifications.write(ShowNotification {
                                message: "Cargo stripped - hauling hull scrap now (F to recall).".into(),
                                notification_type: NotificationType::Info,
                                duration: 3.0,
                            });
                        }
                    } else if dismantling_block {
                        // Cargo's gone — the hull metal itself is the haul.
                        // Crew keep breaking the carcass down into scrap
                        // until recalled or nothing's left.
                        eva.carrying = Some(ItemType::ScrapMetal);
                    }
                    if eva.carrying.is_some() {
                        sprite.color = CARRY_TINT;
                    }

                    // DISMANTLE: the claimed block physically comes off
                    // the hulk — flash + chunks in its own color.
                    if dismantling_block {
                        if let Ok((block_gt, block_sprite)) = block_query.get(eva.grab_target) {
                            let block_pos = block_gt.translation().truncate();
                            crate::combat::spawn_hit_effect(
                                &mut commands,
                                block_pos,
                                Color::srgb(0.7, 0.8, 1.0),
                                35.0,
                            );
                            crate::vfx::debris::spawn_chunks(
                                &mut commands,
                                &fx,
                                &mut rng,
                                block_pos,
                                block_sprite.color,
                                Vec2::ZERO,
                            );
                        }
                        commands.entity(eva.grab_target).try_despawn();

                        // Last block gone? The wreck ceases to exist.
                        let blocks_left = children_query
                            .get(eva.wreck)
                            .map(|children| {
                                children
                                    .iter()
                                    .filter(|c| *c != eva.grab_target && block_query.get(*c).is_ok())
                                    .count()
                            })
                            .unwrap_or(0);
                        if blocks_left == 0 {
                            commands.entity(eva.wreck).try_despawn();
                            notifications.write(ShowNotification {
                                message: "Wreck fully dismantled.".into(),
                                notification_type: NotificationType::Success,
                                duration: 3.0,
                            });
                        }
                    }
                }
                eva.phase = EvaPhase::Returning;
                eva.leg = None;
            }
            EvaPhase::Returning => {
                if pos.distance(ship_pos) > TELEPORT_RANGE {
                    // Stranded — emergency board, keep the haul (they made it).
                    deposit(eva, &mut inventory, &mut notifications);
                    board_crew(&mut commands, ship_entity, entity, eva, None, &mut transform, &mut crew, &mut sprite);
                    continue;
                }
                // The ship has moved off since: work it out again.
                if eva.leg.as_ref().is_some_and(|l| l.ship_at.distance(ship_pos) > REPLAN_DRIFT) {
                    eva.leg = None;
                }
                if eva.leg.is_none() {
                    if routes_left == 0 {
                        continue;
                    }
                    routes_left -= 1;
                    let to = eva.lock.map_or(ship_pos, |l| ship_gt.transform_point(l.extend(0.0)).truncate());
                    let own = own.get_or_insert_with(|| Hull::look(ship_gt, ship_entity, &children_query, &block_query));
                    let hulk = wreck_query.get(eva.wreck).ok().map(|(gt, ..)| {
                        &*hulks.entry(eva.wreck).or_insert_with(|| Hull::look(gt, eva.wreck, &children_query, &block_query))
                    });
                    let points = plan_route(pos, to, &own.cells, hulk.map_or(&[], |h| &h.cells));
                    eva.leg = Some(Leg::new(points, &ship_gt.affine().inverse(), ship_pos));
                }
                let Some(leg) = eva.leg.as_mut() else { continue };
                if !leg.fly(&mut pos, &mut transform, ship_gt, dt) {
                    continue;
                }
                eva.leg = None;

                deposit(eva, &mut inventory, &mut notifications);
                sprite.color = EVA_TINT;

                // Another trip, or board? Worth going back while the wreck
                // still has cargo OR blocks to break down into scrap.
                let center = bounds.map(|(c, _)| c).unwrap_or(ship_pos);
                let radius = bounds.map_or(0.0, |(_, r)| r);
                let more_blocks = children_query
                    .get(eva.wreck)
                    .is_ok_and(|c| c.iter().any(|b| !reserved.contains(&b) && block_query.contains(b)));
                let more_work = !eva.recalled
                    && wreck_query
                        .get(eva.wreck)
                        .map(|(_, wreck, ..)| {
                            (wreck.loot_remaining > 0 || more_blocks) && worksite_distance(ship_pos, center, radius) < BREAK_RANGE
                        })
                        .unwrap_or(false);

                if more_work {
                    eva.grab_target = eva.wreck;
                    eva.phase = EvaPhase::Outbound;
                } else {
                    // In by the lock: they walk back to their posts from it.
                    let lock = eva.lock;
                    board_crew(&mut commands, ship_entity, entity, eva, lock, &mut transform, &mut crew, &mut sprite);
                }
            }
        }
    }
}

/// Wreck explosions (death rattles, hot-wreck cook-offs) hit crew working
/// the hulk. This is the risk that makes "loot it while it burns" a real
/// decision — the fire isn't just eating cargo, it's shooting at your people.
pub fn eva_blast_damage(
    mut explosions: MessageReader<AiModuleExploded>,
    mut eva_query: Query<(Entity, &Transform, &mut CrewMember), With<EvaSalvaging>>,
    mut damage_events: MessageWriter<CrewDamaged>,
) {
    for explosion in explosions.read() {
        for (entity, transform, mut crew) in eva_query.iter_mut() {
            if crew.health <= 0.0 {
                continue;
            }
            let dist = transform.translation.truncate().distance(explosion.position);
            if dist > BLAST_RADIUS {
                continue;
            }
            let damage = explosion.blast_damage * (1.0 - dist / BLAST_RADIUS) * BLAST_SCALE;
            if damage <= 0.0 {
                continue;
            }
            crew.health -= damage;
            // Reporting the wound is the whole job here. Whether it killed
            // them is `crew::report_crew_deaths`'s call, not this system's.
            damage_events.write(CrewDamaged {
                crew: entity,
                amount: damage,
                source: CrewDamageSource::Explosion,
            });
        }
    }
}

/// Wires `abort_eva_on_exit` to the end of a flight -- which a pause is not.
///
/// ESC pauses by leaving Exploring, so a plain OnExit(Exploring) teleported
/// the whole detail aboard mid-job every time the player opened the menu.
/// `State<GameState>` already holds the state being entered while OnExit
/// runs, so each condition reads where we are going. A pause that ends
/// anywhere but back in flight (quit to menu, load) recalls them on the way
/// out of Paused instead.
pub fn schedule_recall(app: &mut App) {
    use crate::states::GameState;
    app.add_systems(
        OnExit(GameState::Exploring),
        abort_eva_on_exit.run_if(not(in_state(GameState::Paused))),
    )
    .add_systems(
        OnExit(GameState::Paused),
        abort_eva_on_exit.run_if(not(in_state(GameState::Exploring))),
    );
}

/// Leaving Exploring (docking, game over, menu) instantly boards every
/// EVA crew member so nobody is left floating in a state we don't simulate.
pub fn abort_eva_on_exit(
    mut commands: Commands,
    ship_query: Query<Entity, With<Ship>>,
    mut eva_query: Query<(Entity, &mut Transform, &mut CrewMember, &mut EvaSalvaging, &mut Sprite)>,
    mut inventory: ResMut<Inventory>,
    mut notifications: MessageWriter<ShowNotification>,
) {
    let Ok(ship) = ship_query.single() else { return };
    for (entity, mut transform, mut crew, mut eva, mut sprite) in eva_query.iter_mut() {
        deposit(&mut eva, &mut inventory, &mut notifications);
        board_crew(&mut commands, ship, entity, &eva, None, &mut transform, &mut crew, &mut sprite);
    }
}

/// A ship's or a wreck's blocks, as they lie in the world this frame.
struct Hull {
    /// The middle of every cell its blocks fill.
    cells: Vec<Vec2>,
    /// Each block, and whether it has open space beside it.
    blocks: Vec<(Entity, Vec2, bool)>,
}

impl Hull {
    fn look(gt: &GlobalTransform, root: Entity, children_query: &Query<&Children>, block_query: &BlockQuery) -> Self {
        let inverse = gt.affine().inverse();
        let mut cells = Vec::new();
        let mut filled: HashSet<IVec2> = HashSet::new();
        let mut found = Vec::new();
        for child in children_query.get(root).into_iter().flat_map(|c| c.iter()) {
            let Ok((block, sprite)) = block_query.get(child) else { continue };
            // A block several cells long fills them all.
            let size = (sprite.custom_size.unwrap_or(Vec2::splat(GRID_SIZE)) / GRID_SIZE).round().max(Vec2::ONE);
            let mut its = Vec::with_capacity((size.x * size.y) as usize);
            for x in 0..size.x as i32 {
                for y in 0..size.y as i32 {
                    let off = (Vec2::new(x as f32, y as f32) - (size - 1.0) * 0.5) * GRID_SIZE;
                    let at = block.transform_point(off.extend(0.0));
                    let cell = local_to_grid(inverse.transform_point3(at).truncate());
                    cells.push(at.truncate());
                    filled.insert(cell);
                    its.push(cell);
                }
            }
            found.push((child, block.translation().truncate(), its));
        }
        let blocks = found
            .into_iter()
            .map(|(e, at, its)| {
                let open = its.iter().any(|c| [IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y].iter().any(|d| !filled.contains(&(*c + *d))));
                (e, at, open)
            })
            .collect();
        Self { cells, blocks }
    }

    fn at(&self, block: Entity) -> Option<Vec2> {
        self.blocks.iter().find(|(e, ..)| *e == block).map(|(_, at, _)| *at)
    }

    /// The block to take next from `pos`: the nearest that can be got at
    /// from outside and nobody has claimed, with room to work beside whoever
    /// is already at it. (It was the one farthest from the wreck's middle,
    /// which half the time was on the far side.)
    fn nearest_open(&self, pos: Vec2, claimed: &HashSet<Entity>) -> Option<Entity> {
        let busy: Vec<Vec2> = self.blocks.iter().filter(|(e, ..)| claimed.contains(e)).map(|(_, at, _)| *at).collect();
        let worth = |at: Vec2, open: bool| {
            let crowded = busy.iter().any(|b| b.distance(at) < ELBOW);
            at.distance(pos) + if crowded { ELBOW_WORTH } else { 0.0 } + if open { 0.0 } else { 1.0e6 }
        };
        self.blocks
            .iter()
            .filter(|(e, ..)| !claimed.contains(e))
            .min_by(|a, b| worth(a.1, a.2).total_cmp(&worth(b.1, b.2)))
            .map(|(e, ..)| *e)
    }
}

impl Leg {
    fn new(points: Vec<Vec2>, inverse: &bevy::math::Affine3A, ship_at: Vec2) -> Self {
        let points = points.into_iter().map(|p| inverse.transform_point3(p.extend(0.0)).truncate()).collect();
        Self { points, next: 0, ship_at }
    }

    /// Fly on along it, turning to face the way they're going. True at the end.
    fn fly(&mut self, pos: &mut Vec2, transform: &mut Transform, frame: &GlobalTransform, dt: f32) -> bool {
        let inverse = frame.affine().inverse();
        let mut local = inverse.transform_point3(pos.extend(0.0)).truncate();
        let (there, heading) = go_along(&mut local, &self.points, &mut self.next, EVA_SPEED * dt);
        *pos = frame.transform_point(local.extend(0.0)).truncate();
        transform.translation.x = pos.x;
        transform.translation.y = pos.y;
        if let Some(h) = heading {
            // Eased round, not snapped: there's nothing to push off out there.
            let want = frame.rotation() * facing(h);
            transform.rotation = transform.rotation.slerp(want, (dt * 6.0).min(1.0));
        }
        there
    }
}

/// Crew art faces up; turned to face `heading` (crew::walking does the same).
fn facing(heading: Vec2) -> Quat {
    Quat::from_rotation_z(heading.to_angle() - std::f32::consts::FRAC_PI_2)
}

/// Wreck center + bounding radius (with clearance margin) for steering.
fn wreck_bounds(
    wreck_gt: &GlobalTransform,
    wreck: Entity,
    children_query: &Query<&Children>,
    block_query: &BlockQuery,
) -> (Vec2, f32) {
    let center = wreck_gt.translation().truncate();
    let mut radius: f32 = 60.0;
    if let Ok(children) = children_query.get(wreck) {
        for child in children.iter() {
            if let Ok((gt, _)) = block_query.get(child) {
                radius = radius.max(gt.translation().truncate().distance(center) + 50.0);
            }
        }
    }
    (center, radius)
}

/// How far the ship is from the worksite: its root to the wreck's rim, never
/// below zero. The rim sits at or inside the nearest block the dispatch check
/// measures to, so anything close enough to order a detail out is at least as
/// close by this measure, and can't be recalled for the same distance.
fn worksite_distance(ship_pos: Vec2, wreck_center: Vec2, wreck_radius: f32) -> f32 {
    (ship_pos.distance(wreck_center) - wreck_radius).max(0.0)
}

/// Banks whatever this crew member is carrying into the cargo hold.
fn deposit(
    eva: &mut EvaSalvaging,
    inventory: &mut Inventory,
    notifications: &mut MessageWriter<ShowNotification>,
) {
    let Some(item) = eva.carrying.take() else { return };
    if inventory.add_item(item, 1) {
        notifications.write(ShowNotification {
            message: format!("Crew salvaged {}", item.name()),
            notification_type: NotificationType::Success,
            duration: 2.0,
        });
    } else {
        eva.recalled = true;
        notifications.write(ShowNotification {
            message: format!("Cargo hold full - {} jettisoned!", item.name()),
            notification_type: NotificationType::Warning,
            duration: 3.0,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn board_crew(
    commands: &mut Commands,
    ship: Entity,
    entity: Entity,
    eva: &EvaSalvaging,
    // Where aboard they turn up, ship-local; None is back where they were.
    at: Option<Vec2>,
    transform: &mut Transform,
    crew: &mut CrewMember,
    sprite: &mut Sprite,
) {
    transform.translation = at.map_or(eva.home_local, |p| p.extend(eva.home_local.z));
    transform.rotation = Quat::IDENTITY;
    sprite.color = eva.base_color;
    if crew.health > 0.0 {
        crew.state = CrewState::Idle;
    }
    // try_* — the crew member may have died (and been despawned) the
    // same frame they board; see the despawn-race pattern in wreck.rs.
    // Back through the lock, the suit goes back on its rack. Suits never came
    // off: every detail permanently took four out of the airlock, until "all
    // suits are already out" and salvage stopped working for the rest of the
    // run.
    commands
        .entity(entity)
        .try_insert(ChildOf(ship))
        .try_remove::<EvaSalvaging>()
        .try_remove::<Suited>();
}

#[cfg(test)]
mod range_tests {
    use super::*;

    /// The tutorial stall: an order accepted at the dispatch limit must not
    /// trip the break-off on the next tick. Wreck of radius 600 (bounds pad
    /// its farthest block by 50), ship parked right at ORDER_RANGE from its
    /// nearest block.
    #[test]
    fn a_detail_ordered_at_the_limit_is_not_called_straight_back() {
        let center = Vec2::ZERO;
        let radius = 600.0;
        let nearest_block = radius - 50.0;
        let ship = Vec2::new(nearest_block + ORDER_RANGE - 1.0, 0.0);
        assert!(worksite_distance(ship, center, radius) < BREAK_RANGE);
    }

    /// A ship that genuinely leaves still recalls them.
    #[test]
    fn flying_off_breaks_the_detail_off() {
        let ship = Vec2::new(600.0 + BREAK_RANGE + 10.0, 0.0);
        assert!(worksite_distance(ship, Vec2::ZERO, 600.0) > BREAK_RANGE);
    }

    /// Parked inside the wreck's bounding circle reads as zero, not negative.
    #[test]
    fn alongside_the_hulk_is_zero() {
        assert_eq!(worksite_distance(Vec2::new(100.0, 0.0), Vec2::ZERO, 600.0), 0.0);
    }

    /// Crew on the far side of a big hulk, with the ship at the break limit,
    /// are still on a normal trip -- not stranded.
    #[test]
    fn far_side_of_a_big_wreck_is_not_stranded() {
        let big_hulk_span = 2.0 * 900.0;
        assert!(BREAK_RANGE + big_hulk_span < TELEPORT_RANGE);
    }
}

#[cfg(test)]
mod out_of_reach_tests {
    use super::*;

    fn app(wreck_at: f32) -> App {
        let mut app = App::new();
        app.init_resource::<InteractPress>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<crate::world::home_base::SystemStations>();
        app.add_message::<ShowNotification>();
        app.add_systems(Update, (crate::resources::refresh_interact_press, order_salvage_detail).chain());
        app.world_mut().spawn((Ship, GlobalTransform::default()));
        app.world_mut().spawn((
            GlobalTransform::from_xyz(wreck_at, 0.0, 0.0),
            Wreck { loot_remaining: 3, is_explored: false },
            PointOfInterest { poi_type: PoiType::Wreck, discovered: true },
        ));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyF);
        app
    }

    fn notices(app: &App) -> Vec<String> {
        app.world().resource::<Messages<ShowNotification>>().iter_current_update_messages().map(|n| n.message.clone()).collect()
    }

    /// F near a wreck that's just too far says so, and leaves the press free.
    #[test]
    fn a_wreck_just_past_reach_is_explained() {
        let mut app = app(ORDER_RANGE + 400.0);
        app.update();
        assert_eq!(notices(&app), vec!["Wreck out of reach (3.4 km) - close within 3.0 km to send a detail.".to_string()]);
        assert!(app.world().resource::<InteractPress>().pending());
    }

    /// A hulk with its cargo gone but its plating still there is still work:
    /// the order goes through (here as far as the suit check, with no airlock
    /// aboard), instead of F doing nothing at all.
    #[test]
    fn a_gutted_hulk_with_plating_can_still_be_ordered() {
        let mut app = App::new();
        app.init_resource::<InteractPress>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<crate::world::home_base::SystemStations>();
        app.add_message::<ShowNotification>();
        app.add_systems(Update, (crate::resources::refresh_interact_press, order_salvage_detail).chain());
        app.world_mut().spawn((Ship, GlobalTransform::default()));
        let hulk = app.world_mut().spawn((
            GlobalTransform::from_xyz(800.0, 0.0, 0.0),
            Wreck { loot_remaining: 0, is_explored: true },
            PointOfInterest { poi_type: PoiType::Wreck, discovered: true },
        )).id();
        let plate = app.world_mut().spawn((
            HullSegment::default(),
            Sprite::default(),
            GlobalTransform::from_xyz(820.0, 0.0, 0.0),
        )).id();
        app.world_mut().entity_mut(hulk).add_child(plate);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyF);
        app.update();
        assert_eq!(notices(&app), vec!["No airlock aboard - nowhere to suit up for EVA.".to_string()]);
    }

    /// Nothing anywhere near: nothing to explain.
    /// Inside docking range F docks, unless the ship is alongside a wreck
    /// and nearer it than the station -- and a wreck a few km off, which
    /// used to win just by being nearer than the station's hull, doesn't.
    #[test]
    fn inside_docking_range_f_docks_unless_alongside_a_wreck() {
        // Haven's approach: 5 km off the hull, a chunk wreck 2.5 km away.
        assert!(station_takes_the_press(5_000.0, 2_500.0));
        // Alongside a wreck, well off the station: salvage.
        assert!(!station_takes_the_press(5_000.0, 600.0));
        // Alongside a wreck that sits against the hull, nearer the station: dock.
        assert!(station_takes_the_press(300.0, 900.0));
    }

    #[test]
    fn no_wreck_nearby_says_nothing() {
        let mut app = app(ORDER_RANGE * 6.0);
        app.update();
        assert!(notices(&app).is_empty());
    }
}

#[cfg(test)]
mod pause_recall_tests {
    use super::*;
    use crate::states::GameState;
    use bevy::state::app::StatesPlugin;

    /// One hand out on a wreck, in flight.
    fn app_with_detail_out() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins(StatesPlugin);
        app.insert_state(GameState::Exploring);
        app.init_resource::<Inventory>();
        app.add_message::<ShowNotification>();
        schedule_recall(&mut app);
        app.world_mut().spawn(Ship);
        let wreck = app.world_mut().spawn_empty().id();
        let hand = app.world_mut().spawn((
            CrewMember {
                name: "Ash".into(),
                health: 100.0,
                max_health: 100.0,
                oxygen: 100.0,
                morale: 100.0,
                state: CrewState::Salvaging,
            },
            Transform::default(),
            Sprite::default(),
            EvaSalvaging {
                wreck,
                grab_target: wreck,
                phase: EvaPhase::Outbound,
                carrying: None,
                recalled: false,
                home_local: Vec3::ZERO,
                base_color: Color::WHITE,
                lock: None,
                leg: None,
            },
        )).id();
        app.update();
        (app, hand)
    }

    fn go(app: &mut App, state: GameState) {
        app.world_mut().resource_mut::<NextState<GameState>>().set(state);
        app.update();
    }

    fn out(app: &App, hand: Entity) -> bool {
        app.world().get::<EvaSalvaging>(hand).is_some()
    }

    #[test]
    fn pausing_leaves_the_detail_at_work() {
        let (mut app, hand) = app_with_detail_out();
        go(&mut app, GameState::Paused);
        assert!(out(&app, hand), "ESC recalled the salvage detail");
        go(&mut app, GameState::Exploring);
        assert!(out(&app, hand), "resuming recalled the salvage detail");
    }

    #[test]
    fn docking_recalls_the_detail() {
        let (mut app, hand) = app_with_detail_out();
        go(&mut app, GameState::StationDocked);
        assert!(!out(&app, hand));
    }

    /// Quit to menu from the pause screen never leaves Exploring again, so
    /// the recall has to happen on the way out of Paused.
    #[test]
    fn quitting_from_the_pause_menu_recalls_the_detail() {
        let (mut app, hand) = app_with_detail_out();
        go(&mut app, GameState::Paused);
        go(&mut app, GameState::MainMenu);
        assert!(!out(&app, hand));
    }
}

#[cfg(test)]
mod trip_tests {
    use super::*;
    use crate::crew::navigation::NavCell;
    use std::time::Duration;

    const FRAME: f32 = 0.05;

    /// A ship three cells by eleven with a corridor down it and a lock at its
    /// upper end, and a square hulk well off to the right of it.
    fn app(frame: f32) -> (App, Entity, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, TransformPlugin));
        app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(frame)));
        app.insert_resource(crate::vfx::effect_textures::EffectTextures::empty());
        app.init_resource::<Inventory>().init_resource::<Statistics>().add_message::<ShowNotification>();
        app.add_systems(Update, run_salvage_detail);

        let mut nav = NavGrid::default();
        for y in -5..=5 {
            nav.cells.insert(IVec2::new(0, y), NavCell::Hallway);
        }
        let ship = app.world_mut().spawn((Ship, nav, Transform::default())).id();
        for x in -1..=1 {
            for y in -5..=5 {
                block(&mut app, ship, IVec2::new(x, y));
            }
        }
        let wreck = app
            .world_mut()
            .spawn((
                Wreck { loot_remaining: 2, is_explored: false },
                PointOfInterest { poi_type: PoiType::Wreck, discovered: true },
                Transform::from_xyz(1_500.0, 0.0, 0.0),
            ))
            .id();
        for x in -3..=3 {
            for y in -3..=3 {
                block(&mut app, wreck, IVec2::new(x, y));
            }
        }
        (app, ship, wreck)
    }

    fn block(app: &mut App, on: Entity, cell: IVec2) {
        app.world_mut().spawn((
            HullSegment::default(),
            Sprite { custom_size: Some(Vec2::splat(GRID_SIZE)), ..default() },
            Transform::from_translation(grid_to_local(cell).extend(0.0)),
            ChildOf(on),
        ));
    }

    /// Someone sent out from the corridor's lower end, as the order sends them.
    fn send(app: &mut App, ship: Entity, wreck: Entity) -> Entity {
        let home = grid_to_local(IVec2::new(0, -5));
        let (lock, way) = way_to_lock(app.world().get::<NavGrid>(ship), home, Some(IVec2::new(0, 5)));
        assert_eq!(way.len(), 11, "not down the corridor: {way:?}");
        app.world_mut()
            .spawn((
                CrewMember { name: "Ash".into(), health: 100.0, max_health: 100.0, oxygen: 100.0, morale: 100.0, state: CrewState::Salvaging },
                Transform::from_translation(home.extend(CREW_Z)),
                Sprite::default(),
                EvaSalvaging {
                    wreck,
                    grab_target: wreck,
                    phase: EvaPhase::ToLock { way, next: 0 },
                    carrying: None,
                    recalled: false,
                    home_local: home.extend(CREW_Z),
                    base_color: Color::WHITE,
                    lock,
                    leg: None,
                },
            ))
            .id()
    }

    /// Fly it until `done`, handing back where they were each frame.
    fn fly(app: &mut App, hand: Entity, frame: f32, done: impl Fn(&App) -> bool) -> Vec<Vec2> {
        let mut track = Vec::new();
        for _ in 0..(180.0 / frame) as usize {
            app.update();
            track.push(app.world().get::<Transform>(hand).unwrap().translation.truncate());
            if done(app) {
                return track;
            }
        }
        panic!("still at it after three minutes, at {:?}", track.last());
    }

    fn carrying(app: &App, hand: Entity) -> bool {
        app.world().get::<EvaSalvaging>(hand).is_some_and(|e| e.carrying.is_some())
    }

    /// Down the corridor, out of the lock, to the near side of the hulk, and
    /// back to the lock: no farther than it is.
    #[test]
    fn a_trip_goes_out_and_back_the_short_way() {
        let (mut app, ship, wreck) = app(FRAME);
        let hand = send(&mut app, ship, wreck);
        let out = fly(&mut app, hand, FRAME, |a| carrying(a, hand));
        let lock = grid_to_local(IVec2::new(0, 5));
        assert!(out.iter().any(|p| p.distance(lock) < 10.0), "never came by the lock");
        let took = *out.last().unwrap();
        assert!(took.x < 1_500.0 - 150.0, "went for {took}, not the near side");
        // Inside the corridor until out.
        let left = out.iter().position(|p| p.distance(lock) < 10.0).unwrap();
        assert!(out[..left].iter().all(|p| p.x.abs() < 5.0), "through the walls");

        let back = fly(&mut app, hand, FRAME, |a| !carrying(a, hand));
        assert!(back.last().unwrap().distance(lock) < 15.0, "home to {}, not the lock", back.last().unwrap());
        let flown: f32 = back.windows(2).map(|w| w[0].distance(w[1])).sum();
        assert!(flown < took.distance(lock) * 1.1, "{flown:.0} flown for {:.0}", took.distance(lock));
        assert_eq!(app.world().resource::<Inventory>().items.values().sum::<u32>(), 1);
    }

    /// With time at four times the speed on a slow machine, the same.
    #[test]
    fn fast_time_changes_nothing() {
        let (mut app, ship, wreck) = app(0.4);
        let hand = send(&mut app, ship, wreck);
        fly(&mut app, hand, 0.4, |a| carrying(a, hand));
        let back = fly(&mut app, hand, 0.4, |a| !carrying(a, hand));
        assert!(back.last().unwrap().distance(grid_to_local(IVec2::new(0, 5))) < 1.0);
    }

    /// Four sent out take four different blocks.
    #[test]
    fn no_two_take_the_same_block() {
        let (mut app, ship, wreck) = app(FRAME);
        let hands: Vec<Entity> = (0..4).map(|_| send(&mut app, ship, wreck)).collect();
        for _ in 0..200 {
            app.update();
        }
        let taken: HashSet<Entity> = hands.iter().map(|h| app.world().get::<EvaSalvaging>(*h).unwrap().grab_target).collect();
        assert_eq!(taken.len(), 4);
        assert!(!taken.contains(&wreck));
    }

    /// Called back, they come in by the lock and are aboard there, a
    /// corridor's walk from their post.
    #[test]
    fn recalled_they_board_at_the_lock() {
        let (mut app, ship, wreck) = app(FRAME);
        let hand = send(&mut app, ship, wreck);
        for _ in 0..240 {
            app.update();
        }
        app.world_mut().get_mut::<EvaSalvaging>(hand).unwrap().recalled = true;
        fly(&mut app, hand, FRAME, |a| a.world().get::<EvaSalvaging>(hand).is_none());
        assert_eq!(app.world().get::<ChildOf>(hand).unwrap().parent(), ship);
        let at = app.world().get::<Transform>(hand).unwrap().translation;
        assert!(at.truncate().distance(grid_to_local(IVec2::new(0, 5))) < 1.0 && (at.z - CREW_Z).abs() < 0.01, "{at}");
    }
}
