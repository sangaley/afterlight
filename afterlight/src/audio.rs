use bevy::prelude::*;
use bevy::audio::{AudioSink, AudioSinkPlayback, Volume};
use rand::Rng;
use std::collections::HashMap;

use crate::components::{ModuleType, Ship, ShipPhysics};
use crate::combat::shell::Load;
use crate::events::*;
use crate::resources::InputState;
use crate::states::GameState;
use crate::celestial::events::WarpJumpStarted;
use crate::ui::menu_buttons::GameSettings;

// ============================================================================
// AUDIO PLUGIN
// Everything is event-driven: gameplay systems write messages (WeaponFired,
// ModuleExploded, HullBreached, ...) and the systems here turn them into
// one-shot AudioPlayer entities or manage the persistent loops (engine,
// ambient drone, alarm).
// ============================================================================

// Per-bus volume scalars. Sounds multiply their own base volume by one of these.
const SFX_VOL: f32 = 0.8;
/// Kill switch for weapon fire sounds only (explosions/impacts unaffected).
const WEAPON_FIRE_SOUNDS: bool = true;
/// The hum of the ship round you, the only thing under everything. It's there
/// to be missed if it stopped, not to be listened to.
const HUM_VOL: f32 = 0.10;
const UI_VOL: f32 = 0.45;
const ALARM_VOL: f32 = 0.30;
const ENGINE_MAX_VOL: f32 = 0.40;

/// Distance (world units) beyond which off-ship sounds are inaudible.
const AUDIBLE_RANGE: f32 = 30_000.0;

pub struct GameAudioPlugin;

impl Plugin for GameAudioPlugin {
    fn build(&self, app: &mut App) {
        // AFTERLIGHT_MUTE=1 (every automated run): silent from the first frame,
        // before any sound can start -- not from whenever the settings are
        // first applied, by which time a loop could already be playing.
        if std::env::var("AFTERLIGHT_MUTE").ok().as_deref() == Some("1") {
            app.insert_resource(GlobalVolume::new(Volume::Linear(0.0)));
        }
        app
            .init_resource::<AlarmState>()
            .add_plugins(crate::music::MusicPlugin)
            .add_systems(Startup, load_audio)
            .add_systems(OnEnter(GameState::Exploring), (start_flight_loops, launch_audio))
            .add_systems(OnEnter(GameState::StationDocked), (start_station_loops, docking_audio))
            .add_systems(OnExit(GameState::StationDocked), stop_station_loops)
            // Deliberately NOT OnExit(Exploring). That fired on every pause,
            // on docking, and on entering the ending — despawning the hum,
            // engine and alarm loops and restarting them from
            // sample zero on the way back. Pausing mid-fight hard-cut the
            // whole soundscape, and the 2.5-minute ending played in total
            // silence because Truth is entered from Exploring.
            .add_systems(OnEnter(GameState::MainMenu), stop_flight_loops)
            .add_systems(OnEnter(GameState::GameOver), stop_flight_loops)
            .add_systems(Update, (
                weapon_fired_audio,
                explosion_audio,
                alarm_audio,
                warp_audio,
                engine_loop_volume,
                ship_damaged_audio,
                update_ambient_volume,
            ).run_if(in_state(GameState::Exploring)))
            // Before Bevy starts what was queued (its audio runs after the
            // transforms are propagated).
            .add_systems(PostUpdate, gate_new_sounds.before(bevy::transform::TransformSystems::Propagate))
            .add_systems(Update, (
                ui_click_audio,
                notification_audio,
                build_audio,
            ));
    }
}

// ============================================================================
// ASSETS
// ============================================================================

#[derive(Resource)]
pub struct GameAudio {
    /// By voice (tools/audio/build_sfx.py makes them), a few takes each.
    weapons: HashMap<Voice, Vec<Handle<AudioSource>>>,
    hull_hits: Vec<Handle<AudioSource>>,
    hull_hits_heavy: Vec<Handle<AudioSource>>,
    blast_small: Vec<Handle<AudioSource>>,
    blast_medium: Vec<Handle<AudioSource>>,
    blast_large: Vec<Handle<AudioSource>>,
    engine_loop: Handle<AudioSource>,
    warps: Vec<Handle<AudioSource>>,
    /// The ship's own interior, and the station's.
    hum: Handle<AudioSource>,
    alarm_loop: Handle<AudioSource>,
    launch: Handle<AudioSource>,
    /// Mass seating on mass: docking, and a block going into place.
    clunks: Vec<Handle<AudioSource>>,
    keys: Vec<Handle<AudioSource>>,
    info: Handle<AudioSource>,
    good: Handle<AudioSource>,
    warning: Handle<AudioSource>,
    danger: Handle<AudioSource>,
}

fn load_audio(mut commands: Commands, assets: Res<AssetServer>) {
    let set = |name: &str, n: usize| -> Vec<Handle<AudioSource>> {
        (1..=n).map(|i| assets.load(format!("audio/{name}_{i}.ogg"))).collect()
    };
    let one = |name: &str| -> Handle<AudioSource> { assets.load(format!("audio/{name}_1.ogg")) };
    commands.insert_resource(GameAudio {
        weapons: Voice::all()
            .into_iter()
            .map(|v| {
                let (name, takes) = v.files();
                (v, (1..=takes).map(|n| assets.load(format!("audio/weapons/{name}_{n}.ogg"))).collect())
            })
            .collect(),
        hull_hits: set("impacts/hull_hit", 4),
        hull_hits_heavy: set("impacts/hull_hit_heavy", 3),
        blast_small: set("impacts/blast_small", 3),
        blast_medium: set("impacts/blast_medium", 2),
        blast_large: set("impacts/blast_large", 2),
        engine_loop: one("ship/engine_loop"),
        warps: set("ship/warp", 2),
        hum: assets.load("audio/ambient/interior_hum.ogg"),
        alarm_loop: one("ship/alarm_loop"),
        launch: one("ship/launch"),
        clunks: set("ship/clunk", 2),
        keys: set("interface/key", 3),
        info: one("interface/info"),
        good: one("interface/good"),
        warning: one("interface/warning"),
        danger: one("interface/danger"),
    });
}

// ============================================================================
// HELPERS
// ============================================================================

fn play_oneshot(commands: &mut Commands, handle: Handle<AudioSource>, volume: f32) {
    commands.spawn((
        AudioPlayer(handle),
        PlaybackSettings::DESPAWN.with_volume(Volume::Linear(volume)),
    ));
}

/// A one-shot at a pitch: `speed` 1.0 is as recorded, lower is bigger. A
/// little is always added or taken, so the same take twice isn't heard as one.
fn play_pitched(commands: &mut Commands, rng: &mut impl Rng, handle: Handle<AudioSource>, volume: f32, speed: f32) {
    let speed = speed * rng.gen_range(0.95..1.05);
    commands.spawn((
        AudioPlayer(handle),
        PlaybackSettings::DESPAWN.with_volume(Volume::Linear(volume)).with_speed(speed),
    ));
}

/// The most one-shots that start in one frame: the loudest go.
const NEW_SOUNDS_PER_FRAME: usize = 6;

/// Every sound decodes its file from the top when it starts -- a millisecond
/// or more each -- and a fight's cook-offs and kills queued a dozen in one
/// frame, heard or not: muted, or too far off to make out. A one-shot too
/// quiet to hear is dropped before it starts, and past the first few in a
/// frame the quietest are.
fn gate_new_sounds(
    mut commands: Commands,
    global: Res<GlobalVolume>,
    fresh: Query<(Entity, &PlaybackSettings, &AudioPlayer), Added<AudioPlayer>>,
    time: Res<Time<Real>>,
    mut trace: Local<Option<bool>>,
) {
    // AFTERLIGHT_SOUND_TRACE=1 names every sound as it's asked for, before
    // the gate: a muted run can still be read.
    let trace = *trace.get_or_insert_with(|| std::env::var("AFTERLIGHT_SOUND_TRACE").is_ok());
    let master = master(&global);
    let mut heard: Vec<(f32, Entity)> = Vec::new();
    for (entity, settings, player) in &fresh {
        if trace {
            let file = player.0.path().map(|p| p.to_string()).unwrap_or_default();
            info!("SOUND t={:.1} {file} vol {:.3} speed {:.2}", time.elapsed_secs(), settings.volume.to_linear(), settings.speed);
        }
        if !matches!(settings.mode, bevy::audio::PlaybackMode::Despawn) {
            continue;
        }
        let loudness = settings.volume.to_linear() * master;
        if loudness < 0.005 {
            commands.entity(entity).try_despawn();
        } else {
            heard.push((loudness, entity));
        }
    }
    if heard.len() > NEW_SOUNDS_PER_FRAME {
        heard.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, entity) in heard.drain(NEW_SOUNDS_PER_FRAME..) {
            commands.entity(entity).try_despawn();
        }
    }
}

fn pick<'a>(rng: &mut impl Rng, v: &'a [Handle<AudioSource>]) -> &'a Handle<AudioSource> {
    &v[rng.gen_range(0..v.len())]
}

/// Quadratic falloff with distance from the player ship. Player-originated
/// sounds pass distance 0.0 and get full volume.
fn attenuate(volume: f32, distance: f32) -> f32 {
    let t = (1.0 - (distance / AUDIBLE_RANGE).clamp(0.0, 1.0)).powi(2);
    volume * t
}

fn player_pos(ship_query: &Query<&Transform, With<Ship>>) -> Vec2 {
    ship_query.single().map(|t| t.translation.truncate()).unwrap_or(Vec2::ZERO)
}

// ============================================================================
// WEAPONS
// ============================================================================

/// The four sizes of built gun, each its own recordings.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Bore {
    Small,
    Light,
    Medium,
    Big,
}

/// What a weapon sounds like.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Voice {
    /// A built gun: how big, and what it's throwing.
    Gun(Bore, Load),
    Cannon,
    Railgun,
    Coilgun,
    Gatling,
    Laser,
    Plasma,
    Ion,
    Emp,
    Missile,
    HeavyMissile,
    Cluster,
}

impl Voice {
    fn all() -> Vec<Voice> {
        let mut all = vec![
            Voice::Cannon, Voice::Railgun, Voice::Coilgun, Voice::Gatling, Voice::Laser, Voice::Plasma,
            Voice::Ion, Voice::Emp, Voice::Missile, Voice::HeavyMissile, Voice::Cluster,
        ];
        for bore in [Bore::Small, Bore::Light, Bore::Medium, Bore::Big] {
            for load in [Load::Ap, Load::He, Load::Frag, Load::Heat, Load::Emp, Load::Fire] {
                all.push(Voice::Gun(bore, load));
            }
        }
        all
    }

    /// Its files' name, and how many takes there are.
    fn files(self) -> (String, usize) {
        let (name, takes) = match self {
            Voice::Gun(bore, load) => {
                let bore = match bore {
                    Bore::Small => "small",
                    Bore::Light => "light",
                    Bore::Medium => "medium",
                    Bore::Big => "big",
                };
                let load = match load {
                    Load::Ap => "ap",
                    Load::He => "he",
                    Load::Frag => "frag",
                    Load::Heat => "heat",
                    Load::Emp => "emp",
                    Load::Fire => "fire",
                };
                return (format!("gun_{bore}_{load}"), 2);
            }
            Voice::Cannon => ("cannon", 3),
            Voice::Railgun => ("railgun", 2),
            Voice::Coilgun => ("coilgun", 2),
            Voice::Gatling => ("gatling", 3),
            Voice::Laser => ("laser_beam", 2),
            Voice::Plasma => ("plasma", 2),
            Voice::Ion => ("ion", 2),
            Voice::Emp => ("emp", 1),
            Voice::Missile => ("missile", 2),
            Voice::HeavyMissile => ("missile_heavy", 2),
            Voice::Cluster => ("cluster", 2),
        };
        (name.to_string(), takes)
    }

    /// Volume, and the least seconds between two of them. The gatling's keeps
    /// a burst from stacking; the laser's (WeaponFired comes every frame it
    /// burns) starts the next stretch of beam as the last one fades.
    fn level(self) -> (f32, f64) {
        match self {
            Voice::Gun(Bore::Small, _) => (0.42, 0.06),
            Voice::Gun(Bore::Light, _) => (0.70, 0.09),
            Voice::Gun(Bore::Medium, _) => (0.90, 0.10),
            Voice::Gun(Bore::Big, _) => (1.10, 0.12),
            Voice::Cannon => (0.75, 0.07),
            Voice::Railgun => (0.80, 0.07),
            Voice::Coilgun => (0.60, 0.07),
            Voice::Gatling => (0.38, 0.06),
            Voice::Laser => (0.20, 1.3),
            Voice::Plasma => (0.60, 0.15),
            Voice::Ion => (0.50, 0.15),
            Voice::Emp => (0.65, 0.3),
            Voice::Missile => (0.55, 0.09),
            Voice::HeavyMissile => (0.70, 0.12),
            Voice::Cluster => (0.55, 0.2),
        }
    }
}

/// A weapon's voice and pitch. A built gun goes by its bore (20 to 500 mm,
/// 60 as it comes) and its shell: four sizes, each deeper still as the bore
/// grows, so what's shooting can be told by ear.
fn voice_of(weapon: ModuleType, gauge_mm: Option<f32>, load: Option<Load>) -> Option<(Voice, f32)> {
    let voice = match weapon {
        ModuleType::FiringPiece => {
            let mm = gauge_mm.unwrap_or(60.0).max(1.0);
            let (bore, made_for) = match mm {
                mm if mm < 60.0 => (Bore::Small, 40.0),
                mm if mm < 110.0 => (Bore::Light, 60.0),
                mm if mm < 260.0 => (Bore::Medium, 170.0),
                _ => (Bore::Big, 340.0),
            };
            return Some((Voice::Gun(bore, load.unwrap_or(Load::Ap)), (made_for / mm).powf(0.25).clamp(0.85, 1.15)));
        }
        ModuleType::Cannon => Voice::Cannon,
        ModuleType::Railgun => Voice::Railgun,
        ModuleType::Coilgun => Voice::Coilgun,
        ModuleType::Gatling => Voice::Gatling,
        ModuleType::Laser => Voice::Laser,
        ModuleType::PlasmaCaster => Voice::Plasma,
        ModuleType::IonDisruptor => Voice::Ion,
        ModuleType::EMPPulse => Voice::Emp,
        ModuleType::GuidedMissile | ModuleType::LaunchPad => Voice::Missile,
        ModuleType::HeavyMissile | ModuleType::RailLauncher | ModuleType::VlsSilo => Voice::HeavyMissile,
        ModuleType::ClusterRocket => Voice::Cluster,
        _ => return None,
    };
    Some((voice, 1.0))
}

fn weapon_fired_audio(
    mut events: MessageReader<WeaponFired>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    ship_query: Query<&Transform, With<Ship>>,
    time: Res<Time>,
    // Yours apart from theirs: a far gun of the same kind must not
    // swallow the shot you just fired.
    mut last_played: Local<HashMap<(Voice, bool), f64>>,
    mut commands: Commands,
) {
    if !WEAPON_FIRE_SOUNDS {
        events.clear();
        return;
    }
    let Some(audio) = audio else { return };
    let mut rng = rand::thread_rng();
    let now = time.elapsed_secs_f64();
    let ppos = player_pos(&ship_query);

    for ev in events.read() {
        let Some((voice, speed)) = voice_of(ev.weapon_type, ev.gauge_mm, ev.load) else { continue };
        let (base_vol, gap) = voice.level();
        let key = (voice, ev.from_player);
        if now - last_played.get(&key).copied().unwrap_or(f64::MIN) < gap {
            continue;
        }
        let Some(takes) = audio.weapons.get(&voice) else { continue };

        let dist = if ev.from_player { 0.0 } else { ev.position.distance(ppos) };
        let vol = attenuate(base_vol * SFX_VOL * settings.sfx_volume, dist);
        if vol < 0.01 { continue; }

        last_played.insert(key, now);
        let take = pick(&mut rng, takes).clone();
        play_pitched(&mut commands, &mut rng, take, vol, speed);
    }
}

// ============================================================================
// EXPLOSIONS / DESTRUCTION
// ============================================================================

fn explosion_audio(
    mut module_exploded: MessageReader<ModuleExploded>,
    mut ai_module_exploded: MessageReader<AiModuleExploded>,
    mut ai_destroyed: MessageReader<AiShipDestroyed>,
    mut hull_destroyed: MessageReader<HullSegmentDestroyed>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    ship_query: Query<&Transform, With<Ship>>,
    time: Res<Time>,
    mut last_hull_crunch: Local<f64>,
    // Yours and theirs: a magazine going takes a dozen modules in one frame,
    // and a dozen deep blasts on top of each other only crackle.
    mut last_blast: Local<[f64; 2]>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    let mut rng = rand::thread_rng();
    let ppos = player_pos(&ship_query);
    let sfx = SFX_VOL * settings.sfx_volume;

    let now = time.elapsed_secs_f64();
    const BLAST_GAP: f64 = 0.16;

    // Module detonations happen on the player's own ship — full volume.
    for _ in module_exploded.read() {
        if now - last_blast[0] < BLAST_GAP { continue; }
        last_blast[0] = now;
        let take = pick(&mut rng, &audio.blast_medium).clone();
        play_pitched(&mut commands, &mut rng, take, 0.8 * sfx, 1.0);
    }

    // Cook-offs on other ships: a bigger blast (a reactor, a full magazine)
    // is a deeper one, and not only a louder one.
    for ev in ai_module_exploded.read() {
        if now - last_blast[1] < BLAST_GAP { continue; }
        let vol = attenuate(0.7 * sfx, ev.position.distance(ppos));
        if vol < 0.01 { continue; }
        last_blast[1] = now;
        let big = ev.blast_damage >= 50.0;
        let take = pick(&mut rng, if big { &audio.blast_medium } else { &audio.blast_small }).clone();
        play_pitched(&mut commands, &mut rng, take, vol, 1.0);
    }

    // A ship dying is the big payoff.
    for ev in ai_destroyed.read() {
        let take = pick(&mut rng, &audio.blast_large).clone();
        play_pitched(&mut commands, &mut rng, take, attenuate(0.95 * sfx, ev.position.distance(ppos)), 1.0);
    }

    // Individual hull blocks popping — quiet, rate-limited so a volley
    // chewing through armor doesn't stack 15 copies in one frame.
    for _ in hull_destroyed.read() {
        if now - *last_hull_crunch < 0.2 { continue; }
        *last_hull_crunch = now;
        let take = pick(&mut rng, &audio.blast_small).clone();
        play_pitched(&mut commands, &mut rng, take, 0.4 * sfx, 1.0);
    }
}

// ============================================================================
// ALARM (hull breach)
// ============================================================================

#[derive(Resource, Default)]
struct AlarmState {
    /// Seconds of alarm remaining; each new breach tops it back up.
    remaining: f32,
}

#[derive(Component)]
struct AlarmLoopAudio;

fn alarm_audio(
    mut breaches: MessageReader<HullBreached>,
    mut state: ResMut<AlarmState>,
    time: Res<Time>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    alarm_query: Query<Entity, With<AlarmLoopAudio>>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };

    for _ in breaches.read() {
        state.remaining = 8.0;
    }

    if state.remaining > 0.0 {
        state.remaining -= time.delta_secs();
        if alarm_query.is_empty() {
            commands.spawn((
                AudioPlayer(audio.alarm_loop.clone()),
                PlaybackSettings::LOOP.with_volume(Volume::Linear(ALARM_VOL * settings.sfx_volume)),
                AlarmLoopAudio,
            ));
        }
    } else if let Ok(entity) = alarm_query.single() {
        commands.entity(entity).despawn();
    }
}

// ============================================================================
// WARP
// ============================================================================

fn warp_audio(
    mut jumps: MessageReader<WarpJumpStarted>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    let mut rng = rand::thread_rng();
    for _ in jumps.read() {
        play_oneshot(&mut commands, pick(&mut rng, &audio.warps).clone(), 0.95 * SFX_VOL * settings.sfx_volume);
    }
}

// ============================================================================
// PERSISTENT LOOPS (engine + the ship's hum)
// ============================================================================

#[derive(Component)]
struct EngineLoopAudio;

#[derive(Component)]
struct AmbientLoopAudio;

/// Station interior ambience. Runs while docked, which used to be silent.
#[derive(Component)]
struct StationLoopAudio;

fn start_flight_loops(
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    // Engine starts silent; engine_loop_volume drives it from throttle.
    commands.spawn((
        AudioPlayer(audio.engine_loop.clone()),
        PlaybackSettings::LOOP.with_volume(Volume::Linear(0.0)),
        EngineLoopAudio,
    ));
    commands.spawn((
        AudioPlayer(audio.hum.clone()),
        PlaybackSettings::LOOP.with_volume(Volume::Linear(HUM_VOL * settings.sfx_volume)),
        AmbientLoopAudio,
    ));
}

/// The master volume (and mute) as a factor. Bevy applies GlobalVolume only
/// when a sound starts; the loops below set their own volume every frame,
/// which used to replace it -- so Mute silenced one-shots while the engine,
/// ambient and dread loops played on. Every live set_volume multiplies by this.
pub(crate) fn master(global: &GlobalVolume) -> f32 {
    global.volume.to_linear()
}

fn start_station_loops(
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    existing: Query<Entity, With<StationLoopAudio>>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    if !existing.is_empty() {
        return;
    }
    let vol = HUM_VOL * settings.sfx_volume;
    commands.spawn((
        AudioPlayer(audio.hum.clone()),
        PlaybackSettings::LOOP.with_volume(Volume::Linear(vol)),
        StationLoopAudio,
    ));
    // There was a machine loop under the hum: three seconds of clank,
    // repeating for as long as you sat at the berth. Players heard it as a
    // fault, not as a station.
}

fn stop_station_loops(loops: Query<Entity, With<StationLoopAudio>>, mut commands: Commands) {
    for e in loops.iter() {
        commands.entity(e).despawn();
    }
}

/// Whether damage is something hitting the ship.
///
/// Starlight, radiation and fire are damage too, in a tick every few frames,
/// and each one used to creak: near a star the ship groaned five times a
/// second for as long as you stayed.
fn lands(source: &DamageSource) -> bool {
    !matches!(source, DamageSource::Radiation | DamageSource::Fire)
}

/// Being shot used to be silent.
///
/// ShipDamaged had no handler at all, and then it borrowed a hull creak, so
/// every hit was a door opening. A round into plate now: harder hits louder
/// and deeper.
fn ship_damaged_audio(
    mut events: MessageReader<ShipDamaged>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    time: Res<Time>,
    mut commands: Commands,
    mut last: Local<f32>,
) {
    let Some(audio) = audio else { return };
    let mut heaviest = 0.0f32;
    for e in events.read().filter(|e| lands(&e.source)) {
        heaviest = heaviest.max(e.amount);
    }
    if heaviest <= 0.0 {
        return;
    }
    // Rate limit: a burst of gatling hits is one sound, not thirty.
    let now = time.elapsed_secs();
    if now - *last < 0.18 {
        return;
    }
    *last = now;

    // Scale with the size of the hit so a graze and a shell are different.
    let weight = (heaviest / 120.0).clamp(0.0, 1.0);
    let mut rng = rand::thread_rng();
    let take = pick(&mut rng, if weight > 0.4 { &audio.hull_hits_heavy } else { &audio.hull_hits }).clone();
    play_pitched(&mut commands, &mut rng, take, (0.22 + weight * 0.45) * SFX_VOL * settings.sfx_volume, 1.08 - 0.16 * weight);
}

/// Nothing marked launch — the most cinematic beat in the first minute.
fn launch_audio(
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    play_oneshot(&mut commands, audio.launch.clone(), 0.7 * SFX_VOL * settings.sfx_volume);
}

/// Keep the hum in step with the SFX slider while it changes live.
fn update_ambient_volume(
    settings: Res<GameSettings>,
    mut sink_query: Query<&mut AudioSink, With<AmbientLoopAudio>>,
    global: Res<GlobalVolume>,
) {
    let Ok(mut sink) = sink_query.single_mut() else { return };
    // A sink only exists a frame after its sound starts: a mute set before
    // then never reached it, and the drone droned on in silent runs.
    if !settings.is_changed() && !global.is_changed() && !sink.is_added() {
        return;
    }
    {
        sink.set_volume(Volume::Linear(HUM_VOL * settings.sfx_volume * master(&global)));
    }
}

fn stop_flight_loops(
    loops: Query<
        Entity,
        Or<(
            With<EngineLoopAudio>,
            With<AmbientLoopAudio>,
            With<AlarmLoopAudio>,
        )>,
    >,
    mut state: ResMut<AlarmState>,
    mut commands: Commands,
) {
    state.remaining = 0.0;
    for entity in loops.iter() {
        commands.entity(entity).despawn();
    }
}

fn engine_loop_volume(
    input: Res<InputState>,
    settings: Res<GameSettings>,
    ship_query: Query<&ShipPhysics, With<Ship>>,
    mut sink_query: Query<&mut AudioSink, With<EngineLoopAudio>>,
    time: Res<Time>,
    mut current: Local<f32>,
    global: Res<GlobalVolume>,
) {
    let Ok(mut sink) = sink_query.single_mut() else { return };
    let throttle = ship_query.single().map(|p| p.throttle.abs()).unwrap_or(0.0);
    let intensity = throttle
        .max(input.movement.x.abs() * 0.5)
        .max(if input.brake { 0.4 } else { 0.0 });

    // Ease toward the target so thrust taps don't click the loop on/off.
    let target = intensity.clamp(0.0, 1.0) * ENGINE_MAX_VOL * settings.sfx_volume;
    let rate = if target > *current { 6.0 } else { 2.5 };
    *current += (target - *current) * (rate * time.delta_secs()).min(1.0);
    sink.set_volume(Volume::Linear(*current * master(&global)));
    // Harder is higher, a little: the drive working rather than turned up.
    let drive = (*current / (ENGINE_MAX_VOL * settings.sfx_volume).max(0.001)).clamp(0.0, 1.0);
    sink.set_speed(0.78 + 0.3 * drive);
}

// ============================================================================
// UI
// ============================================================================

fn ui_click_audio(
    interactions: Query<&Interaction, (Changed<Interaction>, With<Button>)>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    let mut rng = rand::thread_rng();
    for interaction in interactions.iter() {
        if *interaction == Interaction::Pressed {
            play_oneshot(&mut commands, pick(&mut rng, &audio.keys).clone(), UI_VOL * settings.ui_volume);
        }
    }
}

fn notification_audio(
    mut notifications: MessageReader<ShowNotification>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    time: Res<Time>,
    mut last: Local<f64>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    let now = time.elapsed_secs_f64();
    for ev in notifications.read() {
        if now - *last < 0.25 { continue; }
        *last = now;
        let handle = match ev.notification_type {
            NotificationType::Info => audio.info.clone(),
            NotificationType::Success => audio.good.clone(),
            NotificationType::Warning => audio.warning.clone(),
            NotificationType::Danger => audio.danger.clone(),
        };
        play_oneshot(&mut commands, handle, UI_VOL * settings.ui_volume);
    }
}

fn build_audio(
    mut placed: MessageReader<ModulePlaced>,
    mut removed: MessageReader<ModuleRemoved>,
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    let mut rng = rand::thread_rng();
    let vol = 0.45 * UI_VOL * settings.ui_volume.max(settings.sfx_volume * 0.5);
    for _ in placed.read() {
        let take = pick(&mut rng, &audio.clunks).clone();
        play_pitched(&mut commands, &mut rng, take, vol, 1.5);
    }
    for _ in removed.read() {
        let take = pick(&mut rng, &audio.clunks).clone();
        play_pitched(&mut commands, &mut rng, take, vol * 0.8, 1.2);
    }
}

/// Docking had a purpose-built sound that never played: DockingCompleted has
/// a handler and no writer anywhere in the codebase, so the only audible
/// confirmation was the generic notification blip. Driven off the state
/// change instead, which is the thing that actually happens.
fn docking_audio(
    audio: Option<Res<GameAudio>>,
    settings: Res<GameSettings>,
    mut commands: Commands,
) {
    let Some(audio) = audio else { return };
    if let Some(sound) = audio.clunks.first() {
        play_oneshot(&mut commands, sound.clone(), 0.75 * SFX_VOL * settings.sfx_volume);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every weapon that fires has a voice. The built guns -- nearly every
    /// gun in the fleet -- had none, and fired in silence.
    #[test]
    fn every_gun_makes_a_sound() {
        use ModuleType::*;
        for w in [FiringPiece, Cannon, Railgun, Coilgun, Gatling, Laser, PlasmaCaster, IonDisruptor, EMPPulse, HeavyMissile, GuidedMissile, ClusterRocket, LaunchPad, RailLauncher, VlsSilo] {
            assert!(voice_of(w, None, None).is_some(), "{w:?} is silent");
        }
    }

    #[test]
    fn a_bigger_bore_is_a_deeper_gun() {
        let at = |mm| voice_of(ModuleType::FiringPiece, Some(mm), Some(Load::He)).unwrap();
        assert_eq!([20.0, 60.0, 170.0, 500.0].map(|mm| at(mm).0), [Bore::Small, Bore::Light, Bore::Medium, Bore::Big].map(|b| Voice::Gun(b, Load::He)));
        assert!(at(500.0).1 < at(280.0).1 && at(225.0).1 < at(115.0).1);
    }

    #[test]
    fn the_shell_changes_the_shot() {
        use crate::combat::shell::{ShellBody, ShellDesign, ShellHead};
        let load = |head, bodies: &[ShellBody]| ShellDesign { head, bodies: bodies.to_vec(), ..default() }.load();
        assert_eq!(load(ShellHead::Ap, &[ShellBody::Solid]), Load::Ap);
        assert_eq!(load(ShellHead::Ap, &[ShellBody::He]), Load::He);
        assert_eq!(load(ShellHead::Heat, &[ShellBody::Solid]), Load::Heat);
        assert_eq!(load(ShellHead::Frag, &[ShellBody::Frag, ShellBody::ProximityFuse]), Load::Frag);
        assert_eq!(load(ShellHead::Emp, &[]), Load::Emp);
        assert_eq!(load(ShellHead::Incendiary, &[]), Load::Fire);
    }

    /// A star's heat and a fire aboard aren't something hitting the ship.
    #[test]
    fn only_what_lands_sounds_like_a_hit() {
        assert!(lands(&DamageSource::Gunfire) && lands(&DamageSource::Explosion) && lands(&DamageSource::Collision));
        assert!(!lands(&DamageSource::Radiation) && !lands(&DamageSource::Fire));
    }

    /// Every file the code asks for is there and the game can play it: a bad
    /// one is a silent gun, or a crash when it fires.
    #[test]
    fn every_sound_has_its_file() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/audio");
        let plays = |file: String| {
            let bytes = std::fs::read(root.join(&file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            let heard = bevy::audio::Decodable::decoder(&AudioSource { bytes: bytes.into() }).take(4000).count();
            assert_eq!(heard, 4000, "{file} decodes to {heard} samples");
        };
        for v in Voice::all() {
            let (name, takes) = v.files();
            for n in 1..=takes {
                plays(format!("weapons/{name}_{n}.ogg"));
            }
        }
        for (name, takes) in [("hull_hit", 4), ("hull_hit_heavy", 3), ("blast_small", 3), ("blast_medium", 2), ("blast_large", 2)] {
            for n in 1..=takes {
                plays(format!("impacts/{name}_{n}.ogg"));
            }
        }
        for name in ["ship/engine_loop_1", "ship/warp_1", "ship/warp_2", "ship/launch_1", "ship/clunk_1", "ship/clunk_2", "ship/alarm_loop_1", "interface/info_1", "interface/good_1", "interface/warning_1", "interface/danger_1"] {
            plays(format!("{name}.ogg"));
        }
    }

    /// Too quiet to hear is never started; past the first few in a frame
    /// the quietest go; loops are left alone.
    #[test]
    fn only_sounds_worth_hearing_start() {
        let mut app = App::new();
        app.insert_resource(GlobalVolume::new(Volume::Linear(1.0)));
        app.init_resource::<Time<Real>>();
        app.add_systems(Update, gate_new_sounds);
        let shot = |app: &mut App, v: f32| app.world_mut().spawn((AudioPlayer(Handle::<AudioSource>::default()), PlaybackSettings::DESPAWN.with_volume(Volume::Linear(v)))).id();
        let looped = app.world_mut().spawn((AudioPlayer(Handle::<AudioSource>::default()), PlaybackSettings::LOOP.with_volume(Volume::Linear(0.0)))).id();
        let silent = shot(&mut app, 0.001);
        let loud: Vec<Entity> = (0..NEW_SOUNDS_PER_FRAME).map(|i| shot(&mut app, 0.5 + i as f32 * 0.01)).collect();
        let quieter: Vec<Entity> = (0..3).map(|_| shot(&mut app, 0.1)).collect();
        app.update();
        let w = app.world();
        assert!(w.get_entity(looped).is_ok(), "a loop is never dropped");
        assert!(w.get_entity(silent).is_err());
        assert!(loud.iter().all(|e| w.get_entity(*e).is_ok()));
        assert!(quieter.iter().all(|e| w.get_entity(*e).is_err()));
    }
}
