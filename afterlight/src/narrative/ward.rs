//! The Dark Ward: the one block that lets a ship into a system the Cascade
//! has taken ("Live Cascade plan", the user's addition).
//!
//! Without one aboard the warp drive refuses to jump into the dark. With one,
//! you can go in, but its draw climbs steeply with how deep you are (systems
//! in from the edge of the dark), how long you stay, and how big the ship is:
//! a small ship can linger at the edge, a big one deep in can only touch and
//! leave. When the power runs short the ward fails in stages: first every
//! readout lies, then the crew start to break, then the hull goes.
//!
//! The pattern comes from the Abbess with the second piece of the summit
//! record; before that the yard won't lay one.

use bevy::prelude::*;

use crate::celestial::resources::{GalaxyMap, SystemStreamingManager};
use crate::components::{CrewMember, HullSegment, Module, ModuleType, Ship};

use super::front::is_taken;

/// What a ward draws outside the dark.
pub const IDLE_DRAW: f32 = 10.0;
/// The summit record step that gives you the pattern.
pub const PATTERN_STEP: u8 = 2;
/// Seconds of a failing ward before the crew start to break, and before the
/// hull goes.
const CREW_BREAK_AFTER: f32 = 15.0;
const HULL_GOES_AFTER: f32 = 45.0;
/// What a failing ward costs per second: crew health, and a share of each
/// hull plate's full health.
const CREW_HURT_PER_SEC: f32 = 1.5;
const HULL_SHARE_PER_SEC: f32 = 0.01;

/// How many systems in from the edge of the dark a system is: 1 next to a
/// system still standing, more the further in. 0 if it isn't taken.
pub fn depth(galaxy: &GalaxyMap, id: u32) -> u32 {
    use crate::celestial::galaxy::nearest_neighbors;
    let taken = |id: u32| galaxy.systems.iter().find(|s| s.id == id).is_some_and(is_taken);
    if !taken(id) {
        return 0;
    }
    let neighbours = |id: u32| {
        let mut n = nearest_neighbors(galaxy, id, 3);
        n.extend(galaxy.systems.iter().filter(|s| nearest_neighbors(galaxy, s.id, 3).contains(&id)).map(|s| s.id));
        n
    };
    let mut seen = vec![id];
    let mut ring = vec![id];
    for d in 1..=galaxy.systems.len() as u32 {
        let mut next = Vec::new();
        for at in &ring {
            for n in neighbours(*at) {
                if !taken(n) {
                    return d;
                }
                if !seen.contains(&n) {
                    seen.push(n);
                    next.push(n);
                }
            }
        }
        if next.is_empty() {
            return d;
        }
        ring = next;
    }
    galaxy.systems.len() as u32
}

/// The ward's draw: 40 for a hundred-block ship one system in, doubling with
/// each system deeper and climbing 40% a minute inside.
pub fn draw(blocks: usize, depth: u32, minutes_inside: f32) -> f32 {
    40.0 * (blocks as f32 / 100.0) * 2f32.powi(depth as i32) * 1.4f32.powf(minutes_inside)
}

/// How the ward is doing, for the HUD, the warp drive and the failure.
#[derive(Resource, Default, Debug)]
pub struct WardState {
    /// A working ward is aboard.
    pub aboard: bool,
    /// A ward is aboard but isn't working, and why.
    pub idle: Option<IdleWard>,
    /// Seconds spent in the dark this time.
    pub inside: f32,
    /// Seconds the ward has been failing.
    pub failing: f32,
    /// The draw it needs right now.
    pub need: f32,
    stage: u8,
    jolt_timer: f32,
}

/// Why a ward that's aboard does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleWard {
    Off,
    Broken,
}

/// What the drive says it is missing. "It needs a Dark Ward aboard" with one
/// built and switched off sent a player looking for another ward.
pub fn missing(ward: Option<&WardState>) -> &'static str {
    match ward.and_then(|w| w.idle) {
        Some(IdleWard::Off) => "The Dark Ward aboard is switched off: pause [Esc], open the modules [P] and turn it on.",
        Some(IdleWard::Broken) => "The Dark Ward aboard is broken: repair it first.",
        None => "It needs a Dark Ward aboard.",
    }
}

/// Whether the warp drive will take you to `target`: anywhere standing, or
/// into the dark with a working ward aboard.
pub fn may_enter(galaxy: &GalaxyMap, target: u32, ward_aboard: bool) -> bool {
    ward_aboard || !galaxy.systems.iter().find(|s| s.id == target).is_some_and(is_taken)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn run_ward(
    time: Res<Time>,
    galaxy: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    power: Res<crate::resources::PowerState>,
    mut state: ResMut<WardState>,
    mut interference: ResMut<super::interference::Interference>,
    ship: Query<Entity, With<Ship>>,
    mut modules: Query<(&mut Module, &ChildOf)>,
    mut hull: Query<(&mut HullSegment, &ChildOf)>,
    mut crew: Query<&mut CrewMember, Without<crate::ai_ship::components::OwnedByAiShip>>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
    site: Option<Res<super::site::AtSite>>,
) {
    let Ok(ship) = ship.single() else { return };
    let dt = time.delta_secs();
    let here = streaming.loaded_system.and_then(|id| galaxy.systems.iter().find(|s| s.id == id));
    // The summit site is in the dark too, though it is no system.
    let at_site = site.is_some_and(|s| s.0);
    let in_dark = here.is_some_and(is_taken) || at_site;

    let blocks = modules.iter().filter(|(_, p)| p.parent() == ship).count() + hull.iter().filter(|(_, p)| p.parent() == ship).count();
    let wards = modules
        .iter()
        .filter(|(m, p)| p.parent() == ship && m.module_type == ModuleType::DarkWard && m.is_active && m.health > 0.0)
        .count();
    state.aboard = wards > 0;
    state.idle = if wards > 0 {
        None
    } else {
        // One that only needs switching on, before one that needs mending.
        let mut idle = None;
        for (m, _) in modules.iter().filter(|(m, p)| p.parent() == ship && m.module_type == ModuleType::DarkWard) {
            if m.health > 0.0 {
                idle = Some(IdleWard::Off);
                break;
            }
            idle = Some(IdleWard::Broken);
        }
        idle
    };

    if !in_dark {
        state.inside = 0.0;
        state.failing = 0.0;
        state.stage = 0;
        state.need = 0.0;
        for (mut m, p) in &mut modules {
            if p.parent() == ship && m.module_type == ModuleType::DarkWard && m.power_consumption != IDLE_DRAW {
                m.power_consumption = IDLE_DRAW;
            }
        }
        return;
    }

    state.inside += dt;
    let deep = here.map_or(1, |s| depth(&galaxy, s.id));
    state.need = draw(blocks, deep, state.inside / 60.0) * if at_site { super::site::SITE_DRAW } else { 1.0 };
    if wards > 0 {
        let each = state.need / wards as f32;
        for (mut m, p) in &mut modules {
            if p.parent() == ship && m.module_type == ModuleType::DarkWard {
                m.power_consumption = each;
            }
        }
    }

    let holding = wards > 0 && power.power_balance >= 0.0;
    if std::env::var("AFTERLIGHT_WARD").is_ok() && (state.inside % 5.0) < dt {
        info!("WARD: {} for {:.0}s, depth {deep}, {blocks} blocks, draw {:.0}, power balance {:.0}", if holding { "holding" } else { "failing" }, state.inside, state.need, power.power_balance);
    }
    if holding {
        state.failing = 0.0;
        state.stage = 0;
        // Even held, nothing in here reads quite true.
        state.jolt_timer += dt;
        if state.jolt_timer >= 7.0 {
            state.jolt_timer = 0.0;
            interference.jolt(0.8, 2);
        }
        return;
    }

    state.failing += dt;
    let stage = if state.failing >= HULL_GOES_AFTER { 3 } else if state.failing >= CREW_BREAK_AFTER { 2 } else { 1 };
    if stage > state.stage {
        state.stage = stage;
        let message = match stage {
            1 if wards == 0 => "No ward. Nothing reads true in here.",
            1 => "The ward is starving. Nothing reads true.",
            2 => "The crew are breaking. Get out of the dark.",
            _ => "The hull is coming apart. Get out now.",
        };
        notes.write(crate::events::ShowNotification {
            message: message.into(),
            notification_type: crate::events::NotificationType::Danger,
            duration: 6.0,
        });
    }
    interference.jolt(0.3, 3);
    if stage >= 2 {
        for mut c in &mut crew {
            c.health = (c.health - CREW_HURT_PER_SEC * dt).max(0.0);
        }
    }
    if stage >= 3 {
        for (mut seg, p) in &mut hull {
            if p.parent() == ship && seg.health > 0.0 {
                seg.health = (seg.health - seg.max_health * HULL_SHARE_PER_SEC * dt).max(0.0);
            }
        }
    }
}

/// Darkness at which the system you're in counts as being reached: the
/// warning to get out.
const REACHING: f32 = 0.6;
/// Seconds a ward has to be failing before the dark has you.
const THROWN_AFTER: f32 = 60.0;
/// What being thrown out of the dark costs: a share of every plate's full
/// health, and a share of the crew.
const THROWN_HULL: f32 = 0.25;
const THROWN_CREW: f32 = 0.10;

/// The dark had you: you stayed in it without a ward that held. The full
/// game's ending hangs on this (the quiet one, when there's nowhere left to
/// go); the demo throws you back to Haven instead.
#[derive(Message, Clone, Copy, Debug)]
pub struct CascadeReachedYou {
    /// Where it had you: a taken system, or None at the summit site.
    pub system: Option<u32>,
}

/// The demo stops the story before its end, so the dark can't end a demo run.
pub fn is_demo() -> bool {
    super::summit::last_step() < super::summit::STEPS_IN_ALL
}

/// Warn once when the system you're in starts to go: you have a few minutes.
fn warn_reaching(
    galaxy: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
    mut warned: Local<Option<u32>>,
) {
    let Some(sys) = streaming.loaded_system.and_then(|id| galaxy.systems.iter().find(|s| s.id == id)) else { return };
    if sys.dark < REACHING || is_taken(sys) || *warned == Some(sys.id) {
        return;
    }
    *warned = Some(sys.id);
    notes.write(crate::events::ShowNotification {
        message: format!("The dark is reaching {}. Its light is going. Jump out while you can.", sys.name),
        notification_type: crate::events::NotificationType::Danger,
        duration: 10.0,
    });
}

/// Stay in the dark long enough without a ward that holds and it has you.
/// In the demo it spits you out at Haven, hurt.
#[allow(clippy::too_many_arguments)]
fn thrown_out(
    mut commands: Commands,
    state: Res<WardState>,
    streaming: Res<SystemStreamingManager>,
    ship: Query<Entity, (With<Ship>, Without<crate::celestial::components::WarpCharging>)>,
    mut hull: Query<(&mut HullSegment, &ChildOf)>,
    mut crew: Query<&mut CrewMember, Without<crate::ai_ship::components::OwnedByAiShip>>,
    mut reached: MessageWriter<CascadeReachedYou>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
) {
    if state.failing < THROWN_AFTER {
        return;
    }
    // No system to be in at the summit site, and the dark has you all the same.
    let Ok(ship) = ship.single() else { return };
    let system = streaming.loaded_system;
    reached.write(CascadeReachedYou { system });
    if !is_demo() {
        return;
    }
    info!("WARD: the dark has the ship at {system:?}; thrown back to Haven");
    for (mut seg, p) in &mut hull {
        if p.parent() == ship && seg.health > 0.0 {
            seg.health = (seg.health - seg.max_health * THROWN_HULL).max(1.0);
        }
    }
    let mut lost = 0;
    let total = crew.iter().count();
    for mut c in crew.iter_mut().take(((total as f32) * THROWN_CREW).ceil() as usize) {
        c.health = 0.0;
        lost += 1;
    }
    // Home, the long way round: the jump costs nothing and you don't choose it.
    commands.entity(ship).insert(crate::celestial::components::WarpCharging {
        target: crate::celestial::resources::GalaxyWarpTarget::System(0),
        charge_timer: Timer::from_seconds(0.5, TimerMode::Once),
        fuel_cost: 0.0,
        until_loaded: false,
    });
    notes.write(crate::events::ShowNotification {
        message: format!("The dark had you. It let go at Haven. {lost} of the crew didn't come back."),
        notification_type: crate::events::NotificationType::Danger,
        duration: 10.0,
    });
}

/// The yard won't lay a ward until the Abbess has given you the pattern.
pub fn pattern_known(contacts: &crate::diplomacy::contacts::Contacts) -> bool {
    contacts.summit.done >= PATTERN_STEP
}

/// Debug override, in the house style: `AFTERLIGHT_WARD=1` turns one of your
/// ship's sensor or storage blocks into a Dark Ward at launch, so a ward can
/// be flown into the dark without the story's pattern or a refit first.
fn ward_from_env(ship: Query<Entity, With<Ship>>, mut modules: Query<(&mut Module, &ChildOf)>, mut done: Local<bool>) {
    if *done || std::env::var("AFTERLIGHT_WARD").ok().as_deref() != Some("1") {
        return;
    }
    let Ok(ship) = ship.single() else { return };
    let spare = modules.iter_mut().find(|(m, p)| {
        p.parent() == ship && m.health > 0.0 && matches!(m.module_type.category(), crate::components::ModuleCategory::Detection | crate::components::ModuleCategory::Storage)
    });
    if let Some((mut m, _)) = spare {
        info!("AFTERLIGHT_WARD: {:?} is now a Dark Ward", m.module_type);
        m.module_type = ModuleType::DarkWard;
        m.is_active = true;
        m.power_consumption = IDLE_DRAW;
        *done = true;
    }
}

pub struct WardPlugin;

impl Plugin for WardPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WardState>()
            .add_message::<CascadeReachedYou>()
            .add_systems(Update, (ward_from_env, run_ward, warn_reaching, thrown_out).chain().run_if(in_state(crate::states::GameState::Exploring)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The summit site is the story's own errand, and a big ship has to be
    /// able to fly it: at the site's share of the draw, a ship of fifteen
    /// hundred blocks with a modest two thousand of power to spare holds
    /// its ward for well over a minute and a half.
    #[test]
    fn the_ward_gives_a_big_ship_a_minute_at_the_site() {
        let spare = 2_000.0;
        let at = |minutes: f32| draw(1_500, 1, minutes) * super::super::site::SITE_DRAW;
        assert!(at(0.0) < spare * 0.5, "starving on arrival: {}", at(0.0));
        assert!(at(1.5) < spare, "a minute and a half in, the ward is already failing: {}", at(1.5));
        assert!(at(2.5) < spare, "{}", at(2.5));
        // And it is still a clock: nobody sits there for ten minutes.
        assert!(at(10.0) > spare * 4.0);
        // Then a minute more before the dark has the ship.
        assert!(THROWN_AFTER >= 60.0);
    }

    /// Small and shallow is cheap; deeper, longer or bigger costs far more.
    #[test]
    fn the_draw_climbs_steeply() {
        let base = draw(100, 1, 0.0);
        assert!((base - 80.0).abs() < 0.01);
        assert!(draw(100, 2, 0.0) > base * 1.9);
        assert!(draw(100, 1, 5.0) > base * 5.0);
        assert!(draw(400, 1, 0.0) > base * 3.9);
    }

    /// The edge of the dark is depth 1; further in is deeper; a standing
    /// system is depth 0.
    #[test]
    fn depth_counts_in_from_the_edge() {
        let mut galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        assert_eq!(depth(&galaxy, 5), 0);
        super::super::front::seed_origin(&mut galaxy);
        let origin = super::super::front::origin(&galaxy).unwrap();
        assert_eq!(depth(&galaxy, origin), 1);
        // Take everything but Haven: the far edge is now deep.
        let ids: Vec<u32> = galaxy.systems.iter().map(|s| s.id).collect();
        for id in ids {
            super::super::front::take(&mut galaxy, id);
        }
        assert!(depth(&galaxy, origin) > 1);
    }

    /// The demo stops before the story's end, so the dark throws you back
    /// rather than ending the run.
    #[test]
    fn the_demo_throws_you_back() {
        assert!(is_demo(), "the demo build would let the dark end a run");
    }

    /// A ward that's aboard and off, or broken, is told apart from none.
    #[test]
    fn the_drive_says_what_is_wrong_with_the_ward() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<GalaxyMap>()
            .init_resource::<SystemStreamingManager>()
            .init_resource::<crate::resources::PowerState>()
            .init_resource::<WardState>()
            .init_resource::<super::super::interference::Interference>()
            .add_message::<crate::events::ShowNotification>()
            .add_systems(Update, run_ward);
        let ship = app.world_mut().spawn(Ship).id();
        let mut say = |app: &mut App| {
            app.update();
            missing(Some(app.world().resource::<WardState>()))
        };
        assert!(say(&mut app).contains("needs a Dark Ward"));
        let ward = app
            .world_mut()
            .spawn((
                Module {
                    module_type: ModuleType::DarkWard, health: 80.0, max_health: 80.0, power_consumption: IDLE_DRAW, power_generation: 0.0,
                    is_active: false, grid_position: IVec2::ZERO, size: IVec2::ONE, rotation: crate::components::Rotation::East,
                },
                ChildOf(ship),
            ))
            .id();
        assert!(say(&mut app).contains("switched off"));
        app.world_mut().get_mut::<Module>(ward).unwrap().health = 0.0;
        assert!(say(&mut app).contains("broken"));
        {
            let mut m = app.world_mut().get_mut::<Module>(ward).unwrap();
            m.health = 80.0;
            m.is_active = true;
        }
        say(&mut app);
        assert!(app.world().resource::<WardState>().aboard);
        assert_eq!(app.world().resource::<WardState>().idle, None);
    }

    /// The warp drive takes you into the dark only with a ward.
    #[test]
    fn no_ward_no_entry() {
        let mut galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        super::super::front::take(&mut galaxy, 5);
        assert!(!may_enter(&galaxy, 5, false));
        assert!(may_enter(&galaxy, 5, true));
        assert!(may_enter(&galaxy, 6, false));
    }
}
