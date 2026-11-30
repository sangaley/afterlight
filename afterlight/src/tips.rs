//! First-time tips: the shakedown (crate::tutorial) only teaches the loop, so
//! Chief Marlow speaks up the first time the player meets one of the ship's
//! deeper systems. Each tip shows once per player, ever (meta/tips.json, so a
//! new expedition doesn't repeat them), and never during the shakedown.
//!
//! Missile defence has no tip on purpose: working out what stops a missile is
//! left to the player.
//!
//! Besides those three cards, the plain TIPs (`data/tips.json`): short toasts
//! that name a key at the moment it is needed. Some answer an event (a crew
//! member died, the fuel is low, a jump was refused); the rest come one
//! every eight minutes of flight, about something you haven't done yet. Each
//! shows once per player, and Settings > Controls turns them all off or
//! resets them.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::components::Ship;
use crate::events::{CrewDamageSource, CrewDied, HullBreached, NotificationType, ShowNotification};
use crate::ui::menu_buttons::GameSettings;
use crate::narrative::reader::LogQueue;
use crate::resources::{BuildDeck, BuildingState, PowerChannels};
use crate::states::GameState;
use crate::tutorial::Tutorial;

const TIPS_PATH: &str = "meta/tips.json";

/// How long a brownout has to last before Marlow mentions it: a gun cycling
/// for a moment isn't worth a card.
const BROWNOUT_SECS: f32 = 3.0;

/// A first-time tip, by its id in `data/marlow.json`: its words are data,
/// in Marlow's voice while he lives and the ship's own once he doesn't
/// (narrative::marlow).
struct Tip {
    id: &'static str,
}

const BREACH: Tip = Tip { id: "breach" };
const TURRET_DECK: Tip = Tip { id: "turret_deck" };
const BROWNOUT: Tip = Tip { id: "brownout" };

/// The tips this player has already been shown.
#[derive(Resource, Default, Serialize, Deserialize)]
pub struct TipsSeen(pub BTreeSet<String>);

impl TipsSeen {
    /// Marks the tip seen; true only the first time.
    fn first_time(&mut self, tip: &Tip) -> bool {
        self.0.insert(tip.id.to_string())
    }

    /// Queue the tip's card if the player hasn't had it yet. (Written to
    /// disk by `save_tips`, whenever this changes.)
    fn show(&mut self, tip: &Tip, queue: &mut LogQueue, marlow: bool) {
        let Some((title, text)) = crate::narrative::marlow::tip(tip.id, marlow) else { return };
        if !self.first_time(tip) {
            return;
        }
        queue.push_card(crate::narrative::marlow::kicker(marlow), title.to_string(), text.to_string());
    }

    /// Whether a plain TIP has been shown.
    pub fn seen(&self, id: &str) -> bool {
        self.0.contains(&seen_key(id))
    }

    /// Whether the player has done a thing the timed tips watch for.
    pub fn used(&self, flag: &str) -> bool {
        self.0.contains(&used_key(flag))
    }

    /// Forget every tip shown and everything done: they all come again.
    pub fn reset(&mut self) {
        self.0.clear();
    }
}

/// Whether tips are on (Settings > Controls). On when there are no settings.
fn tips_on(settings: Option<&GameSettings>) -> bool {
    settings.is_none_or(|s| s.tips)
}

pub struct TipsPlugin;

impl Plugin for TipsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TipsSeen>()
            .init_resource::<TipClock>()
            .add_systems(Startup, load_tips)
            .add_systems(Update, (breach_tip, turret_deck_tip, brownout_tip))
            .add_systems(Update, (notice_events, watch_what_you_do, release_event_tips, timed_tips, save_tips).chain());
    }
}

fn load_tips(mut seen: ResMut<TipsSeen>) {
    if let Some(loaded) = std::fs::read_to_string(TIPS_PATH).ok().and_then(|d| serde_json::from_str(&d).ok()) {
        *seen = loaded;
    }
    // `AFTERLIGHT_TIPS_RESET=1`: every tip comes again this launch.
    if std::env::var("AFTERLIGHT_TIPS_RESET").ok().as_deref() == Some("1") {
        seen.reset();
        info!("TIP: all tips reset by AFTERLIGHT_TIPS_RESET");
    }
}

/// Write what has been seen and done whenever it changes.
fn save_tips(seen: Res<TipsSeen>) {
    if !seen.is_changed() {
        return;
    }
    let _ = std::fs::create_dir_all("meta");
    if let Ok(data) = serde_json::to_string_pretty(&*seen) {
        let _ = std::fs::write(TIPS_PATH, data);
    }
}

fn training(tutorial: &Tutorial) -> bool {
    tutorial.active
}

/// Whether the tip is in Marlow's voice: only while he is aboard and alive.
fn marlow_speaks(contacts: Option<&crate::diplomacy::contacts::Contacts>) -> bool {
    contacts.is_some_and(crate::narrative::marlow::aboard)
}

/// The first breach in the player's own hull.
fn breach_tip(
    mut breaches: MessageReader<HullBreached>,
    tutorial: Res<Tutorial>,
    parents: Query<&ChildOf>,
    ships: Query<(), With<Ship>>,
    mut seen: ResMut<TipsSeen>,
    mut queue: ResMut<LogQueue>,
    contacts: Option<Res<crate::diplomacy::contacts::Contacts>>,
    settings: Option<Res<GameSettings>>,
) {
    let ours = breaches
        .read()
        .any(|b| parents.get(b.segment).is_ok_and(|p| ships.contains(p.parent())));
    if ours && !training(&tutorial) && tips_on(settings.as_deref()) {
        seen.show(&BREACH, &mut queue, marlow_speaks(contacts.as_deref()));
    }
}

/// The first time build mode goes up onto a turret deck.
fn turret_deck_tip(
    building: Res<BuildingState>,
    tutorial: Res<Tutorial>,
    mut seen: ResMut<TipsSeen>,
    mut queue: ResMut<LogQueue>,
    contacts: Option<Res<crate::diplomacy::contacts::Contacts>>,
    settings: Option<Res<GameSettings>>,
) {
    if building.deck == BuildDeck::Turret && !training(&tutorial) && tips_on(settings.as_deref()) {
        seen.show(&TURRET_DECK, &mut queue, marlow_speaks(contacts.as_deref()));
    }
}

/// The first brownout that lasts, in flight.
fn brownout_tip(
    time: Res<Time>,
    power: Option<Res<PowerChannels>>,
    state: Res<State<GameState>>,
    tutorial: Res<Tutorial>,
    mut since: Local<f32>,
    mut seen: ResMut<TipsSeen>,
    mut queue: ResMut<LogQueue>,
    contacts: Option<Res<crate::diplomacy::contacts::Contacts>>,
    settings: Option<Res<GameSettings>>,
) {
    let short = power.is_some_and(|p| p.brownout) && *state.get() == GameState::Exploring;
    *since = if short { *since + time.delta_secs() } else { 0.0 };
    if *since >= BROWNOUT_SECS && !training(&tutorial) && tips_on(settings.as_deref()) {
        seen.show(&BROWNOUT, &mut queue, marlow_speaks(contacts.as_deref()));
    }
}

// ---------------------------------------------------------------------------
// The plain TIPs
// ---------------------------------------------------------------------------

/// How a TIP toast starts. Tips never answer one another: a toast that
/// starts this way is never read as an event.
pub const TIP_PREFIX: &str = "TIP  ";
/// How long a TIP toast stays up.
const TIP_SECONDS: f32 = 12.0;

#[derive(Deserialize, Debug)]
pub struct TipDef {
    pub id: String,
    /// What it answers (event tips): see the note in data/tips.json.
    #[serde(default)]
    pub on: String,
    /// What having done means it's not needed (timed tips).
    #[serde(default)]
    pub unless: String,
    pub text: String,
}

#[derive(Deserialize)]
pub struct TipData {
    /// Seconds of flight between two timed tips.
    pub every_seconds: f32,
    /// Seconds at least between two event tips.
    pub between_event_tips: f32,
    pub events: Vec<TipDef>,
    pub timed: Vec<TipDef>,
}

/// Every TIP, from `data/tips.json`.
pub fn data() -> &'static TipData {
    static DATA: OnceLock<TipData> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("../data/tips.json")).expect("data/tips.json is malformed"))
}

fn seen_key(id: &str) -> String {
    format!("tip:{id}")
}

fn used_key(flag: &str) -> String {
    format!("used:{flag}")
}

/// The things the timed tips watch you do (`unless` in the data).
pub const WATCHED: [&str; 14] = ["map", "ping", "inside", "air", "build", "power", "diplomacy", "log", "crew", "save", "salvage", "faction_dock", "lead", "course"];

/// Something happened that a tip might answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Happened {
    /// A crew member died: how ("air", "decompression", "fire", "blast",
    /// "other"), and who.
    Death(&'static str, String),
    /// The ship arrived in a star system.
    NewSystem,
    /// A message was shown.
    Toast(String),
}

/// A death's cause, as the tips name it.
pub fn cause_of(source: &CrewDamageSource) -> &'static str {
    match source {
        CrewDamageSource::Suffocation => "air",
        CrewDamageSource::Decompression => "decompression",
        CrewDamageSource::Fire => "fire",
        CrewDamageSource::Explosion => "blast",
        _ => "other",
    }
}

/// The event tip that answers what happened, with its words filled in.
pub fn event_tip(happened: &Happened) -> Option<(&'static TipDef, String)> {
    let events = &data().events;
    match happened {
        Happened::Death(cause, name) => {
            let on = format!("death:{cause}");
            events.iter().find(|t| t.on == on).map(|t| (t, t.text.replace("{name}", name)))
        }
        Happened::NewSystem => events.iter().find(|t| t.on == "new_system").map(|t| (t, t.text.clone())),
        Happened::Toast(message) if !message.starts_with(TIP_PREFIX) => events
            .iter()
            .find(|t| t.on.strip_prefix("toast:").is_some_and(|words| message.contains(words)))
            .map(|t| (t, t.text.clone())),
        Happened::Toast(_) => None,
    }
}

/// The timed tip to show next: the first not yet seen, about something not
/// yet done. None when there is nothing left to teach.
pub fn next_timed(seen: &TipsSeen) -> Option<&'static TipDef> {
    data().timed.iter().find(|t| !seen.seen(&t.id) && (t.unless.is_empty() || !seen.used(&t.unless)))
}

/// Event tips waiting their turn, and the two clocks.
#[derive(Resource)]
pub struct TipClock {
    waiting: Vec<(String, String)>,
    /// Seconds since the last event tip.
    since_event: f32,
    /// Seconds of flight since the last timed tip.
    flight: f32,
}

impl Default for TipClock {
    fn default() -> Self {
        // The first event tip needn't wait for an earlier one.
        Self { waiting: Vec::new(), since_event: f32::MAX, flight: 0.0 }
    }
}

/// Seconds of flight between timed tips: the data's, or
/// `AFTERLIGHT_TIP_EVERY=<secs>` to see them sooner.
fn every() -> f32 {
    static EVERY: OnceLock<f32> = OnceLock::new();
    *EVERY.get_or_init(|| std::env::var("AFTERLIGHT_TIP_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(data().every_seconds))
}

fn show_tip(notes: &mut MessageWriter<ShowNotification>, text: &str) {
    notes.write(ShowNotification { message: format!("{TIP_PREFIX}{text}"), notification_type: NotificationType::Info, duration: TIP_SECONDS });
}

/// What happened this frame that a tip might answer: deaths, arrivals in a
/// system, and the game's own messages (a refused jump, a full hold...).
/// Answers not yet shown wait their turn.
fn notice_events(
    mut deaths: MessageReader<CrewDied>,
    mut arrivals: MessageReader<crate::celestial::events::WarpJumpCompleted>,
    mut toasts: MessageReader<ShowNotification>,
    seen: Res<TipsSeen>,
    mut clock: ResMut<TipClock>,
) {
    let mut happened: Vec<Happened> = deaths.read().map(|d| Happened::Death(cause_of(&d.cause), d.name.clone())).collect();
    happened.extend(arrivals.read().filter(|a| a.system_id.is_some_and(|id| id != 0)).map(|_| Happened::NewSystem));
    happened.extend(toasts.read().map(|t| Happened::Toast(t.message.clone())));
    for h in happened {
        let Some((tip, text)) = event_tip(&h) else { continue };
        if !seen.seen(&tip.id) && !clock.waiting.iter().any(|(id, _)| *id == tip.id) {
            clock.waiting.push((tip.id.clone(), text));
        }
    }
}

/// Note the things the timed tips watch for, once each.
#[allow(clippy::too_many_arguments)]
fn watch_what_you_do(
    keyboard: Res<ButtonInput<KeyCode>>,
    state: Res<State<GameState>>,
    salvaging: Query<(), With<crate::crew::eva_salvage::EvaSalvaging>>,
    market: Option<Res<crate::resources::MarketEvents>>,
    mut seen: ResMut<TipsSeen>,
) {
    let flying = *state.get() == GameState::Exploring;
    let keys = [
        (KeyCode::KeyM, "map"),
        (KeyCode::KeyZ, "ping"),
        (KeyCode::Period, "inside"),
        (KeyCode::KeyQ, "air"),
        (KeyCode::KeyB, "build"),
        (KeyCode::KeyX, "diplomacy"),
        (KeyCode::KeyL, "log"),
        (KeyCode::KeyC, "crew"),
        (KeyCode::F1, "save"),
        (KeyCode::Comma, "lead"),
        (KeyCode::Slash, "course"),
    ];
    let mut done: Vec<&str> = keys.iter().filter(|(k, _)| keyboard.just_pressed(*k)).map(|(_, f)| *f).collect();
    // U is the power panel only in flight; at a berth it opens the services.
    if flying && keyboard.just_pressed(KeyCode::KeyU) {
        done.push("power");
    }
    if !salvaging.is_empty() {
        done.push("salvage");
    }
    if *state.get() == GameState::Docked && market.is_some_and(|m| m.dock_terms.as_ref().is_some_and(|t| t.faction.is_some())) {
        done.push("faction_dock");
    }
    for flag in done {
        // Read before writing, so a frame that changes nothing doesn't count
        // as a change (save_tips writes on change).
        if !seen.used(flag) {
            seen.0.insert(used_key(flag));
        }
    }
}

/// Show the next event tip waiting, no sooner than the data's spacing after
/// the last; drop them all in training, or with tips off.
fn release_event_tips(
    time: Res<Time>,
    mut clock: ResMut<TipClock>,
    mut seen: ResMut<TipsSeen>,
    tutorial: Option<Res<Tutorial>>,
    settings: Option<Res<GameSettings>>,
    mut notes: MessageWriter<ShowNotification>,
) {
    clock.since_event = (clock.since_event + time.delta_secs()).min(f32::MAX / 2.0);
    if clock.waiting.is_empty() {
        return;
    }
    if tutorial.is_some_and(|t| t.active) || !tips_on(settings.as_deref()) {
        clock.waiting.clear();
        return;
    }
    if clock.since_event < data().between_event_tips {
        return;
    }
    let (id, text) = clock.waiting.remove(0);
    if seen.seen(&id) {
        return;
    }
    seen.0.insert(seen_key(&id));
    clock.since_event = 0.0;
    info!("TIP {id}: {text}");
    show_tip(&mut notes, &text);
}

/// One timed tip every so many seconds of flight: never over a card, in
/// training, or with guns on you.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn timed_tips(
    time: Res<Time>,
    state: Res<State<GameState>>,
    mut clock: ResMut<TipClock>,
    mut seen: ResMut<TipsSeen>,
    cards: Option<Res<LogQueue>>,
    tutorial: Option<Res<Tutorial>>,
    settings: Option<Res<GameSettings>>,
    player: Query<(Entity, &Transform), With<Ship>>,
    hostiles: Query<(&Transform, &crate::ai_ship::components::AiShipTarget), (With<crate::ai_ship::components::AiShip>, Without<crate::ai_ship::components::AiShipWreck>)>,
    mut notes: MessageWriter<ShowNotification>,
) {
    if *state.get() != GameState::Exploring || !tips_on(settings.as_deref()) {
        return;
    }
    let Ok((you, at)) = player.single() else { return };
    let no_cards = LogQueue::default();
    let cards = cards.as_deref().unwrap_or(&no_cards);
    let guns = hostiles.iter().map(|(tf, target)| (tf.translation.truncate(), target.entity));
    if !crate::narrative::beats::fit_moment(cards, tutorial.is_some_and(|t| t.active), you, at.translation.truncate(), guns) {
        return;
    }
    clock.flight += time.delta_secs();
    if clock.flight < every() {
        return;
    }
    clock.flight = 0.0;
    let Some(tip) = next_timed(&seen) else { return };
    seen.0.insert(seen_key(&tip.id));
    info!("TIP {} (timed): {}", tip.id, tip.text);
    show_tip(&mut notes, &tip.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tip comes up once, however often its moment comes round, and one
    /// tip seen doesn't use up another.
    #[test]
    fn each_tip_comes_up_once() {
        let mut seen = TipsSeen::default();
        assert!(seen.first_time(&BREACH));
        assert!(!seen.first_time(&BREACH));
        assert!(seen.first_time(&BROWNOUT));
    }

    /// One seen on an earlier run queues nothing (and so writes nothing).
    #[test]
    fn a_tip_seen_before_queues_nothing() {
        let mut seen = TipsSeen(BTreeSet::from([BREACH.id.to_string()]));
        let mut queue = LogQueue::default();
        seen.show(&BREACH, &mut queue, true);
        assert!(queue.pending.is_empty());
    }

    /// A tip is headed by whoever is there to give it: the chief, or with
    /// him dead, the ship.
    #[test]
    fn a_tip_is_in_the_voice_of_whoever_is_left() {
        for (marlow, who) in [(true, "CHIEF MARLOW"), (false, "HALYARD")] {
            let mut seen = TipsSeen::default();
            let mut queue = LogQueue::default();
            seen.0.insert("not_this_one".into());
            let (title, text) = crate::narrative::marlow::tip(BROWNOUT.id, marlow).unwrap();
            // Queue by hand what show() would, without writing meta/tips.json.
            assert!(seen.first_time(&BROWNOUT));
            queue.push_card(crate::narrative::marlow::kicker(marlow), title.to_string(), text.to_string());
            assert_eq!(queue.pending.len(), 1);
            assert_eq!(crate::narrative::marlow::kicker(marlow), who);
        }
    }

    use bevy::state::app::StatesPlugin;

    /// An app with the TIP systems, in flight, with a ship and nothing on
    /// screen. The clock is owned by the test (see bevy_headless_test_time).
    fn tip_app() -> App {
        let mut app = App::new();
        app.add_plugins(StatesPlugin)
            .insert_state(GameState::Exploring)
            .init_resource::<Time>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<CrewDied>()
            .add_message::<crate::celestial::events::WarpJumpCompleted>()
            .add_message::<ShowNotification>()
            .init_resource::<TipsSeen>()
            .init_resource::<TipClock>()
            .init_resource::<LogQueue>()
            .insert_resource(Tutorial::default())
            .insert_resource(GameSettings::default())
            .add_systems(Update, (notice_events, watch_what_you_do, release_event_tips, timed_tips).chain());
        app.world_mut().spawn((Ship, Transform::default()));
        app
    }

    fn wait(app: &mut App, secs: f32) {
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs_f32(secs));
        app.update();
    }

    /// The TIPs shown since the last look.
    fn tips_shown(app: &mut App) -> Vec<String> {
        app.world_mut()
            .resource_mut::<Messages<ShowNotification>>()
            .drain()
            .map(|n| n.message)
            .filter(|m| m.starts_with(TIP_PREFIX))
            .collect()
    }

    fn die(app: &mut App, name: &str, cause: CrewDamageSource) {
        let crew = app.world_mut().spawn_empty().id();
        app.world_mut().write_message(CrewDied { crew, name: name.into(), cause });
    }

    /// A death gets the tip for how it happened, with the name in it.
    #[test]
    fn a_death_gets_the_tip_for_its_cause() {
        for (source, id) in [
            (CrewDamageSource::Suffocation, "death_air"),
            (CrewDamageSource::Decompression, "death_decompression"),
            (CrewDamageSource::Fire, "death_fire"),
            (CrewDamageSource::Explosion, "death_blast"),
            (CrewDamageSource::Boarders, "death_other"),
            (CrewDamageSource::Unknown, "death_other"),
        ] {
            let (tip, text) = event_tip(&Happened::Death(cause_of(&source), "Okafor".into())).unwrap();
            assert_eq!(tip.id, id);
            assert!(text.contains("Okafor") && !text.contains('{'), "{text}");
        }
        let mut app = tip_app();
        die(&mut app, "Okafor", CrewDamageSource::Suffocation);
        wait(&mut app, 0.1);
        let shown = tips_shown(&mut app);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].contains("Okafor ran out of air") && shown[0].contains("[Q]"), "{}", shown[0]);
    }

    /// Each tip shows once, ever: a second death the same way, or the same
    /// message again, shows nothing; and two at once come one after the
    /// other, spaced, not both at once.
    #[test]
    fn each_tip_shows_once_ever() {
        let mut app = tip_app();
        die(&mut app, "Okafor", CrewDamageSource::Suffocation);
        app.world_mut().write_message(ShowNotification { message: "Fuel at 25%! Consider conserving engine power.".into(), notification_type: NotificationType::Warning, duration: 4.0 });
        wait(&mut app, 0.1);
        assert_eq!(tips_shown(&mut app).len(), 1, "two tips at once");
        wait(&mut app, data().between_event_tips * 0.5);
        assert!(tips_shown(&mut app).is_empty(), "the second came too soon");
        wait(&mut app, data().between_event_tips);
        let second = tips_shown(&mut app);
        assert!(second.len() == 1 && second[0].contains("Refuel"), "{second:?}");
        // The same again: nothing, however long you wait.
        die(&mut app, "Vega", CrewDamageSource::Suffocation);
        wait(&mut app, 0.1);
        wait(&mut app, data().between_event_tips * 2.0);
        assert!(tips_shown(&mut app).is_empty(), "a tip came twice");
        // And it's remembered as seen, which is what is saved.
        let seen = app.world().resource::<TipsSeen>();
        assert!(seen.seen("death_air") && seen.seen("fuel_low"));
        let back: TipsSeen = serde_json::from_str(&serde_json::to_string(seen).unwrap()).unwrap();
        assert!(back.seen("death_air"));
    }

    /// A tip of our own never sets off another, and an unrelated message
    /// sets off nothing.
    #[test]
    fn tips_do_not_answer_tips() {
        for e in &data().events {
            assert!(event_tip(&Happened::Toast(format!("{TIP_PREFIX}{}", e.text))).is_none(), "{} answers itself", e.id);
        }
        assert!(event_tip(&Happened::Toast("Warp complete! Arrived at Kestrel".into())).is_none());
    }

    /// Timed tips come after the data's interval of flight, not before, one
    /// at a time, and skip what you have already done.
    #[test]
    fn timed_tips_wait_eight_minutes_of_flight() {
        assert_eq!(data().every_seconds, 480.0, "the agreed interval is eight minutes");
        let mut app = tip_app();
        wait(&mut app, every() - 5.0);
        assert!(tips_shown(&mut app).is_empty(), "a timed tip came early");
        wait(&mut app, 6.0);
        let first = tips_shown(&mut app);
        assert_eq!(first.len(), 1);
        assert!(first[0].contains(&data().timed[0].text), "{first:?}");
        wait(&mut app, 1.0);
        assert!(tips_shown(&mut app).is_empty(), "two timed tips back to back");
    }

    #[test]
    fn timed_tips_skip_what_you_have_done() {
        let mut seen = TipsSeen::default();
        assert_eq!(next_timed(&seen).map(|t| t.id.as_str()), Some(data().timed[0].id.as_str()));
        // Opened the map: its tip is skipped.
        seen.0.insert(used_key(&data().timed[0].unless));
        let next = next_timed(&seen).unwrap();
        assert_ne!(next.id, data().timed[0].id);
        // Pressing the key is what counts.
        let mut app = tip_app();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyM);
        app.update();
        assert!(app.world().resource::<TipsSeen>().used("map"));
        // Everything seen: nothing more is shown.
        let mut all = TipsSeen::default();
        for t in &data().timed {
            all.0.insert(seen_key(&t.id));
        }
        assert!(next_timed(&all).is_none());
    }

    /// No timed tip over a card, in training, or in a fight; and no event tip
    /// in training: they are dropped, not saved for later.
    #[test]
    fn no_tip_in_a_fight_over_a_card_or_in_training() {
        let mut app = tip_app();
        app.world_mut().resource_mut::<LogQueue>().push_card("X", "t".into(), "b".into());
        wait(&mut app, every() + 1.0);
        assert!(tips_shown(&mut app).is_empty(), "a tip over a card");
        app.world_mut().resource_mut::<LogQueue>().pending.clear();
        // A ship with its guns on you, close by.
        let you = app.world_mut().query_filtered::<Entity, With<Ship>>().single(app.world()).unwrap();
        let foe = app
            .world_mut()
            .spawn((
                crate::ai_ship::components::AiShip,
                Transform::from_xyz(3_000.0, 0.0, 0.0),
                crate::ai_ship::components::AiShipTarget { entity: Some(you), ..Default::default() },
            ))
            .id();
        wait(&mut app, every() + 1.0);
        assert!(tips_shown(&mut app).is_empty(), "a tip in a fight");
        app.world_mut().despawn(foe);
        // In training: the clock holds and event tips are dropped.
        app.world_mut().resource_mut::<Tutorial>().active = true;
        die(&mut app, "Okafor", CrewDamageSource::Fire);
        wait(&mut app, every() + 1.0);
        assert!(tips_shown(&mut app).is_empty(), "a tip in training");
        app.world_mut().resource_mut::<Tutorial>().active = false;
        wait(&mut app, 1.0);
        let after = tips_shown(&mut app);
        assert!(after.iter().all(|m| !m.contains("Okafor")), "a training-time death tip came later: {after:?}");
    }

    /// Tips off: none at all, of either kind, and the first-time cards too.
    #[test]
    fn tips_off_means_none() {
        let mut app = tip_app();
        app.world_mut().resource_mut::<GameSettings>().tips = false;
        die(&mut app, "Okafor", CrewDamageSource::Suffocation);
        wait(&mut app, every() + 1.0);
        wait(&mut app, 1.0);
        assert!(tips_shown(&mut app).is_empty());
        assert!(!tips_on(Some(&GameSettings { tips: false, ..default() })));
        assert!(tips_on(None));
        // Reset brings them all back.
        let mut seen = TipsSeen::default();
        seen.0.insert(seen_key("death_air"));
        seen.0.insert(used_key("map"));
        seen.0.insert(BREACH.id.to_string());
        seen.reset();
        assert!(!seen.seen("death_air") && !seen.used("map") && seen.first_time(&BREACH));
    }

    /// A settings file from before tips existed loads with them on.
    #[test]
    fn old_settings_load_with_tips_on() {
        let old: GameSettings = serde_json::from_str(r#"{"master_volume":0.5,"muted":true}"#).unwrap();
        assert!(old.tips);
        assert!(GameSettings::default().tips);
        let off: GameSettings = serde_json::from_str(r#"{"tips":false}"#).unwrap();
        assert!(!off.tips);
    }

    /// Every tip is plain ASCII, short, names a key, and is set off by
    /// something that can happen: a cause, an arrival, a message the game
    /// really shows (its words are found in the source), or a thing the
    /// game watches you do.
    #[test]
    fn every_tip_is_plain_short_and_names_a_key() {
        fn source(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    source(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("tips.rs") {
                    out.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut code = String::new();
        source(std::path::Path::new("src"), &mut code);
        let d = data();
        let mut ids: Vec<&str> = d.events.iter().chain(&d.timed).map(|t| t.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), d.events.len() + d.timed.len(), "two tips share an id");
        for t in d.events.iter().chain(&d.timed) {
            assert!(t.text.is_ascii(), "{}: not plain ASCII", t.id);
            assert!(t.text.split_whitespace().count() <= 30, "{}: too long for a toast", t.id);
            assert!(t.text.contains('[') && t.text.contains(']'), "{}: names no key", t.id);
        }
        for t in &d.events {
            match t.on.split_once(':') {
                Some(("death", cause)) => assert!(["air", "decompression", "fire", "blast", "other"].contains(&cause), "{}: no such cause", t.id),
                Some(("toast", words)) => assert!(code.contains(words), "{}: the game never says '{words}'", t.id),
                None => assert_eq!(t.on, "new_system", "{}: can't read 'on'", t.id),
                _ => panic!("{}: can't read 'on': {}", t.id, t.on),
            }
        }
        for t in &d.timed {
            assert!(WATCHED.contains(&t.unless.as_str()), "{}: nothing watches for '{}'", t.id, t.unless);
        }
        // Every cause a death can have is answered.
        for cause in ["air", "decompression", "fire", "blast", "other"] {
            assert!(event_tip(&Happened::Death(cause, "X".into())).is_some(), "no tip for a death by {cause}");
        }
    }
}
