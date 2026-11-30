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
    let warded = ward.is_some_and(|w| w.aboard);
    match route(&galaxy, streaming.current_galaxy_pos, streaming.loaded_system, dest, reach, warded) {
        Ok(hops) => {
            let to = name_of(&galaxy, *hops.last().unwrap());
            let need = fuel_for(&galaxy, streaming.current_galaxy_pos, &hops);
            *course = Course { hops: hops.clone(), to: to.clone() };
            pending.0 = Some(hops[0]);
            info!("COURSE to {to}: {} jumps, {need:.0} fuel ({:.0} aboard)", hops.len(), fuel.current_fuel);
            let jumps = if hops.len() == 1 { "1 jump".to_string() } else { format!("{} jumps", hops.len()) };
            let mut message = format!("Course set to {to}: {jumps}. [G] for the first.");
            if need > fuel.current_fuel {
                message.push_str(&format!(" It takes {need:.0} fuel and you have {:.0}: refuel on the way.", fuel.current_fuel));
            }
            say(&mut notes, message, NotificationType::Success);
        }
        Err(why) => {
            info!("COURSE refused: {why:?}");
            let message = match why {
                NoRoute::Here => "You're already there.".to_string(),
                NoRoute::NeedsWard => "No course: the way there is through the dark. It needs a Dark Ward aboard.".to_string(),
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

fn forget_on_new_run(mut course: ResMut<Course>) {
    *course = Course::default();
}

pub struct CoursePlugin;

impl Plugin for CoursePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Course>()
            .add_systems(Update, (drop_course_on_another_pick, set_course, follow_course).chain().run_if(in_state(GameState::Exploring)))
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
