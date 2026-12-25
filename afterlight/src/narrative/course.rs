//! Set course: one key plots the jumps to the lead being followed.
//!
//! The jump drive only reaches so far (celestial::warp::drive_reach), so a
//! far system takes several jumps, and until now the player picked each one
//! on the map by hand. Slash plots the whole way to the lead being followed
//! (narrative::direction): fewest jumps, then the shortest way, never
//! through the dark without a ward. The first jump is set as the warp
//! target, so G just goes; after each jump the next one is set. The HUD says
//! what is next and the map draws the whole way.
//!
//! Picking something else on the map, or arriving somewhere off the route,
//! drops the course.

use bevy::prelude::*;

use crate::celestial::resources::{GalaxyMap, GalaxyWarpTarget, PendingGalaxyWarpTarget, SystemStreamingManager};
use crate::events::{NotificationType, ShowNotification};
use crate::states::GameState;

/// Where a course goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dest {
    System(u32),
    /// A point in open space (the summit site).
    Point(Vec2),
}

/// Why there is no route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRoute {
    /// You are already there.
    Here,
    /// The only ways there go through the dark, or end in it: a Dark Ward
    /// would do.
    NeedsWard,
    /// Some gap is wider than the drive reaches: refit the drive.
    TooFar,
}

/// The way from where you are to `to`: the jumps to make, in order, each no
/// longer than `reach`, through no taken system unless `ward` (Haven is
/// never taken). Fewest jumps first, then the shortest way.
pub fn route(galaxy: &GalaxyMap, at: Vec2, here: Option<u32>, to: Dest, reach: f32, ward: bool) -> Result<Vec<GalaxyWarpTarget>, NoRoute> {
    if let Dest::System(id) = to {
        if here == Some(id) {
            return Err(NoRoute::Here);
        }
    }
    match search(galaxy, at, here, to, reach, ward) {
        Some(hops) => Ok(hops),
        None if !ward && search(galaxy, at, here, to, reach, true).is_some() => Err(NoRoute::NeedsWard),
        None => Err(NoRoute::TooFar),
    }
}

fn search(galaxy: &GalaxyMap, at: Vec2, here: Option<u32>, to: Dest, reach: f32, ward: bool) -> Option<Vec<GalaxyWarpTarget>> {
    // Nodes: where you are (0), every system you may enter, and the end.
    let open = |s: &&crate::celestial::resources::StarSystemDef| ward || !super::front::is_taken(s);
    let systems: Vec<(u32, Vec2)> = galaxy.systems.iter().filter(open).filter(|s| Some(s.id) != here).map(|s| (s.id, s.galaxy_pos)).collect();
    let mut nodes: Vec<(Option<GalaxyWarpTarget>, Vec2)> = vec![(None, at)];
    nodes.extend(systems.iter().map(|(id, p)| (Some(GalaxyWarpTarget::System(*id)), *p)));
    let end = match to {
        Dest::System(id) => nodes.iter().position(|(t, _)| *t == Some(GalaxyWarpTarget::System(id)))?,
        Dest::Point(p) => {
            // Open space: reached only with a ward if it's the summit site,
            // which is the only point a course is ever set to.
            if !ward {
                return None;
            }
            nodes.push((Some(GalaxyWarpTarget::BlindPoint(p)), p));
            nodes.len() - 1
        }
    };
    // Dijkstra on (jumps, distance), a few dozen nodes.
    let n = nodes.len();
    let mut best: Vec<Option<(u32, f32)>> = vec![None; n];
    let mut from: Vec<Option<usize>> = vec![None; n];
    let mut done = vec![false; n];
    best[0] = Some((0, 0.0));
    loop {
        let next = (0..n).filter(|i| !done[*i] && best[*i].is_some()).min_by(|a, b| {
            let (ja, da) = best[*a].unwrap();
            let (jb, db) = best[*b].unwrap();
            ja.cmp(&jb).then(da.total_cmp(&db))
        });
        let Some(u) = next else { break };
        if u == end {
            break;
        }
        done[u] = true;
        let (j, d) = best[u].unwrap();
        // The end is a point in open space: never a stop on the way.
        for v in 0..n {
            if done[v] || v == 0 {
                continue;
            }
            let hop = nodes[u].1.distance(nodes[v].1);
            if hop > reach {
                continue;
            }
            let cand = (j + 1, d + hop);
            let better = match best[v] {
                None => true,
                Some((bj, bd)) => cand.0 < bj || (cand.0 == bj && cand.1 < bd),
            };
            if better {
                best[v] = Some(cand);
                from[v] = Some(u);
            }
        }
    }
    best[end]?;
    let mut hops = Vec::new();
    let mut i = end;
    while i != 0 {
        hops.push(nodes[i].0?);
        i = from[i]?;
    }
    hops.reverse();
    Some(hops)
}

/// The fuel a route takes, by the drive's own pricing.
pub fn fuel_for(galaxy: &GalaxyMap, at: Vec2, hops: &[GalaxyWarpTarget]) -> f32 {
    let mut from = at;
    let mut total = 0.0;
    for hop in hops {
        let Some(to) = crate::celestial::warp::target_galaxy_pos(galaxy, *hop) else { continue };
        total += crate::celestial::warp::interstellar_fuel_cost(from.distance(to) / crate::celestial::galaxy::GALAXY_RADIUS);
        from = to;
    }
    total
}

/// A course being followed: the jumps still to make, and where it ends.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct Course {
    pub hops: Vec<GalaxyWarpTarget>,
    /// The name of where it ends.
    pub to: String,
}

impl Course {
    pub fn active(&self) -> bool {
        !self.hops.is_empty()
    }
}

fn name_of(galaxy: &GalaxyMap, target: GalaxyWarpTarget) -> String {
    match target {
        GalaxyWarpTarget::System(id) => galaxy.systems.iter().find(|s| s.id == id).map_or_else(|| "somewhere".to_string(), |s| s.name.clone()),
        GalaxyWarpTarget::BlindPoint(_) => "the summit site".to_string(),
    }
}

/// The HUD's line for a course: where the next jump goes, and how many after.
pub fn course_line(galaxy: &GalaxyMap, course: &Course) -> Option<String> {
    let next = *course.hops.first()?;
    let after = course.hops.len() - 1;
    let more = match after {
        0 => String::new(),
        1 => ", 1 more after".to_string(),
        n => format!(", {n} more after"),
    };
    Some(format!("COURSE to {}: next jump {} [G]{more}", course.to, name_of(galaxy, next)))
}

/// Where the lead being followed is, as a destination.
fn dest_of(goal: &super::summit::SummitObjective) -> Option<Dest> {
    goal.system.map(Dest::System).or(goal.place.map(Dest::Point))
}

/// Slash: plot the course to the lead being followed and set its first jump.
#[allow(clippy::too_many_arguments)]
fn set_course(
    keyboard: Res<ButtonInput<KeyCode>>,
    goal: Res<super::direction::Goal>,
    galaxy: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    fuel: Res<crate::resources::FuelState>,
    ward: Option<Res<super::ward::WardState>>,
    mut course: ResMut<Course>,
    mut pending: ResMut<PendingGalaxyWarpTarget>,
    mut notes: MessageWriter<ShowNotification>,
) {
    if !keyboard.just_pressed(KeyCode::Slash) {
        return;
    }
    let say = |notes: &mut MessageWriter<ShowNotification>, message: String, kind: NotificationType| {
        notes.write(ShowNotification { message, notification_type: kind, duration: 6.0 });
    };
    let Some(dest) = dest_of(&goal.0) else {
        say(&mut notes, "No course to set: the lead you're following has no place yet. [,] picks another.".into(), NotificationType::Info);
        return;
    };
    let reach = crate::celestial::warp::drive_reach(fuel.drive, &galaxy);
    let warded = ward.as_ref().is_some_and(|w| w.aboard);
    match route(&galaxy, streaming.current_galaxy_pos, streaming.loaded_system, dest, reach, warded) {
        Ok(hops) => {
            let to = name_of(&galaxy, *hops.last().unwrap());
            let need = fuel_for(&galaxy, streaming.current_galaxy_pos, &hops);
            *course = Course { hops: hops.clone(), to: to.clone() };
            pending.0 = Some(hops[0]);
            info!("COURSE to {to}: {} jumps, {need:.0} fuel ({:.0} aboard)", hops.len(), fuel.current_fuel);
            let jumps = if hops.len() == 1 { "1 jump".to_string() } else { format!("{} jumps", hops.len()) };
            let mut message = format!("Course set to {to}: {jumps}. [G] for the first.");
            let first = fuel_for(&galaxy, streaming.current_galaxy_pos, &hops[..1]);
            if first > fuel.current_fuel {
                // "On the way" is no help when the first jump is the problem.
                message.push_str(&format!(
                    " The first jump takes {first:.0} fuel and you have {:.0}: dock here first [F], a berth tops the tank up.",
                    fuel.current_fuel
                ));
            } else if need > fuel.current_fuel {
                message.push_str(&format!(" It takes {need:.0} fuel and you have {:.0}: refuel on the way.", fuel.current_fuel));
            }
            say(&mut notes, message, NotificationType::Success);
        }
        Err(why) => {
            info!("COURSE refused: {why:?}");
            let message = match why {
                NoRoute::Here => "You're already there.".to_string(),
                NoRoute::NeedsWard => format!("No course: the way there is through the dark. {}", super::ward::missing(ward.as_deref())),
                NoRoute::TooFar => "No course: a gap on the way is wider than the drive reaches. Refit the drive at a station [U].".to_string(),
            };
            say(&mut notes, message, NotificationType::Warning);
        }
    }
}

/// After each jump: the next one, or arrival, or off course.
fn follow_course(
    mut arrived: MessageReader<crate::celestial::events::WarpJumpCompleted>,
    galaxy: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    mut course: ResMut<Course>,
    mut pending: ResMut<PendingGalaxyWarpTarget>,
    mut notes: MessageWriter<ShowNotification>,
) {
    for jump in arrived.read() {
        let Some(&next) = course.hops.first() else { continue };
        let on_route = match next {
            GalaxyWarpTarget::System(id) => jump.system_id == Some(id),
            GalaxyWarpTarget::BlindPoint(p) => jump.system_id.is_none() && streaming.current_galaxy_pos.distance(p) < crate::celestial::galaxy::SNAP_TOLERANCE,
        };
        if !on_route {
            info!("COURSE dropped: arrived off the route");
            *course = Course::default();
            continue;
        }
        course.hops.remove(0);
        match course.hops.first() {
            Some(&following) => {
                pending.0 = Some(following);
                info!("COURSE next jump {} ({} left)", name_of(&galaxy, following), course.hops.len());
                notes.write(ShowNotification {
                    message: format!("Next jump: {} [G]", name_of(&galaxy, following)),
                    notification_type: NotificationType::Info,
                    duration: 5.0,
                });
            }
            None => {
                info!("COURSE arrived at {}", course.to);
                *course = Course::default();
            }
        }
    }
}

/// Picking somewhere else on the map means you're not following the course.
fn drop_course_on_another_pick(pending: Res<PendingGalaxyWarpTarget>, mut course: ResMut<Course>) {
    if !pending.is_changed() || !course.active() {
        return;
    }
    if let Some(picked) = pending.0 {
        if Some(&picked) != course.hops.first() {
            info!("COURSE dropped: another target picked");
            *course = Course::default();
        }
    }
}

// ---------------------------------------------------------------------------
// The last leg: the starport, inside the system
// ---------------------------------------------------------------------------

/// Farther than this from a starport the goal is at, and the in-system dash
/// is set to take you there.
pub const DASH_FROM: f32 = 25_000.0;
/// How far short of the starport's reach the dash stops.
const DASH_SHORT: f32 = 2_500.0;

/// The last leg, when the goal is a starport in this system: how far off it
/// is, and the dash point set for it.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct Approach {
    /// Kilometres to the starport, while it is far enough to dash.
    pub far_km: Option<f32>,
    /// The dash target this set (ui::PendingWarpTarget), to take back.
    set: Option<Vec2>,
    /// Just arrived in this system: bring the ship out by the goal's
    /// starport once its place is known, for this long yet (seconds).
    drop_into: Option<(u32, f32)>,
}

/// How long after a jump the drop by the starport may still happen.
const DROP_WINDOW: f32 = 5.0;

/// Where to dash to, for a starport at `at` reaching `extent`, from `pos`:
/// `beside_port`, unless you're near it already. None when you're within
/// `DASH_FROM` of its reach: close enough to fly in (and, a city's reach
/// being tens of kilometres, measured from its edge, not its middle).
pub fn dash_point(pos: Vec2, at: Vec2, extent: f32) -> Option<Vec2> {
    let outside = pos.distance(at) - (extent + DOCK_REACH);
    (outside > DASH_FROM).then(|| beside_port(pos, at, extent))
}

/// Beside a starport at `at` reaching `extent`, on the side `pos` is: inside
/// docking reach, clear of its hull.
pub fn beside_port(pos: Vec2, at: Vec2, extent: f32) -> Vec2 {
    at + (pos - at).normalize_or(Vec2::X) * (extent + DASH_SHORT)
}

/// Where a dash aimed at `target` comes out, with this system's starport (its
/// place now, and its reach) where it is: one aimed beside the starport comes
/// out beside it. The aim was taken when the charge began, on a point that
/// moves with its planet, and stopped a little short of it at that: it came
/// out just past where F docks, every time.
pub fn landing(target: Vec2, port: Option<(Vec2, f32)>) -> Vec2 {
    match port {
        Some((at, extent)) if (extent..extent + DOCK_REACH + NEAR_AIM).contains(&target.distance(at)) => beside_port(target, at, extent),
        _ => target,
    }
}

/// How far past docking reach still counts as aimed at the starport.
const NEAR_AIM: f32 = 6_000.0;

/// Whether a job in hand wants the starport of system `here`: its cargo is
/// for that port and no other station there takes it.
fn work_for_port(jobs: &crate::diplomacy::jobs::Jobs, here: u32) -> bool {
    jobs.list.iter().any(|j| {
        j.status == crate::diplomacy::jobs::JobStatus::Active && j.system() == here && super::summit::aim_of(j) == super::summit::Aim::Port
    })
}

/// Whether you're bound for the starport of system `id`: the goal is there;
/// or the goal is somewhere else altogether and you've brought this port's
/// cargo along. (A goal here that isn't the port comes first.)
fn wants_port(goal: &super::direction::Goal, jobs: Option<&crate::diplomacy::jobs::Jobs>, id: u32) -> bool {
    match goal.0.system {
        Some(to) if to == id => goal.0.aim == super::summit::Aim::Port,
        _ => jobs.is_some_and(|j| work_for_port(j, id)),
    }
}

/// A jump charging toward the starport you're bound for: have it built on the
/// way, and come out beside it (diplomacy::stations).
fn port_ahead(
    goal: Res<super::direction::Goal>,
    jobs: Option<Res<crate::diplomacy::jobs::Jobs>>,
    preload: Option<ResMut<crate::celestial::resources::WarpPreload>>,
) {
    let Some(mut preload) = preload else { return };
    if !preload.port && preload.incoming().is_some_and(|id| wants_port(&goal, jobs.as_deref(), id)) {
        preload.port = true;
    }
}

/// How far past its hull a starport takes F to dock (diplomacy::stations).
const DOCK_REACH: f32 = crate::diplomacy::stations::DOCK_MARGIN;

/// The jump lands by the system's outpost; the faction's starport, where the
/// people are, can be well over a hundred kilometres off (a first player
/// arrived at Morrow, pressed every key the HUD named, and never found the
/// Abbess). When the goal is that starport and it's far, the in-system dash
/// is pointed at it, so G takes you there.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn approach_the_port(
    goal: Res<super::direction::Goal>,
    streaming: Res<SystemStreamingManager>,
    ports: Res<crate::diplomacy::stations::FactionStations>,
    mut ship: Query<(&mut Transform, &mut crate::components::Velocity, Has<crate::ui::MapWarpCharging>, Has<crate::celestial::components::WarpCharging>), With<crate::components::Ship>>,
    mut arrived: MessageReader<crate::celestial::events::WarpJumpCompleted>,
    mut dash: ResMut<crate::ui::PendingWarpTarget>,
    mut approach: ResMut<Approach>,
    mut notes: MessageWriter<ShowNotification>,
    jobs: Option<Res<crate::diplomacy::jobs::Jobs>>,
) {
    let here = streaming.loaded_system;
    let wanted = here.is_some_and(|id| wants_port(&goal, jobs.as_deref(), id));
    let post = ports.post.filter(|p| Some(p.0) == here && wanted);
    // A jump into the system the goal's starport is in comes out in its
    // lane, not by the outpost a hundred kilometres off: the far side of
    // the system cost a third of the tank to dash across, every visit.
    // Usually the jump has seen to it already (`port_ahead`); if not, the
    // starport's place is only known once its planet is out, a frame or two
    // after arrival, so the drop waits for it (a few seconds at most).
    for jump in arrived.read() {
        approach.drop_into = jump.system_id.map(|id| (id, DROP_WINDOW));
    }
    if let Some((system, left)) = approach.drop_into {
        let left = left - 1.0 / 60.0;
        approach.drop_into = (left > 0.0 && here == Some(system)).then_some((system, left));
        if let (Some((_, at, extent)), Ok((mut tf, mut vel, false, false))) = (post, ship.single_mut()) {
            let pos = tf.translation.truncate();
            if let Some(point) = dash_point(pos, at, extent) {
                info!("COURSE dropped into the starport's lane, {:.0} km nearer", pos.distance(point) / 1000.0);
                tf.translation.x = point.x;
                tf.translation.y = point.y;
                vel.0 = Vec2::ZERO;
            }
            // Either way you're beside it.
            if at.distance(tf.translation.truncate()) < extent + DOCK_REACH + DASH_FROM {
                notes.write(ShowNotification { message: "The drive brings you out by the starport. [F] docks.".into(), notification_type: NotificationType::Info, duration: 5.0 });
            }
            approach.drop_into = None;
        }
    }
    let ship = ship.single().map(|(tf, _, dashing, jumping)| (tf, dashing, jumping));
    let want = match (post, ship) {
        (Some((_, at, extent)), Ok((tf, dashing, jumping))) if !dashing && !jumping => {
            let pos = tf.translation.truncate();
            dash_point(pos, at, extent).map(|p| (p, pos.distance(at) / 1000.0))
        }
        _ => None,
    };
    let far_km = want.map(|(_, km)| (km / 5.0).round() * 5.0);
    match want {
        Some((point, _)) => {
            // Only into an empty slot or our own: a point the player picked
            // on the map is theirs.
            if dash.0.is_none() || dash.0 == approach.set {
                if dash.0 != Some(point) && approach.set.is_none_or(|s| s.distance(point) > 1_000.0) {
                    dash.0 = Some(point);
                    if approach.set.is_none() {
                        info!("COURSE dash set for the starport, {:.0} km off", pos_km(want));
                    }
                    approach.set = Some(point);
                }
            }
        }
        None => {
            if let Some(ours) = approach.set.take() {
                if dash.0 == Some(ours) {
                    dash.0 = None;
                }
            }
        }
    }
    if approach.far_km != far_km {
        approach.far_km = far_km;
    }
}

fn pos_km(want: Option<(Vec2, f32)>) -> f32 {
    want.map_or(0.0, |w| w.1)
}

/// The HUD's line for the last leg.
pub fn approach_line(approach: &Approach) -> Option<String> {
    approach.far_km.map(|km| format!("The starport is {km:.0} km off: [G] dashes there, then [F] docks."))
}

fn forget_on_new_run(mut course: ResMut<Course>, mut approach: ResMut<Approach>) {
    *course = Course::default();
    *approach = Approach::default();
}

pub struct CoursePlugin;

impl Plugin for CoursePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Course>()
            .init_resource::<Approach>()
            .add_systems(Update, (drop_course_on_another_pick, set_course, follow_course, port_ahead, approach_the_port).chain().run_if(in_state(GameState::Exploring)))
            .add_systems(OnEnter(GameState::MainMenu), forget_on_new_run);
    }
}

#[cfg(test)]
mod course_tests {
    use super::*;

    fn galaxy() -> GalaxyMap {
        crate::celestial::galaxy::generate_galaxy_map(42)
    }

    fn pos(g: &GalaxyMap, t: GalaxyWarpTarget) -> Vec2 {
        crate::celestial::warp::target_galaxy_pos(g, t).unwrap()
    }

    /// The furthest system from Haven, the drive's shortest reach, and a
    /// route there that never jumps further than that.
    #[test]
    fn a_route_never_jumps_past_the_drive() {
        let g = galaxy();
        let reach = crate::celestial::warp::drive_reach(0, &g);
        let far = g.systems.iter().max_by(|a, b| a.galaxy_pos.length().total_cmp(&b.galaxy_pos.length())).unwrap();
        let start = g.systems.iter().find(|s| s.id == 0).unwrap().galaxy_pos;
        let hops = route(&g, start, Some(0), Dest::System(far.id), reach, false).expect("no way to the far edge");
        assert_eq!(*hops.last().unwrap(), GalaxyWarpTarget::System(far.id));
        let mut from = start;
        for hop in &hops {
            let to = pos(&g, *hop);
            assert!(from.distance(to) <= reach + 1.0, "a jump of {:.0} with a reach of {reach:.0}", from.distance(to));
            from = to;
        }
        assert!(hops.len() >= 2, "the far edge in one jump: the test proves nothing");
        assert!(fuel_for(&g, start, &hops) > 0.0);
    }

    /// No hop is wasted: the route is as few jumps as the drive allows, and
    /// one jump when one will do.
    #[test]
    fn fewest_jumps_first() {
        let g = galaxy();
        let reach = crate::celestial::warp::drive_reach(0, &g);
        let start = g.systems.iter().find(|s| s.id == 0).unwrap().galaxy_pos;
        let near = g.systems.iter().filter(|s| s.id != 0).min_by(|a, b| a.galaxy_pos.distance(start).total_cmp(&b.galaxy_pos.distance(start))).unwrap();
        assert_eq!(route(&g, start, Some(0), Dest::System(near.id), reach, false).unwrap().len(), 1);
        // With the biggest drive the far edge takes no more jumps than with the smallest.
        let far = g.systems.iter().max_by(|a, b| a.galaxy_pos.length().total_cmp(&b.galaxy_pos.length())).unwrap();
        let small = route(&g, start, Some(0), Dest::System(far.id), reach, false).unwrap().len();
        let big = route(&g, start, Some(0), Dest::System(far.id), crate::celestial::warp::drive_reach(2, &g), false).unwrap().len();
        assert!(big <= small);
        assert_eq!(route(&g, start, Some(0), Dest::System(0), reach, false), Err(NoRoute::Here));
    }

    /// Without a ward, never into or through a taken system; with one, the
    /// dark is a way like any other. A target in the dark says so.
    #[test]
    fn the_route_avoids_the_dark_without_a_ward() {
        let mut g = galaxy();
        let reach = crate::celestial::warp::drive_reach(0, &g);
        let start = g.systems.iter().find(|s| s.id == 0).unwrap().galaxy_pos;
        let far = g.systems.iter().max_by(|a, b| a.galaxy_pos.length().total_cmp(&b.galaxy_pos.length())).unwrap().id;
        let before = route(&g, start, Some(0), Dest::System(far), reach, false).unwrap();
        // Darken the first stop on the way, if the way has stops.
        if before.len() >= 2 {
            let GalaxyWarpTarget::System(stop) = before[0] else { panic!() };
            g.systems.iter_mut().find(|s| s.id == stop).unwrap().dark = super::super::front::TAKEN;
            let after = route(&g, start, Some(0), Dest::System(far), reach, false);
            match after {
                Ok(hops) => assert!(!hops.contains(&GalaxyWarpTarget::System(stop)), "routed through the dark"),
                Err(why) => assert_eq!(why, NoRoute::NeedsWard),
            }
        }
        g.systems.iter_mut().find(|s| s.id == far).unwrap().dark = super::super::front::TAKEN;
        assert_eq!(route(&g, start, Some(0), Dest::System(far), reach, false), Err(NoRoute::NeedsWard));
        assert!(route(&g, start, Some(0), Dest::System(far), reach, true).is_ok());
    }

    /// A drive that can't bridge a gap says to refit it.
    #[test]
    fn no_route_says_why() {
        let g = galaxy();
        let start = g.systems.iter().find(|s| s.id == 0).unwrap().galaxy_pos;
        let far = g.systems.iter().max_by(|a, b| a.galaxy_pos.length().total_cmp(&b.galaxy_pos.length())).unwrap().id;
        assert_eq!(route(&g, start, Some(0), Dest::System(far), 1_000.0, false), Err(NoRoute::TooFar));
    }

    /// The summit site is open space: the course ends there, and only with a ward.
    #[test]
    fn the_course_to_the_summit_site_ends_in_open_space() {
        let g = galaxy();
        let reach = crate::celestial::warp::drive_reach(0, &g);
        let start = g.systems.iter().find(|s| s.id == 0).unwrap().galaxy_pos;
        let site = super::super::site::pin(&g);
        assert_eq!(route(&g, start, Some(0), Dest::Point(site), reach, false), Err(NoRoute::NeedsWard));
        let hops = route(&g, start, Some(0), Dest::Point(site), reach, true).unwrap();
        assert_eq!(*hops.last().unwrap(), GalaxyWarpTarget::BlindPoint(site));
        assert!(hops[..hops.len() - 1].iter().all(|h| matches!(h, GalaxyWarpTarget::System(_))));
    }

    fn course_app(goal_system: u32) -> App {
        let mut app = App::new();
        let mut goal = super::super::direction::Goal::default();
        goal.0.system = Some(goal_system);
        let g = galaxy();
        let start = g.systems.iter().find(|s| s.id == 0).unwrap().galaxy_pos;
        app.add_message::<ShowNotification>()
            .add_message::<crate::celestial::events::WarpJumpCompleted>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(goal)
            .insert_resource(g)
            .insert_resource(SystemStreamingManager { loaded_system: Some(0), current_galaxy_pos: start, ..default() })
            .insert_resource(crate::resources::FuelState { current_fuel: 100_000.0, ..default() })
            .init_resource::<Course>()
            .init_resource::<PendingGalaxyWarpTarget>()
            .add_systems(Update, (drop_course_on_another_pick, set_course, follow_course).chain());
        app
    }

    fn arrive(app: &mut App, at: GalaxyWarpTarget) {
        let (id, p) = match at {
            GalaxyWarpTarget::System(id) => (Some(id), pos(app.world().resource::<GalaxyMap>(), at)),
            GalaxyWarpTarget::BlindPoint(p) => (None, p),
        };
        {
            let mut s = app.world_mut().resource_mut::<SystemStreamingManager>();
            s.loaded_system = id;
            s.current_galaxy_pos = p;
        }
        // As the warp does on arrival: the target is cleared.
        app.world_mut().resource_mut::<PendingGalaxyWarpTarget>().0 = None;
        app.world_mut().write_message(crate::celestial::events::WarpJumpCompleted { system_id: id });
        app.update();
    }

    /// Slash sets the first jump as the warp target; after each jump the next
    /// is set; at the end the course is done.
    #[test]
    fn the_course_moves_on_after_each_jump() {
        let g = galaxy();
        let far = g.systems.iter().max_by(|a, b| a.galaxy_pos.length().total_cmp(&b.galaxy_pos.length())).unwrap().id;
        let mut app = course_app(far);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Slash);
        app.update();
        let hops = app.world().resource::<Course>().hops.clone();
        assert!(hops.len() >= 2);
        assert_eq!(app.world().resource::<PendingGalaxyWarpTarget>().0, Some(hops[0]));
        let line = course_line(&g, app.world().resource::<Course>()).unwrap();
        assert!(line.contains("[G]") && line.contains("more after"), "{line}");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Slash);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
        for (i, hop) in hops.iter().enumerate() {
            arrive(&mut app, *hop);
            let course = app.world().resource::<Course>();
            if i + 1 < hops.len() {
                assert_eq!(course.hops.first(), Some(&hops[i + 1]), "after jump {i}");
                assert_eq!(app.world().resource::<PendingGalaxyWarpTarget>().0, Some(hops[i + 1]));
            } else {
                assert!(!course.active(), "still on course after arriving");
            }
        }
    }

    /// Far from the starport the goal is at, the dash is aimed just short of
    /// its reach, on your side; close to it, nothing is set.
    #[test]
    fn a_far_starport_gets_the_dash() {
        let at = Vec2::new(0.0, 0.0);
        let far = Vec2::new(140_000.0, 0.0);
        let p = dash_point(far, at, 9_000.0).expect("no dash 140 km out");
        assert!((p.x - (9_000.0 + DASH_SHORT)).abs() < 1.0 && p.y.abs() < 1.0, "{p:?}");
        assert!(p.distance(at) < 9_000.0 + DOCK_REACH, "the dash stops inside docking reach");
        assert!(dash_point(Vec2::new(20_000.0, 0.0), at, 9_000.0).is_none(), "dashing a short way");
        // A big city: 30 km from its middle is already at its edge.
        assert!(dash_point(Vec2::new(30_000.0, 0.0), at, 24_000.0).is_none(), "dashing when F would dock");
        let line = approach_line(&Approach { far_km: Some(140.0), ..default() }).unwrap();
        assert!(line.contains("140 km") && line.contains("[G]") && line.contains("[F]"), "{line}");
    }

    /// A dash aimed there comes out where F docks, though it stops 3,000 short
    /// of its aim and the starport has moved on since; one aimed anywhere
    /// else is left alone.
    #[test]
    fn the_dash_comes_out_in_reach_of_the_dock() {
        let extent = 20_000.0;
        let from = Vec2::new(-160_000.0, 40_000.0);
        let aim = dash_point(from, Vec2::ZERO, extent).unwrap();
        let short = aim + (from - aim).normalize() * 3_000.0;
        for moved in [Vec2::ZERO, Vec2::new(900.0, -600.0), Vec2::new(-1_500.0, 400.0)] {
            let out = landing(short, Some((moved, extent)));
            let past = out.distance(moved) - extent;
            assert!((0.0..DOCK_REACH - 4_000.0).contains(&past), "{past} past its reach");
        }
        let elsewhere = Vec2::new(90_000.0, 0.0);
        assert_eq!(landing(elsewhere, Some((Vec2::ZERO, extent))), elsewhere);
        assert_eq!(landing(elsewhere, None), elsewhere);
    }

    /// The dash point goes only into an empty slot or one this set; a point
    /// the player picked on the map stays theirs; and it is taken back once
    /// the starport is near.
    #[test]
    fn the_dash_never_takes_the_players_own_pick() {
        use crate::components::Ship;
        let mut app = App::new();
        let mut goal = super::super::direction::Goal::default();
        goal.0.system = Some(4);
        goal.0.aim = super::super::summit::Aim::Port;
        let mut ports = crate::diplomacy::stations::FactionStations::default();
        ports.post = Some((4, Vec2::ZERO, 9_000.0));
        app.insert_resource(goal)
            .insert_resource(SystemStreamingManager { loaded_system: Some(4), ..default() })
            .insert_resource(ports)
            .add_message::<crate::celestial::events::WarpJumpCompleted>()
            .add_message::<ShowNotification>()
            .init_resource::<crate::ui::PendingWarpTarget>()
            .init_resource::<Approach>()
            .add_systems(Update, approach_the_port);
        let ship = app.world_mut().spawn((Ship, Transform::from_xyz(140_000.0, 0.0, 0.0), crate::components::Velocity(Vec2::ZERO))).id();
        app.update();
        let set = app.world().resource::<crate::ui::PendingWarpTarget>().0.expect("no dash set");
        assert!(set.x < 15_000.0);
        assert_eq!(app.world().resource::<Approach>().far_km, Some(140.0));
        // Arrived near: taken back.
        app.world_mut().get_mut::<Transform>(ship).unwrap().translation = Vec3::new(12_000.0, 0.0, 0.0);
        app.update();
        assert_eq!(app.world().resource::<crate::ui::PendingWarpTarget>().0, None);
        assert_eq!(app.world().resource::<Approach>().far_km, None);
        // Far again, but the player has picked somewhere else: theirs stays.
        app.world_mut().get_mut::<Transform>(ship).unwrap().translation = Vec3::new(140_000.0, 0.0, 0.0);
        app.world_mut().resource_mut::<crate::ui::PendingWarpTarget>().0 = Some(Vec2::new(0.0, 77_000.0));
        app.update();
        assert_eq!(app.world().resource::<crate::ui::PendingWarpTarget>().0, Some(Vec2::new(0.0, 77_000.0)));
    }

    /// Jumping into the system whose starport is the goal comes out by the
    /// starport, stopped, at no fuel; any other arrival, and any other goal,
    /// is left where the drive put it.
    #[test]
    fn a_jump_to_the_goals_system_comes_out_by_its_starport() {
        use crate::components::{Ship, Velocity};
        let make = |aim: super::super::summit::Aim| {
            let mut app = App::new();
            let mut goal = super::super::direction::Goal::default();
            goal.0.system = Some(4);
            goal.0.aim = aim;
            let mut ports = crate::diplomacy::stations::FactionStations::default();
            ports.post = Some((4, Vec2::ZERO, 9_000.0));
            app.insert_resource(goal)
                .insert_resource(SystemStreamingManager { loaded_system: Some(4), ..default() })
                .insert_resource(ports)
                .add_message::<crate::celestial::events::WarpJumpCompleted>()
                .add_message::<ShowNotification>()
                .init_resource::<crate::ui::PendingWarpTarget>()
                .init_resource::<Approach>()
                .add_systems(Update, approach_the_port);
            let ship = app.world_mut().spawn((Ship, Transform::from_xyz(140_000.0, 0.0, 0.0), Velocity(Vec2::new(500.0, 0.0)))).id();
            app.world_mut().write_message(crate::celestial::events::WarpJumpCompleted { system_id: Some(4) });
            app.update();
            let pos = app.world().get::<Transform>(ship).unwrap().translation.truncate();
            let vel = app.world().get::<Velocity>(ship).unwrap().0;
            (pos, vel)
        };
        let (pos, vel) = make(super::super::summit::Aim::Port);
        assert!(pos.length() < 9_000.0 + DOCK_REACH, "not in docking reach after the jump: {pos:?}");
        assert!(pos.length() > 9_000.0, "dropped inside the starport's hull");
        assert_eq!(vel, Vec2::ZERO);
        let (pos, _) = make(super::super::summit::Aim::Nowhere);
        assert_eq!(pos, Vec2::new(140_000.0, 0.0), "moved for a goal that isn't the starport");
    }

    /// Following the story somewhere else, with a delivery aboard for this
    /// system's starport: the jump still comes out by that port. Without the
    /// job, or with the goal at something else here, it doesn't.
    #[test]
    fn a_delivery_brings_you_out_by_the_port_it_is_for() {
        use crate::components::{Ship, Velocity};
        use crate::diplomacy::jobs::{Job, JobKind, JobStatus, Jobs};
        let come_out = |to: Option<u32>, goal_at: u32| {
            let mut app = App::new();
            let mut goal = super::super::direction::Goal::default();
            goal.0.system = Some(goal_at);
            let mut ports = crate::diplomacy::stations::FactionStations::default();
            ports.post = Some((4, Vec2::ZERO, 9_000.0));
            let mut jobs = Jobs::default();
            if let Some(to_system) = to {
                jobs.list.push(Job {
                    id: 0, giver: "x".into(), faction: crate::ai_ship::components::AiShipType::TheSilence, title: String::new(), brief: String::new(), reward: 0,
                    kind: JobKind::Delivery { to_system, item: crate::resources::ItemType::Crystal, count: 3 }, status: JobStatus::Active, story: None,
                });
            }
            app.insert_resource(goal)
                .insert_resource(jobs)
                .insert_resource(SystemStreamingManager { loaded_system: Some(4), ..default() })
                .insert_resource(ports)
                .add_message::<crate::celestial::events::WarpJumpCompleted>()
                .add_message::<ShowNotification>()
                .init_resource::<crate::ui::PendingWarpTarget>()
                .init_resource::<Approach>()
                .add_systems(Update, approach_the_port);
            let ship = app.world_mut().spawn((Ship, Transform::from_xyz(140_000.0, 0.0, 0.0), Velocity(Vec2::ZERO))).id();
            app.world_mut().write_message(crate::celestial::events::WarpJumpCompleted { system_id: Some(4) });
            app.update();
            app.world().get::<Transform>(ship).unwrap().translation.truncate().length() < 9_000.0 + DOCK_REACH
        };
        assert!(come_out(Some(4), 7), "left far from the port the cargo is for");
        assert!(!come_out(None, 7));
        assert!(!come_out(Some(5), 7), "that cargo is for somewhere else");
        assert!(!come_out(Some(4), 4), "taken away from the goal, which is here");
    }

    /// Picking another target, or arriving off the route, drops the course.
    #[test]
    fn picking_elsewhere_drops_the_course() {
        let g = galaxy();
        let far = g.systems.iter().max_by(|a, b| a.galaxy_pos.length().total_cmp(&b.galaxy_pos.length())).unwrap().id;
        let mut app = course_app(far);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Slash);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
        let first = app.world().resource::<Course>().hops[0];
        let other = g.systems.iter().map(|s| GalaxyWarpTarget::System(s.id)).find(|t| *t != first && *t != GalaxyWarpTarget::System(0)).unwrap();
        app.world_mut().resource_mut::<PendingGalaxyWarpTarget>().0 = Some(other);
        app.update();
        assert!(!app.world().resource::<Course>().active(), "the course survived another pick");
        // Set again, then arrive somewhere else.
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Slash);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
        arrive(&mut app, other);
        assert!(!app.world().resource::<Course>().active(), "the course survived arriving off the route");
    }
}
