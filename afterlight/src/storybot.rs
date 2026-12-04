//! The story bot: plays the Summit Record from the start, the way a player
//! would, and writes down everything a player would have had to work out.
//!
//! `AFTERLIGHT_STORYBOT=1` arms it. It presses the same keys a player presses
//! (set course, jump, fly, dock, turn tabs, talk, take the work, fight) and
//! follows only what the game tells the player: the lead being followed
//! (narrative::direction::Goal) and the HUD's own words. It never reaches
//! into the story to move it on itself.
//!
//! It keeps a journal (`AFTERLIGHT_STORYBOT_DIR`, default
//! /tmp/afterlight_storybot/journal.txt): every message shown, every card,
//! every HUD line, every key it pressed and why, and a FRICTION line wherever
//! a player would have been stuck or confused: a goal that doesn't change for
//! minutes, a course refused, a dock refused, a hint that names a key that did
//! nothing. It stops after `AFTERLIGHT_STORYBOT_UNTIL` pieces of the record
//! (default 1: the Abbess, her three jobs and the minutes) or at the deadline.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;

use bevy::input::InputSystems;
use bevy::prelude::*;

use crate::ai_ship::components::{AiShip, AiShipState, AiShipTarget, AiShipWreck};
use crate::ai_ship::fleet::FleetMember;
use crate::celestial::components::WarpCharging;
use crate::celestial::resources::SystemStreamingManager;
use crate::components::{DockTab, DockTabState, DockingOverlay, Ship};
use crate::diplomacy::contacts::{self, Contacts};
use crate::diplomacy::jobs::{JobStatus, Jobs};
use crate::diplomacy::stations::{StationAnchor, StationCore};
use crate::events::ShowNotification;
use crate::narrative::reader::LogQueue;
use crate::narrative::summit::Aim;
use crate::resources::{Currency, InputState, MarketEvents};
use crate::states::GameState;

/// Fight at this range, and fire inside that.
const STANDOFF: f32 = 2_600.0;
const FIRE_RANGE: f32 = 5_000.0;
/// A goal unchanged this long (seconds of game time) is written down as stuck.
const STUCK_AFTER: f32 = 240.0;
/// Seconds between decisions: about a player's pace with keys.
const BEAT: f32 = 0.6;

#[derive(Resource)]
pub struct StoryBot {
    held: HashSet<KeyCode>,
    taps: Vec<KeyCode>,
    emulated: HashSet<KeyCode>,
    aim: Option<Vec2>,
    journal: Option<std::fs::File>,
    /// Game seconds since the run began.
    t: f32,
    beat: f32,
    until: u8,
    deadline: f32,
    done: bool,
    /// The HUD line last seen, and since when.
    last_line: String,
    line_since: f32,
    stuck_said: bool,
    /// This dock visit: what has been done in the Comm directory.
    visit: Visit,
    /// A course has been asked for since the last arrival.
    asked_course: bool,
    /// Cards are read for a moment before they are closed.
    card_up: f32,
    /// What was last pressed and why, to catch keys that do nothing.
    last_press: Option<(KeyCode, String, f32)>,
    milestones: Vec<(f32, String)>,
    /// When the bot last wrote down where it is steering.
    nav_at: f32,
    /// Friction already written down, and when.
    said: Vec<(String, f32)>,
}

#[derive(Default, Clone, PartialEq)]
struct Visit {
    talked: Vec<String>,
    took: bool,
    leave_at: Option<f32>,
    tab_presses: u8,
}

impl StoryBot {
    fn log(&mut self, kind: &str, msg: &str) {
        // The same complaint once a minute is plenty.
        if kind == "FRICTION" {
            if self.said.iter().any(|(m, at)| m == msg && self.t - at < 60.0) {
                return;
            }
            self.said.retain(|(m, _)| m != msg);
            self.said.push((msg.to_string(), self.t));
        }
        let line = format!("t={:>7.1}  [{kind}] {msg}", self.t);
        info!("STORYBOT {line}");
        if let Some(f) = self.journal.as_mut() {
            let _ = writeln!(f, "{line}");
            let _ = f.flush();
        }
    }

    fn tap(&mut self, key: KeyCode, why: &str) {
        self.taps.push(key);
        self.log("key", &format!("{key:?}: {why}"));
        self.last_press = Some((key, why.to_string(), self.t));
    }

    fn hold(&mut self, key: KeyCode) {
        self.held.insert(key);
    }

    fn milestone(&mut self, what: String) {
        if self.milestones.iter().any(|(_, m)| *m == what) {
            return;
        }
        self.log("MILESTONE", &what);
        self.milestones.push((self.t, what));
    }
}

/// Presses and releases what the brain asked for (as autoplay does).
fn apply_keys(mut keyboard: ResMut<ButtonInput<KeyCode>>, mut bot: ResMut<StoryBot>) {
    let mut want: HashSet<KeyCode> = bot.held.clone();
    // A tap on a key already down isn't a press: let it up this frame and
    // tap it on the next (Space closing a card right after firing).
    let taps: Vec<KeyCode> = bot.taps.drain(..).collect();
    for key in taps {
        if bot.emulated.contains(&key) && !want.contains(&key) {
            bot.taps.push(key);
        } else if bot.emulated.contains(&key) {
            want.remove(&key);
            bot.taps.push(key);
        } else {
            want.insert(key);
        }
    }
    for key in bot.emulated.difference(&want).copied().collect::<Vec<_>>() {
        keyboard.release(key);
    }
    for key in &want {
        keyboard.press(*key);
    }
    // Held keys stay down until the next decision (brain clears them each
    // beat). Cleared here every frame, W was down one frame in thirty: the
    // throttle averaged 3% and a planet's pull carried the ship off.
    bot.emulated = want;
}

fn apply_aim(mut input: ResMut<InputState>, bot: Res<StoryBot>) {
    if let Some(aim) = bot.aim {
        input.gamepad_aim = Some(aim);
    }
}

/// Everything shown to the player goes in the journal.
fn record_what_is_shown(mut bot: ResMut<StoryBot>, mut toasts: MessageReader<ShowNotification>) {
    for t in toasts.read() {
        let msg = t.message.clone();
        bot.log("shown", &msg);
    }
}

/// Fly toward a point, braking on arrival.
fn fly_to(bot: &mut StoryBot, pos: Vec2, vel: Vec2, to: Vec2, arrive: f32) {
    let d = to - pos;
    let dist = d.length();
    if dist > 1.0 {
        bot.aim = Some(d / dist);
    }
    let closing = if dist > 1.0 { vel.dot(d / dist) } else { 0.0 };
    // Speed to have at this distance: brake well before arriving.
    let want = (dist - arrive).max(0.0).sqrt() * 9.0;
    if dist > arrive && closing < want {
        bot.hold(KeyCode::KeyW);
    } else if closing > want.max(60.0) || dist <= arrive {
        bot.hold(KeyCode::ShiftLeft);
    }
}

fn engage(bot: &mut StoryBot, pos: Vec2, vel: Vec2, at: Vec2) {
    let d = at - pos;
    let dist = d.length();
    if dist > 1.0 {
        bot.aim = Some(d / dist);
    }
    let closing = if dist > 1.0 { vel.dot(d / dist) } else { 0.0 };
    if dist > STANDOFF * 1.15 && closing < 600.0 {
        bot.hold(KeyCode::KeyW);
    } else if dist < STANDOFF * 0.7 {
        bot.hold(KeyCode::KeyS);
    } else if closing > 240.0 {
        bot.hold(KeyCode::ShiftLeft);
    }
    if dist < FIRE_RANGE {
        bot.hold(KeyCode::Space);
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn brain(
    time: Res<Time>,
    state: Res<State<GameState>>,
    mut bot: ResMut<StoryBot>,
    story: (Res<Contacts>, Res<Jobs>, Res<crate::narrative::direction::Goal>, Res<crate::narrative::course::Course>, Res<Currency>, Res<crate::narrative::course::Approach>),
    world: (Res<SystemStreamingManager>, Res<crate::celestial::resources::GalaxyMap>, Res<MarketEvents>, Res<LogQueue>),
    ship: Query<(Entity, &Transform, Option<&crate::components::Velocity>, Has<WarpCharging>, Has<crate::ui::MapWarpCharging>), With<Ship>>,
    ports: (Query<(&Transform, &StationAnchor, &AiShipState), With<StationCore>>, Res<crate::diplomacy::stations::FactionStations>),
    ships: Query<(&Transform, &AiShipState, Option<&FleetMember>, Option<&AiShipTarget>), (With<AiShip>, Without<AiShipWreck>)>,
    windows: Query<&DockTabState, With<DockingOverlay>>,
    extra: (
        Query<&Transform, (With<crate::narrative::beats::ErrandRaider>, Without<AiShipWreck>, Without<Ship>)>,
        Query<&Transform, (With<crate::narrative::summit::StoryBeacon>, Without<Ship>, Without<crate::narrative::beats::ErrandRaider>)>,
    ),
    tutorial: Option<ResMut<crate::tutorial::Tutorial>>,
    supply: (Res<crate::resources::FuelState>, Res<crate::world::home_base::SystemStations>),
    mut exit: MessageWriter<AppExit>,
) {
    let (contacts, work, goal, course, currency, approach) = story;
    let (streaming, galaxy, market, cards) = world;
    let dt = time.delta_secs();
    bot.t += dt;
    bot.beat += dt;
    let summit = &contacts.summit;

    // Milestones, read off the saved story.
    if summit.hailed {
        bot.milestone("hailed by the Silence".into());
    }
    if summit.commissioned {
        bot.milestone("the Abbess asked for the pieces".into());
    }
    for n in 1..=contacts.story.errands {
        bot.milestone(format!("the Abbess's job {n} done"));
    }
    for n in 1..=summit.done {
        bot.milestone(format!("piece {n} of the record"));
    }
    if bot.done {
        bot.held.clear();
        return;
    }
    if summit.done >= bot.until || bot.t > bot.deadline {
        bot.done = true;
        let why = if summit.done >= bot.until { "goal reached" } else { "DEADLINE: ran out of time" };
        let summary: Vec<String> = bot.milestones.iter().map(|(t, m)| format!("{:>7.1}s  {m}", t)).collect();
        bot.log("END", &format!("{why}. Milestones:\n{}", summary.join("\n")));
        exit.write(AppExit::Success);
        return;
    }

    // The HUD's line: written down when it changes, and as stuck when it
    // hasn't for minutes.
    let line = goal.0.line.clone().unwrap_or_default();
    if line != bot.last_line {
        bot.log("hud", &line.replace('\n', " / "));
        bot.last_line = line.clone();
        bot.line_since = bot.t;
        bot.stuck_said = false;
    } else if bot.t - bot.line_since > STUCK_AFTER && !bot.stuck_said {
        bot.stuck_said = true;
        let at = streaming.loaded_system.map_or("open space".to_string(), crate::celestial::galaxy::system_name);
        bot.log("FRICTION", &format!("the HUD has said the same thing for {:.0} s, in {at}: {}", STUCK_AFTER, line.replace('\n', " / ")));
        bot.tap(KeyCode::F7, "screenshot of the stuck moment");
    }

    // Training is the shakedown's own business: skip it.
    if let Some(mut t) = tutorial {
        if t.active {
            t.active = false;
            bot.log("note", "skipped the shakedown");
        }
    }

    if bot.beat < BEAT {
        return;
    }
    bot.beat = 0.0;
    bot.held.clear();

    // A card up: read it, then close it.
    if let Some((title, text)) = cards.pending.first() {
        if bot.card_up == 0.0 {
            let (title, text) = (title.clone(), text.clone());
            bot.log("card", &format!("{title}: {}", text.replace('\n', " ")));
        }
        bot.card_up += BEAT;
        if bot.card_up > 2.0 {
            bot.card_up = 0.0;
            bot.tap(KeyCode::Space, "close the card");
        }
        return;
    }

    match *state.get() {
        GameState::MainMenu => bot.tap(KeyCode::Enter, "new expedition"),
        GameState::StationDocked => bot.tap(KeyCode::Enter, "launch from the berth"),
        GameState::GameOver => {
            bot.log("FRICTION", "the ship was lost");
            bot.done = true;
        }
        GameState::Docked => docked(&mut bot, &contacts, &work, &galaxy, &streaming, &market, &currency, windows.single().ok()),
        GameState::Exploring => {
            bot.visit = Visit::default();
            let Ok((you, tf, vel, jumping, dashing)) = ship.single() else { return };
            let charging = jumping || dashing;
            let pos = tf.translation.truncate();
            let vel = vel.map_or(Vec2::ZERO, |v| v.0);
            if charging {
                return;
            }
            // Self-defence first: anyone with guns on us, close.
            let threat = ships
                .iter()
                .filter(|(_, s, _, target)| !s.is_destroyed && target.is_some_and(|t| t.entity == Some(you)))
                .map(|(t, ..)| t.translation.truncate())
                .filter(|p| p.distance(pos) < 15_000.0)
                .min_by(|a, b| a.distance(pos).total_cmp(&b.distance(pos)));
            if let Some(at) = threat {
                engage(&mut bot, pos, vel, at);
                return;
            }
            // Short of fuel for the next jump: a berth here tops it up.
            let refuel = course
                .hops
                .first()
                .filter(|_| course.active())
                .map(|hop| crate::narrative::course::fuel_for(&galaxy, streaming.current_galaxy_pos, std::slice::from_ref(hop)))
                .filter(|need| *need > supply.0.current_fuel)
                .and_then(|_| supply.1.sites.iter().min_by(|a, b| a.pos.distance(pos).total_cmp(&b.pos.distance(pos))))
                .map(|s| (s.pos, s.dock_range()));
            if let Some((at, range)) = refuel.filter(|_| goal.0.system != streaming.loaded_system) {
                if pos.distance(at) < range - 300.0 {
                    bot.hold(KeyCode::ShiftLeft);
                    bot.tap(KeyCode::KeyF, "dock: not enough fuel for the next jump");
                } else {
                    fly_to(&mut bot, pos, vel, at, range - 800.0);
                }
                return;
            }
            flight(&mut bot, &goal.0, &course, &streaming, pos, vel, (&ports.0, &ports.1), &ships, approach.far_km.is_some(), (&extra.0, &extra.1));
            // Where it is steering, now and then: a stuck flight reads off this.
            if bot.t - bot.nav_at > 20.0 {
                bot.nav_at = bot.t;
                let near = |q: &mut dyn Iterator<Item = Vec2>| q.map(|p| p.distance(pos)).fold(f32::INFINITY, f32::min);
                let beacon = near(&mut extra.1.iter().map(|t| t.translation.truncate()));
                let raider = near(&mut extra.0.iter().map(|t| t.translation.truncate()));
                let facing = (tf.rotation * Vec3::X).truncate();
                let mut keys: Vec<String> = bot.held.iter().map(|k| format!("{k:?}")).collect();
                keys.sort();
                let msg = format!(
                    "goal {:?} aim {:?} | at ({:.0},{:.0}) speed {:.0} facing ({:.2},{:.2}) want {:?} | beacon {:.0} raider {:.0} | holding {}",
                    goal.0.system, goal.0.aim, pos.x, pos.y, vel.length(), facing.x, facing.y, bot.aim.map(|a| (a.x * 100.0).round() / 100.0), beacon, raider, keys.join(",")
                );
                bot.log("nav", &msg);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn flight(
    bot: &mut StoryBot,
    goal: &crate::narrative::summit::SummitObjective,
    course: &crate::narrative::course::Course,
    streaming: &SystemStreamingManager,
    pos: Vec2,
    vel: Vec2,
    ports: (&Query<(&Transform, &StationAnchor, &AiShipState), With<StationCore>>, &crate::diplomacy::stations::FactionStations),
    ships: &Query<(&Transform, &AiShipState, Option<&FleetMember>, Option<&AiShipTarget>), (With<AiShip>, Without<AiShipWreck>)>,
    far: bool,
    extra: (
        &Query<&Transform, (With<crate::narrative::beats::ErrandRaider>, Without<AiShipWreck>, Without<Ship>)>,
        &Query<&Transform, (With<crate::narrative::summit::StoryBeacon>, Without<Ship>, Without<crate::narrative::beats::ErrandRaider>)>,
    ),
) {
    let Some(system) = goal.system else {
        bot.hold(KeyCode::ShiftLeft);
        return;
    };
    // Elsewhere: set a course, then jump, as the HUD says.
    if streaming.loaded_system != Some(system) {
        if !course.active() {
            if !bot.asked_course {
                bot.asked_course = true;
                bot.tap(KeyCode::Slash, "set a course to the goal");
            } else {
                bot.log("FRICTION", "asked for a course and none was set (see the message above)");
                bot.asked_course = false;
            }
            return;
        }
        // Stop before jumping: a drifting ship flies off the arrival point.
        if vel.length() > 80.0 {
            bot.hold(KeyCode::ShiftLeft);
            return;
        }
        bot.tap(KeyCode::KeyG, "jump to the next system on the course");
        return;
    }
    bot.asked_course = false;
    match goal.aim {
        Aim::Port => {
            // Where the starport is, built or not: it is only built when
            // you come near (diplomacy::stations, the same place the edge
            // marker points at).
            let Some((_, at, extent)) = ports.1.post.filter(|p| Some(p.0) == streaming.loaded_system) else {
                bot.log("note", "the goal is a starport and none is known here yet");
                return;
            };
            // Once built, its own reach is what docking checks.
            let extent = ports
                .0
                .iter()
                .filter(|(_, _, s)| !s.is_destroyed)
                .find(|(t, ..)| t.translation.truncate().distance(at) < 5_000.0)
                .map_or(extent, |(_, a, _)| a.extent);
            let reach = extent + 3_500.0;
            let dist = pos.distance(at);
            if dist < reach - 300.0 {
                bot.hold(KeyCode::ShiftLeft);
                bot.tap(KeyCode::KeyF, "dock: in the starport's reach");
            } else if far && vel.length() < 150.0 {
                // The HUD says the starport is far and [G] dashes there.
                bot.tap(KeyCode::KeyG, "dash to the starport, as the HUD says");
            } else if far {
                bot.hold(KeyCode::ShiftLeft);
            } else {
                let stand = at + (pos - at).normalize_or(Vec2::X) * (extent + 1_500.0);
                fly_to(bot, pos, vel, stand, 400.0);
            }
        }
        Aim::Fleet(fleet) => {
            let target = ships
                .iter()
                .filter(|(_, s, m, _)| !s.is_destroyed && m.is_some_and(|m| m.fleet == fleet))
                .map(|(t, ..)| t.translation.truncate())
                .min_by(|a, b| a.distance(pos).total_cmp(&b.distance(pos)));
            match target {
                Some(at) => engage(bot, pos, vel, at),
                None => bot.hold(KeyCode::ShiftLeft),
            }
        }
        // A fight that came to you, a wreck to find, or a wait.
        Aim::Nowhere => {
            let nearest = |points: &mut dyn Iterator<Item = Vec2>| points.min_by(|a, b| a.distance(pos).total_cmp(&b.distance(pos)));
            if let Some(at) = nearest(&mut extra.0.iter().map(|t| t.translation.truncate())) {
                engage(bot, pos, vel, at);
            } else if let Some(at) = nearest(&mut extra.1.iter().map(|t| t.translation.truncate())) {
                fly_to(bot, pos, vel, at, 1_200.0);
            } else {
                bot.hold(KeyCode::ShiftLeft);
            }
        }
    }
}

/// In a starport's window: turn to the Comm directory, find who the story
/// wants, talk, take their work, leave.
#[allow(clippy::too_many_arguments)]
fn docked(
    bot: &mut StoryBot,
    contacts: &Contacts,
    work: &Jobs,
    galaxy: &crate::celestial::resources::GalaxyMap,
    streaming: &SystemStreamingManager,
    market: &MarketEvents,
    currency: &Currency,
    window: Option<&DockTabState>,
) {
    if let Some(at) = bot.visit.leave_at {
        if bot.t >= at {
            bot.visit.leave_at = None;
            bot.tap(KeyCode::Escape, "undock");
        }
        return;
    }
    let Some(window) = window else { return };
    if window.tab != DockTab::Comm {
        bot.visit.tab_presses += 1;
        if bot.visit.tab_presses > 6 {
            bot.log("FRICTION", "pressed E six times and never reached the Comm directory");
            bot.visit.leave_at = Some(bot.t + 1.0);
            return;
        }
        bot.tap(KeyCode::KeyE, "turn to the Comm directory");
        return;
    }
    let owner = market.dock_terms.as_ref().and_then(|t| t.faction);
    let Some(system) = streaming.loaded_system else { return };
    let here = contacts::comm_people(galaxy, contacts, system, owner);
    let summit = &contacts.summit;
    // Who to see: the Abbess until she has asked, then whoever holds the step.
    let wanted = here.iter().position(|c| crate::narrative::summit::wanted(contacts, c));
    let Some(i) = wanted else {
        if !bot.visit.talked.is_empty() || bot.visit.took {
            bot.visit.leave_at = Some(bot.t + 1.5);
        } else {
            let names: Vec<&str> = here.iter().map(|c| c.name.as_str()).collect();
            bot.log("note", &format!("nobody here the story wants (here: {})", names.join(", ")));
            bot.visit.leave_at = Some(bot.t + 1.5);
        }
        return;
    };
    let def = here[i];
    if window.contact != i {
        let key = if window.contact < i { KeyCode::ArrowDown } else { KeyCode::ArrowUp };
        bot.tap(key, &format!("select {}", def.name));
        return;
    }
    if !bot.visit.talked.contains(&def.id) {
        bot.visit.talked.push(def.id.clone());
        bot.tap(KeyCode::Enter, &format!("talk to {}", def.name));
        return;
    }
    // Their ordinary work on offer (the Abbess's first jobs): take it.
    if work.of(&def.id).is_some_and(|j| j.status == JobStatus::Offered) {
        bot.visit.took = true;
        bot.tap(KeyCode::KeyA, &format!("take {}'s job", def.name));
        return;
    }
    // The story's step: the deal way. The first is a price.
    if summit.holds_current(def) && work.story().is_none() && !bot.visit.took {
        let price = crate::diplomacy::jobs::MINUTES_PRICE;
        if summit.current() == Some(1) && currency.credits < price {
            bot.log("note", &format!("{} wants {price} cr and we have {}: back to the Abbess's work", def.name, currency.credits));
        } else {
            bot.visit.took = true;
            bot.tap(KeyCode::Digit1, &format!("take {}'s step the deal way", def.name));
            return;
        }
    }
    bot.visit.leave_at = Some(bot.t + 2.0);
}

/// Faster through the empty stretches, real time near anything that matters.
fn pace(
    bot: Res<StoryBot>,
    state: Res<State<GameState>>,
    mut virtual_time: ResMut<Time<Virtual>>,
    ship: Query<&Transform, With<Ship>>,
    ships: Query<&Transform, (With<AiShip>, Without<AiShipWreck>)>,
) {
    let busy = *state.get() != GameState::Exploring
        || ship.single().is_ok_and(|you| ships.iter().any(|t| t.translation.truncate().distance(you.translation.truncate()) < 20_000.0));
    let want = if busy || bot.done { 1.0 } else { bot_speed() };
    if (virtual_time.relative_speed() - want).abs() > 0.01 {
        virtual_time.set_relative_speed(want);
    }
}

fn bot_speed() -> f32 {
    std::env::var("AFTERLIGHT_STORYBOT_SPEED").ok().and_then(|v| v.parse().ok()).unwrap_or(4.0)
}

pub struct StoryBotPlugin;

impl Plugin for StoryBotPlugin {
    fn build(&self, app: &mut App) {
        if std::env::var("AFTERLIGHT_STORYBOT").ok().as_deref() != Some("1") {
            return;
        }
        let dir = std::env::var("AFTERLIGHT_STORYBOT_DIR").unwrap_or_else(|_| "/tmp/afterlight_storybot".to_string());
        let _ = std::fs::create_dir_all(&dir);
        let journal = OpenOptions::new().create(true).write(true).truncate(true).open(format!("{dir}/journal.txt")).ok();
        let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let mut bot = StoryBot {
            held: HashSet::new(),
            taps: Vec::new(),
            emulated: HashSet::new(),
            aim: None,
            journal,
            t: 0.0,
            beat: 0.0,
            until: env("AFTERLIGHT_STORYBOT_UNTIL", 1.0) as u8,
            deadline: env("AFTERLIGHT_STORYBOT_DEADLINE", 5_400.0),
            done: false,
            last_line: String::new(),
            line_since: 0.0,
            stuck_said: false,
            visit: Visit::default(),
            asked_course: false,
            card_up: 0.0,
            last_press: None,
            milestones: Vec::new(),
            nav_at: 0.0,
            said: Vec::new(),
        };
        bot.log("start", &format!("playing the story until {} piece(s) of the record", bot.until));
        app.insert_resource(bot)
            .add_systems(PreUpdate, apply_keys.after(InputSystems))
            .add_systems(Update, (record_what_is_shown, brain, pace).chain())
            .add_systems(Update, apply_aim.in_set(crate::states::ShipSet::Movement).before(crate::ship::ship_movement));
    }
}
